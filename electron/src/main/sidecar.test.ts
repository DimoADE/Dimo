import { spawn, type ChildProcess } from 'node:child_process';
import { EventEmitter } from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { PassThrough } from 'node:stream';

import { afterEach, describe, expect, it, vi } from 'vitest';

import {
  SHUTDOWN_GRACE_MS,
  SidecarManager,
  generateDesktopToken,
  isInsideMacosAppBundle,
  normalizeSha256Fingerprint,
  parseReadyLine,
  resolveClaudeDriverScript,
  resolveDefaultDataDir,
  resolveElectronUserDataDir,
  resolveSidecarBinaryPath,
  resolveSidecarStdio,
  sanitizeSidecarEnv,
  serverBinaryFilename,
  verifySidecarCertificate,
  type SidecarUnexpectedExitInfo,
} from './sidecar';
import {
  installAppSessionCertificatePinning,
  isAllowedAppCertPinPartition,
} from './windows';

const REPO_ROOT = path.resolve(__dirname, '..', '..', '..');
const DEBUG_SERVER_BIN = path.join(
  REPO_ROOT,
  'target',
  'debug',
  serverBinaryFilename()
);

function isPidAlive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return (error as NodeJS.ErrnoException)?.code === 'EPERM';
  }
}

describe('sidecar helpers', () => {
  const tempDirs: string[] = [];

  afterEach(() => {
    while (tempDirs.length > 0) {
      const dir = tempDirs.pop()!;
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it('generates 32-byte hex desktop tokens', () => {
    const token = generateDesktopToken();
    expect(token).toMatch(/^[0-9a-f]{64}$/);
  });

  it('isolates dev Electron userData into Dimo-Dev while keeping packaged builds on default path', () => {
    const appDataDir = path.join('C:', 'Users', 'tester', 'AppData', 'Roaming');
    expect(
      resolveElectronUserDataDir({
        isPackaged: true,
        appDataDir,
        env: {},
      })
    ).toBeUndefined();
    expect(
      resolveElectronUserDataDir({
        isPackaged: false,
        appDataDir,
        env: {},
      })
    ).toBe(path.join(appDataDir, 'Dimo-Dev'));
    expect(
      resolveElectronUserDataDir({
        isPackaged: true,
        appDataDir,
        env: { DIMO_ELECTRON_USER_DATA_DIR: '  /custom/user-data  ' },
      })
    ).toBe('/custom/user-data');
  });

  it('parses dimo-server-ready handshake lines including dualMode, tlsFingerprint, and incarnation', () => {
    expect(parseReadyLine('INFO starting server...')).toBeNull();
    expect(parseReadyLine('{"type":"other"}')).toBeNull();
    expect(
      parseReadyLine(
        '{"type":"dimo-server-ready","listen_addr":"127.0.0.1:41234","port":41234,"pid":9999,"protocol_version":"1.0","tlsFingerprint":"sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","incarnation":"inc-uuid-1","dualMode":true}'
      )
    ).toEqual({
      type: 'dimo-server-ready',
      listen_addr: '127.0.0.1:41234',
      port: 41234,
      pid: 9999,
      protocol_version: '1.0',
      tlsFingerprint:
        'sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef',
      incarnation: 'inc-uuid-1',
      dualMode: true,
    });
  });

  it('pins ONLY loopback sidecar certs on App sessions and refuses webview browser partitions', () => {
    const rawDigest = Buffer.alloc(32, 0xab);
    const hexFp = `sha256:${rawDigest.toString('hex')}`;
    const b64Fp = `sha256/${rawDigest.toString('base64')}`;
    expect(normalizeSha256Fingerprint(b64Fp)).toBe(hexFp);

    const pinTarget = { port: 41234, tlsFingerprint: hexFp };
    // Exact fingerprint on loopback -> accept (0)
    expect(
      verifySidecarCertificate(
        { hostname: '127.0.0.1', certificate: { fingerprint: b64Fp } },
        pinTarget
      )
    ).toBe(0);
    expect(
      verifySidecarCertificate(
        { hostname: 'localhost', certificate: { fingerprint: b64Fp } },
        pinTarget
      )
    ).toBe(0);
    // Mismatched cert on loopback -> fall back to Chromium default (-3), never accept
    expect(
      verifySidecarCertificate(
        {
          hostname: '127.0.0.1',
          certificate: { fingerprint: `sha256:${'00'.repeat(32)}` },
        },
        pinTarget
      )
    ).toBe(-3);
    // External hostname -> never pinned (-3)
    expect(
      verifySidecarCertificate(
        { hostname: 'example.com', certificate: { fingerprint: b64Fp } },
        pinTarget
      )
    ).toBe(-3);

    // Partition isolation: default & persist:host-* allowed; persist:browser-* strictly refused!
    expect(isAllowedAppCertPinPartition(undefined)).toBe(true);
    expect(isAllowedAppCertPinPartition('persist:host-remote-1')).toBe(true);
    expect(isAllowedAppCertPinPartition('persist:browser-profile-1')).toBe(
      false
    );
    expect(isAllowedAppCertPinPartition('persist:other')).toBe(false);

    const browserSetProc = vi.fn();
    const browserSession = {
      setCertificateVerifyProc: browserSetProc,
    } as unknown as Electron.Session;
    expect(
      installAppSessionCertificatePinning(browserSession, () => pinTarget, {
        partition: 'persist:browser-default',
      })
    ).toBe(false);
    expect(browserSetProc).not.toHaveBeenCalled();

    const hostSetProc = vi.fn();
    const hostSession = {
      setCertificateVerifyProc: hostSetProc,
    } as unknown as Electron.Session;
    expect(
      installAppSessionCertificatePinning(hostSession, () => pinTarget, {
        partition: 'persist:host-abc',
      })
    ).toBe(true);
    expect(hostSetProc).toHaveBeenCalledTimes(1);
  });

  it('throws a clear error when sidecar binary cannot be located', () => {
    expect(() =>
      resolveSidecarBinaryPath({
        explicitPath: path.join(os.tmpdir(), 'definitely-missing-dimo-server-bin'),
        env: {},
      })
    ).toThrow(/Could not locate/);
  });

  it('uses ignored stdin on Windows and piped stdin on POSIX', () => {
    expect(resolveSidecarStdio('win32')).toEqual(['ignore', 'pipe', 'pipe']);
    expect(resolveSidecarStdio('darwin')).toEqual(['pipe', 'pipe', 'pipe']);
    expect(resolveSidecarStdio('linux')).toEqual(['pipe', 'pipe', 'pipe']);
  });

  it('resolves bundled claude-native-driver.mjs from resourcesDir unless overridden by env', () => {
    const resourcesDir = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-res-'));
    tempDirs.push(resourcesDir);
    expect(resolveClaudeDriverScript(resourcesDir, {})).toBeUndefined();

    const scriptPath = path.join(resourcesDir, 'scripts', 'claude-native-driver.mjs');
    fs.mkdirSync(path.dirname(scriptPath), { recursive: true });
    fs.writeFileSync(scriptPath, '// driver\n', 'utf8');

    expect(resolveClaudeDriverScript(resourcesDir, {})).toBe(scriptPath);
    expect(
      resolveClaudeDriverScript(resourcesDir, {
        DIMO_CLAUDE_DRIVER_SCRIPT: '/custom/driver.mjs',
      })
    ).toBe('/custom/driver.mjs');
  });

  it('aligns default data dir and bootstrap.json resolution with Rust assets.rs (VIBEX fallback & .app rejection)', () => {
    const fakeHome = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-home-'));
    tempDirs.push(fakeHome);

    expect(
      isInsideMacosAppBundle('/Applications/Dimo.app/Contents/MacOS/data', 'darwin')
    ).toBe(true);
    expect(
      isInsideMacosAppBundle('/Users/alice/Library/Application Support/app.dimo.dimo', 'darwin')
    ).toBe(false);

    // VIBEX_DATA_DIR fallback when DIMO_DATA_DIR is unset
    expect(
      resolveDefaultDataDir({
        platform: 'linux',
        homedir: fakeHome,
        isPackaged: true,
        env: { VIBEX_DATA_DIR: '/var/tmp/vibex-legacy' },
      })
    ).toBe('/var/tmp/vibex-legacy');

    // Rejects macOS .app bundle paths in env and falls back safely
    expect(
      resolveDefaultDataDir({
        platform: 'darwin',
        homedir: fakeHome,
        isPackaged: true,
        env: { DIMO_DATA_DIR: '/Applications/Dimo.app/Contents/Resources/data' },
      })
    ).toBe(path.join(fakeHome, 'Library', 'Application Support', 'app.dimo.dimo'));

    // Pre-rename VibeX bootstrap.json fallback on macOS
    const vibexBootstrapDir = path.join(
      fakeHome,
      'Library',
      'Application Support',
      'app.vibex.vibex'
    );
    fs.mkdirSync(vibexBootstrapDir, { recursive: true });
    fs.writeFileSync(
      path.join(vibexBootstrapDir, 'bootstrap.json'),
      JSON.stringify({ custom_data_dir: '/Users/alice/dimo-custom' }),
      'utf8'
    );
    expect(
      resolveDefaultDataDir({
        platform: 'darwin',
        homedir: fakeHome,
        isPackaged: true,
        env: {},
      })
    ).toBe('/Users/alice/dimo-custom');
  });
});

describe('SidecarManager stdout draining & crash supervision', () => {
  const tempDirs: string[] = [];
  const managers: SidecarManager[] = [];

  afterEach(async () => {
    while (managers.length > 0) {
      await managers.pop()!.shutdown();
    }
    while (tempDirs.length > 0) {
      fs.rmSync(tempDirs.pop()!, { recursive: true, force: true });
    }
  });

  it('continuously drains child stdout after ready handshake and passes DIMO_CLAUDE_DRIVER_SCRIPT', async () => {
    const prevDriverEnv = process.env.DIMO_CLAUDE_DRIVER_SCRIPT;
    delete process.env.DIMO_CLAUDE_DRIVER_SCRIPT;
    try {
      const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-drain-'));
      tempDirs.push(dir);
      const driverPath = path.join(dir, 'scripts', 'claude-native-driver.mjs');
      fs.mkdirSync(path.dirname(driverPath), { recursive: true });
      fs.writeFileSync(driverPath, '// mock\n', 'utf8');
      const doneMarker = path.join(dir, 'drained.json');
      const fakeBin = path.join(dir, 'fake-server');
      fs.writeFileSync(fakeBin, '', 'utf8');

      const childScript = `
        const fs = require('node:fs');
        process.stdout.write(JSON.stringify({
          type: 'dimo-server-ready',
          listen_addr: '127.0.0.1:41235',
          port: 41235,
          pid: process.pid,
          protocol_version: '1.0',
        }) + '\\n');
        setTimeout(() => {
          const chunk = 'x'.repeat(1024) + '\\n';
          let remaining = 128;
          function writeMore() {
            while (remaining > 0) {
              remaining -= 1;
              if (!process.stdout.write(chunk)) {
                process.stdout.once('drain', writeMore);
                return;
              }
            }
            fs.writeFileSync(${JSON.stringify(doneMarker)}, JSON.stringify({
              driver: process.env.DIMO_CLAUDE_DRIVER_SCRIPT || null,
            }));
          }
          writeMore();
        }, 20);
        setInterval(() => {}, 1000);
      `;

      const manager = new SidecarManager();
      managers.push(manager);

      await manager.start({
        binaryPath: fakeBin,
        resourcesDir: dir,
        appVersion: '0.5.2-test',
        logger: { info: () => undefined, warn: () => undefined, error: () => undefined },
        spawnProcess: ((_cmd: string, _args: readonly string[], opts: Record<string, unknown>) =>
          spawn(process.execPath, ['-e', childScript], opts)) as unknown as typeof spawn,
      });

      // Wait up to 3s for 128 KiB stdout burst to finish without pipe deadlock.
      const deadline = Date.now() + 3_000;
      while (!fs.existsSync(doneMarker) && Date.now() < deadline) {
        await new Promise((r) => setTimeout(r, 25));
      }
      expect(fs.existsSync(doneMarker)).toBe(true);
      const written = JSON.parse(fs.readFileSync(doneMarker, 'utf8')) as {
        driver: string | null;
      };
      expect(written.driver).toBe(driverPath);
    } finally {
      if (prevDriverEnv !== undefined) {
        process.env.DIMO_CLAUDE_DRIVER_SCRIPT = prevDriverEnv;
      }
    }
  });

  it('invalidates dead connection on unexpected exit and performs bounded auto-restart with backoff', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-supervise-'));
    tempDirs.push(dir);
    const fakeBin = path.join(dir, 'fake-server');
    fs.writeFileSync(fakeBin, '', 'utf8');

    let spawnCount = 0;
    const exits: SidecarUnexpectedExitInfo[] = [];
    const restarts: Array<{ port: string; attempt: number }> = [];

    const manager = new SidecarManager();
    managers.push(manager);

    await manager.start({
      binaryPath: fakeBin,
      appVersion: '0.5.2-test',
      maxRestartAttempts: 2,
      restartBaseDelayMs: 40,
      restartWindowMs: 10_000,
      logger: { info: () => undefined, warn: () => undefined, error: () => undefined },
      onUnexpectedExit: (info) => exits.push(info),
      onRestarted: (conn, attempt) => restarts.push({ port: conn.baseUrl, attempt }),
      spawnProcess: ((_cmd: string, _args: readonly string[], opts: Record<string, unknown>) => {
        spawnCount += 1;
        const port = 42000 + spawnCount;
        const crashQuickly = spawnCount === 1;
        const script = crashQuickly
          ? `
            process.stdout.write(JSON.stringify({
              type: 'dimo-server-ready',
              listen_addr: '127.0.0.1:${port}',
              port: ${port},
              pid: process.pid,
              protocol_version: '1.0',
            }) + '\\n');
            setTimeout(() => process.exit(1), 30);
          `
          : `
            process.stdout.write(JSON.stringify({
              type: 'dimo-server-ready',
              listen_addr: '127.0.0.1:${port}',
              port: ${port},
              pid: process.pid,
              protocol_version: '1.0',
            }) + '\\n');
            setInterval(() => {}, 1000);
          `;
        return spawn(process.execPath, ['-e', script], opts);
      }) as unknown as typeof spawn,
    });

    expect(manager.getStatus()).toBe('running');
    expect(manager.getConnectionOrNull()?.baseUrl).toBe('http://127.0.0.1:42001');

    // Wait for crash + auto-restart
    const deadline = Date.now() + 3_000;
    while (restarts.length === 0 && Date.now() < deadline) {
      await new Promise((r) => setTimeout(r, 20));
    }

    expect(exits).toHaveLength(1);
    expect(exits[0]).toMatchObject({
      code: 1,
      willRestart: true,
      attempt: 1,
      maxAttempts: 2,
      restartDelayMs: 40,
    });
    expect(restarts).toEqual([{ port: 'http://127.0.0.1:42002', attempt: 1 }]);
    expect(manager.getStatus()).toBe('running');
    expect(manager.getConnectionOrNull()?.baseUrl).toBe('http://127.0.0.1:42002');
  });

  it('sanitizes Linux AppImage LD_LIBRARY_PATH while preserving non-AppImage and non-Linux envs', () => {
    const stripped = sanitizeSidecarEnv(
      {
        APPIMAGE: '/tmp/Dimo.AppImage',
        LD_LIBRARY_PATH: '/tmp/.mount_Dimo/usr/lib',
        PATH: '/usr/bin',
      },
      'linux'
    );
    expect(stripped.LD_LIBRARY_PATH).toBeUndefined();
    expect(stripped.PATH).toBe('/usr/bin');

    const restored = sanitizeSidecarEnv(
      {
        APPIMAGE: '/tmp/Dimo.AppImage',
        LD_LIBRARY_PATH: '/tmp/.mount_Dimo/usr/lib:/usr/local/lib',
        APPIMAGE_ORIG_LD_LIBRARY_PATH: '/usr/local/lib',
      },
      'linux'
    );
    expect(restored.LD_LIBRARY_PATH).toBe('/usr/local/lib');

    const nonAppImage = sanitizeSidecarEnv(
      { LD_LIBRARY_PATH: '/custom/lib' },
      'linux'
    );
    expect(nonAppImage.LD_LIBRARY_PATH).toBe('/custom/lib');

    const nonLinux = sanitizeSidecarEnv(
      { APPIMAGE: '/tmp/fake', LD_LIBRARY_PATH: '/custom/lib' },
      'darwin'
    );
    expect(nonLinux.LD_LIBRARY_PATH).toBe('/custom/lib');
  });

  it('deduplicates concurrent start() calls, keeps persistent child/stdin error listeners, and passes AbortSignal to fetch', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-dedup-'));
    tempDirs.push(dir);
    const fakeBin = path.join(dir, 'fake-server');
    fs.writeFileSync(fakeBin, '', 'utf8');

    let spawnCount = 0;
    let fakeChild!: EventEmitter & {
      pid: number;
      exitCode: number | null;
      stdin: PassThrough;
      stdout: PassThrough;
      stderr: PassThrough;
      kill: ReturnType<typeof vi.fn>;
    };

    const manager = new SidecarManager();
    managers.push(manager);

    const startOpts = {
      binaryPath: fakeBin,
      appVersion: '0.5.2-test',
      logger: { info: () => undefined, warn: () => undefined, error: () => undefined },
      spawnProcess: (() => {
        spawnCount += 1;
        const emitter = new EventEmitter();
        const stdin = new PassThrough();
        const stdout = new PassThrough();
        const stderr = new PassThrough();
        fakeChild = Object.assign(emitter, {
          pid: 55555,
          exitCode: null as number | null,
          stdin,
          stdout,
          stderr,
          kill: vi.fn(() => {
            fakeChild.exitCode = 0;
            fakeChild.emit('exit', 0, null);
            return true;
          }),
        });
        setTimeout(() => {
          stdout.write(
            JSON.stringify({
              type: 'dimo-server-ready',
              listen_addr: '127.0.0.1:42111',
              port: 42111,
              pid: 55555,
              protocol_version: '1.0',
            }) + '\n'
          );
        }, 25);
        return fakeChild as unknown as ChildProcess;
      }) as unknown as typeof spawn,
    };

    const [conn1, conn2] = await Promise.all([
      manager.start(startOpts),
      manager.start(startOpts),
    ]);
    expect(spawnCount).toBe(1);
    expect(conn1).toEqual(conn2);
    expect(conn1.baseUrl).toBe('http://127.0.0.1:42111');

    // Post-ready child 'error' and stdin 'error' must not throw unhandled errors
    expect(() => fakeChild.emit('error', new Error('late child error'))).not.toThrow();
    expect(() => fakeChild.stdin.emit('error', new Error('EPIPE'))).not.toThrow();

    // Verify healthCheck & notifyWindowDestroyed always pass AbortSignal, while
    // invokeDesktopCommand only applies an AbortSignal when timeoutMs is opted in.
    const signals: Array<AbortSignal | undefined> = [];
    const fetchSpy = vi
      .spyOn(globalThis, 'fetch')
      .mockImplementation(async (_input, init) => {
        signals.push(init?.signal ?? undefined);
        return new Response(
          JSON.stringify({ status: 'ok', desktop_mode: true, pid: 55555, version: '0.5.2' }),
          { status: 200, headers: { 'Content-Type': 'application/json' } }
        );
      });
    try {
      await manager.healthCheck();
      await manager.invokeDesktopCommand('get_developer_mode', {}, 'main');
      await manager.invokeDesktopCommand('get_developer_mode', {}, 'main', {
        timeoutMs: 2500,
      });
      await manager.notifyWindowDestroyed('main', false);
      expect(signals).toHaveLength(4);
      expect(signals[0]).toBeInstanceOf(AbortSignal);
      expect(signals[1]).toBeUndefined();
      expect(signals[2]).toBeInstanceOf(AbortSignal);
      expect(signals[3]).toBeInstanceOf(AbortSignal);
    } finally {
      fetchSpy.mockRestore();
    }

    // Mark child exited so afterEach shutdown doesn't invoke taskkill on fake PID
    fakeChild.exitCode = 0;
  });
});

describe.skipIf(!fs.existsSync(DEBUG_SERVER_BIN))(
  'SidecarManager live dimo-server --desktop lifecycle',
  () => {
    const tempDirs: string[] = [];
    const managers: SidecarManager[] = [];

    afterEach(async () => {
      while (managers.length > 0) {
        const manager = managers.pop()!;
        await manager.shutdown();
      }
      while (tempDirs.length > 0) {
        const dir = tempDirs.pop()!;
        fs.rmSync(dir, { recursive: true, force: true });
      }
    });

    it(
      'starts dimo-server --desktop, verifies auth/commands, and shuts down cleanly without orphans',
      async () => {
        const dataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-sidecar-test-'));
        tempDirs.push(dataDir);

        const manager = new SidecarManager();
        managers.push(manager);

        const connection = await manager.start({
          binaryPath: DEBUG_SERVER_BIN,
          dataDir,
          appVersion: '0.5.2-test',
          readyTimeoutMs: 25_000,
          logger: {
            info: () => undefined,
            warn: () => undefined,
            error: () => undefined,
          },
        });

        const internal = manager.getInternalHttpConnection();
        expect(internal.baseUrl).toBe(connection.baseUrl.replace(/^https:/, 'http:'));
        expect(internal.baseUrl).toMatch(/^http:\/\/127\.0\.0\.1:\d+$/);
        expect(connection.token).toMatch(/^[0-9a-f]{64}$/);
        const readyInfo = manager.getReadyInfo();
        expect(readyInfo).not.toBeNull();
        expect(readyInfo!.pid).toBeGreaterThan(0);

        // Unauthenticated desktop health endpoint must reject with 401.
        const unauthRes = await fetch(`${internal.baseUrl}/api/v1/desktop/health`);
        expect(unauthRes.status).toBe(401);

        // Authenticated desktop health check succeeds.
        const health = await manager.healthCheck();
        expect(health.status).toBe('ok');
        expect(health.desktop_mode).toBe(true);

        // Standard server capabilities endpoint responds with Bearer token.
        const capsRes = await fetch(`${internal.baseUrl}/api/v1/capabilities`, {
          headers: { Authorization: `Bearer ${connection.token}` },
        });
        expect(capsRes.status).toBe(200);

        // Desktop command proxy works end-to-end.
        const hostClientStatus = (await manager.invokeDesktopCommand(
          'host_client_status',
          {},
          'main'
        )) as { profiles?: unknown[] };
        expect(hostClientStatus).toBeTruthy();
        expect(Array.isArray(hostClientStatus.profiles)).toBe(true);

        const webStatus = (await manager.invokeDesktopCommand(
          'get_web_server_status',
          {},
          'main'
        )) as { running?: boolean };
        expect(typeof webStatus.running).toBe('boolean');

        // Persisted developer_mode round-trips via settings.json system.developer_mode.
        expect(
          await manager.invokeDesktopCommand('get_developer_mode', {}, 'main')
        ).toBe(false);
        expect(
          await manager.invokeDesktopCommand(
            'set_developer_mode',
            { enabled: true },
            'main'
          )
        ).toBe(true);
        expect(
          await manager.invokeDesktopCommand('get_developer_mode', {}, 'main')
        ).toBe(true);
        const settingsJson = JSON.parse(
          fs.readFileSync(path.join(dataDir, 'settings.json'), 'utf8')
        ) as { system?: { developer_mode?: boolean } };
        expect(settingsJson.system?.developer_mode).toBe(true);
        expect(
          await manager.invokeDesktopCommand(
            'set_developer_mode',
            { enabled: false },
            'main'
          )
        ).toBe(false);

        // Shell crash report recording writes a valid crash-<millis>.txt file.
        const crashRes = (await manager.invokeDesktopCommand(
          'record_shell_crash',
          {
            source: 'electron-main:test',
            message: 'Simulated shell exception',
            stack: 'Error: Simulated\n  at test:1:1',
          },
          'main'
        )) as { id?: string };
        expect(crashRes.id).toMatch(/^crash-\d+\.txt$/);
        const crashContent = fs.readFileSync(
          path.join(dataDir, 'crashes', crashRes.id!),
          'utf8'
        );
        expect(crashContent).toContain('source: electron-main:test');
        expect(crashContent).toContain('Simulated shell exception');

        // Graceful shutdown leaves no orphan process.
        const pid = readyInfo!.pid;
        await manager.shutdown();
        expect(manager.isRunning()).toBe(false);
        expect(isPidAlive(pid)).toBe(false);
      },
      30_000
    );
  }
);

describe('SidecarManager parallel startup readiness', () => {
  it('reports starting status while spawning and resolves waitForReady() once ready handshake arrives', async () => {
    const { EventEmitter } = await import('node:events');
    const { PassThrough } = await import('node:stream');

    const stdout = new PassThrough();
    const stderr = new PassThrough();
    const fakeChild = Object.assign(new EventEmitter(), {
      stdout,
      stderr,
      stdin: new PassThrough(),
      pid: 98765,
      exitCode: null as number | null,
      killed: false,
      kill: vi.fn(() => {
        fakeChild.exitCode = 0;
        fakeChild.killed = true;
        fakeChild.emit('exit', 0, null);
        return true;
      }),
    });

    const manager = new SidecarManager();
    const startPromise = manager.start({
      binaryPath: process.execPath,
      appVersion: '0.5.4',
      readyTimeoutMs: 5_000,
      spawnProcess: (() => fakeChild) as unknown as typeof import('node:child_process').spawn,
    });

    expect(manager.getStatus()).toBe('starting');
    expect(manager.getConnectionOrNull()).toBeNull();

    const waitPromise = manager.waitForReady();
    stdout.write(
      `${JSON.stringify({
        type: 'dimo-server-ready',
        listen_addr: '127.0.0.1:49999',
        port: 49999,
        pid: 98765,
        protocol_version: '1.0',
        data_dir: '/tmp/dimo-test',
      })}\n`
    );

    const [started, waited] = await Promise.all([startPromise, waitPromise]);
    expect(started.baseUrl).toBe('http://127.0.0.1:49999');
    expect(waited).toEqual(started);
    expect(manager.getStatus()).toBe('running');
    expect(manager.getDataDir()).toBe('/tmp/dimo-test');

    const shutdownPromise = manager.shutdown();
    fakeChild.kill();
    await shutdownPromise;
    expect(manager.getStatus()).toBe('stopped');
  });
});

describe('SidecarManager Host RPC proxy & capabilities cache', () => {
  const servers: Array<import('node:http').Server> = [];
  const running: Array<{ manager: SidecarManager; kill: () => void }> = [];

  afterEach(async () => {
    while (running.length > 0) {
      const entry = running.pop()!;
      const shutdownPromise = entry.manager.shutdown();
      entry.kill();
      await shutdownPromise;
    }
    while (servers.length > 0) {
      const server = servers.pop()!;
      await new Promise<void>((resolve) => server.close(() => resolve()));
    }
  });

  async function startFakeSidecarWithHttpServer(
    handler: import('node:http').RequestListener
  ) {
    const http = await import('node:http');
    const server = http.createServer(handler);
    servers.push(server);
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
    const address = server.address();
    if (!address || typeof address === 'string') {
      throw new Error('Failed to bind ephemeral loopback port');
    }

    const stdout = new PassThrough();
    const stderr = new PassThrough();
    const fakeChild = Object.assign(new EventEmitter(), {
      stdout,
      stderr,
      stdin: new PassThrough(),
      pid: 77777,
      exitCode: null as number | null,
      killed: false,
      kill: vi.fn(() => {
        if (!fakeChild.killed) {
          fakeChild.exitCode = 0;
          fakeChild.killed = true;
          fakeChild.emit('exit', 0, null);
        }
        return true;
      }),
    });

    const manager = new SidecarManager();
    running.push({ manager, kill: () => fakeChild.kill() });
    const startPromise = manager.start({
      binaryPath: process.execPath,
      appVersion: '0.5.4',
      readyTimeoutMs: 5_000,
      spawnProcess: (() => fakeChild) as unknown as typeof spawn,
    });
    stdout.write(
      `${JSON.stringify({
        type: 'dimo-server-ready',
        listen_addr: `127.0.0.1:${address.port}`,
        port: address.port,
        pid: 77777,
        protocol_version: '1.0',
      })}\n`
    );
    const connection = await startPromise;
    return { manager, fakeChild, connection };
  }

  it('pins TLS before notifying renderers on dualMode startup and falls back silently to http:// on cert pin mismatch (WFP SSL-MITM)', async () => {
    const http = await import('node:http');
    const server = http.createServer((req, res) => {
      if (req.url === '/api/v1/health') {
        res.writeHead(200, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({ status: 'ok', incarnation: 'inc-mitm-1' }));
        return;
      }
      if (req.url === '/api/v1/capabilities') {
        res.writeHead(200, { 'Content-Type': 'application/json' });
        res.end(
          JSON.stringify({
            protocol_version: '1.0',
            server_version: '0.5.5',
            minimum_client_version: '0.5.0',
            capabilities: ['application.call', 'desktop.electron'],
          })
        );
        return;
      }
      res.writeHead(404).end();
    });
    servers.push(server);
    await new Promise<void>((resolve) =>
      server.listen(0, '127.0.0.1', () => resolve())
    );
    const port = (server.address() as { port: number }).port;

    const createChild = () => {
      const stdout = new PassThrough();
      const stderr = new PassThrough();
      const child = Object.assign(new EventEmitter(), {
        stdout,
        stderr,
        stdin: new PassThrough(),
        pid: 77777,
        exitCode: null as number | null,
        killed: false,
        kill: vi.fn(() => {
          if (!child.killed) {
            child.exitCode = 0;
            child.killed = true;
            child.emit('exit', 0, null);
          }
          return true;
        }),
      });
      return { child, stdout };
    };

    const validFp = `sha256:${'ab'.repeat(32)}`;
    const pinUpdates: Array<{ port: number; tlsFingerprint: string } | null> = [];

    // 1. Successful pinned HTTPS probe -> effectiveScheme='https', protocolMode='h2-tls'
    const okManager = new SidecarManager();
    const okChild = createChild();
    running.push({ manager: okManager, kill: () => okChild.child.kill() });
    const okStart = okManager.start({
      binaryPath: process.execPath,
      appVersion: '0.5.5',
      readyTimeoutMs: 5_000,
      logger: { info: () => undefined, warn: () => undefined, error: () => undefined },
      onTlsPinUpdated: (target) => pinUpdates.push(target),
      probeHttpsWithPin: async () => {
        // Pin MUST already be installed before probe/renderer notification!
        expect(okManager.getPinnedTlsTarget()).toEqual({
          port,
          tlsFingerprint: validFp,
        });
        return { ok: true };
      },
      spawnProcess: (() => okChild.child) as unknown as typeof spawn,
    });
    okChild.stdout.write(
      `${JSON.stringify({
        type: 'dimo-server-ready',
        listen_addr: `127.0.0.1:${port}`,
        port,
        pid: 77777,
        protocol_version: '1.0',
        tlsFingerprint: validFp,
        incarnation: 'inc-h2-1',
        dualMode: true,
      })}\n`
    );
    const httpsConn = await okStart;
    expect(httpsConn.baseUrl).toBe(`https://127.0.0.1:${port}`);
    expect(httpsConn.wsUrl).toBe(`wss://127.0.0.1:${port}/api/v1/ws`);
    expect(httpsConn.effectiveScheme).toBe('https');
    expect(httpsConn.protocolMode).toBe('h2-tls');
    expect(httpsConn.incarnation).toBe('inc-h2-1');
    expect(pinUpdates[0]).toEqual({ port, tlsFingerprint: validFp });
    // Main-process internal HTTP connection still uses plain http:// on the same dual-mode port!
    expect(okManager.getInternalHttpConnection().baseUrl).toBe(
      `http://127.0.0.1:${port}`
    );

    // 2. Simulated WFP SSL-MITM cert pin mismatch -> silent fallback within 3s to plain http:// on SAME port
    const fallbackManager = new SidecarManager();
    const fallbackChild = createChild();
    running.push({
      manager: fallbackManager,
      kill: () => fallbackChild.child.kill(),
    });
    const startedAt = Date.now();
    const fallbackStart = fallbackManager.start({
      binaryPath: process.execPath,
      appVersion: '0.5.5',
      readyTimeoutMs: 5_000,
      tlsProbeTimeoutMs: 2_500,
      logger: { info: () => undefined, warn: () => undefined, error: () => undefined },
      probeHttpsWithPin: async () => ({
        ok: false,
        reason: 'cert_pin_mismatch',
        detail: 'WFP AV MITM certificate mismatch',
      }),
      spawnProcess: (() => fallbackChild.child) as unknown as typeof spawn,
    });
    fallbackChild.stdout.write(
      `${JSON.stringify({
        type: 'dimo-server-ready',
        listen_addr: `127.0.0.1:${port}`,
        port,
        pid: 77778,
        protocol_version: '1.0',
        tlsFingerprint: validFp,
        incarnation: 'inc-mitm-1',
        dualMode: true,
      })}\n`
    );
    const fallbackConn = await fallbackStart;
    expect(Date.now() - startedAt).toBeLessThan(3_000);
    expect(fallbackConn.baseUrl).toBe(`http://127.0.0.1:${port}`);
    expect(fallbackConn.wsUrl).toBe(`ws://127.0.0.1:${port}/api/v1/ws`);
    expect(fallbackConn.effectiveScheme).toBe('http');
    expect(fallbackConn.protocolMode).toBe('http1-fallback');
    expect(fallbackManager.getPinnedTlsTarget()).toBeNull();

    // Capabilities fetch succeeds immediately over plain HTTP fallback with 0 errors
    const caps = await fallbackManager.fetchCapabilities();
    expect(caps.protocol_version).toBe('1.0');
  });

  it('caches and deduplicates fetchCapabilities() and clears cache on shutdown', async () => {
    let capsHits = 0;
    const { manager, fakeChild } = await startFakeSidecarWithHttpServer(
      (req, res) => {
        if (req.url === '/api/v1/capabilities') {
          capsHits += 1;
          setTimeout(() => {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(
              JSON.stringify({
                protocol_version: '1.0',
                server_version: '0.5.4',
                minimum_client_version: '0.5.0',
                capabilities: ['application.call', 'desktop.electron'],
              })
            );
          }, 25);
          return;
        }
        res.writeHead(404).end();
      }
    );

    expect(manager.getCachedCapabilities()).toBeNull();

    // Concurrent calls share one in-flight request
    const [first, second] = await Promise.all([
      manager.fetchCapabilities(),
      manager.fetchCapabilities(),
    ]);
    expect(capsHits).toBe(1);
    expect(first).toEqual(second);
    expect(manager.getCachedCapabilities()).toEqual(first);

    // Subsequent call returns cached capabilities without hitting sidecar
    const third = await manager.fetchCapabilities();
    expect(capsHits).toBe(1);
    expect(third).toEqual(first);

    // forceRefresh re-fetches
    await manager.fetchCapabilities({ forceRefresh: true });
    expect(capsHits).toBe(2);

    // Shutdown clears cached capabilities
    const shutdownPromise = manager.shutdown();
    fakeChild.kill();
    await shutdownPromise;
    expect(manager.getCachedCapabilities()).toBeNull();
  });

  it('reportStall triggers self-healing restart and ignores stale incarnations or cooldown storms', async () => {
    let spawnCount = 0;
    const manager = new SidecarManager();
    const children: Array<{ kill: () => boolean }> = [];
    running.push({
      manager,
      kill: () => {
        for (const c of children) {
          c.kill();
        }
      },
    });

    await manager.start({
      binaryPath: process.execPath,
      appVersion: '0.5.5',
      stallRestartCooldownMs: 60_000,
      logger: { info: () => undefined, warn: () => undefined, error: () => undefined },
      spawnProcess: (() => {
        spawnCount += 1;
        const stdout = new PassThrough();
        const stderr = new PassThrough();
        const stdin = new PassThrough();
        const child = Object.assign(new EventEmitter(), {
          stdout,
          stderr,
          stdin,
          pid: 78000 + spawnCount,
          exitCode: null as number | null,
          killed: false,
          kill: vi.fn(() => {
            if (!child.killed) {
              child.exitCode = 0;
              child.killed = true;
              child.emit('exit', 0, null);
            }
            return true;
          }),
        });
        stdin.once('finish', () => {
          child.kill();
        });
        children.push(child);
        const inc = `inc-stall-${spawnCount}`;
        const port = 45000 + spawnCount;
        queueMicrotask(() => {
          stdout.write(
            `${JSON.stringify({
              type: 'dimo-server-ready',
              listen_addr: `127.0.0.1:${port}`,
              port,
              pid: child.pid,
              protocol_version: '1.0',
              incarnation: inc,
            })}\n`
          );
        });
        return child as unknown as ChildProcess;
      }) as unknown as typeof spawn,
    });

    expect(manager.getConnection().incarnation).toBe('inc-stall-1');

    // Stale incarnation report is ignored
    const staleRes = await manager.reportStall({
      reason: 'health_ping_failed',
      incarnation: 'inc-old-0',
    });
    expect(staleRes.triggeredRestart).toBe(false);
    expect(spawnCount).toBe(1);

    // Matching incarnation report triggers self-healing restart
    const restartRes = await manager.reportStall({
      reason: 'health_ping_failed',
      inFlightCount: 1,
      silentMs: 30_000,
      incarnation: 'inc-stall-1',
    });
    expect(restartRes).toEqual({
      triggeredRestart: true,
      incarnation: 'inc-stall-2',
    });
    expect(spawnCount).toBe(2);

    // Immediate duplicate stall report within cooldown window is suppressed
    const cooledRes = await manager.reportStall({
      reason: 'health_ping_failed',
      incarnation: 'inc-stall-2',
    });
    expect(cooledRes.triggeredRestart).toBe(false);
    expect(spawnCount).toBe(2);
  });
});

describe('SidecarManager restart tracking & shutdown race guards (E3/E4)', () => {
  function createFakeChild(options: {
    pid?: number;
    stdin?: PassThrough | null;
  } = {}) {
    const stdout = new PassThrough();
    const stderr = new PassThrough();
    const stdin = options.stdin === undefined ? new PassThrough() : options.stdin;
    const child = Object.assign(new EventEmitter(), {
      pid: options.pid,
      exitCode: null as number | null,
      killed: false,
      stdin,
      stdout,
      stderr,
      kill: vi.fn(() => {
        if (!child.killed) {
          child.killed = true;
          child.exitCode = 1;
          child.emit('exit', 1, 'SIGKILL');
        }
        return true;
      }),
    });
    return child;
  }

  it('tracks scheduled auto-restart inside startPromise so waitForReady awaits it and start() reuses it without duplicate spawns (E3)', async () => {
    const children: Array<ReturnType<typeof createFakeChild>> = [];
    let spawnCount = 0;
    const manager = new SidecarManager();

    const startOpts = {
      binaryPath: process.execPath,
      appVersion: '0.5.4',
      readyTimeoutMs: 5_000,
      restartBaseDelayMs: 30,
      maxRestartAttempts: 2,
      logger: { info: () => undefined, warn: () => undefined, error: () => undefined },
      spawnProcess: (() => {
        spawnCount += 1;
        const child = createFakeChild();
        children.push(child);
        const port = 43000 + spawnCount;
        setTimeout(() => {
          if (child.exitCode === null) {
            child.stdout.write(
              `${JSON.stringify({
                type: 'dimo-server-ready',
                listen_addr: `127.0.0.1:${port}`,
                port,
                pid: 60000 + spawnCount,
                protocol_version: '1.0',
              })}\n`
            );
          }
        }, 15);
        return child as unknown as ChildProcess;
      }) as unknown as typeof spawn,
    };

    const initial = await manager.start(startOpts);
    expect(initial.baseUrl).toBe('http://127.0.0.1:43001');
    expect(spawnCount).toBe(1);

    // Trigger unexpected crash -> scheduleRestart creates a tracked startPromise
    children[0].exitCode = 1;
    children[0].emit('exit', 1, null);

    const [waited, joinedStart] = await Promise.all([
      manager.waitForReady(),
      manager.start(startOpts),
    ]);

    expect(spawnCount).toBe(2);
    expect(waited.baseUrl).toBe('http://127.0.0.1:43002');
    expect(joinedStart).toEqual(waited);

    const shutdownPromise = manager.shutdown();
    children[1].kill();
    await shutdownPromise;
  });

  it('force-kills superseded child and rejects dead/exited child instead of resolving a stale connection (E3)', async () => {
    // Case 1: Child superseded before ready line finishes
    {
      const child = createFakeChild();
      const manager = new SidecarManager();
      const startPromise = manager.start({
        binaryPath: process.execPath,
        appVersion: '0.5.4',
        readyTimeoutMs: 5_000,
        logger: { info: () => undefined, warn: () => undefined, error: () => undefined },
        spawnProcess: (() => child) as unknown as typeof spawn,
      });

      // Simulate another child superseding this.child before handshake resolves
      (manager as unknown as { child: unknown }).child = createFakeChild();

      child.stdout.write(
        `${JSON.stringify({
          type: 'dimo-server-ready',
          listen_addr: '127.0.0.1:44001',
          port: 44001,
          pid: 61001,
          protocol_version: '1.0',
        })}\n`
      );

      await expect(startPromise).rejects.toThrow(/superseded/i);
      expect(child.kill).toHaveBeenCalled();
    }

    // Case 2: Child already has exitCode !== null when ready handshake completes
    {
      const child = createFakeChild();
      const manager = new SidecarManager();
      const startPromise = manager.start({
        binaryPath: process.execPath,
        appVersion: '0.5.4',
        readyTimeoutMs: 5_000,
        logger: { info: () => undefined, warn: () => undefined, error: () => undefined },
        spawnProcess: (() => child) as unknown as typeof spawn,
      });

      child.exitCode = 137;
      child.stdout.write(
        `${JSON.stringify({
          type: 'dimo-server-ready',
          listen_addr: '127.0.0.1:44002',
          port: 44002,
          pid: 61002,
          protocol_version: '1.0',
        })}\n`
      );

      await expect(startPromise).rejects.toThrow(
        /exited immediately after ready/i
      );
      expect(manager.getConnectionOrNull()).toBeNull();
    }
  });

  it('does not reset shuttingDown in spawnAndAwaitReady and kills null-stdin pre-handshake child immediately on shutdown (E4)', async () => {
    // Case 1: Calling shutdown() rejects subsequent start() without resetting shuttingDown or spawning an orphan
    let orphanSpawns = 0;
    const manager1 = new SidecarManager();
    await manager1.shutdown();
    await expect(
      manager1.start({
        binaryPath: process.execPath,
        appVersion: '0.5.4',
        logger: { info: () => undefined, warn: () => undefined, error: () => undefined },
        spawnProcess: (() => {
          orphanSpawns += 1;
          return createFakeChild() as unknown as ChildProcess;
        }) as unknown as typeof spawn,
      })
    ).rejects.toThrow(/shutting down/i);
    expect(orphanSpawns).toBe(0);

    // Case 2: Pre-handshake Windows child (conn === null && child.stdin === null) is force-killed immediately without 5s stall
    const winPreHandshakeChild = createFakeChild({ stdin: null });
    const manager2 = new SidecarManager();
    const startPromise = manager2.start({
      binaryPath: process.execPath,
      appVersion: '0.5.4',
      readyTimeoutMs: 10_000,
      logger: { info: () => undefined, warn: () => undefined, error: () => undefined },
      spawnProcess: (() => winPreHandshakeChild) as unknown as typeof spawn,
    });

    const t0 = Date.now();
    await manager2.shutdown();
    const elapsedMs = Date.now() - t0;

    expect(winPreHandshakeChild.kill).toHaveBeenCalled();
    expect(elapsedMs).toBeLessThan(1_000);
    await expect(startPromise).rejects.toThrow();
  });

  it('uses an 8s shutdown grace window and catches exit emitted in the microtask gap between ready resolution and startup commit', async () => {
    expect(SHUTDOWN_GRACE_MS).toBe(8_000);

    const stdout = new PassThrough();
    const stderr = new PassThrough();
    const stdin = new PassThrough();
    const child = Object.assign(new EventEmitter(), {
      pid: 62001,
      exitCode: null as number | null,
      signalCode: null as NodeJS.Signals | null,
      killed: false,
      stdout,
      stderr,
      stdin,
      kill: vi.fn(() => true),
    });

    const onUnexpectedExit = vi.fn();
    const manager = new SidecarManager();
    const startPromise = manager.start({
      binaryPath: process.execPath,
      appVersion: '0.5.4',
      readyTimeoutMs: 5_000,
      logger: { info: () => undefined, warn: () => undefined, error: () => undefined },
      onUnexpectedExit,
      spawnProcess: (() => child) as unknown as typeof spawn,
    });

    // Write the ready line and synchronously emit 'exit' before the await
    // microtask after spawnAndAwaitReady resolves.
    stdout.write(
      `${JSON.stringify({
        type: 'dimo-server-ready',
        listen_addr: '127.0.0.1:44111',
        port: 44111,
        pid: 62001,
        protocol_version: '1.0',
      })}\n`
    );
    child.exitCode = 1;
    child.emit('exit', 1, null);

    await expect(startPromise).rejects.toThrow(/exited immediately after ready/i);
    expect(onUnexpectedExit).not.toHaveBeenCalled();
    expect(manager.getConnectionOrNull()).toBeNull();
  });
});
