import { EventEmitter } from 'node:events';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { PassThrough } from 'node:stream';
import type { ChildProcess, spawn } from 'node:child_process';

import { afterEach, describe, expect, it, vi } from 'vitest';

const ipcHandleMap = new Map<string, (...args: unknown[]) => unknown>();
const ipcOnMap = new Map<string, (...args: unknown[]) => unknown>();

vi.mock('electron', () => ({
  app: {
    on: vi.fn(),
    off: vi.fn(),
    getGPUFeatureStatus: vi.fn(() => ({})),
  },
  ipcMain: {
    handle: vi.fn((channel: string, handler: (...args: unknown[]) => unknown) => {
      ipcHandleMap.set(channel, handler);
    }),
    on: vi.fn((channel: string, handler: (...args: unknown[]) => unknown) => {
      ipcOnMap.set(channel, handler);
    }),
  },
  dialog: {
    showOpenDialog: vi.fn(async () => ({ canceled: true, filePaths: [] })),
    showSaveDialog: vi.fn(async () => ({ canceled: true, filePath: undefined })),
  },
  shell: {
    openExternal: vi.fn(async () => undefined),
    showItemInFolder: vi.fn(),
  },
}));

import { IPC_CHANNELS } from '../shared/ipcContract';
import {
  RENDERER_AUTO_RELOAD_MAX_ATTEMPTS,
  RendererCrashRecovery,
  buildRendererRecoveryDataUrl,
} from './crashReporter';
import { registerIpcHandlers, type IpcContext } from './ipc';
import { PreviewAssetScope } from './protocol';
import {
  DEFAULT_HOST_CALL_TIMEOUT_MS,
  SidecarManager,
  isWindowsOsShutdownExitCode,
  resolveHostCallTimeoutMs,
} from './sidecar';

interface FakeChildHandle {
  child: ChildProcess;
  emitReady: (port?: number) => void;
  exitWith: (code: number | null, signal?: NodeJS.Signals | null) => void;
}

function createFakeChild(pid = 42000): FakeChildHandle {
  const emitter = new EventEmitter();
  const stdout = new PassThrough();
  const stderr = new PassThrough();
  const stdin = new PassThrough();
  const fake = Object.assign(emitter, {
    pid,
    stdout,
    stderr,
    stdin,
    exitCode: null as number | null,
    signalCode: null as NodeJS.Signals | null,
    kill: vi.fn(() => {
      if (fake.exitCode === null && fake.signalCode === null) {
        fake.signalCode = 'SIGTERM';
        emitter.emit('exit', null, 'SIGTERM');
      }
      return true;
    }),
  });

  stdin.once('finish', () => {
    if (fake.exitCode === null && fake.signalCode === null) {
      fake.exitCode = 0;
      emitter.emit('exit', 0, null);
    }
  });

  return {
    child: fake as unknown as ChildProcess,
    emitReady(port = 41234) {
      stdout.write(
        `${JSON.stringify({
          type: 'dimo-server-ready',
          listen_addr: `127.0.0.1:${port}`,
          port,
          pid,
          protocol_version: '1.0',
        })}\n`
      );
    },
    exitWith(code: number | null, signal: NodeJS.Signals | null = null) {
      fake.exitCode = code;
      fake.signalCode = signal;
      emitter.emit('exit', code, signal);
    },
  };
}

function createSilentLogger() {
  return {
    info: vi.fn(),
    warn: vi.fn(),
    error: vi.fn(),
  };
}

describe('Windows OS shutdown exit-code filter & manualRestart', () => {
  const tempDirs: string[] = [];
  const managers: SidecarManager[] = [];

  afterEach(async () => {
    vi.useRealTimers();
    while (managers.length > 0) {
      await managers.pop()!.shutdown();
    }
    while (tempDirs.length > 0) {
      fs.rmSync(tempDirs.pop()!, { recursive: true, force: true });
    }
  });

  it('recognizes Windows OS shutdown exit codes 0x40010004 and 0xC0000142 only on win32', () => {
    expect(isWindowsOsShutdownExitCode(1073807364, 'win32')).toBe(true);
    expect(isWindowsOsShutdownExitCode(0x40010004, 'win32')).toBe(true);
    expect(isWindowsOsShutdownExitCode(3221225794, 'win32')).toBe(true);
    expect(isWindowsOsShutdownExitCode(0xc0000142, 'win32')).toBe(true);
    // Signed 32-bit representation of 0xC0000142
    expect(isWindowsOsShutdownExitCode(-1073741502, 'win32')).toBe(true);

    // Ordinary crash codes and non-Windows platforms must NOT be suppressed.
    expect(isWindowsOsShutdownExitCode(1, 'win32')).toBe(false);
    expect(isWindowsOsShutdownExitCode(0, 'win32')).toBe(false);
    expect(isWindowsOsShutdownExitCode(null, 'win32')).toBe(false);
    expect(isWindowsOsShutdownExitCode(0x40010004, 'darwin')).toBe(false);
    expect(isWindowsOsShutdownExitCode(0xc0000142, 'linux')).toBe(false);
  });

  it.each([
    { label: '0x40010004 (DBG_CONTROL_C)', code: 1073807364 },
    { label: '0xC0000142 (STATUS_DLL_INIT_FAILED)', code: 3221225794 },
  ])(
    'suppresses respawn and crash dumps on Windows exit $label',
    async ({ code }) => {
      const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-win-shutdown-'));
      tempDirs.push(dir);
      const fakeBin = path.join(dir, 'dimo-server.exe');
      fs.writeFileSync(fakeBin, '', 'utf8');

      let spawnCount = 0;
      const children: FakeChildHandle[] = [];
      const onUnexpectedExit = vi.fn();
      const onRestarted = vi.fn();
      const logger = createSilentLogger();

      const manager = new SidecarManager();
      managers.push(manager);

      const startPromise = manager.start({
        binaryPath: fakeBin,
        appVersion: '0.5.5-test',
        platform: 'win32',
        maxRestartAttempts: 3,
        restartBaseDelayMs: 10,
        logger,
        onUnexpectedExit,
        onRestarted,
        spawnProcess: (() => {
          spawnCount += 1;
          const handle = createFakeChild(50000 + spawnCount);
          children.push(handle);
          queueMicrotask(() => handle.emitReady(42000 + spawnCount));
          return handle.child;
        }) as unknown as typeof spawn,
      });

      await startPromise;
      expect(spawnCount).toBe(1);
      expect(manager.getStatus()).toBe('running');

      children[0]!.exitWith(code, null);
      await new Promise((r) => setTimeout(r, 50));

      expect(spawnCount).toBe(1);
      expect(onUnexpectedExit).not.toHaveBeenCalled();
      expect(onRestarted).not.toHaveBeenCalled();
      expect(logger.error).not.toHaveBeenCalled();
      expect(manager.getStatus()).toBe('stopped');
    }
  );

  it('suppresses respawn when app is already quitting', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-quitting-'));
    tempDirs.push(dir);
    const fakeBin = path.join(dir, 'dimo-server');
    fs.writeFileSync(fakeBin, '', 'utf8');

    let quitting = false;
    let spawnCount = 0;
    const children: FakeChildHandle[] = [];
    const onUnexpectedExit = vi.fn();

    const manager = new SidecarManager();
    managers.push(manager);

    await manager.start({
      binaryPath: fakeBin,
      appVersion: '0.5.5-test',
      isAppQuitting: () => quitting,
      restartBaseDelayMs: 10,
      logger: createSilentLogger(),
      onUnexpectedExit,
      spawnProcess: (() => {
        spawnCount += 1;
        const handle = createFakeChild(51000 + spawnCount);
        children.push(handle);
        queueMicrotask(() => handle.emitReady(43000 + spawnCount));
        return handle.child;
      }) as unknown as typeof spawn,
    });

    quitting = true;
    children[0]!.exitWith(1, null);
    await new Promise((r) => setTimeout(r, 40));

    expect(spawnCount).toBe(1);
    expect(onUnexpectedExit).not.toHaveBeenCalled();
  });

  it('manualRestart resets exhausted crash-loop backoff and restarts dimo-server', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-manual-restart-'));
    tempDirs.push(dir);
    const fakeBin = path.join(dir, 'dimo-server');
    fs.writeFileSync(fakeBin, '', 'utf8');

    let spawnCount = 0;
    const children: FakeChildHandle[] = [];
    const exits: Array<{ willRestart: boolean; attempt: number }> = [];
    const onRestarted = vi.fn();

    const manager = new SidecarManager();
    managers.push(manager);

    await manager.start({
      binaryPath: fakeBin,
      appVersion: '0.5.5-test',
      maxRestartAttempts: 1,
      restartBaseDelayMs: 10,
      restartWindowMs: 60_000,
      logger: createSilentLogger(),
      onUnexpectedExit: (info) => {
        exits.push({ willRestart: info.willRestart, attempt: info.attempt });
      },
      onRestarted,
      spawnProcess: (() => {
        spawnCount += 1;
        const handle = createFakeChild(52000 + spawnCount);
        children.push(handle);
        queueMicrotask(() => handle.emitReady(44000 + spawnCount));
        return handle.child;
      }) as unknown as typeof spawn,
    });

    // Crash 1 -> auto-restarts (attempt 1/1)
    children[0]!.exitWith(1, null);
    await vi.waitFor(() => {
      expect(spawnCount).toBe(2);
      expect(manager.getStatus()).toBe('running');
    });

    // Crash 2 -> exhausted (`willRestart: false`)
    children[1]!.exitWith(1, null);
    expect(exits[exits.length - 1]).toEqual({ willRestart: false, attempt: 1 });
    expect(manager.getStatus()).toBe('stopped');

    // Explicit manualRestart resets backoff and brings sidecar back up.
    const conn = await manager.manualRestart();
    expect(spawnCount).toBe(3);
    expect(conn.baseUrl).toBe('http://127.0.0.1:44003');
    expect(manager.getStatus()).toBe('running');
    expect(onRestarted).toHaveBeenCalledWith(conn, 0);

    // Because backoff was reset, a subsequent crash gets a fresh auto-restart budget.
    children[2]!.exitWith(1, null);
    await vi.waitFor(() => {
      expect(spawnCount).toBe(4);
      expect(manager.getStatus()).toBe('running');
    });
  });

  it('registers SIDECAR_MANUAL_RESTART IPC restricted to trusted local windows', async () => {
    ipcHandleMap.clear();
    ipcOnMap.clear();

    const manualRestart = vi.fn(async () => ({
      baseUrl: 'http://127.0.0.1:45000',
      token: 't'.repeat(64),
    }));
    const mainSender = Object.assign(new EventEmitter(), {
      id: 101,
      getType: () => 'window',
    });
    const remoteSender = Object.assign(new EventEmitter(), {
      id: 102,
      getType: () => 'window',
    });
    const labels = new Map<unknown, string>([
      [mainSender, 'main'],
      [remoteSender, 'host-remote-1'],
    ]);

    registerIpcHandlers({
      appVersion: '0.5.5',
      windows: {
        getRegisteredLabelForWebContents: (wc: unknown) => labels.get(wc) ?? null,
        getLabelForWebContents: (wc: unknown) => labels.get(wc) ?? 'main',
        getAllowedAppOrigin: () => 'dimo-app://localhost',
        isDeveloperModeEnabled: () => false,
        isDevSession: () => false,
      } as unknown as IpcContext['windows'],
      sidecar: { manualRestart } as unknown as IpcContext['sidecar'],
      assetScope: new PreviewAssetScope(),
      toast: {} as unknown as IpcContext['toast'],
      deeplinks: {} as unknown as IpcContext['deeplinks'],
      chrome: {} as unknown as IpcContext['chrome'],
      browser: {} as unknown as IpcContext['browser'],
      browserRpc: {} as unknown as IpcContext['browserRpc'],
      updater: {} as unknown as IpcContext['updater'],
      onExitRequested: async () => undefined,
    });

    const handler = ipcHandleMap.get(IPC_CHANNELS.SIDECAR_MANUAL_RESTART);
    expect(handler).toBeTypeOf('function');

    await expect(
      handler!({
        sender: remoteSender,
        senderFrame: { url: 'dimo-app://localhost/', parent: null },
      })
    ).rejects.toThrow(/restricted to trusted local windows/);
    expect(manualRestart).not.toHaveBeenCalled();

    const result = await handler!({
      sender: mainSender,
      senderFrame: { url: 'dimo-app://localhost/', parent: null },
    });
    expect(manualRestart).toHaveBeenCalledTimes(1);
    expect(result).toEqual({
      baseUrl: 'http://127.0.0.1:45000',
      token: 't'.repeat(64),
    });
  });
});

describe('HOST_CALL default timeout guardrails', () => {
  const tempDirs: string[] = [];
  const managers: SidecarManager[] = [];
  const servers: http.Server[] = [];

  afterEach(async () => {
    while (managers.length > 0) {
      await managers.pop()!.shutdown();
    }
    while (servers.length > 0) {
      const server = servers.pop()!;
      server.closeAllConnections?.();
      await new Promise<void>((resolve) => server.close(() => resolve()));
    }
    while (tempDirs.length > 0) {
      fs.rmSync(tempDirs.pop()!, { recursive: true, force: true });
    }
  });

  it('resolves 30s default timeout for standard commands and exempts long-running install/stream commands', () => {
    expect(resolveHostCallTimeoutMs('get_projects')).toBe(
      DEFAULT_HOST_CALL_TIMEOUT_MS
    );
    expect(resolveHostCallTimeoutMs('get_projects', 5_000)).toBe(5_000);
    expect(resolveHostCallTimeoutMs('plugin_install')).toBeNull();
    expect(resolveHostCallTimeoutMs('subscribe_conversation_stream')).toBeNull();
    expect(resolveHostCallTimeoutMs('plugin_install', 12_000)).toBe(12_000);
  });

  it('aborts wedged proxyHostCommand calls at the default timeout with request_timeout', async () => {
    const server = http.createServer((_req, _res) => {
      // Intentionally never responds to simulate a wedged backend handler.
    });
    servers.push(server);
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
    const port = (server.address() as { port: number }).port;

    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-host-timeout-'));
    tempDirs.push(dir);
    const fakeBin = path.join(dir, 'dimo-server');
    fs.writeFileSync(fakeBin, '', 'utf8');

    const manager = new SidecarManager();
    managers.push(manager);

    await manager.start({
      binaryPath: fakeBin,
      appVersion: '0.5.5-test',
      defaultHostCallTimeoutMs: 60,
      logger: createSilentLogger(),
      spawnProcess: (() => {
        const handle = createFakeChild(53001);
        queueMicrotask(() => handle.emitReady(port));
        return handle.child;
      }) as unknown as typeof spawn,
    });

    const response = await manager.proxyHostCommand({
      command: 'get_projects',
      args: {},
    });

    expect(response).toEqual({
      ok: false,
      code: 'request_timeout',
      message: 'Dimo Server request timed out after 60ms',
      retryable: true,
    });
  });
});

describe('RendererCrashRecovery (render-process-gone self-healing)', () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  function createFakeWebContents(options?: {
    url?: string;
    type?: string;
    destroyed?: boolean;
  }) {
    const emitter = new EventEmitter();
    let destroyed = Boolean(options?.destroyed);
    const reload = vi.fn();
    const loadURL = vi.fn(async (_url: string) => undefined);
    const wc = Object.assign(emitter, {
      isDestroyed: () => destroyed,
      getType: () => options?.type ?? 'window',
      getURL: () => options?.url ?? 'dimo-app://localhost/',
      reload,
      loadURL,
      markDestroyed: () => {
        destroyed = true;
        emitter.emit('destroyed');
      },
    });
    return {
      wc: wc as unknown as Electron.WebContents,
      reload,
      loadURL,
      markDestroyed: wc.markDestroyed,
    };
  }

  it('auto-reloads up to 2 times with exponential backoff within 60s and then loads recovery HTML with Reload Dimo button', () => {
    vi.useFakeTimers();
    let clock = 1_000;
    const recovery = new RendererCrashRecovery({
      maxAutoReloads: RENDERER_AUTO_RELOAD_MAX_ATTEMPTS,
      windowMs: 60_000,
      baseDelayMs: 500,
      now: () => clock,
      resolveReloadUrl: () => 'dimo-app://localhost/',
    });

    const { wc, reload, loadURL } = createFakeWebContents();

    // Crash 1 -> auto-reload after 500ms
    expect(
      recovery.handleRenderProcessGone(wc, { reason: 'crashed', exitCode: 139 })
    ).toBe('scheduled-reload');
    vi.advanceTimersByTime(499);
    expect(reload).toHaveBeenCalledTimes(0);
    vi.advanceTimersByTime(1);
    expect(reload).toHaveBeenCalledTimes(1);

    // Crash 2 within 60s -> auto-reload after 1000ms (exponential backoff)
    clock += 5_000;
    expect(
      recovery.handleRenderProcessGone(wc, { reason: 'oom', exitCode: 1 })
    ).toBe('scheduled-reload');
    vi.advanceTimersByTime(999);
    expect(reload).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(1);
    expect(reload).toHaveBeenCalledTimes(2);

    // Crash 3 within 60s -> cap exhausted, load built-in recovery HTML page
    clock += 5_000;
    expect(
      recovery.handleRenderProcessGone(wc, { reason: 'crashed', exitCode: 255 })
    ).toBe('recovery-page');
    expect(loadURL).toHaveBeenCalledTimes(1);
    const recoveryDataUrl = loadURL.mock.calls[0]![0] as string;
    expect(recoveryDataUrl).toMatch(/^data:text\/html;charset=utf-8,/);
    const decodedHtml = decodeURIComponent(
      recoveryDataUrl.slice('data:text/html;charset=utf-8,'.length)
    );
    expect(decodedHtml).toContain('Reload Dimo');
    expect(decodedHtml).toContain('dimo-app://localhost/');
    expect(decodedHtml).toContain('crashed');

    // After 60s window expires, auto-reload budget resets cleanly.
    clock += 61_000;
    expect(
      recovery.handleRenderProcessGone(wc, { reason: 'crashed', exitCode: 1 })
    ).toBe('scheduled-reload');
    vi.advanceTimersByTime(500);
    expect(reload).toHaveBeenCalledTimes(3);

    recovery.dispose();
  });

  it('ignores clean-exit, destroyed windows, webviews, and quitting state', () => {
    vi.useFakeTimers();
    let quitting = false;
    const recovery = new RendererCrashRecovery({
      isQuitting: () => quitting,
      resolveReloadUrl: () => 'dimo-app://localhost/',
    });

    const normal = createFakeWebContents();
    expect(
      recovery.handleRenderProcessGone(normal.wc, {
        reason: 'clean-exit',
        exitCode: 0,
      })
    ).toBe('ignored');

    const webview = createFakeWebContents({ type: 'webview' });
    expect(
      recovery.handleRenderProcessGone(webview.wc, {
        reason: 'crashed',
        exitCode: 1,
      })
    ).toBe('ignored');

    const destroyed = createFakeWebContents({ destroyed: true });
    expect(
      recovery.handleRenderProcessGone(destroyed.wc, {
        reason: 'crashed',
        exitCode: 1,
      })
    ).toBe('ignored');

    quitting = true;
    expect(
      recovery.handleRenderProcessGone(normal.wc, {
        reason: 'crashed',
        exitCode: 1,
      })
    ).toBe('ignored');

    expect(normal.reload).not.toHaveBeenCalled();
    expect(normal.loadURL).not.toHaveBeenCalled();
    recovery.dispose();
  });

  it('escapes HTML special characters in buildRendererRecoveryDataUrl', () => {
    const url = buildRendererRecoveryDataUrl({
      reloadUrl: 'dimo-app://localhost/',
      reason: '<script>alert(1)</script>',
      exitCode: 7,
    });
    const html = decodeURIComponent(url.split(',')[1] ?? '');
    expect(html).not.toContain('<script>alert(1)</script>');
    expect(html).toContain('&lt;script&gt;alert(1)&lt;/script&gt;');
  });
});
