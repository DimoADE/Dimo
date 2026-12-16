import { randomUUID } from '@/utils/randomUUID';
import {
  buildEncryptedRequestHeaders,
  decryptResponseBodyText,
  decryptWsFrame,
  encryptRequestBody,
  encryptWsFrame,
  handshakeWebE2ee,
  hasSubtleCrypto,
  HEADER_E2EE,
  isE2eeMandatory,
  isE2eeVerificationError,
  isLoopbackOrigin,
  shouldUseWebE2ee,
  wsE2eeSubprotocol,
  type SecurityFloor,
  type WebE2eeSession,
} from '@/lib/connectivity/webE2ee';
import {
  classifyRouteKind,
  normalizeRemoteOrigin,
  selectBestEndpoint,
  type EndpointCandidate,
  type ReachabilityEndpoint,
} from '@/lib/connectivity/happyEyeballs';
import type {
  BackendTransport,
  CreateDevicePairingRequest,
  DevicePairingChallenge,
  RemoteEvent,
  ServerCapabilities,
  SubscriptionRequest,
} from './backendTransport';
import {
  ChannelBudget,
  IncarnationGuard,
  ReconnectConvergence,
  StaleIncarnationError,
  classifyCommandChannel,
} from './orcaTransportPrimitives';

import {
  AsyncEventQueue,
  CONTROL_REQUEST_TIMEOUT_MS,
  DEFAULT_CALL_REQUEST_TIMEOUT_MS,
  LONG_RUNNING_COMMANDS,
  MAX_ASYNC_EVENT_QUEUE_SIZE,
  MAX_CONCURRENT_PLUGIN_CALLS,
  PROTOCOL_VERSION,
  STREAM_RECONNECT_EVENT_KIND,
  StreamOverflowError,
  WEB_SOCKET_KEEPALIVE_MS,
  WebTransportError,
  acquireWsAuthSubprotocolWithContext,
  applyBackoffJitter,
  disposeHostEventChannels,
  globalReconnectListeners,
  isNonRetryableWsSetupError,
  listenHostEventWithContext,
  normalizeEndpointCandidates,
  onWebTransportReconnected,
  parseJsonResponse,
  sequenceFromWire,
  sequenceToWire,
  type ActiveSubscription,
  type CommandResponse,
  type ErrorEnvelope,
  type HostEventChannelEntry,
  type RouteChangeInfo,
  type RouteKind,
  type WebTransportCallOptions,
  type WebTransportOptions,
  type WireServerMessage,
} from './webTransportSupport';

export {
  CONTROL_REQUEST_TIMEOUT_MS,
  DEFAULT_CALL_REQUEST_TIMEOUT_MS,
  MAX_ASYNC_EVENT_QUEUE_SIZE,
  MAX_CONCURRENT_PLUGIN_CALLS,
  STREAM_RECONNECT_EVENT_KIND,
  StreamOverflowError,
  WEB_SOCKET_KEEPALIVE_MS,
  WebTransportError,
  onWebTransportReconnected,
  type RouteChangeInfo,
  type RouteKind,
  type WebTransportCallOptions,
  type WebTransportOptions,
};

export class WebTransport implements BackendTransport {
  readonly environment = 'web' as const;
  private baseUrl: string;
  private token: string;
  private issueWsTicketFn?: (options?: {
    e2eeSessionId?: string;
  }) => Promise<{ ticket: string; incarnation?: string }>;
  private readonly onActivity?: () => void;
  private endpoints: ReachabilityEndpoint[];
  private hostId: string | undefined;
  private hostIdentityPubkey: string | undefined;
  private securityFloor: SecurityFloor;
  private readonly onAuthError?: (error: WebTransportError) => void;
  private readonly onRouteChange?: (info: RouteChangeInfo) => void;
  private readonly onHostIdentityPinned?: (pubkey: string) => void;
  private readonly requestTimeoutMs: number | null;
  private readonly hasExplicitRequestTimeout: boolean;
  private socket: WebSocket | undefined;
  private socketE2eeSession: WebE2eeSession | undefined;
  private readonly reconnectConvergence = new ReconnectConvergence();
  private readonly incarnationGuard: IncarnationGuard;
  private readonly channelBudget = new ChannelBudget({
    bulk: MAX_CONCURRENT_PLUGIN_CALLS,
  });
  private hasOpenedSocketOnce = false;
  private readonly reconnectListeners = new Set<(generation: number) => void>();
  private wsSendChain: Promise<void> = Promise.resolve();
  private wsRecvChain: Promise<void> = Promise.resolve();
  private e2eeSession: WebE2eeSession | undefined;
  private e2eeHandshakePromise: Promise<WebE2eeSession | null> | undefined;
  private e2eeUnsupported = false;
  private wsTicketUnsupported = false;
  private reconnectTimer: ReturnType<typeof setTimeout> | undefined;
  private pingTimer: ReturnType<typeof setInterval> | undefined;
  private reconnectAttempts = 0;
  private consecutiveWsFailures = 0;
  private failoverPromise: Promise<void> | undefined;
  private awaitingPong = false;
  private destroyed = false;
  private visibilityListener: (() => void) | undefined;
  private onlineListener: (() => void) | undefined;
  private readonly subscriptions = new Map<string, ActiveSubscription>();
  private readonly hostEventChannels = new Map<string, HostEventChannelEntry>();
  private readonly readyResolvers = new Map<string, () => void>();
  private capabilitiesCache: ServerCapabilities | undefined;
  private capabilitiesPromise: Promise<ServerCapabilities> | undefined;

  constructor(options: WebTransportOptions) {
    this.baseUrl = options.baseUrl.replace(/\/+$/, '');
    this.token = options.token;
    this.issueWsTicketFn = options.issueWsTicket;
    this.onActivity = options.onActivity;
    this.incarnationGuard = new IncarnationGuard({
      initialIncarnation: options.incarnation,
    });
    this.hostId = options.hostId?.trim() || undefined;
    this.hostIdentityPubkey = options.hostIdentityPubkey?.trim() || undefined;
    this.securityFloor =
      options.securityFloor === 'e2ee_required' ||
      Boolean(this.hostIdentityPubkey)
        ? 'e2ee_required'
        : (options.securityFloor ?? 'plaintext_allowed');
    this.endpoints = normalizeEndpointCandidates(
      this.baseUrl,
      options.endpoints
    );
    this.onAuthError = options.onAuthError;
    this.onRouteChange = options.onRouteChange;
    this.onHostIdentityPinned = options.onHostIdentityPinned;
    this.hasExplicitRequestTimeout = options.requestTimeoutMs !== undefined;
    this.requestTimeoutMs =
      options.requestTimeoutMs === undefined
        ? DEFAULT_CALL_REQUEST_TIMEOUT_MS
        : options.requestTimeoutMs;
  }

  getConnectionGeneration(): number {
    return this.reconnectConvergence.getGeneration();
  }

  getIncarnation(): string | null {
    return this.incarnationGuard.getIncarnation();
  }

  onReconnected(listener: (generation: number) => void): () => void {
    this.reconnectListeners.add(listener);
    return () => {
      this.reconnectListeners.delete(listener);
    };
  }

  private notifyReconnected(generation: number): void {
    for (const listener of this.reconnectListeners) {
      try {
        listener(generation);
      } catch (err) {
        console.error('[WebTransport] Reconnect listener failed:', err);
      }
    }
    for (const listener of globalReconnectListeners) {
      try {
        listener(this);
      } catch (err) {
        console.error('[WebTransport] Global reconnect listener failed:', err);
      }
    }
  }

  get origin(): string {
    return this.baseUrl;
  }

  getPinnedHostIdentityPubkey(): string | undefined {
    return this.hostIdentityPubkey;
  }

  getVerifiedHostId(): string | undefined {
    return this.e2eeSession?.hostId ?? this.hostId;
  }

  getSecurityFloor(): SecurityFloor {
    return this.securityFloor;
  }

  reconfigure(options: {
    baseUrl: string;
    token?: string;
    incarnation?: string;
    issueWsTicket?: (options?: {
      e2eeSessionId?: string;
    }) => Promise<{ ticket: string; incarnation?: string }>;
    endpoints?: ReadonlyArray<EndpointCandidate>;
    hostId?: string;
    hostIdentityPubkey?: string;
    securityFloor?: SecurityFloor;
  }): void {
    if (this.destroyed) {
      return;
    }
    const nextBaseUrl = options.baseUrl.replace(/\/+$/, '');
    const nextToken = options.token ?? this.token;
    if (options.issueWsTicket !== undefined) {
      this.issueWsTicketFn = options.issueWsTicket;
    }
    if (!nextBaseUrl || (!nextToken && !this.issueWsTicketFn)) {
      return;
    }
    this.baseUrl = nextBaseUrl;
    this.token = nextToken;
    this.incarnationGuard.bumpEpoch(options.incarnation ?? null);
    if (options.hostId !== undefined) {
      this.hostId = options.hostId.trim() || undefined;
    }
    if (options.hostIdentityPubkey !== undefined) {
      this.hostIdentityPubkey = options.hostIdentityPubkey.trim() || undefined;
    }
    if (options.securityFloor !== undefined) {
      this.securityFloor =
        this.securityFloor === 'e2ee_required' ||
        options.securityFloor === 'e2ee_required' ||
        Boolean(this.hostIdentityPubkey)
          ? 'e2ee_required'
          : options.securityFloor;
    }
    if (options.endpoints !== undefined) {
      this.endpoints = normalizeEndpointCandidates(
        nextBaseUrl,
        options.endpoints
      );
    }
    this.e2eeSession = undefined;
    this.e2eeHandshakePromise = undefined;
    this.e2eeUnsupported = false;
    this.wsTicketUnsupported = false;
    this.socketE2eeSession = undefined;
    this.reconnectConvergence.invalidate();
    this.capabilitiesCache = undefined;
    this.capabilitiesPromise = undefined;
    this.reconnectAttempts = 0;
    this.consecutiveWsFailures = 0;
    this.failoverPromise = undefined;
    this.stopKeepalive();
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = undefined;
    }
    if (this.socket) {
      const staleSocket = this.socket;
      this.socket = undefined;
      this.detachSocketHandlers(staleSocket);
      try {
        staleSocket.close();
      } catch {
        // Ignore errors closing an already dead socket.
      }
    }
    if (this.subscriptions.size > 0) {
      this.connectSocket();
    }
  }

  async call(
    command: string,
    args?: Record<string, unknown>,
    options?: WebTransportCallOptions
  ): Promise<unknown> {
    if (this.destroyed) {
      throw new WebTransportError('transport destroyed', 'transport_closed', true);
    }
    const channel = classifyCommandChannel(command);
    const releaseSlot = await this.channelBudget.acquire(channel);
    const stamp = this.incarnationGuard.capture();
    const callTimeoutMs =
      options?.timeoutMs !== undefined
        ? options.timeoutMs
        : this.hasExplicitRequestTimeout
          ? this.requestTimeoutMs
          : LONG_RUNNING_COMMANDS.has(command)
            ? null
            : DEFAULT_CALL_REQUEST_TIMEOUT_MS;
    try {
      const response = await this.request(
        `/api/v1/call/${encodeURIComponent(command)}`,
        {
          method: 'POST',
          body: JSON.stringify({
            operation_id: options?.operationId ?? randomUUID(),
            args: args ?? {},
          }),
        },
        callTimeoutMs
      );
      const responseIncarnation = response.headers?.get?.('x-dimo-incarnation');
      try {
        this.incarnationGuard.assertCurrent(stamp, responseIncarnation);
      } catch (err) {
        if (err instanceof StaleIncarnationError) {
          throw new WebTransportError(err.message, err.code, true);
        }
        throw err;
      }
      this.onActivity?.();
      const envelope = await parseJsonResponse<CommandResponse>(
        response,
        `command "${command}"`
      );
      return envelope.data;
    } finally {
      releaseSlot();
    }
  }

  getCachedCapabilities(): ServerCapabilities | null {
    return this.capabilitiesCache ?? null;
  }

  async capabilities(): Promise<ServerCapabilities> {
    if (this.capabilitiesCache) {
      return this.capabilitiesCache;
    }
    if (this.capabilitiesPromise) {
      return this.capabilitiesPromise;
    }
    const pending = this.request(
      '/api/v1/capabilities',
      {},
      this.requestTimeoutMs ?? CONTROL_REQUEST_TIMEOUT_MS
    )
      .then((response) =>
        parseJsonResponse<ServerCapabilities>(response, 'capabilities')
      )
      .then((caps) => {
        if (this.capabilitiesPromise === pending) {
          this.capabilitiesCache = caps;
          this.capabilitiesPromise = undefined;
        }
        return caps;
      })
      .catch((error) => {
        if (this.capabilitiesPromise === pending) {
          this.capabilitiesPromise = undefined;
        }
        throw error;
      });
    this.capabilitiesPromise = pending;
    return pending;
  }

  async listen<T>(
    event: string,
    handler: (payload: T) => void
  ): Promise<() => void> {
    return this.listenHostEvent(event, handler);
  }

  async createDevicePairing(
    request: CreateDevicePairingRequest
  ): Promise<DevicePairingChallenge> {
    const response = await this.request(
      '/api/v1/auth/pairings',
      {
        method: 'POST',
        body: JSON.stringify(request),
      },
      this.requestTimeoutMs ?? CONTROL_REQUEST_TIMEOUT_MS
    );
    return parseJsonResponse<DevicePairingChallenge>(
      response,
      'device pairing'
    );
  }

  artifactPreviewUrl(lease: {
    leaseId: string;
    capabilityToken: string;
  }): string {
    return `${this.baseUrl}/api/v1/previews/${encodeURIComponent(
      lease.leaseId
    )}/c/${encodeURIComponent(lease.capabilityToken)}/`;
  }

  subscribe(request: SubscriptionRequest): AsyncIterable<RemoteEvent> {
    return {
      [Symbol.asyncIterator]: (): AsyncIterator<RemoteEvent> => {
        let subscription: ActiveSubscription | undefined;
        let closed = false;

        const cleanup = () => {
          if (closed) return;
          closed = true;
          if (!subscription) return;
          this.resolveReady(request.subscription_id);
          subscription.queue.close();
          if (
            this.subscriptions.get(request.subscription_id) === subscription
          ) {
            this.subscriptions.delete(request.subscription_id);
            this.safeSend(
              this.socket,
              JSON.stringify({
                type: 'detach',
                subscription_id: request.subscription_id,
              })
            );
          }
        };

        return {
          next: async (): Promise<IteratorResult<RemoteEvent>> => {
            if (closed) {
              return { value: undefined, done: true };
            }
            if (!subscription) {
              subscription = {
                request,
                cursor:
                  'after_sequence' in request ? request.after_sequence : 0n,
                queue: new AsyncEventQueue(),
              };
              this.subscriptions.set(request.subscription_id, subscription);
              this.connectSocket();
              if (this.socket?.readyState === WebSocket.OPEN) {
                this.sendAttach(subscription);
              }
            }
            try {
              const next = await subscription.queue.next();
              if (next.done || closed) {
                cleanup();
                return { value: undefined, done: true };
              }
              return next;
            } catch (err) {
              cleanup();
              throw err;
            }
          },
          async return(): Promise<IteratorResult<RemoteEvent>> {
            cleanup();
            return { value: undefined, done: true };
          },
          async throw(err?: unknown): Promise<IteratorResult<RemoteEvent>> {
            cleanup();
            throw err;
          },
        };
      },
    };
  }

  destroy(): void {
    this.destroyed = true;
    this.reconnectConvergence.invalidate();
    this.e2eeSession = undefined;
    this.e2eeHandshakePromise = undefined;
    this.socketE2eeSession = undefined;
    this.failoverPromise = undefined;
    this.stopKeepalive();
    this.detachLifecycleListeners();
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = undefined;
    }
    if (this.socket) {
      const socket = this.socket;
      this.socket = undefined;
      this.detachSocketHandlers(socket);
      try {
        socket.close();
      } catch {
        // Ignore errors closing an already dead socket.
      }
    }
    this.channelBudget.rejectAllWaiters(
      new WebTransportError('transport destroyed', 'transport_closed', true),
      true
    );
    disposeHostEventChannels(this.hostEventChannels);
    for (const resolve of this.readyResolvers.values()) {
      resolve();
    }
    this.readyResolvers.clear();
    for (const subscription of this.subscriptions.values()) {
      subscription.queue.close();
    }
    this.subscriptions.clear();
    this.reconnectListeners.clear();
    this.hasOpenedSocketOnce = false;
  }

  /**
   * Sends an authenticated (and E2EE-encrypted on non-loopback origins) JSON
   * request to a REST endpoint on the connected Host (e.g. `/api/v1/host/connectivity/*`).
   */
  async requestJson<T>(
    path: string,
    init?: { method?: string; body?: unknown; timeoutMs?: number }
  ): Promise<T> {
    const response = await this.request(
      path,
      {
        method: init?.method ?? 'GET',
        body: init?.body !== undefined ? JSON.stringify(init.body) : undefined,
      },
      init?.timeoutMs ?? this.requestTimeoutMs ?? CONTROL_REQUEST_TIMEOUT_MS
    );
    const text = await response.text();
    if (!text.trim()) {
      return undefined as T;
    }
    try {
      return JSON.parse(text) as T;
    } catch (error) {
      throw new WebTransportError(
        `Invalid JSON in response for ${path}: ${
          error instanceof Error ? error.message : String(error)
        }`,
        'invalid_json',
        true
      );
    }
  }

  private resolveReady(subscriptionId: string): void {
    const resolver = this.readyResolvers.get(subscriptionId);
    if (resolver) {
      this.readyResolvers.delete(subscriptionId);
      resolver();
    }
  }

  private isE2eeMandatoryFor(origin: string): boolean {
    return isE2eeMandatory(origin, {
      securityFloor: this.securityFloor,
      hostIdentityPubkey: this.hostIdentityPubkey,
    });
  }

  private shouldAttemptE2eeFor(origin: string): boolean {
    return shouldUseWebE2ee(origin) || this.isE2eeMandatoryFor(origin);
  }

  private hasFailoverCandidates(): boolean {
    return this.endpoints.length > 1;
  }

  private async ensureE2eeSession(
    forceRefresh = false,
    signal?: AbortSignal
  ): Promise<WebE2eeSession | null> {
    const targetBaseUrl = this.baseUrl;
    const mandatory = this.isE2eeMandatoryFor(targetBaseUrl);
    if (mandatory && !hasSubtleCrypto()) {
      throw new WebTransportError(
        'E2EE is required for this Host, but WebCrypto is unavailable in this browser context',
        'e2ee_required',
        false
      );
    }
    if (!this.shouldAttemptE2eeFor(targetBaseUrl)) {
      return null;
    }
    if (!forceRefresh && this.e2eeUnsupported && !mandatory) {
      return null;
    }
    if (!forceRefresh && this.e2eeSession) {
      return this.e2eeSession;
    }
    if (!forceRefresh && this.e2eeHandshakePromise) {
      return this.e2eeHandshakePromise;
    }
    const pending = handshakeWebE2ee(targetBaseUrl, {
      signal,
      expectedHostId: this.hostId,
      expectedHostPubkey: this.hostIdentityPubkey,
    })
      .then((session) => {
        if (this.baseUrl === targetBaseUrl && !this.destroyed) {
          this.e2eeSession = session;
          this.e2eeUnsupported = false;
          if (!isLoopbackOrigin(targetBaseUrl)) {
            this.securityFloor = 'e2ee_required';
            if (session.hostIdentityPubkey && !this.hostIdentityPubkey) {
              this.hostIdentityPubkey = session.hostIdentityPubkey;
              this.onHostIdentityPinned?.(session.hostIdentityPubkey);
            }
          }
        }
        return session;
      })
      .catch((err) => {
        if (isE2eeVerificationError(err)) {
          throw new WebTransportError(err.message, err.code, false);
        }
        if (this.isE2eeMandatoryFor(targetBaseUrl)) {
          throw new WebTransportError(
            `E2EE handshake required for this connection: ${
              err instanceof Error ? err.message : String(err)
            }`,
            'e2ee_handshake_failed',
            true
          );
        }
        if (this.baseUrl === targetBaseUrl && !this.destroyed) {
          this.e2eeUnsupported = true;
        }
        return null;
      })
      .finally(() => {
        if (this.e2eeHandshakePromise === pending) {
          this.e2eeHandshakePromise = undefined;
        }
      });
    this.e2eeHandshakePromise = pending;
    return pending;
  }

  private async request(
    path: string,
    init: Omit<RequestInit, 'headers'> = {},
    timeoutMs: number | null = this.requestTimeoutMs
  ): Promise<Response> {
    const result = await this.requestInternal(path, init, timeoutMs);
    return result.response;
  }

  private async requestInternal(
    path: string,
    init: Omit<RequestInit, 'headers' | 'body'> & {
      body?: BodyInit | null | ((session: WebE2eeSession | null) => string);
    } = {},
    timeoutMs: number | null = this.requestTimeoutMs
  ): Promise<{ response: Response; session: WebE2eeSession | null }> {
    const effectiveTimeoutMs =
      typeof timeoutMs === 'number' &&
      Number.isFinite(timeoutMs) &&
      timeoutMs > 0
        ? timeoutMs
        : null;
    const controller = new AbortController();
    const externalSignal = init.signal;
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
    let timedOut = false;
    const timeoutTimer =
      effectiveTimeoutMs !== null
        ? setTimeout(() => {
            timedOut = true;
            controller.abort();
          }, effectiveTimeoutMs)
        : undefined;

    let response: Response | undefined;
    let activeSession: WebE2eeSession | null = null;
    try {
      const mandatory = this.isE2eeMandatoryFor(this.baseUrl);
      if (mandatory && !hasSubtleCrypto()) {
        throw new WebTransportError(
          'E2EE is required for this Host, but WebCrypto is unavailable in this browser context',
          'e2ee_required',
          false
        );
      }
      const attemptE2ee = this.shouldAttemptE2eeFor(this.baseUrl);
      for (let attempt = 0; attempt < 2; attempt += 1) {
        activeSession =
          attemptE2ee && (!this.e2eeUnsupported || mandatory)
            ? await this.ensureE2eeSession(attempt > 0, controller.signal)
            : null;
        if (this.isE2eeMandatoryFor(this.baseUrl) && !activeSession) {
          throw new WebTransportError(
            'E2EE session required; refusing plaintext request',
            'e2ee_required',
            false
          );
        }
        const resolvedBody =
          typeof init.body === 'function' ? init.body(activeSession) : init.body;
        let headers: Record<string, string>;
        let body: BodyInit | null | undefined = resolvedBody;
        if (activeSession) {
          const encHeaders = await buildEncryptedRequestHeaders(
            activeSession,
            this.token
          );
          headers = {
            ...encHeaders,
            'X-Dimo-Protocol-Version': PROTOCOL_VERSION,
          };
          if (typeof resolvedBody === 'string') {
            body = await encryptRequestBody(activeSession, resolvedBody);
          }
        } else {
          headers = {
            Authorization: `Bearer ${this.token}`,
            'Content-Type': 'application/json',
            'X-Dimo-Protocol-Version': PROTOCOL_VERSION,
          };
        }
        const candidate = await fetch(`${this.baseUrl}${path}`, {
          ...init,
          body,
          signal: controller.signal,
          headers,
        });
        if (candidate.status === 412 && attempt === 0 && activeSession) {
          this.e2eeSession = undefined;
          continue;
        }
        response = candidate;
        break;
      }
    } catch (err) {
      if (timedOut) {
        throw new WebTransportError(
          `Dimo Server request timed out after ${effectiveTimeoutMs}ms`,
          'request_timeout',
          true
        );
      }
      throw err;
    } finally {
      if (timeoutTimer !== undefined) {
        clearTimeout(timeoutTimer);
      }
      if (externalSignal && onExternalAbort) {
        externalSignal.removeEventListener('abort', onExternalAbort);
      }
    }

    if (!response) {
      throw new WebTransportError(
        'Dimo Server E2EE session re-key failed',
        'e2ee_rekey_failed',
        true
      );
    }

    const respE2eeHeader = response.headers?.get(HEADER_E2EE)?.toLowerCase();
    if (
      activeSession &&
      (respE2eeHeader === 'v1' || respE2eeHeader === 'v2')
    ) {
      const respIncarnation = response.headers?.get('x-dimo-incarnation');
      const decryptedText = await decryptResponseBodyText(
        activeSession,
        response
      );
      const decryptedHeaders: Record<string, string> = {
        'Content-Type': 'application/json',
      };
      if (respIncarnation) {
        decryptedHeaders['x-dimo-incarnation'] = respIncarnation;
      }
      response = new Response(decryptedText, {
        status: response.status,
        statusText: response.statusText,
        headers: decryptedHeaders,
      });
    }

    if (!response.ok) {
      let envelope: ErrorEnvelope = {};
      try {
        envelope = (await response.json()) as ErrorEnvelope;
      } catch {
        // Preserve a stable local error even if an intermediary returned HTML.
      }
      const err = new WebTransportError(
        envelope.message ?? `Dimo Server returned HTTP ${response.status}`,
        envelope.code ?? 'remote_http_error',
        envelope.retryable ?? false,
        envelope.operation_id,
        response.status,
        envelope.details
      );
      if (response.status === 401 || err.code === 'unauthorized') {
        this.onAuthError?.(err);
      }
      throw err;
    }
    return { response, session: activeSession };
  }


  private async acquireWsAuthSubprotocol(
    initialSession: WebE2eeSession | null
  ): Promise<{ session: WebE2eeSession | null; authSubprotocol: string }> {
    return acquireWsAuthSubprotocolWithContext(
      {
        issueWsTicketFn: this.issueWsTicketFn,
        wsTicketUnsupported: this.wsTicketUnsupported,
        setWsTicketUnsupported: (value) => {
          this.wsTicketUnsupported = value;
        },
        token: this.token,
        e2eeSession: this.e2eeSession,
        requestTimeoutMs: this.requestTimeoutMs,
        requestInternal: (path, init, timeoutMs) =>
          this.requestInternal(path, init, timeoutMs),
      },
      initialSession
    );
  }

  private isNonRetryableWsSetupError(err: unknown): boolean {
    return isNonRetryableWsSetupError(err);
  }

  private connectSocket(): void {
    if (this.destroyed || this.subscriptions.size === 0) {
      return;
    }
    if (this.socket) {
      const closingState = WebSocket.CLOSING ?? 2;
      const closedState = WebSocket.CLOSED ?? 3;
      if (
        this.socket.readyState === closingState ||
        this.socket.readyState === closedState
      ) {
        this.detachAndClearSocket(this.socket, false);
      } else {
        return;
      }
    }
    if (this.isE2eeMandatoryFor(this.baseUrl) && !hasSubtleCrypto()) {
      return;
    }
    this.attachLifecycleListeners();
    void this.reconnectConvergence.converge((generation) =>
      this.establishSocket(generation)
    );
  }

  private async establishSocket(generation: number): Promise<void> {
    try {
      let session: WebE2eeSession | null = null;
      if (this.shouldAttemptE2eeFor(this.baseUrl)) {
        session = await this.ensureE2eeSession();
      }
      if (this.isE2eeMandatoryFor(this.baseUrl) && !session) {
        throw new WebTransportError(
          'E2EE session required; refusing plaintext WebSocket',
          'e2ee_required',
          false
        );
      }
      if (
        this.destroyed ||
        !this.reconnectConvergence.isCurrent(generation) ||
        this.subscriptions.size === 0
      ) {
        return;
      }

      const { session: activeSession, authSubprotocol } =
        await this.acquireWsAuthSubprotocol(session);

      if (
        this.destroyed ||
        !this.reconnectConvergence.isCurrent(generation) ||
        this.subscriptions.size === 0
      ) {
        return;
      }
      if (this.isE2eeMandatoryFor(this.baseUrl) && !activeSession) {
        throw new WebTransportError(
          'E2EE session required; refusing plaintext WebSocket',
          'e2ee_required',
          false
        );
      }

      this.openSocketWithSession(activeSession, authSubprotocol, generation);
    } catch (err) {
      if (!this.reconnectConvergence.isCurrent(generation)) {
        return;
      }
      if (this.destroyed || this.subscriptions.size === 0) {
        return;
      }
      if (this.isNonRetryableWsSetupError(err)) {
        return;
      }
      this.handleWsFailure();
    }
  }

  private openSocketWithSession(
    session: WebE2eeSession | null,
    authSubprotocol: string,
    generation: number
  ): void {
    if (
      this.destroyed ||
      this.socket ||
      this.subscriptions.size === 0 ||
      !this.reconnectConvergence.isCurrent(generation)
    ) {
      return;
    }
    const protocols = ['dimo.v1', authSubprotocol];
    if (session) {
      protocols.push(wsE2eeSubprotocol(session));
    }
    const socket = new WebSocket(this.webSocketUrl(), protocols);
    this.socket = socket;
    this.socketE2eeSession = session ?? undefined;
    this.wsSendChain = Promise.resolve();
    this.wsRecvChain = Promise.resolve();
    let opened = false;
    this.attachLifecycleListeners();
    socket.onopen = () => {
      if (
        this.socket !== socket ||
        this.destroyed ||
        !this.reconnectConvergence.isCurrent(generation)
      ) {
        return;
      }
      const isReconnect = this.hasOpenedSocketOnce;
      this.hasOpenedSocketOnce = true;
      opened = true;
      this.reconnectAttempts = 0;
      this.consecutiveWsFailures = 0;
      this.awaitingPong = false;
      this.onActivity?.();
      this.startKeepalive();
      for (const [subscriptionId, subscription] of Array.from(
        this.subscriptions.entries()
      )) {
        // Process-scoped streams restart their HostEventBus sequence from zero.
        if (
          subscription.request.resource === 'host_event' ||
          subscription.request.resource === 'patch_stream'
        ) {
          subscription.cursor = 0n;
          if (isReconnect && subscription.request.resource === 'patch_stream') {
            const enqueued = subscription.queue.push({
              sequence: 0n,
              kind: STREAM_RECONNECT_EVENT_KIND,
              payload: null,
            });
            if (!enqueued) {
              this.subscriptions.delete(subscriptionId);
              continue;
            }
          }
        }
        this.sendAttach(subscription);
      }
      if (isReconnect) {
        this.notifyReconnected(generation);
      }
    };
    socket.onmessage = (message) => {
      if (
        this.socket !== socket ||
        this.destroyed ||
        !this.reconnectConvergence.isCurrent(generation)
      ) {
        return;
      }
      this.onActivity?.();
      const raw = typeof message.data === 'string' ? message.data : '';
      if (!raw) return;
      if (session) {
        this.wsRecvChain = this.wsRecvChain
          .then(async () => {
            if (
              this.socket !== socket ||
              this.destroyed ||
              !this.reconnectConvergence.isCurrent(generation)
            ) {
              return;
            }
            const plain = await decryptWsFrame(session, raw);
            if (
              this.socket !== socket ||
              this.destroyed ||
              !this.reconnectConvergence.isCurrent(generation)
            ) {
              return;
            }
            this.handleServerMessage(JSON.parse(plain) as WireServerMessage);
          })
          .catch(() => {
            // Ignore malformed or undecryptable frames while keeping chain alive.
          });
        return;
      }
      try {
        this.handleServerMessage(JSON.parse(raw) as WireServerMessage);
      } catch {
        // Unknown or malformed frames are ignored without damaging siblings.
      }
    };
    socket.onerror = () => {
      if (!this.reconnectConvergence.isCurrent(generation)) {
        return;
      }
      this.handleBrokenSocket(socket, !opened);
    };
    socket.onclose = () => {
      if (this.socket !== socket) {
        return;
      }
      const failedSession = this.socketE2eeSession;
      this.stopKeepalive();
      this.socket = undefined;
      this.socketE2eeSession = undefined;
      // If an E2EE socket failed to open (e.g. HTTP 412 after Host restart) or
      // dropped while carrying a cached session, force a fresh handshake next time.
      if (failedSession && (!opened || this.e2eeSession === failedSession)) {
        this.e2eeSession = undefined;
      }
      if (
        !this.destroyed &&
        this.subscriptions.size > 0 &&
        this.reconnectConvergence.isCurrent(generation)
      ) {
        this.handleWsFailure();
      }
    };
  }

  private sendAttach(subscription: ActiveSubscription): void {
    this.safeSend(
      this.socket,
      JSON.stringify({
        type: 'attach',
        request: {
          ...subscription.request,
          after_sequence: sequenceToWire(subscription.cursor),
        },
      })
    );
  }

  private handleServerMessage(message: WireServerMessage): void {
    if (message.type === 'pong') {
      this.awaitingPong = false;
      return;
    }
    if (message.type === 'error') {
      const envelope =
        typeof message.error === 'object' && message.error !== null
          ? (message.error as ErrorEnvelope)
          : undefined;
      const err = new WebTransportError(
        envelope?.message ?? 'Subscription stream failed',
        envelope?.code ?? 'subscription_error',
        envelope?.retryable ?? false,
        envelope?.operation_id,
        undefined,
        envelope?.details
      );
      if (err.code === 'unauthorized') {
        this.onAuthError?.(err);
      }
      if (!message.subscription_id) {
        for (const resolve of this.readyResolvers.values()) {
          resolve();
        }
        this.readyResolvers.clear();
        for (const [id, active] of this.subscriptions.entries()) {
          this.subscriptions.delete(id);
          active.queue.error(err);
        }
        return;
      }
      this.resolveReady(message.subscription_id);
      const failed = this.subscriptions.get(message.subscription_id);
      if (!failed) {
        return;
      }
      this.subscriptions.delete(message.subscription_id);
      failed.queue.error(err);
      return;
    }
    this.resolveReady(message.subscription_id);
    const subscription = this.subscriptions.get(message.subscription_id);
    if (!subscription || message.type === 'ready') {
      return;
    }
    if (message.type === 'detached') {
      this.subscriptions.delete(message.subscription_id);
      subscription.queue.error(
        new WebTransportError(
          `Subscription detached: ${message.reason || 'unknown reason'}`,
          'subscription_detached',
          true
        )
      );
      return;
    }
    if (message.type === 'snapshot') {
      const sequence = sequenceFromWire(message.snapshot.through_sequence);
      if (sequence >= subscription.cursor) {
        subscription.cursor = sequence;
        if (
          !subscription.queue.push({
            sequence,
            kind: 'subscription_snapshot',
            payload: message.snapshot.payload,
          })
        ) {
          this.detachOverflowedSubscription(message.subscription_id);
        }
      }
      return;
    }
    if (message.type === 'live') {
      const sequence = sequenceFromWire(message.high_water_mark);
      if (sequence > subscription.cursor) {
        subscription.cursor = sequence;
      }
      return;
    }
    const sequence = sequenceFromWire(message.event.sequence);
    if (sequence <= subscription.cursor) {
      return;
    }
    subscription.cursor = sequence;
    if (!subscription.queue.push({ ...message.event, sequence })) {
      this.detachOverflowedSubscription(message.subscription_id);
    }
  }

  private detachOverflowedSubscription(subscriptionId: string): void {
    this.subscriptions.delete(subscriptionId);
    this.safeSend(
      this.socket,
      JSON.stringify({
        type: 'detach',
        subscription_id: subscriptionId,
      })
    );
  }


  private async listenHostEvent<T>(
    channel: string,
    handler: (payload: T) => void
  ): Promise<() => void> {
    return listenHostEventWithContext(
      {
        isDestroyed: () => this.destroyed,
        isSocketOpen: () => this.socket?.readyState === WebSocket.OPEN,
        readyResolvers: this.readyResolvers,
        resolveReady: (subscriptionId) => this.resolveReady(subscriptionId),
        subscribe: (request) => this.subscribe(request),
        channels: this.hostEventChannels,
      },
      channel,
      handler
    );
  }


  private startKeepalive(): void {
    this.stopKeepalive();
    this.pingTimer = setInterval(() => {
      const socket = this.socket;
      if (!socket) {
        return;
      }
      const closingState = WebSocket.CLOSING ?? 2;
      const closedState = WebSocket.CLOSED ?? 3;
      if (
        socket.readyState === closingState ||
        socket.readyState === closedState
      ) {
        this.handleBrokenSocket(socket);
        return;
      }
      if (socket.readyState !== WebSocket.OPEN) {
        return;
      }
      if (this.awaitingPong) {
        this.handleBrokenSocket(socket);
        return;
      }
      this.awaitingPong = true;
      this.safeSend(socket, JSON.stringify({ type: 'ping' }));
    }, WEB_SOCKET_KEEPALIVE_MS);
  }

  private stopKeepalive(): void {
    if (!this.pingTimer) {
      return;
    }
    clearInterval(this.pingTimer);
    this.pingTimer = undefined;
    this.awaitingPong = false;
  }

  private attachLifecycleListeners(): void {
    if (this.visibilityListener || typeof document === 'undefined') {
      return;
    }
    this.visibilityListener = () => {
      if (document.visibilityState === 'visible') {
        this.probeOrReconnect(false);
      }
    };
    this.onlineListener = () => this.probeOrReconnect(true);
    document.addEventListener('visibilitychange', this.visibilityListener);
    window.addEventListener('online', this.onlineListener);
  }

  private detachLifecycleListeners(): void {
    if (this.visibilityListener) {
      document.removeEventListener('visibilitychange', this.visibilityListener);
      this.visibilityListener = undefined;
    }
    if (this.onlineListener) {
      window.removeEventListener('online', this.onlineListener);
      this.onlineListener = undefined;
    }
  }

  private probeOrReconnect(fromOnlineEvent = false): void {
    if (this.destroyed || this.subscriptions.size === 0) {
      return;
    }
    let socket = this.socket;
    if (socket?.readyState === WebSocket.OPEN) {
      // Restart the keepalive interval before marking awaitingPong so an
      // imminent timer tick cannot mistake this fresh probe for a missed pong.
      this.startKeepalive();
      this.awaitingPong = true;
      this.safeSend(socket, JSON.stringify({ type: 'ping' }));
      return;
    }
    if (
      socket &&
      (socket.readyState === (WebSocket.CLOSING ?? 2) ||
        socket.readyState === (WebSocket.CLOSED ?? 3))
    ) {
      this.detachAndClearSocket(socket, false);
      socket = undefined;
    }
    if (!socket) {
      if (this.reconnectTimer) {
        clearTimeout(this.reconnectTimer);
        this.reconnectTimer = undefined;
      }
      if (fromOnlineEvent && this.hasFailoverCandidates()) {
        void this.attemptRouteFailover();
        return;
      }
      this.connectSocket();
    }
  }

  private handleWsFailure(): void {
    if (this.destroyed || this.subscriptions.size === 0) {
      return;
    }
    this.consecutiveWsFailures += 1;
    if (this.consecutiveWsFailures >= 2 && this.hasFailoverCandidates()) {
      void this.attemptRouteFailover();
      return;
    }
    this.scheduleReconnect();
  }

  private attemptRouteFailover(): Promise<void> {
    if (this.failoverPromise) {
      return this.failoverPromise;
    }
    if (this.destroyed || !this.hasFailoverCandidates()) {
      return Promise.resolve();
    }
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = undefined;
    }
    const generation = this.reconnectConvergence.invalidate();
    const candidates = this.endpoints.slice();

    const run = (async () => {
      try {
        const winner = await selectBestEndpoint(candidates, {
          expectedHostId: this.hostId,
          expectedHostPubkey: this.hostIdentityPubkey,
          securityFloor: this.securityFloor,
        });
        if (this.destroyed || !this.reconnectConvergence.isCurrent(generation)) {
          return;
        }
        if (!winner) {
          if (this.subscriptions.size > 0) {
            this.scheduleReconnect();
          }
          return;
        }
        const previousBaseUrl = this.baseUrl;
        const nextBaseUrl = normalizeRemoteOrigin(winner.origin);
        this.baseUrl = nextBaseUrl;
        this.e2eeSession = undefined;
        this.e2eeHandshakePromise = undefined;
        this.e2eeUnsupported = false;
        this.wsTicketUnsupported = false;
        this.socketE2eeSession = undefined;
        this.capabilitiesCache = undefined;
        this.capabilitiesPromise = undefined;
        this.consecutiveWsFailures = 0;
        this.reconnectAttempts = 0;

        if (this.shouldAttemptE2eeFor(nextBaseUrl)) {
          try {
            await this.ensureE2eeSession(true);
          } catch (e2eeErr) {
            if (this.isNonRetryableWsSetupError(e2eeErr)) {
              this.baseUrl = previousBaseUrl;
            }
            throw e2eeErr;
          }
        }
        if (this.destroyed || !this.reconnectConvergence.isCurrent(generation)) {
          return;
        }

        const matchedEndpoint = this.endpoints.find(
          (ep) => ep.origin === nextBaseUrl
        );
        const routeKind = classifyRouteKind(nextBaseUrl, matchedEndpoint?.kind);
        if (nextBaseUrl !== previousBaseUrl) {
          this.onRouteChange?.({ baseUrl: nextBaseUrl, routeKind });
        }
        if (!this.destroyed && this.subscriptions.size > 0) {
          this.connectSocket();
        }
      } catch (err) {
        if (this.destroyed || !this.reconnectConvergence.isCurrent(generation)) {
          return;
        }
        if (this.isNonRetryableWsSetupError(err)) {
          return;
        }
        if (this.subscriptions.size > 0) {
          this.scheduleReconnect();
        }
      }
    })().finally(() => {
      if (this.failoverPromise === run) {
        this.failoverPromise = undefined;
      }
    });

    this.failoverPromise = run;
    return run;
  }

  private scheduleReconnect(): void {
    if (this.reconnectTimer) {
      return;
    }
    const baseDelay = Math.min(250 * 2 ** this.reconnectAttempts, 8_000);
    const delay = applyBackoffJitter(baseDelay);
    this.reconnectAttempts += 1;
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = undefined;
      this.connectSocket();
    }, delay);
  }

  private safeSend(socket: WebSocket | undefined, payload: string): boolean {
    if (!socket || socket.readyState !== WebSocket.OPEN) {
      return false;
    }
    const e2ee = socket === this.socket ? this.socketE2eeSession : undefined;
    if (e2ee) {
      this.wsSendChain = this.wsSendChain
        .then(async () => {
          if (this.socket !== socket || socket.readyState !== WebSocket.OPEN) {
            return;
          }
          const wire = await encryptWsFrame(e2ee, payload);
          if (this.socket === socket && socket.readyState === WebSocket.OPEN) {
            socket.send(wire);
          }
        })
        .catch(() => {
          this.handleBrokenSocket(socket);
        });
      return true;
    }
    try {
      socket.send(payload);
      return true;
    } catch {
      this.handleBrokenSocket(socket);
      return false;
    }
  }

  private detachAndClearSocket(
    socket: WebSocket,
    failedBeforeOpen: boolean
  ): boolean {
    if (this.socket !== socket) {
      try {
        socket.close();
      } catch {
        // Ignore secondary close errors on a stale socket.
      }
      return false;
    }
    const failedSession = this.socketE2eeSession;
    this.stopKeepalive();
    this.socket = undefined;
    this.socketE2eeSession = undefined;
    if (
      failedSession &&
      (failedBeforeOpen || this.e2eeSession === failedSession)
    ) {
      this.e2eeSession = undefined;
    }
    this.detachSocketHandlers(socket);
    try {
      socket.close();
    } catch {
      // Ignore secondary close errors on a broken socket.
    }
    return true;
  }

  private handleBrokenSocket(
    socket: WebSocket,
    failedBeforeOpen = false
  ): void {
    if (!this.detachAndClearSocket(socket, failedBeforeOpen)) {
      return;
    }
    if (!this.destroyed && this.subscriptions.size > 0) {
      this.handleWsFailure();
    }
  }

  private detachSocketHandlers(socket: WebSocket): void {
    socket.onopen = null;
    socket.onmessage = null;
    socket.onclose = null;
    socket.onerror = null;
  }

  private webSocketUrl(): string {
    return `${this.baseUrl.replace(/^http/, 'ws')}/api/v1/ws`;
  }
}

