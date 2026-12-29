import { spawn, type ChildProcess } from 'node:child_process';
import crypto from 'node:crypto';
import readline from 'node:readline';

import {
  type CachedServerCapabilities,
  type ElectronBackendConnectionInfo,
  type SidecarEffectiveScheme,
  type SidecarProtocolMode,
  type SidecarRuntimeStatus,
  type SidecarStallReport,
} from '../shared/ipcContract';
import {
  DEFAULT_TLS_PROBE_TIMEOUT_MS,
  WINDOWS_OS_SHUTDOWN_EXIT_CODES,
  buildWsUrlFromBaseUrl,
  computePemCertSha256Fingerprint,
  generateDesktopToken,
  isInsideMacosAppBundle,
  isWindowsOsShutdownExitCode,
  normalizeSha256Fingerprint,
  parseReadyLine,
  probeSidecarHttpsWithPin,
  resolveBootstrapConfigPath,
  resolveClaudeDriverScript,
  resolveDefaultDataDir,
  resolveElectronUserDataDir,
  resolveEnvDataDir,
  resolvePreRenameBootstrapConfigPath,
  resolveSidecarBinaryPath,
  resolveSidecarStdio,
  sanitizeSidecarEnv,
  serverBinaryFilename,
  verifySidecarCertificate,
  type PinnedSidecarTlsTarget,
  type SidecarHttpsProbeResult,
} from './sidecarHelpers';
import {
  buildReattachedSidecarConnection,
  findAndAttachDaemon,
  killProcessTreeWindows,
  requestDesktopShutdownHttp,
  startAttachedDaemonMonitor,
  tryDetachBusySidecar,
} from './sidecarDaemon';

export {
  DEFAULT_TLS_PROBE_TIMEOUT_MS,
  WINDOWS_OS_SHUTDOWN_EXIT_CODES,
  buildWsUrlFromBaseUrl,
  computePemCertSha256Fingerprint,
  generateDesktopToken,
  isInsideMacosAppBundle,
  isWindowsOsShutdownExitCode,
  normalizeSha256Fingerprint,
  parseReadyLine,
  probeSidecarHttpsWithPin,
  resolveBootstrapConfigPath,
  resolveClaudeDriverScript,
  resolveDefaultDataDir,
  resolveElectronUserDataDir,
  resolveEnvDataDir,
  resolvePreRenameBootstrapConfigPath,
  resolveSidecarBinaryPath,
  resolveSidecarStdio,
  sanitizeSidecarEnv,
  serverBinaryFilename,
  verifySidecarCertificate,
  type PinnedSidecarTlsTarget,
  type SidecarHttpsProbeResult,
};

export interface ServerReadyMessage {
  type: 'dimo-server-ready';
  listen_addr: string;
  port: number;
  pid: number;
  protocol_version: string;
  data_dir?: string;
  tlsFingerprint?: string;
  incarnation?: string;
  dualMode?: boolean;
}

export interface SidecarUnexpectedExitInfo {
  code: number | null;
  signal: NodeJS.Signals | null;
  stderrTail: string[];
  willRestart: boolean;
  attempt: number;
  maxAttempts: number;
  restartDelayMs: number | null;
}

export interface SidecarStartOptions {
  binaryPath?: string;
  repoRoot?: string;
  resourcesDir?: string;
  dataDir?: string;
  appVersion: string;
  port?: number;
  readyTimeoutMs?: number;
  tlsProbeTimeoutMs?: number;
  stallRestartCooldownMs?: number;
  platform?: NodeJS.Platform;
  isAppQuitting?: () => boolean;
  env?: NodeJS.ProcessEnv;
  logger?: Pick<Console, 'info' | 'warn' | 'error'>;
  maxRestartAttempts?: number;
  restartWindowMs?: number;
  restartBaseDelayMs?: number;
  onTlsPinUpdated?: (target: PinnedSidecarTlsTarget | null) => void;
  probeHttpsWithPin?: typeof probeSidecarHttpsWithPin;
  onUnexpectedExit?: (info: SidecarUnexpectedExitInfo) => void;
  onRestarted?: (
    connection: ElectronBackendConnectionInfo,
    attempt: number
  ) => void;
  onRestartFailed?: (error: Error, attempt: number, exhausted: boolean) => void;
  spawnProcess?: typeof spawn;
  /** Skip attempting to reattach to an existing kept dimo-server daemon. */
  disableDaemonReattach?: boolean;
}

export interface SidecarShutdownOptions {
  /**
   * When true, checks `/api/v1/desktop/active-work` before shutting down; if
   * agent turns or background async tasks are still active, detaches cleanly
   * so `dimo-server` keeps them running until the next Electron launch reattaches.
   */
  detachIfBusy?: boolean;
}

class SidecarOsShutdownExitError extends Error {
  readonly code: number | null;

  constructor(code: number | null, message: string) {
    super(message);
    this.name = 'SidecarOsShutdownExitError';
    this.code = code;
  }
}

const DEFAULT_READY_TIMEOUT_MS = 30_000;
export const SHUTDOWN_GRACE_MS = 8_000;
const SHUTDOWN_HTTP_TIMEOUT_MS = 1_500;
const HEALTH_CHECK_TIMEOUT_MS = 5_000;
const WINDOW_DESTROYED_TIMEOUT_MS = 5_000;
const TASKKILL_TIMEOUT_MS = 5_000;
const STDERR_RING_LIMIT = 40;
const DEFAULT_MAX_RESTART_ATTEMPTS = 3;
const DEFAULT_RESTART_WINDOW_MS = 60_000;
const DEFAULT_RESTART_BASE_DELAY_MS = 1_000;
const DEFAULT_STALL_RESTART_COOLDOWN_MS = 15_000;
const HOST_PROTOCOL_VERSION = '1.0';
const HOST_CAPABILITIES_TIMEOUT_MS = 30_000;

function hasChildExited(child: ChildProcess): boolean {
  return child.exitCode != null || child.signalCode != null;
}

export class SidecarManager {
  private child: ChildProcess | null = null;
  private attachedDaemonPid: number | null = null;
  private attachedHealthTimer: ReturnType<typeof setInterval> | null = null;
  private connection: ElectronBackendConnectionInfo | null = null;
  private internalHttpBaseUrl: string | null = null;
  private pinnedTlsTarget: PinnedSidecarTlsTarget | null = null;
  private readyInfo: ServerReadyMessage | null = null;
  private shuttingDown = false;
  private restarting = false;
  private startPromise: Promise<ElectronBackendConnectionInfo> | null = null;
  private manualRestartPromise: Promise<ElectronBackendConnectionInfo> | null =
    null;
  private shutdownPromise: Promise<void> | null = null;
  private restartTimer: NodeJS.Timeout | null = null;
  private restartDeferred: {
    promise: Promise<ElectronBackendConnectionInfo>;
    resolve: (conn: ElectronBackendConnectionInfo) => void;
    reject: (error: Error) => void;
  } | null = null;
  private restartTimestamps: number[] = [];
  private lastStallRestartAt = 0;
  private lastStartOptions: SidecarStartOptions | null = null;
  private logger: Pick<Console, 'info' | 'warn' | 'error'> = console;
  private cachedCapabilities: CachedServerCapabilities | null = null;
  private capabilitiesInflight: Promise<CachedServerCapabilities> | null = null;

  getConnection(): ElectronBackendConnectionInfo {
    if (!this.connection) {
      throw new Error('dimo-server sidecar has not started yet');
    }
    return this.connection;
  }

  getConnectionOrNull(): ElectronBackendConnectionInfo | null {
    return this.isRunning() ? this.connection : null;
  }

  /**
   * Returns a loopback plain-HTTP connection object pointing at the same dual-mode port
   * for Electron Main Node.js callers (`fetch` / `WebSocket`) that do not use Chromium's
   * `session.setCertificateVerifyProc`.
   */
  getInternalHttpConnection(): ElectronBackendConnectionInfo {
    const conn = this.getConnection();
    return {
      ...conn,
      baseUrl: this.internalHttpBaseUrl ?? conn.baseUrl,
    };
  }

  getInternalHttpConnectionOrNull(): ElectronBackendConnectionInfo | null {
    const conn = this.getConnectionOrNull();
    if (!conn) {
      return null;
    }
    return {
      ...conn,
      baseUrl: this.internalHttpBaseUrl ?? conn.baseUrl,
    };
  }

  getPinnedTlsTarget(): PinnedSidecarTlsTarget | null {
    return this.pinnedTlsTarget;
  }

  private setPinnedTlsTarget(target: PinnedSidecarTlsTarget | null): void {
    this.pinnedTlsTarget = target;
    this.lastStartOptions?.onTlsPinUpdated?.(target);
  }

  private resolveInternalBaseUrl(conn: ElectronBackendConnectionInfo): string {
    if (this.connection === conn && this.internalHttpBaseUrl) {
      return this.internalHttpBaseUrl;
    }
    return conn.baseUrl.replace(/^https:\/\//i, 'http://');
  }

  getCachedCapabilities(): CachedServerCapabilities | null {
    return this.isRunning() && this.connection ? this.cachedCapabilities : null;
  }

  private clearCapabilitiesCache(): void {
    this.cachedCapabilities = null;
    this.capabilitiesInflight = null;
  }

  async waitForReady(): Promise<ElectronBackendConnectionInfo> {
    if (this.connection && this.isRunning()) {
      return this.connection;
    }
    if (this.startPromise) {
      return this.startPromise;
    }
    throw new Error('dimo-server sidecar has not started yet');
  }

  getStatus(): SidecarRuntimeStatus {
    if (this.isRunning() && this.connection) {
      return 'running';
    }
    if (this.restarting) {
      return 'restarting';
    }
    if (this.startPromise) {
      return 'starting';
    }
    return 'stopped';
  }

  getReadyInfo(): ServerReadyMessage | null {
    return this.readyInfo;
  }

  getDataDir(): string | undefined {
    return this.connection?.dataDir ?? this.readyInfo?.data_dir;
  }

  isRunning(): boolean {
    return (
      (this.child !== null && !hasChildExited(this.child)) ||
      this.attachedDaemonPid !== null
    );
  }

  private clearAttachedMonitor(): void {
    if (this.attachedHealthTimer) {
      clearInterval(this.attachedHealthTimer);
      this.attachedHealthTimer = null;
    }
    this.attachedDaemonPid = null;
  }

  private async tryReattachExistingDaemon(
    options: SidecarStartOptions
  ): Promise<ElectronBackendConnectionInfo | null> {
    const candidateDataDir =
      options.dataDir ??
      resolveEnvDataDir(options.env ?? process.env) ??
      resolveDefaultDataDir({
        repoRoot: options.repoRoot,
        env: options.env,
      });
    if (!candidateDataDir) {
      return null;
    }
    const found = await findAndAttachDaemon({
      dataDir: candidateDataDir,
      appVersion: options.appVersion,
      port: options.port,
      parentPid: process.pid,
    });
    if (!found) {
      return null;
    }
    const { record } = found;
    const built = await buildReattachedSidecarConnection({
      record,
      dataDir: options.dataDir,
      tlsProbeTimeoutMs: options.tlsProbeTimeoutMs,
      probeHttpsWithPin: options.probeHttpsWithPin,
      onTlsPinUpdated: (target) => this.setPinnedTlsTarget(target),
    });

    this.clearCapabilitiesCache();
    this.readyInfo = {
      type: 'dimo-server-ready',
      listen_addr: record.listenAddr,
      port: record.port,
      pid: record.pid,
      protocol_version: record.protocolVersion,
      data_dir: record.dataDir,
      tlsFingerprint: record.tlsFingerprint ?? undefined,
      incarnation: built.incarnation,
      dualMode: record.dualMode,
    };
    this.internalHttpBaseUrl = built.internalHttpBaseUrl;
    this.attachedDaemonPid = record.pid;
    this.connection = built.connection;
    this.attachedHealthTimer = startAttachedDaemonMonitor({
      pid: record.pid,
      isActive: () => !this.shuttingDown && this.attachedDaemonPid === record.pid,
      onLost: (lostPid) => {
        this.clearAttachedMonitor();
        this.connection = null;
        this.internalHttpBaseUrl = null;
        this.setPinnedTlsTarget(null);
        this.readyInfo = null;
        this.logger.warn(
          `[electron:sidecar] reattached dimo-server daemon (pid=${lostPid}) exited unexpectedly; restarting`
        );
        void this.manualRestart().catch((err) => {
          this.logger.error(
            `[electron:sidecar] failed to restart after daemon exit: ${err instanceof Error ? err.message : String(err)}`
          );
        });
      },
    });

    this.logger.info(
      `[electron:sidecar] reattached to live kept dimo-server daemon (pid=${record.pid}, port=${record.port}, activeTurns=${found.activeTurns}, activeTasks=${found.activeAsyncTasks})`
    );
    return this.connection;
  }

  async start(
    options: SidecarStartOptions
  ): Promise<ElectronBackendConnectionInfo> {
    if (this.shuttingDown) {
      throw new Error('dimo-server sidecar is shutting down');
    }
    if (this.connection && this.isRunning()) {
      return this.connection;
    }
    if (this.startPromise) {
      return this.startPromise;
    }
    this.cancelPendingRestart();
    this.restartTimestamps = [];
    this.restarting = false;
    this.lastStartOptions = options;
    const promise = this.spawnAndAwaitReady(options).finally(() => {
      if (this.startPromise === promise) {
        this.startPromise = null;
      }
    });
    this.startPromise = promise;
    return promise;
  }

  /**
   * Explicitly restarts `dimo-server` on user request (e.g. recovery banner).
   * Resets crash-loop backoff history, cancels any scheduled auto-restart, stops
   * any stale child process cleanly, and spawns a fresh sidecar instance.
   */
  async manualRestart(): Promise<ElectronBackendConnectionInfo> {
    if (this.shuttingDown) {
      throw new Error('dimo-server sidecar is shutting down');
    }
    const opts = this.lastStartOptions;
    if (!opts) {
      throw new Error('dimo-server sidecar has not been started yet');
    }
    if (this.manualRestartPromise) {
      return this.manualRestartPromise;
    }

    const promise = (async (): Promise<ElectronBackendConnectionInfo> => {
      this.clearRestartTimer();
      this.restartTimestamps = [];
      this.restarting = true;
      this.clearCapabilitiesCache();

      // Detach any existing child before stopping it so its `exit` event does
      // not re-enter `handleUnexpectedExit`.
      const previousChild = this.child;
      const previousConnection = this.connection;
      const previousAttachedPid = this.attachedDaemonPid;
      this.clearAttachedMonitor();
      this.child = null;
      this.connection = null;
      this.internalHttpBaseUrl = null;
      this.setPinnedTlsTarget(null);
      this.readyInfo = null;
      if (previousChild && !hasChildExited(previousChild)) {
        await this.stopChildProcess(previousChild, previousConnection);
      } else if (previousAttachedPid !== null && previousConnection) {
        await requestDesktopShutdownHttp(
          this.resolveInternalBaseUrl(previousConnection),
          previousConnection.token,
          SHUTDOWN_HTTP_TIMEOUT_MS
        );
      }

      if (this.shuttingDown) {
        throw new Error('dimo-server sidecar is shutting down');
      }

      const conn = await this.spawnAndAwaitReady({
        ...opts,
        disableDaemonReattach: true,
      });
      if (this.shuttingDown) {
        throw new Error('dimo-server sidecar is shutting down');
      }
      this.restarting = false;
      this.resolveRestartPromise(conn);
      opts.onRestarted?.(conn, 0);
      return conn;
    })()
      .catch((error) => {
        this.restarting = false;
        const err = error instanceof Error ? error : new Error(String(error));
        this.rejectRestartPromise(err);
        throw err;
      })
      .finally(() => {
        if (this.manualRestartPromise === promise) {
          this.manualRestartPromise = null;
        }
        if (this.startPromise === promise) {
          this.startPromise = null;
        }
      });

    this.manualRestartPromise = promise;
    this.startPromise = promise;
    return promise;
  }

  /**
   * Handles a renderer StallWatch report (30s silence + failed 5s health ping) and
   * triggers a guarded self-healing sidecar restart with anti-storm cooldown.
   */
  async reportStall(
    report?: SidecarStallReport
  ): Promise<{ triggeredRestart: boolean; incarnation?: string }> {
    if (this.shuttingDown || !this.lastStartOptions) {
      return { triggeredRestart: false };
    }
    const currentIncarnation = this.connection?.incarnation;
    if (
      report?.incarnation &&
      currentIncarnation &&
      report.incarnation !== currentIncarnation
    ) {
      return { triggeredRestart: false, incarnation: currentIncarnation };
    }
    const now = Date.now();
    const cooldownMs =
      this.lastStartOptions.stallRestartCooldownMs ??
      DEFAULT_STALL_RESTART_COOLDOWN_MS;
    if (now - this.lastStallRestartAt < cooldownMs) {
      return { triggeredRestart: false, incarnation: currentIncarnation };
    }
    this.lastStallRestartAt = now;
    this.logger.warn(
      `[electron:sidecar] StallWatch reported unresponsive sidecar (reason=${report?.reason ?? 'health_ping_failed'}, inFlight=${report?.inFlightCount ?? 0}, silentMs=${report?.silentMs ?? 0}); triggering self-healing restart`
    );
    const restarted = await this.manualRestart();
    return {
      triggeredRestart: true,
      incarnation: restarted.incarnation,
    };
  }

  private async spawnAndAwaitReady(
    options: SidecarStartOptions
  ): Promise<ElectronBackendConnectionInfo> {
    this.logger = options.logger ?? console;
    if (this.shuttingDown) {
      throw new Error('dimo-server sidecar is shutting down');
    }

    const shouldTryReattach =
      !options.disableDaemonReattach &&
      !options.spawnProcess &&
      options.env?.DIMO_DISABLE_DAEMON_REATTACH !== '1';
    if (shouldTryReattach) {
      const reattached = await this.tryReattachExistingDaemon(options);
      if (reattached) {
        return reattached;
      }
    }

    const binaryPath = resolveSidecarBinaryPath({
      explicitPath: options.binaryPath,
      env: options.env,
      resourcesDir: options.resourcesDir,
      repoRoot: options.repoRoot,
    });

    const token = generateDesktopToken();
    const args: string[] = [
      '--desktop',
      '--parent-pid',
      String(process.pid),
      '--app-version',
      options.appVersion,
    ];
    if (typeof options.port === 'number' && options.port > 0) {
      args.push('--port', String(options.port));
    }
    if (options.resourcesDir) {
      args.push('--resources-dir', options.resourcesDir);
    }

    const baseEnv = options.env ?? process.env;
    const childEnv: NodeJS.ProcessEnv = {
      ...sanitizeSidecarEnv(baseEnv),
      DIMO_DESKTOP_TOKEN: token,
    };
    if (options.dataDir) {
      childEnv.DIMO_DATA_DIR = options.dataDir;
    }
    const claudeDriverScript = resolveClaudeDriverScript(
      options.resourcesDir,
      childEnv
    );
    if (claudeDriverScript) {
      childEnv.DIMO_CLAUDE_DRIVER_SCRIPT = claudeDriverScript;
    }

    this.logger.info(
      `[electron:sidecar] spawning ${binaryPath} ${args.join(' ')}`
    );

    const spawnFn = options.spawnProcess ?? spawn;
    const child = spawnFn(binaryPath, args, {
      env: childEnv,
      stdio: resolveSidecarStdio(),
      detached: process.platform !== 'win32',
      windowsHide: true,
    });
    this.child = child;

    // Prevent uncaught EPIPE / stream-destroyed errors if stdin is closed after
    // the sidecar has already exited (Unix piped stdin watchdog).
    child.stdin?.on('error', () => {
      // Best-effort ignore; exit handling drives supervision.
    });

    const stderrTail: string[] = [];
    const stderrReader = child.stderr
      ? readline.createInterface({ input: child.stderr })
      : null;
    stderrReader?.on('line', (line) => {
      stderrTail.push(line);
      if (stderrTail.length > STDERR_RING_LIMIT) {
        stderrTail.shift();
      }
      this.logger.info(`[dimo-server] ${line}`);
    });

    const drainStdout = () => {
      if (!child.stdout) return;
      child.stdout.on('data', (chunk: Buffer | string) => {
        const text =
          typeof chunk === 'string'
            ? chunk.trim()
            : chunk.toString('utf8').trim();
        if (text.length > 0) {
          this.logger.info(`[dimo-server:stdout] ${text}`);
        }
      });
      child.stdout.resume();
    };

    const onPostReadyError = (error: Error) => {
      this.logger.error(
        `[electron:sidecar] dimo-server process error: ${error.message}`
      );
    };

    const handoffState: {
      postReadyArmed: boolean;
      exit: { code: number | null; signal: NodeJS.Signals | null } | null;
    } = {
      postReadyArmed: false,
      exit: null,
    };

    const onPostReadyExit = (
      code: number | null,
      signal: NodeJS.Signals | null
    ) => {
      stderrReader?.close();
      if (!handoffState.postReadyArmed) {
        // Child exited in the microtask window after emitting the ready line
        // but before `spawnAndAwaitReady` committed `this.readyInfo` and
        // `this.connection`. Record the exit so the post-await check rejects
        // cleanly without racing `this.child` or firing `handleUnexpectedExit`.
        handoffState.exit = { code, signal };
        return;
      }
      if (this.child !== child) {
        return;
      }
      this.child = null;
      this.connection = null;
      this.internalHttpBaseUrl = null;
      this.setPinnedTlsTarget(null);
      this.readyInfo = null;

      if (this.shuttingDown || options.isAppQuitting?.()) {
        this.clearCapabilitiesCache();
        this.restarting = false;
        this.clearRestartTimer();
        return;
      }

      const effectivePlatform = options.platform ?? process.platform;
      if (isWindowsOsShutdownExitCode(code, effectivePlatform)) {
        this.clearCapabilitiesCache();
        this.restarting = false;
        this.clearRestartTimer();
        this.rejectRestartPromise(
          new SidecarOsShutdownExitError(
            code,
            `dimo-server exited during Windows OS shutdown (code=${code})`
          )
        );
        this.logger.info(
          `[electron:sidecar] dimo-server exited during Windows OS shutdown/logoff (code=${code}, signal=${signal ?? 'null'}); suppressing respawn and crash dump`
        );
        return;
      }

      this.logger.error(
        `[electron:sidecar] dimo-server exited unexpectedly (code=${code ?? 'null'}, signal=${signal ?? 'null'})`
      );
      this.handleUnexpectedExit(code, signal, [...stderrTail]);
    };

    const ready = await new Promise<ServerReadyMessage>((resolve, reject) => {
      let settled = false;
      const timeoutMs = options.readyTimeoutMs ?? DEFAULT_READY_TIMEOUT_MS;
      const timer = setTimeout(() => {
        if (settled) return;
        settled = true;
        cleanupListeners();
        reject(
          new Error(
            `Timed out after ${timeoutMs}ms waiting for dimo-server ready handshake.\n${stderrTail.join('\n')}`
          )
        );
      }, timeoutMs);

      const stdoutReader = child.stdout
        ? readline.createInterface({ input: child.stdout })
        : null;

      const onStdoutLine = (line: string) => {
        const parsed = parseReadyLine(line);
        if (parsed && !settled) {
          settled = true;
          clearTimeout(timer);
          // Attach persistent post-ready error/exit handlers before removing
          // startup listeners so `child` is never left without an error handler.
          child.on('error', onPostReadyError);
          child.on('exit', onPostReadyExit);
          cleanupListeners();
          // Resume draining stdout synchronously so OS pipe buffers (4 KiB on Windows)
          // never stall dimo-server or inherited children even for a single tick.
          drainStdout();
          resolve(parsed);
        }
      };

      const onError = (error: Error) => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        cleanupListeners();
        reject(new Error(`Failed to spawn dimo-server: ${error.message}`));
      };

      const onExit = (
        code: number | null,
        signal: NodeJS.Signals | null
      ) => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        cleanupListeners();
        const effectivePlatform = options.platform ?? process.platform;
        if (
          this.shuttingDown ||
          options.isAppQuitting?.() ||
          isWindowsOsShutdownExitCode(code, effectivePlatform)
        ) {
          reject(
            new SidecarOsShutdownExitError(
              code,
              `dimo-server exited during OS shutdown or app quit (code=${code ?? 'null'}, signal=${signal ?? 'null'})`
            )
          );
          return;
        }
        reject(
          new Error(
            `dimo-server exited before ready (code=${code ?? 'null'}, signal=${signal ?? 'null'}).\n${stderrTail.join('\n')}`
          )
        );
      };

      const cleanupListeners = () => {
        stdoutReader?.off('line', onStdoutLine);
        stdoutReader?.close();
        child.off('error', onError);
        child.off('exit', onExit);
      };

      stdoutReader?.on('line', onStdoutLine);
      child.on('error', onError);
      child.on('exit', onExit);
    }).catch(async (error) => {
      // Keep an error listener attached during cleanup so force-kill never
      // emits an unhandled 'error' event on `child`.
      child.on('error', onPostReadyError);
      stderrReader?.close();
      await this.forceKillChild(child);
      if (this.child === child) {
        this.child = null;
      }
      throw error;
    });

    if (
      this.child !== child ||
      handoffState.exit !== null ||
      hasChildExited(child) ||
      this.shuttingDown
    ) {
      const superseded = this.child !== child;
      stderrReader?.close();
      if (!hasChildExited(child) && handoffState.exit === null) {
        await this.forceKillChild(child);
      }
      if (this.child === child) {
        this.child = null;
      }
      if (this.shuttingDown) {
        throw new Error('dimo-server sidecar is shutting down');
      }
      if (superseded) {
        throw new Error('dimo-server sidecar instance was superseded before ready');
      }
      const exitCode = handoffState.exit ? handoffState.exit.code : child.exitCode;
      const exitSignal = handoffState.exit
        ? handoffState.exit.signal
        : child.signalCode;
      throw new Error(
        `dimo-server exited immediately after ready (code=${exitCode}, signal=${exitSignal})`
      );
    }

    const incarnation = ready.incarnation ?? crypto.randomUUID();
    const plainBaseUrl = `http://127.0.0.1:${ready.port}`;
    const httpsBaseUrl = `https://127.0.0.1:${ready.port}`;
    let effectiveScheme: SidecarEffectiveScheme = 'http';
    let protocolMode: SidecarProtocolMode = 'http1-legacy';
    let rendererBaseUrl = plainBaseUrl;

    const normalizedFingerprint =
      ready.dualMode && ready.tlsFingerprint
        ? normalizeSha256Fingerprint(ready.tlsFingerprint)
        : null;

    if (normalizedFingerprint) {
      // Pin the new ephemeral certificate BEFORE probing or notifying any renderer
      // so every App session trusts the new sidecar immediately on restart.
      this.setPinnedTlsTarget({
        port: ready.port,
        tlsFingerprint: normalizedFingerprint,
      });

      const probeFn = options.probeHttpsWithPin ?? probeSidecarHttpsWithPin;
      const probe = await probeFn({
        port: ready.port,
        expectedFingerprint: normalizedFingerprint,
        timeoutMs: options.tlsProbeTimeoutMs ?? DEFAULT_TLS_PROBE_TIMEOUT_MS,
      });

      if (
        this.child !== child ||
        handoffState.exit !== null ||
        hasChildExited(child) ||
        this.shuttingDown
      ) {
        this.setPinnedTlsTarget(null);
        stderrReader?.close();
        if (!hasChildExited(child) && handoffState.exit === null) {
          await this.forceKillChild(child);
        }
        if (this.child === child) {
          this.child = null;
        }
        throw new Error(
          this.shuttingDown
            ? 'dimo-server sidecar is shutting down'
            : 'dimo-server exited during TLS startup health probe'
        );
      }

      if (probe.ok) {
        effectiveScheme = 'https';
        protocolMode = 'h2-tls';
        rendererBaseUrl = httpsBaseUrl;
      } else {
        this.logger.warn(
          `[electron:sidecar] HTTPS startup probe failed (${probe.reason}: ${probe.detail}); silently falling back to plain ${plainBaseUrl} on the same dual-mode port`
        );
        this.setPinnedTlsTarget(null);
        effectiveScheme = 'http';
        protocolMode = 'http1-fallback';
        rendererBaseUrl = plainBaseUrl;
      }
    } else {
      this.setPinnedTlsTarget(null);
    }

    this.clearCapabilitiesCache();
    this.readyInfo = ready;
    this.internalHttpBaseUrl = plainBaseUrl;
    this.connection = {
      baseUrl: rendererBaseUrl,
      wsUrl: buildWsUrlFromBaseUrl(rendererBaseUrl),
      token,
      incarnation,
      protocolMode,
      effectiveScheme,
      dataDir: options.dataDir ?? ready.data_dir,
    };
    handoffState.postReadyArmed = true;

    this.logger.info(
      `[electron:sidecar] ready at ${this.connection.baseUrl} (mode=${protocolMode}, incarnation=${incarnation}, pid=${ready.pid})`
    );
    return this.connection;
  }

  private ensureRestartPromise(): void {
    if (this.restartDeferred) {
      return;
    }
    let resolve!: (conn: ElectronBackendConnectionInfo) => void;
    let reject!: (error: Error) => void;
    const promise = new Promise<ElectronBackendConnectionInfo>((res, rej) => {
      resolve = res;
      reject = rej;
    });
    // Prevent unhandled rejection when no caller is currently awaiting waitForReady()/start().
    promise.catch(() => undefined);
    this.restartDeferred = { promise, resolve, reject };
    this.startPromise = promise;
  }

  private resolveRestartPromise(conn: ElectronBackendConnectionInfo): void {
    const deferred = this.restartDeferred;
    if (!deferred) {
      return;
    }
    this.restartDeferred = null;
    if (this.startPromise === deferred.promise) {
      this.startPromise = null;
    }
    deferred.resolve(conn);
  }

  private rejectRestartPromise(error: Error): void {
    const deferred = this.restartDeferred;
    if (!deferred) {
      return;
    }
    this.restartDeferred = null;
    if (this.startPromise === deferred.promise) {
      this.startPromise = null;
    }
    deferred.reject(error);
  }

  private handleUnexpectedExit(
    code: number | null,
    signal: NodeJS.Signals | null,
    stderrTail: string[]
  ): void {
    this.clearCapabilitiesCache();
    const opts = this.lastStartOptions;
    const maxAttempts = opts?.maxRestartAttempts ?? DEFAULT_MAX_RESTART_ATTEMPTS;
    const windowMs = opts?.restartWindowMs ?? DEFAULT_RESTART_WINDOW_MS;
    const baseDelayMs = opts?.restartBaseDelayMs ?? DEFAULT_RESTART_BASE_DELAY_MS;

    const now = Date.now();
    this.restartTimestamps = this.restartTimestamps.filter(
      (ts) => now - ts < windowMs
    );

    if (opts && maxAttempts > 0 && this.restartTimestamps.length < maxAttempts) {
      const attempt = this.restartTimestamps.length + 1;
      const restartDelayMs = baseDelayMs * 2 ** (attempt - 1);
      this.restartTimestamps.push(now);
      this.restarting = true;
      this.ensureRestartPromise();

      opts.onUnexpectedExit?.({
        code,
        signal,
        stderrTail,
        willRestart: true,
        attempt,
        maxAttempts,
        restartDelayMs,
      });

      this.scheduleRestart(attempt, maxAttempts, restartDelayMs);
      return;
    }

    this.restarting = false;
    opts?.onUnexpectedExit?.({
      code,
      signal,
      stderrTail,
      willRestart: false,
      attempt: this.restartTimestamps.length,
      maxAttempts,
      restartDelayMs: null,
    });
  }

  private scheduleRestart(
    attempt: number,
    maxAttempts: number,
    delayMs: number
  ): void {
    this.clearRestartTimer();
    this.ensureRestartPromise();
    this.restartTimer = setTimeout(() => {
      this.restartTimer = null;
      if (this.shuttingDown || !this.lastStartOptions || this.lastStartOptions.isAppQuitting?.()) {
        this.restarting = false;
        this.rejectRestartPromise(
          new Error('dimo-server sidecar is shutting down')
        );
        return;
      }

      const opts = this.lastStartOptions;
      this.logger.warn(
        `[electron:sidecar] attempting auto-restart ${attempt}/${maxAttempts} after ${delayMs}ms`
      );

      void this.spawnAndAwaitReady(opts)
        .then((conn) => {
          if (this.shuttingDown || opts.isAppQuitting?.()) {
            this.restarting = false;
            this.rejectRestartPromise(
              new Error('dimo-server sidecar is shutting down')
            );
            return;
          }
          this.restarting = false;
          this.resolveRestartPromise(conn);
          opts.onRestarted?.(conn, attempt);
        })
        .catch((err) => {
          if (
            this.shuttingDown ||
            opts.isAppQuitting?.() ||
            err instanceof SidecarOsShutdownExitError
          ) {
            this.restarting = false;
            this.rejectRestartPromise(
              err instanceof Error
                ? err
                : new Error('dimo-server sidecar is shutting down')
            );
            return;
          }
          const error = err instanceof Error ? err : new Error(String(err));
          this.logger.error(
            `[electron:sidecar] auto-restart ${attempt}/${maxAttempts} failed: ${error.message}`
          );

          const windowMs = opts.restartWindowMs ?? DEFAULT_RESTART_WINDOW_MS;
          const baseDelayMs =
            opts.restartBaseDelayMs ?? DEFAULT_RESTART_BASE_DELAY_MS;
          const now = Date.now();
          this.restartTimestamps = this.restartTimestamps.filter(
            (ts) => now - ts < windowMs
          );

          if (this.restartTimestamps.length < maxAttempts) {
            opts.onRestartFailed?.(error, attempt, false);
            const nextAttempt = this.restartTimestamps.length + 1;
            const nextDelayMs = baseDelayMs * 2 ** (nextAttempt - 1);
            this.restartTimestamps.push(now);
            this.scheduleRestart(nextAttempt, maxAttempts, nextDelayMs);
          } else {
            this.restarting = false;
            this.rejectRestartPromise(error);
            opts.onRestartFailed?.(error, attempt, true);
          }
        });
    }, delayMs);
    this.restartTimer.unref?.();
  }

  private clearRestartTimer(): void {
    if (this.restartTimer) {
      clearTimeout(this.restartTimer);
      this.restartTimer = null;
    }
  }

  private cancelPendingRestart(): void {
    this.clearRestartTimer();
    this.rejectRestartPromise(new Error('dimo-server sidecar is shutting down'));
  }

  private async withAbortTimeout<T>(
    timeoutMs: number,
    fn: (signal: AbortSignal) => Promise<T>
  ): Promise<T> {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), timeoutMs);
    timer.unref?.();
    try {
      return await fn(controller.signal);
    } finally {
      clearTimeout(timer);
    }
  }

  async healthCheck(): Promise<{
    status: string;
    desktop_mode: boolean;
    pid: number;
    version: string;
  }> {
    const conn = await this.waitForReady();
    const internalBaseUrl = this.resolveInternalBaseUrl(conn);
    return this.withAbortTimeout(HEALTH_CHECK_TIMEOUT_MS, async (signal) => {
      const response = await fetch(`${internalBaseUrl}/api/v1/desktop/health`, {
        method: 'GET',
        headers: {
          Authorization: `Bearer ${conn.token}`,
        },
        signal,
      });
      if (!response.ok) {
        throw new Error(
          `Desktop health check failed with HTTP ${response.status}`
        );
      }
      return (await response.json()) as {
        status: string;
        desktop_mode: boolean;
        pid: number;
        version: string;
      };
    });
  }

  async invokeDesktopCommand(
    command: string,
    args: Record<string, unknown> | undefined,
    windowLabel: string,
    options?: { timeoutMs?: number }
  ): Promise<unknown> {
    const conn = await this.waitForReady();
    const internalBaseUrl = this.resolveInternalBaseUrl(conn);
    const run = async (signal?: AbortSignal): Promise<unknown> => {
      const response = await fetch(
        `${internalBaseUrl}/api/v1/desktop/invoke/${encodeURIComponent(command)}`,
        {
          method: 'POST',
          headers: {
            Authorization: `Bearer ${conn.token}`,
            'Content-Type': 'application/json',
            'X-Dimo-Window-Label': windowLabel || 'main',
          },
          body: JSON.stringify(args ?? {}),
          ...(signal ? { signal } : {}),
        }
      );

      const text = await response.text();
      let parsed: unknown = null;
      if (text.length > 0) {
        try {
          parsed = JSON.parse(text);
        } catch {
          parsed = text;
        }
      }

      if (!response.ok) {
        const message =
          typeof parsed === 'object' &&
          parsed !== null &&
          'message' in parsed &&
          typeof (parsed as { message?: unknown }).message === 'string'
            ? (parsed as { message: string }).message
            : typeof parsed === 'string' && parsed.length > 0
              ? parsed
              : `Desktop command "${command}" failed with HTTP ${response.status}`;
        throw new Error(message);
      }

      return parsed;
    };

    const timeoutMs = options?.timeoutMs;
    if (
      typeof timeoutMs === 'number' &&
      Number.isFinite(timeoutMs) &&
      timeoutMs > 0
    ) {
      return this.withAbortTimeout(timeoutMs, (signal) => run(signal));
    }
    return run();
  }

  async fetchCapabilities(options?: {
    forceRefresh?: boolean;
    timeoutMs?: number;
    signal?: AbortSignal;
  }): Promise<CachedServerCapabilities> {
    const conn = await this.waitForReady();
    if (!options?.forceRefresh && this.cachedCapabilities && this.connection === conn) {
      return this.cachedCapabilities;
    }
    if (!options?.forceRefresh && !options?.signal && this.capabilitiesInflight) {
      return this.capabilitiesInflight;
    }

    const effectiveTimeoutMs =
      typeof options?.timeoutMs === 'number' &&
      Number.isFinite(options.timeoutMs) &&
      options.timeoutMs > 0
        ? options.timeoutMs
        : HOST_CAPABILITIES_TIMEOUT_MS;

    const run = async (): Promise<CachedServerCapabilities> => {
      const controller = new AbortController();
      let timedOut = false;
      const externalSignal = options?.signal;
      let onExternalAbort: (() => void) | undefined;
      if (externalSignal) {
        if (externalSignal.aborted) {
          controller.abort(externalSignal.reason);
        } else {
          onExternalAbort = () => controller.abort(externalSignal.reason);
          externalSignal.addEventListener('abort', onExternalAbort, {
            once: true,
          });
        }
      }
      const timer = setTimeout(() => {
        timedOut = true;
        controller.abort();
      }, effectiveTimeoutMs);
      timer.unref?.();

      try {
        const internalBaseUrl = this.resolveInternalBaseUrl(conn);
        const response = await fetch(`${internalBaseUrl}/api/v1/capabilities`, {
          method: 'GET',
          headers: {
            Authorization: `Bearer ${conn.token}`,
            'Content-Type': 'application/json',
            'X-Dimo-Protocol-Version': HOST_PROTOCOL_VERSION,
          },
          signal: controller.signal,
        });
        if (!response.ok) {
          throw new Error(
            `Dimo Server capabilities request failed with HTTP ${response.status}`
          );
        }
        const caps = (await response.json()) as CachedServerCapabilities;
        if (this.connection === conn) {
          this.cachedCapabilities = caps;
        }
        return caps;
      } catch (error) {
        if (timedOut) {
          throw new Error(
            `Dimo Server capabilities request timed out after ${effectiveTimeoutMs}ms`
          );
        }
        throw error;
      } finally {
        clearTimeout(timer);
        if (externalSignal && onExternalAbort) {
          externalSignal.removeEventListener('abort', onExternalAbort);
        }
      }
    };

    if (options?.signal) {
      return run();
    }

    const pending = run().finally(() => {
      if (this.capabilitiesInflight === pending) {
        this.capabilitiesInflight = null;
      }
    });
    this.capabilitiesInflight = pending;
    return pending;
  }

  async notifyWindowDestroyed(
    label: string,
    windowStillOpen = false
  ): Promise<void> {
    if (!this.connection || !this.isRunning() || this.shuttingDown) {
      return;
    }
    const conn = this.connection;
    const internalBaseUrl = this.resolveInternalBaseUrl(conn);
    try {
      await this.withAbortTimeout(WINDOW_DESTROYED_TIMEOUT_MS, (signal) =>
        fetch(`${internalBaseUrl}/api/v1/desktop/window-destroyed`, {
          method: 'POST',
          headers: {
            Authorization: `Bearer ${conn.token}`,
            'Content-Type': 'application/json',
          },
          body: JSON.stringify({ label, windowStillOpen }),
          signal,
        })
      );
    } catch {
      // Sidecar may already be shutting down during app quit.
    }
  }

  async shutdown(options?: SidecarShutdownOptions): Promise<void> {
    if (this.shutdownPromise) {
      return this.shutdownPromise;
    }
    this.shuttingDown = true;
    this.restarting = false;
    this.clearCapabilitiesCache();
    this.cancelPendingRestart();
    this.shutdownPromise = this.performShutdown(options);
    return this.shutdownPromise;
  }

  private async performShutdown(
    options?: SidecarShutdownOptions
  ): Promise<void> {
    const child = this.child;
    const conn = this.connection;
    const attachedPid = this.attachedDaemonPid;
    this.clearAttachedMonitor();

    if ((!child || hasChildExited(child)) && attachedPid === null) {
      this.child = null;
      this.connection = null;
      this.internalHttpBaseUrl = null;
      this.setPinnedTlsTarget(null);
      this.readyInfo = null;
      return;
    }

    if (options?.detachIfBusy && conn) {
      const detached = await tryDetachBusySidecar({
        internalBaseUrl: this.resolveInternalBaseUrl(conn),
        token: conn.token,
        child,
        logger: this.logger,
      });
      if (detached) {
        if (this.child === child) {
          this.child = null;
        }
        this.connection = null;
        this.internalHttpBaseUrl = null;
        this.setPinnedTlsTarget(null);
        this.readyInfo = null;
        return;
      }
    }

    if (child && !hasChildExited(child)) {
      await this.stopChildProcess(child, conn);
    } else if (attachedPid !== null && conn) {
      await requestDesktopShutdownHttp(
        this.resolveInternalBaseUrl(conn),
        conn.token,
        SHUTDOWN_HTTP_TIMEOUT_MS
      );
    }

    if (this.child === child) {
      this.child = null;
    }
    this.connection = null;
    this.internalHttpBaseUrl = null;
    this.setPinnedTlsTarget(null);
    this.readyInfo = null;
  }

  private async stopChildProcess(
    child: ChildProcess,
    conn: ElectronBackendConnectionInfo | null
  ): Promise<void> {
    if (hasChildExited(child)) {
      return;
    }

    if (!conn && !child.stdin) {
      await this.forceKillChild(child);
      return;
    }

    const exitPromise = new Promise<void>((resolve) => {
      if (hasChildExited(child)) {
        resolve();
        return;
      }
      child.once('exit', () => resolve());
    });

    if (conn) {
      const internalBaseUrl = this.resolveInternalBaseUrl(conn);
      try {
        await this.withAbortTimeout(SHUTDOWN_HTTP_TIMEOUT_MS, (signal) =>
          fetch(`${internalBaseUrl}/api/v1/desktop/shutdown`, {
            method: 'POST',
            headers: {
              Authorization: `Bearer ${conn.token}`,
            },
            signal,
          })
        );
      } catch {
        // Fallback to closing stdin and signaling.
      }
    }

    try {
      child.stdin?.end();
    } catch {
      // Ignore already-closed stdin.
    }

    let graceTimer: ReturnType<typeof setTimeout> | null = null;
    const exitedCleanly = await Promise.race([
      exitPromise.then(() => true),
      new Promise<boolean>((resolve) => {
        graceTimer = setTimeout(() => resolve(false), SHUTDOWN_GRACE_MS);
        graceTimer.unref?.();
      }),
    ]).finally(() => {
      if (graceTimer) {
        clearTimeout(graceTimer);
        graceTimer = null;
      }
    });

    if (!exitedCleanly && !hasChildExited(child)) {
      this.logger.warn(
        '[electron:sidecar] dimo-server did not exit within grace period; terminating'
      );
      await this.forceKillChild(child);
    }
  }

  private async forceKillChild(child: ChildProcess): Promise<void> {
    if (hasChildExited(child)) {
      return;
    }
    const exitPromise = new Promise<void>((resolve) => {
      if (hasChildExited(child)) {
        resolve();
        return;
      }
      child.once('exit', () => resolve());
    });

    const signalUnixChild = (signal: NodeJS.Signals) => {
      if (child.pid && child.pid > 0) {
        try {
          process.kill(-child.pid, signal);
          return;
        } catch {
          // Child may not be a process-group leader (e.g. non-detached test mock).
        }
      }
      try {
        child.kill(signal);
      } catch {
        // Process already exited.
      }
    };

    try {
      if (process.platform === 'win32' && child.pid) {
        await killProcessTreeWindows(child.pid, TASKKILL_TIMEOUT_MS);
      } else {
        signalUnixChild('SIGTERM');
        let sigtermTimer: ReturnType<typeof setTimeout> | null = null;
        const exited = await Promise.race([
          exitPromise.then(() => true),
          new Promise<boolean>((resolve) => {
            sigtermTimer = setTimeout(() => resolve(false), 1_500);
            sigtermTimer.unref?.();
          }),
        ]).finally(() => {
          if (sigtermTimer) {
            clearTimeout(sigtermTimer);
            sigtermTimer = null;
          }
        });
        if (!exited && !hasChildExited(child)) {
          signalUnixChild('SIGKILL');
        }
      }
    } catch {
      // Best-effort process cleanup.
    }

    let finalTimer: ReturnType<typeof setTimeout> | null = null;
    await Promise.race([
      exitPromise,
      new Promise<void>((resolve) => {
        finalTimer = setTimeout(resolve, 2_000);
        finalTimer.unref?.();
      }),
    ]).finally(() => {
      if (finalTimer) {
        clearTimeout(finalTimer);
        finalTimer = null;
      }
    });
  }
}
