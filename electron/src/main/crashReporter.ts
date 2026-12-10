import fs from 'node:fs';
import path from 'node:path';

import { app } from 'electron';

import type { SidecarManager } from './sidecar';

const CRASH_FILE_PREFIX = 'crash-';
const CRASH_FILE_SUFFIX = '.txt';
const MAX_KEPT_REPORTS = 20;

export const RENDERER_AUTO_RELOAD_MAX_ATTEMPTS = 2;
export const RENDERER_AUTO_RELOAD_WINDOW_MS = 60_000;
export const RENDERER_AUTO_RELOAD_BASE_DELAY_MS = 500;

function escapeHtml(raw: string): string {
  return raw
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

export function buildRendererRecoveryDataUrl(options: {
  reloadUrl: string;
  reason: string;
  exitCode?: number;
}): string {
  const safeReason = escapeHtml(options.reason || 'crashed');
  const safeExitCode =
    typeof options.exitCode === 'number' && Number.isFinite(options.exitCode)
      ? ` (exit ${options.exitCode})`
      : '';
  const safeHref = escapeHtml(options.reloadUrl);
  const encodedTarget = JSON.stringify(options.reloadUrl).replace(/</g, '\\u003c');
  const html = `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<title>Dimo Recovery</title>
<style>
  :root { color-scheme: dark; }
  body {
    margin: 0;
    min-height: 100vh;
    display: flex;
    align-items: center;
    justify-content: center;
    background: #121316;
    color: #f4f4f5;
    font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
  }
  .card {
    max-width: 420px;
    width: calc(100% - 32px);
    padding: 24px;
    border-radius: 12px;
    background: #1b1d22;
    border: 1px solid #2e323b;
    box-shadow: 0 12px 32px rgba(0, 0, 0, 0.35);
  }
  h1 {
    margin: 0 0 8px;
    font-size: 16px;
    font-weight: 600;
  }
  p {
    margin: 0 0 18px;
    font-size: 13px;
    line-height: 1.5;
    color: #a1a1aa;
  }
  button {
    appearance: none;
    border: 0;
    border-radius: 8px;
    padding: 9px 16px;
    font-size: 13px;
    font-weight: 500;
    color: #09090b;
    background: #f4f4f5;
    cursor: pointer;
  }
  button:hover { background: #e4e4e7; }
</style>
</head>
<body>
  <main class="card" role="alert">
    <h1>Dimo window stopped unexpectedly</h1>
    <p>Renderer process exited (${safeReason}${safeExitCode}). Automatic reload limit reached.</p>
    <button id="reload-dimo" type="button">Reload Dimo</button>
    <noscript><p><a href="${safeHref}">Reload Dimo</a></p></noscript>
  </main>
  <script>
    document.getElementById('reload-dimo').addEventListener('click', function () {
      window.location.replace(${encodedTarget});
    });
  </script>
</body>
</html>`;
  return `data:text/html;charset=utf-8,${encodeURIComponent(html)}`;
}

export interface RendererCrashRecoveryOptions {
  maxAutoReloads?: number;
  windowMs?: number;
  baseDelayMs?: number;
  now?: () => number;
  isQuitting?: () => boolean;
  resolveReloadUrl?: (webContents: Electron.WebContents) => string | null;
}

interface RendererRecoveryState {
  timestamps: number[];
  timer: ReturnType<typeof setTimeout> | null;
  destroyedHooked: boolean;
}

export class RendererCrashRecovery {
  private readonly states = new WeakMap<
    Electron.WebContents,
    RendererRecoveryState
  >();
  private readonly activeTimers = new Set<ReturnType<typeof setTimeout>>();
  private readonly maxAutoReloads: number;
  private readonly windowMs: number;
  private readonly baseDelayMs: number;
  private readonly now: () => number;
  private readonly isQuitting: () => boolean;
  private readonly resolveReloadUrl?: (
    webContents: Electron.WebContents
  ) => string | null;
  private disposed = false;

  constructor(options: RendererCrashRecoveryOptions = {}) {
    this.maxAutoReloads =
      options.maxAutoReloads ?? RENDERER_AUTO_RELOAD_MAX_ATTEMPTS;
    this.windowMs = options.windowMs ?? RENDERER_AUTO_RELOAD_WINDOW_MS;
    this.baseDelayMs =
      options.baseDelayMs ?? RENDERER_AUTO_RELOAD_BASE_DELAY_MS;
    this.now = options.now ?? Date.now;
    this.isQuitting = options.isQuitting ?? (() => false);
    this.resolveReloadUrl = options.resolveReloadUrl;
  }

  handleRenderProcessGone(
    webContents: Electron.WebContents,
    details: Electron.RenderProcessGoneDetails
  ): 'ignored' | 'scheduled-reload' | 'recovery-page' {
    if (
      this.disposed ||
      details.reason === 'clean-exit' ||
      this.isQuitting() ||
      !webContents ||
      webContents.isDestroyed()
    ) {
      return 'ignored';
    }
    if (
      typeof webContents.getType === 'function' &&
      webContents.getType() === 'webview'
    ) {
      return 'ignored';
    }

    const reloadUrl = this.resolveReloadUrl
      ? this.resolveReloadUrl(webContents)
      : (typeof webContents.getURL === 'function' ? webContents.getURL() : '') ||
        'about:blank';
    if (!reloadUrl) {
      return 'ignored';
    }

    let state = this.states.get(webContents);
    if (!state) {
      state = { timestamps: [], timer: null, destroyedHooked: false };
      this.states.set(webContents, state);
    }
    if (!state.destroyedHooked) {
      state.destroyedHooked = true;
      webContents.once?.('destroyed', () => {
        if (state && state.timer) {
          clearTimeout(state.timer);
          this.activeTimers.delete(state.timer);
          state.timer = null;
        }
      });
    }

    if (state.timer) {
      clearTimeout(state.timer);
      this.activeTimers.delete(state.timer);
      state.timer = null;
    }

    const currentTime = this.now();
    state.timestamps = state.timestamps.filter(
      (ts) => currentTime - ts < this.windowMs
    );

    if (state.timestamps.length < this.maxAutoReloads) {
      const attempt = state.timestamps.length + 1;
      const delayMs = this.baseDelayMs * 2 ** (attempt - 1);
      state.timestamps.push(currentTime);

      const timer = setTimeout(() => {
        this.activeTimers.delete(timer);
        if (state && state.timer === timer) {
          state.timer = null;
        }
        if (this.disposed || this.isQuitting() || webContents.isDestroyed()) {
          return;
        }
        const currentUrl =
          typeof webContents.getURL === 'function' ? webContents.getURL() : '';
        if (
          !currentUrl ||
          currentUrl === 'about:blank' ||
          currentUrl.startsWith('data:')
        ) {
          void Promise.resolve(webContents.loadURL(reloadUrl)).catch(
            () => undefined
          );
        } else {
          webContents.reload();
        }
      }, delayMs);
      timer.unref?.();
      state.timer = timer;
      this.activeTimers.add(timer);
      return 'scheduled-reload';
    }

    const recoveryUrl = buildRendererRecoveryDataUrl({
      reloadUrl,
      reason: details.reason,
      exitCode: details.exitCode,
    });
    void Promise.resolve(webContents.loadURL(recoveryUrl)).catch(
      () => undefined
    );
    return 'recovery-page';
  }

  dispose(): void {
    this.disposed = true;
    for (const timer of this.activeTimers) {
      clearTimeout(timer);
    }
    this.activeTimers.clear();
  }
}

export function isValidCrashReportFilename(name: string): boolean {
  if (!name.startsWith(CRASH_FILE_PREFIX) || !name.endsWith(CRASH_FILE_SUFFIX)) {
    return false;
  }
  const stem = name.slice(
    CRASH_FILE_PREFIX.length,
    name.length - CRASH_FILE_SUFFIX.length
  );
  return stem.length > 0 && /^\d+$/.test(stem);
}

export function formatShellCrashReport(input: {
  source: string;
  message: string;
  stack?: string;
  appVersion: string;
  now?: Date;
}): string {
  const timestamp = (input.now ?? new Date()).toISOString();
  const source = input.source.trim() || 'desktop-shell';
  const stack = input.stack?.trim() || '<no stack trace>';
  return [
    'Dimo crash report',
    '==================',
    `time (UTC): ${timestamp}`,
    `app version: ${input.appVersion}`,
    `os: ${process.platform} (${process.arch})`,
    `source: ${source}`,
    '',
    'error message:',
    input.message.trim(),
    '',
    'stack:',
    stack,
    '',
  ].join('\n');
}

export function writeFallbackCrashReport(options: {
  dataDir: string;
  source: string;
  message: string;
  stack?: string;
  appVersion: string;
  nowMs?: number;
}): string {
  const dir = path.join(options.dataDir, 'crashes');
  fs.mkdirSync(dir, { recursive: true });

  let millis = options.nowMs ?? Date.now();
  let filename = `${CRASH_FILE_PREFIX}${millis}${CRASH_FILE_SUFFIX}`;
  let targetPath = path.join(dir, filename);
  while (fs.existsSync(targetPath)) {
    millis += 1;
    filename = `${CRASH_FILE_PREFIX}${millis}${CRASH_FILE_SUFFIX}`;
    targetPath = path.join(dir, filename);
  }

  const content = formatShellCrashReport({
    source: options.source,
    message: options.message,
    stack: options.stack,
    appVersion: options.appVersion,
    now: new Date(millis),
  });
  fs.writeFileSync(targetPath, content, 'utf8');
  pruneCrashReportsDir(dir);
  return filename;
}

export function pruneCrashReportsDir(dir: string): void {
  let entries: string[];
  try {
    entries = fs
      .readdirSync(dir)
      .filter(isValidCrashReportFilename)
      .sort()
      .reverse();
  } catch {
    return;
  }

  if (entries.length <= MAX_KEPT_REPORTS) {
    return;
  }

  for (const stale of entries.slice(MAX_KEPT_REPORTS)) {
    try {
      fs.unlinkSync(path.join(dir, stale));
    } catch {
      // Best-effort cleanup.
    }
  }
}

export interface InstallCrashHandlersOptions {
  sidecar: SidecarManager;
  appVersion: string;
  getDataDir: () => string | undefined;
  onGpuProcessGone?: (details: Electron.Details) => void;
  onRenderProcessGone?: (
    webContents: Electron.WebContents,
    details: Electron.RenderProcessGoneDetails
  ) => void;
  rendererRecovery?: RendererCrashRecovery;
}

export type CrashRecorder = (
  source: string,
  message: string,
  stack?: string
) => void;

export function createCrashRecorder(
  options: InstallCrashHandlersOptions
): CrashRecorder {
  return (source: string, message: string, stack?: string) => {
    const tryFallback = () => {
      const dataDir = options.getDataDir();
      if (!dataDir) {
        return;
      }
      try {
        writeFallbackCrashReport({
          dataDir,
          source,
          message,
          stack,
          appVersion: options.appVersion,
        });
      } catch {
        // Best-effort only: crash reporting must never throw.
      }
    };

    if (options.sidecar.isRunning()) {
      void options.sidecar
        .invokeDesktopCommand(
          'record_shell_crash',
          { source, message, stack: stack ?? null },
          'main'
        )
        .catch(() => {
          tryFallback();
        });
    } else {
      tryFallback();
    }
  };
}

export function installCrashHandlers(
  options: InstallCrashHandlersOptions
): () => void {
  const recordCrash = createCrashRecorder(options);

  const onUncaughtException = (error: Error) => {
    console.error('[electron:crash] uncaughtException:', error);
    recordCrash(
      'electron-main:uncaughtException',
      error.message || String(error),
      error.stack
    );
  };

  const onUnhandledRejection = (reason: unknown) => {
    const error = reason instanceof Error ? reason : null;
    const message = error ? error.message : String(reason);
    console.error('[electron:crash] unhandledRejection:', reason);
    recordCrash('electron-main:unhandledRejection', message, error?.stack);
  };

  const onRenderProcessGone = (
    _event: Electron.Event,
    webContents: Electron.WebContents,
    details: Electron.RenderProcessGoneDetails
  ) => {
    if (details.reason === 'clean-exit') {
      return;
    }
    const message = `Renderer process gone: reason=${details.reason}, exitCode=${details.exitCode}`;
    console.error('[electron:crash]', message);
    recordCrash('electron-renderer:render-process-gone', message);
    options.rendererRecovery?.handleRenderProcessGone(webContents, details);
    options.onRenderProcessGone?.(webContents, details);
  };

  const onChildProcessGone = (
    _event: Electron.Event,
    details: Electron.Details
  ) => {
    if (details.reason === 'clean-exit') {
      return;
    }
    if (details.type === 'GPU') {
      let featureSummary = '';
      try {
        featureSummary = ` gpuFeatureStatus=${JSON.stringify(app.getGPUFeatureStatus())}`;
      } catch {
        featureSummary = '';
      }
      const message = `GPU process gone: reason=${details.reason}, exitCode=${details.exitCode}${featureSummary}`;
      console.error('[electron:crash]', message);
      recordCrash('electron-gpu:child-process-gone', message);
      options.onGpuProcessGone?.(details);
    }
  };

  process.on('uncaughtException', onUncaughtException);
  process.on('unhandledRejection', onUnhandledRejection);
  app.on('render-process-gone', onRenderProcessGone);
  app.on('child-process-gone', onChildProcessGone);

  return () => {
    options.rendererRecovery?.dispose();
    process.off('uncaughtException', onUncaughtException);
    process.off('unhandledRejection', onUnhandledRejection);
    app.off('render-process-gone', onRenderProcessGone);
    app.off('child-process-gone', onChildProcessGone);
  };
}
