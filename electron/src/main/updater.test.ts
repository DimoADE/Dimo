import { EventEmitter } from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

import { afterEach, describe, expect, it, vi } from 'vitest';

const mockAppEmitter = vi.hoisted(() => {
  const listeners = new Map<string, Set<(...args: unknown[]) => void>>();
  return {
    once: vi.fn((event: string, cb: (...args: unknown[]) => void) => {
      let set = listeners.get(event);
      if (!set) {
        set = new Set();
        listeners.set(event, set);
      }
      const wrapped = (...args: unknown[]) => {
        set!.delete(wrapped);
        cb(...args);
      };
      (wrapped as { _orig?: unknown })._orig = cb;
      set.add(wrapped);
    }),
    removeListener: vi.fn((event: string, cb: (...args: unknown[]) => void) => {
      const set = listeners.get(event);
      if (!set) return;
      for (const fn of Array.from(set)) {
        if (fn === cb || (fn as { _orig?: unknown })._orig === cb) {
          set.delete(fn);
        }
      }
    }),
    emit: (event: string, ...args: unknown[]) => {
      for (const fn of Array.from(listeners.get(event) ?? [])) {
        fn(...args);
      }
    },
    clear: () => {
      listeners.clear();
    },
  };
});

vi.mock('electron', () => ({
  app: {
    isPackaged: true,
    relaunch: vi.fn(),
    exit: vi.fn(),
    once: mockAppEmitter.once,
    removeListener: mockAppEmitter.removeListener,
  },
}));

import {
  DesktopUpdaterManager,
  ProgressDeltaTracker,
  detectLinuxPackageType,
  isAutoUpdateSupportedOnPlatform,
  isUpdateNewer,
  normalizeReleaseNotes,
  type AutoUpdaterLike,
  type UpdaterCheckResultLike,
} from './updater';

class FakeAutoUpdater extends EventEmitter implements AutoUpdaterLike {
  autoDownload = true;
  autoInstallOnAppQuit = true;
  allowDowngrade = true;
  private _channel: string | null = null;
  forceDevUpdateConfig = false;
  updateConfigPath: string | null = null;

  get channel(): string | null {
    return this._channel;
  }

  set channel(value: string | null) {
    this._channel = value;
    // Mirror electron-updater's AppUpdater.channel setter side effect.
    this.allowDowngrade = true;
  }

  checkImpl: () => Promise<UpdaterCheckResultLike | null> = async () => null;
  downloadImpl: () => Promise<unknown> = async () => [];
  quitAndInstall = vi.fn();

  checkForUpdates(): Promise<UpdaterCheckResultLike | null> {
    return this.checkImpl();
  }

  downloadUpdate(): Promise<unknown> {
    return this.downloadImpl();
  }
}

describe('Electron M5 DesktopUpdaterManager', () => {
  const tempDirs: string[] = [];

  afterEach(() => {
    vi.useRealTimers();
    mockAppEmitter.clear();
    while (tempDirs.length > 0) {
      fs.rmSync(tempDirs.pop()!, { recursive: true, force: true });
    }
  });

  it('compares SemVer versions accurately including prereleases', () => {
    expect(isUpdateNewer('0.6.0', '0.5.2')).toBe(true);
    expect(isUpdateNewer('v0.5.3', '0.5.2')).toBe(true);
    expect(isUpdateNewer('0.5.2', '0.5.2')).toBe(false);
    expect(isUpdateNewer('0.5.1', '0.5.2')).toBe(false);
    expect(isUpdateNewer('0.6.0', '0.6.0-beta.1')).toBe(true);
    expect(isUpdateNewer('0.6.0-beta.2', '0.6.0-beta.1')).toBe(true);
    expect(isUpdateNewer('0.6.0-beta.1', '0.6.0')).toBe(false);
  });

  it('normalizes string and structured release notes', () => {
    expect(normalizeReleaseNotes('  Hello release  ')).toBe('Hello release');
    expect(normalizeReleaseNotes('   ')).toBeNull();
    expect(
      normalizeReleaseNotes([
        { version: '0.6.0', note: 'Added Electron shell' },
        { version: '0.5.9', note: 'Bug fixes' },
      ])
    ).toBe('## 0.6.0\nAdded Electron shell\n\n## 0.5.9\nBug fixes');
  });

  it('converts cumulative electron-updater progress into incremental chunk deltas', () => {
    const tracker = new ProgressDeltaTracker();
    const first = tracker.handleProgress('tok-1', {
      total: 1000,
      transferred: 250,
    });
    expect(first).toEqual([
      { token: 'tok-1', event: 'Started', data: { contentLength: 1000 } },
      { token: 'tok-1', event: 'Progress', data: { chunkLength: 250 } },
    ]);

    const second = tracker.handleProgress('tok-1', {
      total: 1000,
      transferred: 700,
    });
    expect(second).toEqual([
      { token: 'tok-1', event: 'Progress', data: { chunkLength: 450 } },
    ]);

    const done = tracker.finish('tok-1');
    expect(done).toEqual([
      { token: 'tok-1', event: 'Progress', data: { chunkLength: 300 } },
      { token: 'tok-1', event: 'Finished' },
    ]);
  });

  it('returns null when app is unpackaged in dev mode', async () => {
    const fake = new FakeAutoUpdater();
    const manager = new DesktopUpdaterManager({
      currentVersion: '0.5.2',
      beforeQuitForUpdate: vi.fn().mockResolvedValue(undefined),
      isPackaged: () => false,
      platform: 'win32',
      loadAutoUpdater: () => fake,
    });
    expect(await manager.check()).toBeNull();
  });

  it('drives check -> download -> beforeQuitForUpdate -> quitAndInstall lifecycle', async () => {
    const fake = new FakeAutoUpdater();
    const callOrder: string[] = [];

    fake.checkImpl = async () => ({
      updateInfo: {
        version: '0.6.0',
        releaseDate: '2026-11-20T00:00:00Z',
        releaseNotes: 'Electron migration release',
      },
    });
    fake.downloadImpl = async () => {
      fake.emit('download-progress', { total: 500, transferred: 200 });
      fake.emit('download-progress', { total: 500, transferred: 500 });
      return ['/tmp/Dimo-0.6.0-setup.exe'];
    };
    fake.quitAndInstall.mockImplementation(() => {
      callOrder.push('quitAndInstall');
    });

    const beforeQuit = vi.fn(async () => {
      callOrder.push('beforeQuitForUpdate');
    });
    const relaunchApp = vi.fn();
    const exitApp = vi.fn();

    const manager = new DesktopUpdaterManager({
      currentVersion: '0.5.2',
      beforeQuitForUpdate: beforeQuit,
      isPackaged: () => true,
      platform: 'win32',
      loadAutoUpdater: () => fake,
      relaunchApp,
      exitApp,
    });

    const update = await manager.check({ timeout: 5_000 });
    expect(update).not.toBeNull();
    expect(update?.version).toBe('0.6.0');
    expect(update?.body).toBe('Electron migration release');
    expect(fake.autoDownload).toBe(false);
    expect(fake.autoInstallOnAppQuit).toBe(false);

    // Installing before download must fail
    await expect(manager.install(update!.token)).rejects.toThrow(
      /must be downloaded/
    );

    const events: unknown[] = [];
    await manager.download(update!.token, (ev) => events.push(ev));
    expect(events).toEqual([
      {
        token: update!.token,
        event: 'Started',
        data: { contentLength: 500 },
      },
      {
        token: update!.token,
        event: 'Progress',
        data: { chunkLength: 200 },
      },
      {
        token: update!.token,
        event: 'Progress',
        data: { chunkLength: 300 },
      },
      { token: update!.token, event: 'Finished' },
    ]);

    await manager.install(update!.token);
    expect(callOrder).toEqual(['beforeQuitForUpdate', 'quitAndInstall']);
    expect(fake.quitAndInstall).toHaveBeenCalledWith(false, true);

    // Subsequent relaunch call after install is a safe no-op
    await manager.relaunch();
    expect(relaunchApp).not.toHaveBeenCalled();
  });

  it('keeps allowDowngrade disabled after setting latest-arm64 channel on Windows arm64', async () => {
    const fake = new FakeAutoUpdater();
    fake.checkImpl = async () => null;
    const manager = new DesktopUpdaterManager({
      currentVersion: '0.5.2',
      beforeQuitForUpdate: vi.fn().mockResolvedValue(undefined),
      isPackaged: () => true,
      platform: 'win32',
      arch: 'arm64',
      env: {},
      loadAutoUpdater: () => fake,
    });

    await manager.check();
    expect(fake.channel).toBe('latest-arm64');
    expect(fake.allowDowngrade).toBe(false);
  });

  it('resets autoInstallOnAppQuit on macOS when a downloaded or failed update is dismissed/closed', async () => {
    const fake = new FakeAutoUpdater();
    fake.checkImpl = async () => ({
      updateInfo: { version: '0.6.0' },
    });
    fake.downloadImpl = async () => ['/tmp/Dimo-0.6.0-mac.zip'];

    const manager = new DesktopUpdaterManager({
      currentVersion: '0.5.2',
      beforeQuitForUpdate: vi.fn().mockResolvedValue(undefined),
      isPackaged: () => true,
      platform: 'darwin',
      env: {},
      loadAutoUpdater: () => fake,
      logger: { info: () => undefined, warn: () => undefined, error: () => undefined },
    });

    const update = await manager.check();
    expect(update).not.toBeNull();
    await manager.download(update!.token, () => undefined);
    expect(fake.autoInstallOnAppQuit).toBe(true);

    await manager.close(update!.token);
    expect(fake.autoInstallOnAppQuit).toBe(false);

    // Failed download also resets autoInstallOnAppQuit
    const second = await manager.check();
    fake.downloadImpl = async () => {
      throw new Error('network error');
    };
    await expect(manager.download(second!.token, () => undefined)).rejects.toThrow(
      /network error/
    );
    expect(fake.autoInstallOnAppQuit).toBe(false);
  });

  it('skips electron-updater on Linux .deb/non-AppImage installs and allows Linux AppImage updates', async () => {
    const debResources = fs.mkdtempSync(path.join(os.tmpdir(), 'dimo-deb-'));
    tempDirs.push(debResources);
    fs.writeFileSync(path.join(debResources, 'package-type'), 'deb\n', 'utf8');

    expect(
      detectLinuxPackageType({ env: {}, resourcesPath: debResources })
    ).toBe('deb');
    expect(
      isAutoUpdateSupportedOnPlatform({
        platform: 'linux',
        env: {},
        resourcesPath: debResources,
      })
    ).toBe(false);

    const debLoader = vi.fn(() => new FakeAutoUpdater());
    const debManager = new DesktopUpdaterManager({
      currentVersion: '0.5.2',
      beforeQuitForUpdate: vi.fn().mockResolvedValue(undefined),
      isPackaged: () => true,
      platform: 'linux',
      env: {},
      resourcesPath: debResources,
      loadAutoUpdater: debLoader,
      logger: { info: () => undefined, warn: () => undefined, error: () => undefined },
    });
    expect(await debManager.check()).toBeNull();
    expect(debLoader).not.toHaveBeenCalled();

    // Linux AppImage proceeds normally
    const appImageUpdater = new FakeAutoUpdater();
    appImageUpdater.checkImpl = async () => ({
      updateInfo: { version: '0.6.0' },
    });
    const appImageManager = new DesktopUpdaterManager({
      currentVersion: '0.5.2',
      beforeQuitForUpdate: vi.fn().mockResolvedValue(undefined),
      isPackaged: () => true,
      platform: 'linux',
      env: { APPIMAGE: '/opt/Dimo-0.5.2.AppImage' },
      resourcesPath: debResources,
      loadAutoUpdater: () => appImageUpdater,
      logger: { info: () => undefined, warn: () => undefined, error: () => undefined },
    });
    const result = await appImageManager.check();
    expect(result?.version).toBe('0.6.0');
  });

  it('shuts down sidecar cleanly before plain relaunch', async () => {
    const callOrder: string[] = [];
    const manager = new DesktopUpdaterManager({
      currentVersion: '0.5.2',
      beforeQuitForUpdate: async () => {
        callOrder.push('shutdown');
      },
      isPackaged: () => true,
      platform: 'win32',
      loadAutoUpdater: () => new FakeAutoUpdater(),
      relaunchApp: () => callOrder.push('relaunch'),
      exitApp: () => callOrder.push('exit'),
    });

    await manager.relaunch();
    expect(callOrder).toEqual(['shutdown', 'relaunch', 'exit']);
  });

  it('resets state, reports error, and exits cleanly when quitAndInstall throws after teardown', async () => {
    const fake = new FakeAutoUpdater();
    fake.checkImpl = async () => ({
      updateInfo: { version: '0.6.0' },
    });
    fake.downloadImpl = async () => ['/tmp/Dimo-0.6.0-setup.exe'];
    fake.quitAndInstall.mockImplementation(() => {
      throw new Error('NSIS launcher failed');
    });

    const onInstallError = vi.fn();
    const exitApp = vi.fn();
    const logger = { info: vi.fn(), warn: vi.fn(), error: vi.fn() };

    const manager = new DesktopUpdaterManager({
      currentVersion: '0.5.2',
      beforeQuitForUpdate: vi.fn().mockResolvedValue(undefined),
      isPackaged: () => true,
      platform: 'win32',
      loadAutoUpdater: () => fake,
      exitApp,
      onInstallError,
      logger,
      deferInstall: true,
    });

    const update = await manager.check();
    await manager.download(update!.token, () => undefined);
    await manager.install(update!.token);

    // Flush deferred setImmediate install task
    await new Promise<void>((resolve) => setImmediate(resolve));
    await Promise.resolve();

    expect(manager.isInstalling()).toBe(false);
    expect(onInstallError).toHaveBeenCalledWith(
      expect.objectContaining({ message: 'NSIS launcher failed' }),
      'install'
    );
    expect(exitApp).toHaveBeenCalledWith(1);
    expect(logger.error).toHaveBeenCalled();
  });

  it('resets state and exits cleanly when relaunch throws after teardown', async () => {
    const onInstallError = vi.fn();
    const exitApp = vi.fn();
    const logger = { info: vi.fn(), warn: vi.fn(), error: vi.fn() };

    const manager = new DesktopUpdaterManager({
      currentVersion: '0.5.2',
      beforeQuitForUpdate: vi.fn().mockResolvedValue(undefined),
      isPackaged: () => true,
      platform: 'win32',
      loadAutoUpdater: () => new FakeAutoUpdater(),
      relaunchApp: () => {
        throw new Error('relaunch failed');
      },
      exitApp,
      onInstallError,
      logger,
      deferInstall: false,
    });

    await expect(manager.relaunch()).rejects.toThrow('relaunch failed');
    expect(manager.isInstalling()).toBe(false);
    expect(onInstallError).toHaveBeenCalledWith(
      expect.objectContaining({ message: 'relaunch failed' }),
      'relaunch'
    );
    expect(exitApp).toHaveBeenCalledWith(1);
  });

  it('exits deterministically and idempotently when autoUpdater emits an async error after quitAndInstall', async () => {
    vi.useFakeTimers();
    const fake = new FakeAutoUpdater();
    fake.checkImpl = async () => ({
      updateInfo: { version: '0.6.0' },
    });
    fake.downloadImpl = async () => ['/tmp/Dimo-0.6.0-mac.zip'];
    // Non-throwing quitAndInstall that emits an async error event afterwards
    fake.quitAndInstall.mockImplementation(() => undefined);

    const onInstallError = vi.fn();
    const exitApp = vi.fn();
    const logger = { info: vi.fn(), warn: vi.fn(), error: vi.fn() };

    const manager = new DesktopUpdaterManager({
      currentVersion: '0.5.2',
      beforeQuitForUpdate: vi.fn().mockResolvedValue(undefined),
      isPackaged: () => true,
      platform: 'darwin',
      loadAutoUpdater: () => fake,
      exitApp,
      onInstallError,
      logger,
      deferInstall: false,
      installExitWatchdogMs: 5_000,
    });

    const update = await manager.check();
    await manager.download(update!.token, () => undefined);
    await manager.install(update!.token);

    expect(manager.isInstalling()).toBe(true);
    expect(exitApp).not.toHaveBeenCalled();

    // Async Squirrel/NSIS error arrives after quitAndInstall returned
    fake.emit('error', new Error('Squirrel async launch failure'));

    expect(manager.isInstalling()).toBe(false);
    expect(onInstallError).toHaveBeenCalledTimes(1);
    expect(onInstallError).toHaveBeenCalledWith(
      expect.objectContaining({ message: 'Squirrel async launch failure' }),
      'install'
    );
    expect(exitApp).toHaveBeenCalledTimes(1);
    expect(exitApp).toHaveBeenCalledWith(1);

    // Duplicate error events or watchdog expiry must not double-trigger exit
    fake.emit('error', new Error('late duplicate error'));
    await vi.advanceTimersByTimeAsync(10_000);
    expect(onInstallError).toHaveBeenCalledTimes(1);
    expect(exitApp).toHaveBeenCalledTimes(1);
  });

  it('triggers the post-quitAndInstall watchdog exit if quitAndInstall silently fails to quit, and cancels it on will-quit', async () => {
    vi.useFakeTimers();

    // Case 1: silent non-quitting quitAndInstall -> watchdog logs and exits(1)
    const fakeHung = new FakeAutoUpdater();
    fakeHung.checkImpl = async () => ({
      updateInfo: { version: '0.6.0' },
    });
    fakeHung.downloadImpl = async () => ['/tmp/Dimo-0.6.0-setup.exe'];
    fakeHung.quitAndInstall.mockImplementation(() => undefined);

    const onInstallErrorHung = vi.fn();
    const exitAppHung = vi.fn();
    const loggerHung = { info: vi.fn(), warn: vi.fn(), error: vi.fn() };

    const hungManager = new DesktopUpdaterManager({
      currentVersion: '0.5.2',
      beforeQuitForUpdate: vi.fn().mockResolvedValue(undefined),
      isPackaged: () => true,
      platform: 'win32',
      loadAutoUpdater: () => fakeHung,
      exitApp: exitAppHung,
      onInstallError: onInstallErrorHung,
      logger: loggerHung,
      deferInstall: false,
      installExitWatchdogMs: 5_000,
    });

    const update1 = await hungManager.check();
    await hungManager.download(update1!.token, () => undefined);
    await hungManager.install(update1!.token);

    await vi.advanceTimersByTimeAsync(4_999);
    expect(exitAppHung).not.toHaveBeenCalled();

    await vi.advanceTimersByTimeAsync(1);
    expect(hungManager.isInstalling()).toBe(false);
    expect(loggerHung.error).toHaveBeenCalled();
    expect(onInstallErrorHung).toHaveBeenCalledTimes(1);
    expect(onInstallErrorHung).toHaveBeenCalledWith(
      expect.objectContaining({
        message: expect.stringMatching(/did not exit within 5000ms/),
      }),
      'install'
    );
    expect(exitAppHung).toHaveBeenCalledTimes(1);
    expect(exitAppHung).toHaveBeenCalledWith(1);

    // Case 2: normal fast quit emits app 'will-quit' -> watchdog is cancelled and never calls exitApp(1)
    const fakeNormal = new FakeAutoUpdater();
    fakeNormal.checkImpl = async () => ({
      updateInfo: { version: '0.6.1' },
    });
    fakeNormal.downloadImpl = async () => ['/tmp/Dimo-0.6.1-setup.exe'];
    fakeNormal.quitAndInstall.mockImplementation(() => undefined);

    const onInstallErrorNormal = vi.fn();
    const exitAppNormal = vi.fn();

    const normalManager = new DesktopUpdaterManager({
      currentVersion: '0.5.2',
      beforeQuitForUpdate: vi.fn().mockResolvedValue(undefined),
      isPackaged: () => true,
      platform: 'win32',
      loadAutoUpdater: () => fakeNormal,
      exitApp: exitAppNormal,
      onInstallError: onInstallErrorNormal,
      logger: { info: vi.fn(), warn: vi.fn(), error: vi.fn() },
      deferInstall: false,
      installExitWatchdogMs: 5_000,
    });

    const update2 = await normalManager.check();
    await normalManager.download(update2!.token, () => undefined);
    await normalManager.install(update2!.token);

    // Electron begins normal quit sequence
    mockAppEmitter.emit('will-quit');
    await vi.advanceTimersByTimeAsync(20_000);
    expect(onInstallErrorNormal).not.toHaveBeenCalled();
    expect(exitAppNormal).not.toHaveBeenCalled();
  });
});
