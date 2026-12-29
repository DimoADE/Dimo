import { randomUUID } from '@/utils/randomUUID';
import type { SecurityFloor, WebE2eeSession } from '@/lib/connectivity/webE2ee';
import {
  normalizeRemoteOrigin,
  type EndpointCandidate,
  type ReachabilityEndpoint,
} from '@/lib/connectivity/happyEyeballs';
import type { RemoteEvent, SubscriptionRequest } from './backendTransport';
import type { WebTransport } from './webTransport';

export const PROTOCOL_VERSION = '1.0';
export const WEB_SOCKET_KEEPALIVE_MS = 15_000;
export const CONTROL_REQUEST_TIMEOUT_MS = 30_000;
export const DEFAULT_CALL_REQUEST_TIMEOUT_MS = 30_000;
export const MAX_CONCURRENT_PLUGIN_CALLS = 2;
export const STREAM_RECONNECT_EVENT_KIND = 'reconnect';

export const LONG_RUNNING_COMMANDS = new Set([
  'conversation_ensure_session_controls',
  'conversation_rebind_session',
  'plugin_invoke_contribution',
  'plugin_command_invoke',
  'plugin_install',
  'plugin_update',
  'agent_install',
  'agent_repair',
  'agent_uninstall',
  'agent_login',
  'clone_repository',
]);

export interface WebTransportCallOptions {
  operationId?: string;
  /** Override request timeout in ms; pass `null` or `0` to disable timeout for this call. */
  timeoutMs?: number | null;
}

export type RouteKind = 'direct' | 'lan' | 'relay';

export interface RouteChangeInfo {
  baseUrl: string;
  routeKind: RouteKind;
}

export interface WebTransportOptions {
  baseUrl: string;
  token: string;
  /** Optional sidecar incarnation identifier for generation isolation. */
  incarnation?: string;
  /**
   * Optional scoped WebSocket ticket issuer (used by Electron Preload closure so
   * the Renderer Main World never holds the raw bearer token).
   */
  issueWsTicket?: (options?: {
    e2eeSessionId?: string;
  }) => Promise<{ ticket: string; incarnation?: string }>;
  onActivity?: () => void;
  onAuthError?: (error: WebTransportError) => void;
  /** Default timeout in ms for `call()` requests (`30_000` when omitted; pass `null` or `0` to disable). */
  requestTimeoutMs?: number | null;
  endpoints?: ReadonlyArray<EndpointCandidate>;
  hostId?: string;
  hostIdentityPubkey?: string;
  securityFloor?: SecurityFloor;
  onRouteChange?: (info: RouteChangeInfo) => void;
  onHostIdentityPinned?: (pubkey: string) => void;
}

export type CommandResponse = {
  operation_id: string;
  data: unknown;
};

export type ErrorEnvelope = {
  code?: string;
  message?: string;
  retryable?: boolean;
  operation_id?: string;
  details?: unknown;
};

export class WebTransportError extends Error {
  constructor(
    message: string,
    readonly code: string,
    readonly retryable: boolean,
    readonly operationId?: string,
    readonly status?: number,
    readonly details?: unknown
  ) {
    super(message);
    this.name = 'WebTransportError';
  }
}

export type WireRemoteEvent = Omit<RemoteEvent, 'sequence'> & {
  sequence: number;
};

export type WireServerMessage =
  | { type: 'ready'; subscription_id: string }
  | {
      type: 'snapshot';
      subscription_id: string;
      snapshot: {
        through_sequence: number;
        payload: RemoteEvent['payload'];
      };
    }
  | {
      type: 'event';
      subscription_id: string;
      event: WireRemoteEvent;
    }
  | {
      type: 'live';
      subscription_id: string;
      high_water_mark: number;
    }
  | { type: 'detached'; subscription_id: string; reason: string }
  | { type: 'pong' }
  | { type: 'error'; error: unknown; subscription_id?: string };

export class StreamOverflowError extends WebTransportError {
  constructor(
    message = `Subscription event queue exceeded capacity (${MAX_ASYNC_EVENT_QUEUE_SIZE}); resync required`
  ) {
    super(message, 'stream_overflow', true);
    this.name = 'StreamOverflowError';
  }
}

export const MAX_ASYNC_EVENT_QUEUE_SIZE = 4096;

export class AsyncEventQueue {
  private values: Array<RemoteEvent | undefined> = [];
  private head = 0;
  private readonly waiters: Array<{
    resolve: (result: IteratorResult<RemoteEvent>) => void;
    reject: (error: unknown) => void;
  }> = [];
  private ended = false;
  private overflowed = false;
  private failure: unknown = null;

  private compactIfNeeded(): void {
    if (this.head === 0) return;
    if (this.head >= this.values.length) {
      this.values.length = 0;
      this.head = 0;
    } else if (this.head >= 256 && this.head * 2 >= this.values.length) {
      this.values = this.values.slice(this.head);
      this.head = 0;
    }
  }

  push(value: RemoteEvent): boolean {
    if (this.ended || this.failure !== null || this.overflowed) {
      return false;
    }
    const waiter = this.waiters.shift();
    if (waiter) {
      waiter.resolve({ done: false, value });
      return true;
    }
    if (this.values.length - this.head >= MAX_ASYNC_EVENT_QUEUE_SIZE) {
      this.overflowed = true;
      this.values.length = 0;
      this.head = 0;
      this.error(new StreamOverflowError());
      return false;
    }
    this.values.push(value);
    return true;
  }

  isOverflowed(): boolean {
    return this.overflowed;
  }

  next(): Promise<IteratorResult<RemoteEvent>> {
    if (this.head < this.values.length) {
      const value = this.values[this.head]!;
      this.values[this.head] = undefined;
      this.head += 1;
      this.compactIfNeeded();
      return Promise.resolve({ done: false, value });
    }
    if (this.failure !== null) {
      const err = this.failure;
      this.failure = null;
      this.ended = true;
      return Promise.reject(err);
    }
    if (this.ended) {
      return Promise.resolve({ done: true, value: undefined });
    }
    return new Promise((resolve, reject) =>
      this.waiters.push({ resolve, reject })
    );
  }

  error(err: unknown): void {
    if (this.ended || this.failure !== null) {
      return;
    }
    const normalized =
      err instanceof Error ? err : new Error(String(err ?? 'Stream error'));
    if (this.waiters.length > 0) {
      this.ended = true;
      for (const waiter of this.waiters.splice(0)) {
        waiter.reject(normalized);
      }
      return;
    }
    this.failure = normalized;
  }

  close(): void {
    this.ended = true;
    this.values.length = 0;
    this.head = 0;
    for (const waiter of this.waiters.splice(0)) {
      waiter.resolve({ done: true, value: undefined });
    }
  }
}

export type ActiveSubscription = {
  request: SubscriptionRequest;
  cursor: bigint;
  queue: AsyncEventQueue;
};

export const globalReconnectListeners = new Set<
  (transport: WebTransport) => void
>();

/**
 * Subscribe to WebSocket reconnect notifications across any active `WebTransport`
 * instance (including internal transports wrapped by desktop adapters).
 */
export function onWebTransportReconnected(
  listener: (transport: WebTransport) => void
): () => void {
  globalReconnectListeners.add(listener);
  return () => {
    globalReconnectListeners.delete(listener);
  };
}

export async function parseJsonResponse<T>(
  response: Response,
  context: string
): Promise<T> {
  try {
    return (await response.json()) as T;
  } catch (error) {
    throw new WebTransportError(
      `Invalid JSON in ${context}: ${
        error instanceof Error ? error.message : String(error)
      }`,
      'invalid_json',
      true
    );
  }
}

export function normalizeEndpointCandidates(
  baseUrl: string,
  endpoints?: ReadonlyArray<EndpointCandidate>
): ReachabilityEndpoint[] {
  if (!endpoints || endpoints.length === 0) {
    return [];
  }
  const seen = new Set<string>();
  const normalized: ReachabilityEndpoint[] = [];
  const push = (origin: string, kind?: string) => {
    const clean = normalizeRemoteOrigin(origin);
    if (!clean || seen.has(clean)) return;
    seen.add(clean);
    normalized.push(kind ? { origin: clean, kind } : { origin: clean });
  };
  for (const item of endpoints) {
    if (typeof item === 'string') {
      push(item);
    } else {
      push(item.origin, item.kind);
    }
  }
  push(baseUrl);
  return normalized;
}

export function applyBackoffJitter(baseDelayMs: number): number {
  const jitterFactor = 0.75 + Math.random() * 0.5;
  return Math.max(1, Math.round(baseDelayMs * jitterFactor));
}

export function sequenceToWire(sequence: bigint): number {
  if (
    sequence < BigInt(Number.MIN_SAFE_INTEGER) ||
    sequence > BigInt(Number.MAX_SAFE_INTEGER)
  ) {
    throw new Error('Conversation sequence exceeds JSON-safe integer range');
  }
  return Number(sequence);
}

export function sequenceFromWire(sequence: number): bigint {
  if (!Number.isSafeInteger(sequence)) {
    throw new Error('Server returned a non-JSON-safe conversation sequence');
  }
  return BigInt(sequence);
}

export function base64UrlEncode(value: string): string {
  const bytes = new TextEncoder().encode(value);
  let binary = '';
  for (const byte of bytes) {
    binary += String.fromCharCode(byte);
  }
  return btoa(binary)
    .replace(/\+/g, '-')
    .replace(/\//g, '_')
    .replace(/=+$/g, '');
}

export function isNonRetryableWsSetupError(err: unknown): boolean {
  if (!(err instanceof WebTransportError)) {
    return false;
  }
  if (err.status === 401 || err.status === 403) {
    return true;
  }
  return (
    err.code === 'unauthorized' ||
    err.code === 'forbidden' ||
    err.code === 'e2ee_required' ||
    err.code === 'e2ee_host_identity_mismatch' ||
    err.code === 'e2ee_signature_invalid' ||
    err.code === 'e2ee_downgrade_blocked'
  );
}

export interface AcquireWsAuthContext {
  issueWsTicketFn?: (params?: {
    e2eeSessionId?: string;
  }) => Promise<{ ticket?: unknown }>;
  wsTicketUnsupported: boolean;
  setWsTicketUnsupported: (value: boolean) => void;
  token: string;
  e2eeSession?: WebE2eeSession;
  requestTimeoutMs?: number | null;
  requestInternal: (
    path: string,
    init: { method: string; body?: (session: WebE2eeSession | null) => string },
    timeoutMs: number
  ) => Promise<{ response: Response; session: WebE2eeSession | null }>;
}

export async function acquireWsAuthSubprotocolWithContext(
  ctx: AcquireWsAuthContext,
  initialSession: WebE2eeSession | null
): Promise<{ session: WebE2eeSession | null; authSubprotocol: string }> {
  if (ctx.issueWsTicketFn) {
    const issued = await ctx.issueWsTicketFn(
      initialSession ? { e2eeSessionId: initialSession.sessionId } : undefined
    );
    const ticket =
      typeof issued?.ticket === 'string' ? issued.ticket.trim() : '';
    if (!ticket) {
      throw new WebTransportError(
        'Preload WebSocket ticket issuer returned an invalid ticket',
        'ws_ticket_invalid',
        true
      );
    }
    return {
      session: initialSession,
      authSubprotocol: `dimo.ticket.${ticket}`,
    };
  }
  if (ctx.wsTicketUnsupported) {
    return {
      session: initialSession,
      authSubprotocol: `dimo.token.${base64UrlEncode(ctx.token)}`,
    };
  }
  try {
    const { response, session } = await ctx.requestInternal(
      '/api/v1/auth/ws-ticket',
      {
        method: 'POST',
        body: (activeSession) =>
          JSON.stringify(
            activeSession ? { e2ee_session_id: activeSession.sessionId } : {}
          ),
      },
      ctx.requestTimeoutMs ?? CONTROL_REQUEST_TIMEOUT_MS
    );
    const raw = await parseJsonResponse<{
      ticket?: unknown;
      expires_at_ms?: unknown;
      data?: { ticket?: unknown; expires_at_ms?: unknown };
    }>(response, 'WebSocket ticket');
    const ticket =
      typeof raw?.ticket === 'string' && raw.ticket.trim()
        ? raw.ticket.trim()
        : typeof raw?.data?.ticket === 'string' && raw.data.ticket.trim()
          ? raw.data.ticket.trim()
          : '';
    if (!ticket) {
      throw new WebTransportError(
        'Host returned an invalid WebSocket ticket payload',
        'ws_ticket_invalid',
        true
      );
    }
    return {
      session: session ?? initialSession,
      authSubprotocol: `dimo.ticket.${ticket}`,
    };
  } catch (err) {
    if (
      err instanceof WebTransportError &&
      (err.status === 404 || err.status === 405)
    ) {
      ctx.setWsTicketUnsupported(true);
      return {
        session: ctx.e2eeSession ?? initialSession,
        authSubprotocol: `dimo.token.${base64UrlEncode(ctx.token)}`,
      };
    }
    throw err;
  }
}

type HostEventListenerEntry = {
  handler: (payload: unknown) => void;
};

export interface HostEventChannelEntry {
  readonly readyPromise: Promise<void>;
  addListener: (listener: HostEventListenerEntry) => void;
  removeListener: (listener: HostEventListenerEntry) => void;
  dispose: () => void;
}

export interface HostEventListenerContext {
  isDestroyed: () => boolean;
  isSocketOpen: () => boolean;
  readyResolvers: Map<string, () => void>;
  resolveReady: (subscriptionId: string) => void;
  subscribe: (request: SubscriptionRequest) => AsyncIterable<RemoteEvent>;
  channels?: Map<string, HostEventChannelEntry>;
}

export function disposeHostEventChannels(
  channels: Map<string, HostEventChannelEntry>
): void {
  const entries = Array.from(channels.values());
  channels.clear();
  for (const entry of entries) {
    entry.dispose();
  }
}

function isNonRetriableHostEventError(err: unknown): boolean {
  if (!(err instanceof WebTransportError)) {
    return false;
  }
  if (
    err.status === 400 ||
    err.status === 401 ||
    err.status === 403 ||
    err.status === 404
  ) {
    return true;
  }
  return (
    err.code === 'unauthorized' ||
    err.code === 'forbidden' ||
    err.code === 'not_found' ||
    err.code === 'bad_request' ||
    err.code === 'invalid_request'
  );
}

function createHostEventChannelEntry(
  ctx: HostEventListenerContext,
  channel: string,
  channels: Map<string, HostEventChannelEntry> | undefined,
  initialListener: HostEventListenerEntry
): HostEventChannelEntry {
  const listeners = new Set<HostEventListenerEntry>([initialListener]);
  let stopped = false;
  let retryTimer: ReturnType<typeof setTimeout> | undefined;
  let resolveRetry: (() => void) | undefined;
  let retryAttempts = 0;
  let currentIterator: AsyncIterator<RemoteEvent> | undefined;

  const createIterator = (subscriptionId = randomUUID()) =>
    ctx
      .subscribe({
        subscription_id: subscriptionId,
        resource: 'host_event',
        channel,
        after_sequence: 0n,
      } as SubscriptionRequest)
      [Symbol.asyncIterator]();

  const initialSubscriptionId = randomUUID();
  const shouldAwaitReady = ctx.isSocketOpen();
  let readyTimer: ReturnType<typeof setTimeout> | undefined;
  let finishReady: (() => void) | undefined;
  const readyPromise = shouldAwaitReady
    ? new Promise<void>((resolve) => {
        let settled = false;
        const finish = () => {
          if (settled) {
            return;
          }
          settled = true;
          if (readyTimer !== undefined) {
            clearTimeout(readyTimer);
            readyTimer = undefined;
          }
          ctx.readyResolvers.delete(initialSubscriptionId);
          resolve();
        };
        finishReady = finish;
        ctx.readyResolvers.set(initialSubscriptionId, finish);
        readyTimer = setTimeout(finish, 500);
      })
    : Promise.resolve();

  const dispose = () => {
    if (stopped) {
      return;
    }
    stopped = true;
    if (channels?.get(channel) === entry) {
      channels.delete(channel);
    }
    listeners.clear();
    finishReady?.();
    ctx.resolveReady(initialSubscriptionId);
    if (retryTimer !== undefined) {
      clearTimeout(retryTimer);
      retryTimer = undefined;
    }
    if (resolveRetry) {
      const wake = resolveRetry;
      resolveRetry = undefined;
      wake();
    }
    const active = currentIterator;
    currentIterator = undefined;
    void active?.return?.();
  };

  const entry: HostEventChannelEntry = {
    readyPromise,
    addListener: (listener) => {
      if (stopped) {
        return;
      }
      listeners.add(listener);
    },
    removeListener: (listener) => {
      if (!listeners.delete(listener)) {
        return;
      }
      if (listeners.size === 0) {
        dispose();
      }
    },
    dispose,
  };

  const run = async (initialIterator: AsyncIterator<RemoteEvent>) => {
    let iterator: AsyncIterator<RemoteEvent> | undefined = initialIterator;
    while (!stopped && !ctx.isDestroyed()) {
      try {
        if (!iterator) {
          iterator = createIterator();
          currentIterator = iterator;
        }
        const next = await iterator.next();
        if (stopped || ctx.isDestroyed()) {
          return;
        }
        if (next.done) {
          throw new WebTransportError(
            `Host event stream "${channel}" ended unexpectedly`,
            'stream_ended',
            true
          );
        }
        retryAttempts = 0;
        const payload = next.value.payload;
        for (const listener of Array.from(listeners)) {
          if (stopped || ctx.isDestroyed()) {
            break;
          }
          if (!listeners.has(listener)) {
            continue;
          }
          try {
            listener.handler(payload);
          } catch (handlerErr) {
            console.error(
              `[WebTransport] Host event listener "${channel}" failed:`,
              handlerErr
            );
          }
        }
      } catch (err) {
        if (stopped || ctx.isDestroyed()) {
          return;
        }
        void iterator?.return?.();
        if (currentIterator === iterator) {
          currentIterator = undefined;
        }
        iterator = undefined;
        console.warn(
          `[WebTransport] Host event listener "${channel}" interrupted:`,
          err
        );
        if (isNonRetriableHostEventError(err)) {
          dispose();
          return;
        }
        const baseDelay = Math.min(500 * 2 ** retryAttempts, 8_000);
        const delay = applyBackoffJitter(baseDelay);
        retryAttempts += 1;
        await new Promise<void>((resolve) => {
          resolveRetry = resolve;
          retryTimer = setTimeout(() => {
            retryTimer = undefined;
            resolveRetry = undefined;
            resolve();
          }, delay);
        });
      }
    }
  };

  channels?.set(channel, entry);
  currentIterator = createIterator(initialSubscriptionId);
  void run(currentIterator);

  return entry;
}

export async function listenHostEventWithContext<T>(
  ctx: HostEventListenerContext,
  channel: string,
  handler: (payload: T) => void
): Promise<() => void> {
  if (ctx.isDestroyed()) {
    return () => {};
  }

  const listener: HostEventListenerEntry = {
    handler: (payload) => handler(payload as T),
  };

  let entry = ctx.channels?.get(channel);
  if (!entry) {
    entry = createHostEventChannelEntry(ctx, channel, ctx.channels, listener);
  } else {
    entry.addListener(listener);
  }

  await entry.readyPromise;

  let removed = false;
  return () => {
    if (removed) {
      return;
    }
    removed = true;
    entry.removeListener(listener);
  };
}

export function detachSocketHandlers(socket: WebSocket): void {
  socket.onopen = null;
  socket.onmessage = null;
  socket.onclose = null;
  socket.onerror = null;
}

export function closeSocketQuietly(socket: WebSocket): void {
  try {
    socket.close();
  } catch {
    // Ignore secondary close errors on a stale or broken socket.
  }
}
