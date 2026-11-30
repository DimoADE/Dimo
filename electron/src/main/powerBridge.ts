import type { ElectronBackendConnectionInfo } from '../shared/ipcContract';

export type PowerWakeEventName = 'resume' | 'unlock-screen';
export type PowerMonitorEventName = 'suspend' | PowerWakeEventName;

/** Minimal structural interface for Electron's `powerMonitor` so tests can inject an EventEmitter. */
export interface PowerMonitorLike {
  on(event: PowerMonitorEventName, listener: () => void): unknown;
  off?(event: PowerMonitorEventName, listener: () => void): unknown;
  removeListener?(event: PowerMonitorEventName, listener: () => void): unknown;
}

export interface PowerResumePayload {
  event: PowerWakeEventName | 'coalesced';
  resumedAt: string;
  suspendedAt: string | null;
  sleepDurationMs: number | null;
  sleepDurationSecs: number | null;
  triggerEvents: PowerWakeEventName[];
}

export interface PowerResumeDispatchResult {
  delivered: boolean;
  status?: number;
  reason?:
    | 'disposed'
    | 'quitting'
    | 'sidecar_not_ready'
    | 'http_not_found'
    | 'http_error'
    | 'network_error';
}

export interface PowerResumeBridgeOptions {
  powerMonitor: PowerMonitorLike;
  getConnection: () => ElectronBackendConnectionInfo | null;
  isQuitting?: () => boolean;
  onPowerResumed?: (payload: PowerResumePayload) => void;
  onDispatchResult?: (
    result: PowerResumeDispatchResult,
    payload: PowerResumePayload
  ) => void;
  endpointPath?: string;
  coalesceWindowMs?: number;
  postResumeCooldownMs?: number;
  requestTimeoutMs?: number;
  fetchImpl?: typeof fetch;
  now?: () => number;
  logger?: Pick<Console, 'info' | 'warn' | 'error'>;
}

export const DEFAULT_POWER_RESUME_ENDPOINT = '/api/pulse/power-resume';
export const DEFAULT_COALESCE_WINDOW_MS = 1_500;
export const DEFAULT_POST_RESUME_COOLDOWN_MS = 3_000;
export const DEFAULT_POWER_RESUME_TIMEOUT_MS = 5_000;

/**
 * Bridges Electron `powerMonitor` lifecycle events (`suspend`, `resume`, `unlock-screen`)
 * to the local `dimo-server` sidecar so Pulse can run coalesced catch-up after machine sleep.
 */
export class PowerResumeBridge {
  private readonly powerMonitor: PowerMonitorLike;
  private readonly getConnection: () => ElectronBackendConnectionInfo | null;
  private readonly isQuitting: () => boolean;
  private readonly onPowerResumed?: (payload: PowerResumePayload) => void;
  private readonly onDispatchResult?: (
    result: PowerResumeDispatchResult,
    payload: PowerResumePayload
  ) => void;
  private readonly endpointPath: string;
  private readonly coalesceWindowMs: number;
  private readonly postResumeCooldownMs: number;
  private readonly requestTimeoutMs: number;
  private readonly fetchImpl: typeof fetch;
  private readonly now: () => number;
  private readonly logger: Pick<Console, 'info' | 'warn' | 'error'>;

  private started = false;
  private disposed = false;
  private suspendedAtMs: number | null = null;
  private firstPendingWakeMs: number | null = null;
  private pendingEvents: PowerWakeEventName[] = [];
  private coalesceTimer: ReturnType<typeof setTimeout> | null = null;
  private lastResumeFlushAtMs: number | null = null;
  private activeAbortController: AbortController | null = null;

  private readonly handleSuspend = (): void => {
    if (this.disposed || this.isQuitting()) {
      return;
    }
    this.clearCoalesceTimer();
    this.pendingEvents = [];
    this.firstPendingWakeMs = null;
    this.lastResumeFlushAtMs = null;
    this.suspendedAtMs = this.now();
  };

  private readonly handleResume = (): void => {
    this.enqueueWakeEvent('resume');
  };

  private readonly handleUnlockScreen = (): void => {
    this.enqueueWakeEvent('unlock-screen');
  };

  constructor(options: PowerResumeBridgeOptions) {
    this.powerMonitor = options.powerMonitor;
    this.getConnection = options.getConnection;
    this.isQuitting = options.isQuitting ?? (() => false);
    this.onPowerResumed = options.onPowerResumed;
    this.onDispatchResult = options.onDispatchResult;
    this.endpointPath = options.endpointPath ?? DEFAULT_POWER_RESUME_ENDPOINT;
    this.coalesceWindowMs = Math.max(
      0,
      options.coalesceWindowMs ?? DEFAULT_COALESCE_WINDOW_MS
    );
    this.postResumeCooldownMs = Math.max(
      0,
      options.postResumeCooldownMs ?? DEFAULT_POST_RESUME_COOLDOWN_MS
    );
    this.requestTimeoutMs = Math.max(
      100,
      options.requestTimeoutMs ?? DEFAULT_POWER_RESUME_TIMEOUT_MS
    );
    this.fetchImpl = options.fetchImpl ?? globalThis.fetch.bind(globalThis);
    this.now = options.now ?? (() => Date.now());
    this.logger = options.logger ?? console;
  }

  start(): void {
    if (this.started || this.disposed) {
      return;
    }
    this.started = true;
    this.powerMonitor.on('suspend', this.handleSuspend);
    this.powerMonitor.on('resume', this.handleResume);
    this.powerMonitor.on('unlock-screen', this.handleUnlockScreen);
  }

  dispose(): void {
    if (this.disposed) {
      return;
    }
    this.disposed = true;
    this.clearCoalesceTimer();
    this.pendingEvents = [];
    this.firstPendingWakeMs = null;
    this.suspendedAtMs = null;
    this.activeAbortController?.abort();
    this.activeAbortController = null;

    if (this.started) {
      this.started = false;
      this.detachListener('suspend', this.handleSuspend);
      this.detachListener('resume', this.handleResume);
      this.detachListener('unlock-screen', this.handleUnlockScreen);
    }
  }

  private detachListener(
    event: PowerMonitorEventName,
    listener: () => void
  ): void {
    if (typeof this.powerMonitor.off === 'function') {
      this.powerMonitor.off(event, listener);
    } else if (typeof this.powerMonitor.removeListener === 'function') {
      this.powerMonitor.removeListener(event, listener);
    }
  }

  private clearCoalesceTimer(): void {
    if (this.coalesceTimer !== null) {
      clearTimeout(this.coalesceTimer);
      this.coalesceTimer = null;
    }
  }

  private enqueueWakeEvent(eventName: PowerWakeEventName): void {
    if (this.disposed || this.isQuitting()) {
      return;
    }

    const currentMs = this.now();

    // Suppress trailing `unlock-screen` immediately following a flushed `resume`
    // when no new `suspend` occurred in between.
    if (
      eventName === 'unlock-screen' &&
      this.pendingEvents.length === 0 &&
      this.suspendedAtMs === null &&
      this.lastResumeFlushAtMs !== null &&
      currentMs - this.lastResumeFlushAtMs <= this.postResumeCooldownMs
    ) {
      return;
    }

    if (this.firstPendingWakeMs === null) {
      this.firstPendingWakeMs = currentMs;
    }
    if (!this.pendingEvents.includes(eventName)) {
      this.pendingEvents.push(eventName);
    }

    if (this.coalesceWindowMs === 0) {
      void this.flushPendingWake();
      return;
    }

    if (this.coalesceTimer === null) {
      this.coalesceTimer = setTimeout(() => {
        this.coalesceTimer = null;
        void this.flushPendingWake();
      }, this.coalesceWindowMs);
      this.coalesceTimer.unref?.();
    }
  }

  private async flushPendingWake(): Promise<PowerResumeDispatchResult> {
    if (this.disposed) {
      return { delivered: false, reason: 'disposed' };
    }
    if (this.isQuitting()) {
      return { delivered: false, reason: 'quitting' };
    }

    const triggerEvents = [...this.pendingEvents];
    if (triggerEvents.length === 0) {
      return { delivered: false, reason: 'disposed' };
    }

    const wakeMs = this.firstPendingWakeMs ?? this.now();
    const suspendedAtMs = this.suspendedAtMs;
    this.pendingEvents = [];
    this.firstPendingWakeMs = null;
    this.suspendedAtMs = null;

    if (triggerEvents.includes('resume')) {
      this.lastResumeFlushAtMs = this.now();
    }

    const sleepDurationMs =
      suspendedAtMs !== null ? Math.max(0, wakeMs - suspendedAtMs) : null;
    const sleepDurationSecs =
      sleepDurationMs !== null ? Math.floor(sleepDurationMs / 1000) : null;
    const event: PowerResumePayload['event'] =
      triggerEvents.length > 1 ? 'coalesced' : triggerEvents[0];

    const payload: PowerResumePayload = {
      event,
      resumedAt: new Date(wakeMs).toISOString(),
      suspendedAt:
        suspendedAtMs !== null ? new Date(suspendedAtMs).toISOString() : null,
      sleepDurationMs,
      sleepDurationSecs,
      triggerEvents,
    };

    try {
      this.onPowerResumed?.(payload);
    } catch (error) {
      this.logger.warn('[electron:powerBridge] onPowerResumed callback failed:', error);
    }

    const result = await this.notifySidecar(payload);
    try {
      this.onDispatchResult?.(result, payload);
    } catch {
      // Never propagate observer errors from wake notifications.
    }
    return result;
  }

  async notifySidecar(
    payload: PowerResumePayload
  ): Promise<PowerResumeDispatchResult> {
    if (this.disposed) {
      return { delivered: false, reason: 'disposed' };
    }
    if (this.isQuitting()) {
      return { delivered: false, reason: 'quitting' };
    }

    let connection: ElectronBackendConnectionInfo | null = null;
    try {
      connection = this.getConnection();
    } catch {
      connection = null;
    }

    if (!connection || !connection.baseUrl) {
      return { delivered: false, reason: 'sidecar_not_ready' };
    }

    const normalizedBase = connection.baseUrl.replace(/\/+$/, '');
    const normalizedPath = this.endpointPath.startsWith('/')
      ? this.endpointPath
      : `/${this.endpointPath}`;
    const url = `${normalizedBase}${normalizedPath}`;

    const controller = new AbortController();
    this.activeAbortController = controller;
    const timeoutTimer = setTimeout(() => {
      controller.abort();
    }, this.requestTimeoutMs);
    timeoutTimer.unref?.();

    try {
      const response = await this.fetchImpl(url, {
        method: 'POST',
        headers: {
          Authorization: `Bearer ${connection.token}`,
          'Content-Type': 'application/json',
        },
        body: JSON.stringify(payload),
        signal: controller.signal,
      });

      if (response.ok) {
        return { delivered: true, status: response.status };
      }
      if (response.status === 404) {
        return {
          delivered: false,
          status: response.status,
          reason: 'http_not_found',
        };
      }
      this.logger.warn(
        `[electron:powerBridge] sidecar power-resume returned HTTP ${response.status}`
      );
      return {
        delivered: false,
        status: response.status,
        reason: 'http_error',
      };
    } catch (error) {
      if (!this.disposed) {
        const message = error instanceof Error ? error.message : String(error);
        this.logger.warn(
          `[electron:powerBridge] sidecar power-resume notification skipped: ${message}`
        );
      }
      return { delivered: false, reason: 'network_error' };
    } finally {
      clearTimeout(timeoutTimer);
      if (this.activeAbortController === controller) {
        this.activeAbortController = null;
      }
    }
  }
}
