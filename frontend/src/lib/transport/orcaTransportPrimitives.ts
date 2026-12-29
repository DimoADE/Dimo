/**
 * Orca Transport Governance Primitives for Dimo's Renderer <-> Rust data plane.
 *
 * 1. `IncarnationGuard`: generation isolation across sidecar restarts.
 * 2. `ChannelBudget`: per-channel concurrency quotas isolating heavy/bulk ops
 *    from interactive clicks and abort/control signals.
 * 3. `StallWatch`: zero-idle stall detector (0 heartbeats when idle; 30s silence
 *    while >= 1 request is in-flight -> 5s `/api/v1/health` ping -> Main self-heal).
 * 4. `ReconnectConvergence`: monotonic `connectionGeneration` deduplicating
 *    concurrent reconnects and rejecting stale snapshots/events.
 */

export const DEFAULT_STALL_SILENCE_MS = 30_000;
export const DEFAULT_STALL_PING_TIMEOUT_MS = 5_000;
export const DEFAULT_BULK_CHANNEL_QUOTA = 2;
export const DEFAULT_INTERACTIVE_CHANNEL_QUOTA = 16;
export const DEFAULT_CONTROL_CHANNEL_QUOTA = 8;

export const SLOW_ISOLATED_COMMANDS = new Set<string>([
  'plugin_invoke_contribution',
  'plugin_command_invoke',
  'conversation_ensure_session_controls',
  'conversation_rebind_session',
  'agent_scan_local_history',
  'agent_import_local_history',
  'agent_import_local_history_batch',
  'conversation_export',
  'conversation_export_html',
  'conversation_export_markdown',
  'conversation_import',
  'bot_v2.export_bundle',
  'bot_v2.import_bundle',
  'db_optimize',
]);

export type TransportChannel = 'control' | 'interactive' | 'bulk';

const CONTROL_COMMAND_PATTERN =
  /(?:^|_|\.)(cancel|abort|interrupt|stop)(?:$|_)/;

export function classifyCommandChannel(command: string): TransportChannel {
  if (SLOW_ISOLATED_COMMANDS.has(command)) {
    return 'bulk';
  }
  if (CONTROL_COMMAND_PATTERN.test(command)) {
    return 'control';
  }
  return 'interactive';
}

export class StaleIncarnationError extends Error {
  readonly code = 'stale_incarnation';
  readonly retryable = true;

  constructor(
    message = 'Discarded response or event from a previous sidecar incarnation',
    readonly expectedIncarnation?: string | null,
    readonly receivedIncarnation?: string | null
  ) {
    super(message);
    this.name = 'StaleIncarnationError';
  }
}

export interface IncarnationStamp {
  readonly incarnation: string | null;
  readonly epoch: number;
}

export class IncarnationGuard {
  private incarnation: string | null;
  private epoch = 0;
  private readonly onEpochChanged?: (
    epoch: number,
    incarnation: string | null
  ) => void;

  constructor(options?: {
    initialIncarnation?: string | null;
    onEpochChanged?: (epoch: number, incarnation: string | null) => void;
  }) {
    this.incarnation = normalizeIncarnation(options?.initialIncarnation);
    this.onEpochChanged = options?.onEpochChanged;
  }

  getIncarnation(): string | null {
    return this.incarnation;
  }

  getEpoch(): number {
    return this.epoch;
  }

  setIncarnation(next: string | null | undefined): boolean {
    const normalized = normalizeIncarnation(next);
    if (normalized === this.incarnation) {
      return false;
    }
    this.incarnation = normalized;
    this.epoch += 1;
    this.onEpochChanged?.(this.epoch, this.incarnation);
    return true;
  }

  bumpEpoch(nextIncarnation?: string | null): number {
    if (nextIncarnation !== undefined) {
      this.incarnation = normalizeIncarnation(nextIncarnation);
    }
    this.epoch += 1;
    this.onEpochChanged?.(this.epoch, this.incarnation);
    return this.epoch;
  }

  capture(): IncarnationStamp {
    return {
      incarnation: this.incarnation,
      epoch: this.epoch,
    };
  }

  isCurrent(
    stamp: IncarnationStamp,
    responseIncarnation?: string | null
  ): boolean {
    if (stamp.epoch !== this.epoch) {
      return false;
    }
    const normalizedResp = normalizeIncarnation(responseIncarnation);
    if (
      normalizedResp !== null &&
      this.incarnation !== null &&
      normalizedResp !== this.incarnation
    ) {
      return false;
    }
    return true;
  }

  assertCurrent(
    stamp: IncarnationStamp,
    responseIncarnation?: string | null
  ): void {
    if (!this.isCurrent(stamp, responseIncarnation)) {
      throw new StaleIncarnationError(
        'Discarded stale response from previous sidecar incarnation',
        this.incarnation,
        normalizeIncarnation(responseIncarnation) ?? stamp.incarnation
      );
    }
  }
}

function normalizeIncarnation(value: string | null | undefined): string | null {
  if (typeof value !== 'string') {
    return null;
  }
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : null;
}

interface ChannelWaiter {
  resolve: (release: () => void) => void;
  reject: (error: unknown) => void;
  cleanupAbort?: () => void;
}

interface ChannelState {
  readonly max: number;
  active: number;
  readonly waiters: ChannelWaiter[];
}

export interface ChannelBudgetQuotas {
  control?: number;
  interactive?: number;
  bulk?: number;
}

export interface ChannelStats {
  active: number;
  queued: number;
  max: number;
}

/**
 * Independent per-channel concurrency quotas so slow/bulk operations (`bulk <= 2`)
 * can never starve interactive UI RPCs (`interactive`) or cancel/abort calls (`control`).
 */
export class ChannelBudget {
  private readonly channels: Record<TransportChannel, ChannelState>;
  private closedError: Error | null = null;

  constructor(quotas?: ChannelBudgetQuotas) {
    this.channels = {
      control: {
        max: clampQuota(quotas?.control, DEFAULT_CONTROL_CHANNEL_QUOTA),
        active: 0,
        waiters: [],
      },
      interactive: {
        max: clampQuota(quotas?.interactive, DEFAULT_INTERACTIVE_CHANNEL_QUOTA),
        active: 0,
        waiters: [],
      },
      bulk: {
        max: clampQuota(quotas?.bulk, DEFAULT_BULK_CHANNEL_QUOTA),
        active: 0,
        waiters: [],
      },
    };
  }

  acquire(
    channel: TransportChannel,
    signal?: AbortSignal
  ): Promise<() => void> {
    if (this.closedError) {
      return Promise.reject(this.closedError);
    }
    if (signal?.aborted) {
      return Promise.reject(
        signal.reason instanceof Error
          ? signal.reason
          : new Error('Channel budget acquisition aborted')
      );
    }
    const state = this.channels[channel];
    if (state.active < state.max) {
      state.active += 1;
      return Promise.resolve(this.createReleaser(state));
    }

    return new Promise<() => void>((resolve, reject) => {
      const waiter: ChannelWaiter = { resolve, reject };
      if (signal) {
        const onAbort = () => {
          const idx = state.waiters.indexOf(waiter);
          if (idx >= 0) {
            state.waiters.splice(idx, 1);
          }
          reject(
            signal.reason instanceof Error
              ? signal.reason
              : new Error('Channel budget acquisition aborted')
          );
        };
        signal.addEventListener('abort', onAbort, { once: true });
        waiter.cleanupAbort = () =>
          signal.removeEventListener('abort', onAbort);
      }
      state.waiters.push(waiter);
    });
  }

  private createReleaser(state: ChannelState): () => void {
    let released = false;
    return () => {
      if (released) {
        return;
      }
      released = true;
      const next = state.waiters.shift();
      if (next) {
        next.cleanupAbort?.();
        next.resolve(this.createReleaser(state));
        return;
      }
      state.active = Math.max(0, state.active - 1);
    };
  }

  rejectAllWaiters(error: Error, permanent = false): void {
    if (permanent) {
      this.closedError = error;
    }
    for (const channel of Object.values(this.channels)) {
      const waiters = channel.waiters.splice(0, channel.waiters.length);
      for (const waiter of waiters) {
        waiter.cleanupAbort?.();
        waiter.reject(error);
      }
    }
  }

  reopen(): void {
    this.closedError = null;
  }

  getStats(): Record<TransportChannel, ChannelStats> {
    return {
      control: {
        active: this.channels.control.active,
        queued: this.channels.control.waiters.length,
        max: this.channels.control.max,
      },
      interactive: {
        active: this.channels.interactive.active,
        queued: this.channels.interactive.waiters.length,
        max: this.channels.interactive.max,
      },
      bulk: {
        active: this.channels.bulk.active,
        queued: this.channels.bulk.waiters.length,
        max: this.channels.bulk.max,
      },
    };
  }
}

function clampQuota(value: number | undefined, fallback: number): number {
  if (typeof value === 'number' && Number.isFinite(value) && value >= 1) {
    return Math.floor(value);
  }
  return fallback;
}

export interface StallWatchEvent {
  inFlightCount: number;
  silentMs: number;
  reason: 'health_ping_failed' | 'health_ping_timeout';
}

export interface StallWatchOptions {
  stallSilenceMs?: number;
  pingTimeoutMs?: number;
  pingHealth: (timeoutMs: number) => Promise<boolean>;
  onStallDetected: (event: StallWatchEvent) => void;
  now?: () => number;
}

/**
 * Zero-idle stall detector:
 * - Sends 0 heartbeats while idle (`inFlightCount === 0`).
 * - When `>= 1` request is in-flight and no activity occurs for `stallSilenceMs` (30s),
 *   fires a single health ping with `pingTimeoutMs` (5s).
 * - If the ping fails or times out, invokes `onStallDetected` once per episode so
 *   Electron Main can trigger automatic sidecar self-healing.
 */
export class StallWatch {
  private readonly stallSilenceMs: number;
  private readonly pingTimeoutMs: number;
  private readonly pingHealth: (timeoutMs: number) => Promise<boolean>;
  private readonly onStallDetected: (event: StallWatchEvent) => void;
  private readonly now: () => number;

  private inFlightCount = 0;
  private lastActivityAt = 0;
  private silenceTimer: ReturnType<typeof setTimeout> | null = null;
  private pingInFlight = false;
  private stallReported = false;
  private epoch = 0;
  private destroyed = false;

  constructor(options: StallWatchOptions) {
    this.stallSilenceMs =
      typeof options.stallSilenceMs === 'number' &&
      Number.isFinite(options.stallSilenceMs) &&
      options.stallSilenceMs > 0
        ? options.stallSilenceMs
        : DEFAULT_STALL_SILENCE_MS;
    this.pingTimeoutMs =
      typeof options.pingTimeoutMs === 'number' &&
      Number.isFinite(options.pingTimeoutMs) &&
      options.pingTimeoutMs > 0
        ? options.pingTimeoutMs
        : DEFAULT_STALL_PING_TIMEOUT_MS;
    this.pingHealth = options.pingHealth;
    this.onStallDetected = options.onStallDetected;
    this.now = options.now ?? (() => Date.now());
  }

  getInFlightCount(): number {
    return this.inFlightCount;
  }

  isArmed(): boolean {
    return this.silenceTimer !== null;
  }

  beginRequest(): () => void {
    if (this.destroyed) {
      return () => undefined;
    }
    this.inFlightCount += 1;
    if (this.inFlightCount === 1) {
      this.lastActivityAt = this.now();
      this.stallReported = false;
      this.armSilenceTimer(this.stallSilenceMs);
    }

    let ended = false;
    return () => {
      if (ended) {
        return;
      }
      ended = true;
      this.inFlightCount = Math.max(0, this.inFlightCount - 1);
      if (this.destroyed) {
        return;
      }
      if (this.inFlightCount === 0) {
        this.clearSilenceTimer();
        this.stallReported = false;
      } else {
        this.recordActivity();
      }
    };
  }

  recordActivity(): void {
    if (this.destroyed) {
      return;
    }
    this.lastActivityAt = this.now();
    this.stallReported = false;
    if (this.inFlightCount > 0 && !this.pingInFlight) {
      this.armSilenceTimer(this.stallSilenceMs);
    }
  }

  reset(): void {
    this.epoch += 1;
    this.clearSilenceTimer();
    this.pingInFlight = false;
    this.stallReported = false;
    this.lastActivityAt = this.now();
    if (!this.destroyed && this.inFlightCount > 0) {
      this.armSilenceTimer(this.stallSilenceMs);
    }
  }

  destroy(): void {
    this.destroyed = true;
    this.epoch += 1;
    this.clearSilenceTimer();
    this.inFlightCount = 0;
    this.pingInFlight = false;
    this.stallReported = false;
  }

  private clearSilenceTimer(): void {
    if (this.silenceTimer !== null) {
      clearTimeout(this.silenceTimer);
      this.silenceTimer = null;
    }
  }

  private armSilenceTimer(delayMs: number): void {
    this.clearSilenceTimer();
    if (this.destroyed || this.inFlightCount === 0) {
      return;
    }
    this.silenceTimer = setTimeout(
      () => {
        this.silenceTimer = null;
        void this.onSilenceElapsed();
      },
      Math.max(1, delayMs)
    );
  }

  private async onSilenceElapsed(): Promise<void> {
    if (
      this.destroyed ||
      this.inFlightCount === 0 ||
      this.pingInFlight ||
      this.stallReported
    ) {
      return;
    }
    const elapsed = this.now() - this.lastActivityAt;
    if (elapsed < this.stallSilenceMs) {
      this.armSilenceTimer(this.stallSilenceMs - elapsed);
      return;
    }

    const activeEpoch = this.epoch;
    this.pingInFlight = true;
    let timedOut = false;
    let pingTimer: ReturnType<typeof setTimeout> | null = null;
    let healthy = false;
    try {
      const timeoutPromise = new Promise<boolean>((resolve) => {
        pingTimer = setTimeout(() => {
          timedOut = true;
          resolve(false);
        }, this.pingTimeoutMs);
      });
      healthy = await Promise.race([
        this.pingHealth(this.pingTimeoutMs).catch(() => false),
        timeoutPromise,
      ]);
    } finally {
      if (pingTimer !== null) {
        clearTimeout(pingTimer);
      }
      if (this.epoch === activeEpoch) {
        this.pingInFlight = false;
      }
    }

    if (
      this.destroyed ||
      this.epoch !== activeEpoch ||
      this.inFlightCount === 0
    ) {
      return;
    }

    if (healthy) {
      this.lastActivityAt = this.now();
      this.armSilenceTimer(this.stallSilenceMs);
      return;
    }

    this.stallReported = true;
    this.onStallDetected({
      inFlightCount: this.inFlightCount,
      silentMs: this.now() - this.lastActivityAt,
      reason: timedOut ? 'health_ping_timeout' : 'health_ping_failed',
    });
  }
}

/**
 * Explicit monotonic `connectionGeneration` reconnect convergence.
 * Deduplicates concurrent reconnect triggers and allows subscribers to discard
 * stale snapshots/events produced by superseded generations.
 */
export class ReconnectConvergence {
  private generation = 0;
  private inFlight: {
    generation: number;
    promise: Promise<void>;
  } | null = null;

  getGeneration(): number {
    return this.generation;
  }

  nextGeneration(): number {
    this.generation += 1;
    this.inFlight = null;
    return this.generation;
  }

  isCurrent(generation: number): boolean {
    return generation === this.generation;
  }

  converge(connectFn: (generation: number) => Promise<void>): Promise<void> {
    if (this.inFlight && this.inFlight.generation === this.generation) {
      return this.inFlight.promise;
    }
    const generation = this.nextGeneration();
    let rawPromise: Promise<void>;
    try {
      rawPromise = Promise.resolve(connectFn(generation));
    } catch (error) {
      rawPromise = Promise.reject(error);
    }
    const promise = rawPromise.finally(() => {
      if (this.inFlight && this.inFlight.generation === generation) {
        this.inFlight = null;
      }
    });
    this.inFlight = { generation, promise };
    return promise;
  }

  invalidate(): number {
    return this.nextGeneration();
  }
}
