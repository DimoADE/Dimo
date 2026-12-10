import {
  DESKTOP_SHELL_COMMANDS,
  HOST_COMMANDS,
  HOST_EVENT_CHANNELS,
} from 'shared/hostCommands';

import {
  getDesktopShell,
  hasElectronDesktopRuntime,
  type ElectronBackendConnectionInfo,
  type ElectronHostRpcBridge,
  type ElectronSidecarStatus,
} from '@/lib/desktopShell';
import { randomUUID } from '@/utils/randomUUID';

import type {
  BackendTransport,
  CreateDevicePairingRequest,
  DevicePairingChallenge,
  RemoteEvent,
  ServerCapabilities,
  SubscriptionRequest,
} from './backendTransport';
import {
  MAX_CONCURRENT_PLUGIN_CALLS,
  WebTransport,
  WebTransportError,
} from './webTransport';

export const READY_WAIT_TIMEOUT_MS = 30_000;

const SLOW_ISOLATED_COMMANDS = new Set([
  'plugin_invoke_contribution',
  'plugin_command_invoke',
  'conversation_ensure_session_controls',
  'conversation_rebind_session',
]);

const HOST_COMMAND_SET = new Set<string>(HOST_COMMANDS);
const DESKTOP_SHELL_COMMAND_SET = new Set<string>(DESKTOP_SHELL_COMMANDS);
const SIDECAR_READY_EVENT = 'sidecar-ready';
const SIDECAR_EXITED_EVENT = 'sidecar-exited';
const SIDECAR_RESTARTED_EVENT = 'sidecar-restarted';
const SHELL_ONLY_EVENTS = new Set<string>([
  'desktop-toast',
  'desktop-toast-activated',
  'desktop-open-file',
  'dimo://modelrouter-import',
  SIDECAR_READY_EVENT,
  SIDECAR_EXITED_EVENT,
  SIDECAR_RESTARTED_EVENT,
  'system-power-resumed',
]);
const DUAL_BUS_EVENTS = new Set<string>(['theme-changed']);

type ElectronDesktopBridgeWithGetBackend = NonNullable<
  Window['dimoDesktop']
> & {
  getBackend?: () => ElectronBackendConnectionInfo | undefined;
};

type SidecarRestartedEventPayload = {
  backend?: Partial<ElectronBackendConnectionInfo> | null;
  attempt?: number;
};

type SidecarExitedEventPayload = {
  willRestart?: boolean;
  code?: number | null;
  signal?: string | null;
  attempt?: number;
  maxAttempts?: number;
  exhausted?: boolean;
};

export interface SidecarStatusSnapshot {
  status: ElectronSidecarStatus;
  willRestart?: boolean;
  code?: number | null;
  signal?: string | null;
  attempt?: number;
  maxAttempts?: number;
  exhausted?: boolean;
}

function isValidBackendConnectionInfo(
  candidate: unknown
): candidate is ElectronBackendConnectionInfo {
  if (!candidate || typeof candidate !== 'object') {
    return false;
  }
  const record = candidate as Partial<ElectronBackendConnectionInfo>;
  return (
    typeof record.baseUrl === 'string' &&
    record.baseUrl.length > 0 &&
    typeof record.token === 'string' &&
    record.token.length > 0
  );
}

function readCurrentElectronBackend():
  | ElectronBackendConnectionInfo
  | undefined {
  if (typeof window === 'undefined' || !window.dimoDesktop) {
    return undefined;
  }
  const desktop = window.dimoDesktop as ElectronDesktopBridgeWithGetBackend;
  const candidate =
    typeof desktop.getBackend === 'function'
      ? desktop.getBackend()
      : desktop.backend;
  return isValidBackendConnectionInfo(candidate) ? candidate : undefined;
}

function isElectronSidecarStarting(): boolean {
  if (typeof window === 'undefined' || !window.dimoDesktop) {
    return false;
  }
  const desktop = window.dimoDesktop;
  const status =
    typeof desktop.getSidecarStatus === 'function'
      ? desktop.getSidecarStatus()
      : desktop.sidecarStatus;
  return status === 'starting' || status === 'restarting';
}

function extractBackendFromRestartPayload(
  payload: unknown
): ElectronBackendConnectionInfo | undefined {
  if (payload && typeof payload === 'object') {
    const candidate =
      'backend' in payload
        ? (payload as SidecarRestartedEventPayload).backend
        : payload;
    if (isValidBackendConnectionInfo(candidate)) {
      return {
        baseUrl: candidate.baseUrl,
        token: candidate.token,
        ...(typeof candidate.dataDir === 'string'
          ? { dataDir: candidate.dataDir }
          : {}),
      };
    }
  }
  return readCurrentElectronBackend();
}

function isServerHostEvent(event: string): boolean {
  if (SHELL_ONLY_EVENTS.has(event)) {
    return false;
  }
  return HOST_EVENT_CHANNELS.some(
    (channel) =>
      event === channel.prefix || event.startsWith(`${channel.prefix}:`)
  );
}

function normalizeElectronCapabilities(
  serverCaps: ServerCapabilities
): ServerCapabilities {
  const capabilities = serverCaps.capabilities.includes('desktop.electron')
    ? serverCaps.capabilities
    : [...serverCaps.capabilities, 'desktop.electron'];
  return {
    ...serverCaps,
    capabilities,
  };
}

function readCachedElectronCapabilities(): ServerCapabilities | null {
  if (typeof window === 'undefined' || !window.dimoDesktop) {
    return null;
  }
  const cached = window.dimoDesktop.getCachedCapabilities?.();
  if (!cached || !Array.isArray(cached.capabilities)) {
    return null;
  }
  return normalizeElectronCapabilities(cached as ServerCapabilities);
}

function readElectronHostRpc(): ElectronHostRpcBridge | undefined {
  if (typeof window === 'undefined' || !window.dimoDesktop) {
    return undefined;
  }
  const hostRpc = window.dimoDesktop.hostRpc;
  if (!hostRpc || typeof hostRpc.call !== 'function') {
    return undefined;
  }
  return hostRpc;
}

export interface ElectronTransportOptions {
  backend?: ElectronBackendConnectionInfo | null;
  webTransport?: WebTransport;
  shell?: ReturnType<typeof getDesktopShell>;
  onReconfigure?: (backend: ElectronBackendConnectionInfo) => void;
  readyTimeoutMs?: number;
}

/**
 * Local desktop transport for the Electron shell.
 *
 * - `HOST_COMMANDS` and `capabilities` go through Electron Main's whitelisted
 *   IPC proxy (`window.dimoDesktop.hostRpc`) over Node.js's connection pool so
 *   long-running commands can never exhaust Chromium's 6-connection HTTP/1.1
 *   origin limit shared across main + settings windows.
 * - Durable/patch/host-event WebSocket subscriptions go directly to the
 *   co-spawned `dimo-server --desktop` process via `WebTransport`.
 * - `DESKTOP_SHELL_COMMANDS` go through `window.dimoDesktop.invoke`, which
 *   handles native GUI operations in Electron Main immediately and proxies
 *   migrated desktop business commands to `dimo-server /api/v1/desktop/invoke/*`.
 */
export class ElectronTransport implements BackendTransport {
  readonly environment = 'desktop' as const;
  private web: WebTransport | null;
  private readonly usesCustomWebTransport: boolean;
  private readonly shellOverride?: ReturnType<typeof getDesktopShell>;
  private readonly onReconfigure?: (
    backend: ElectronBackendConnectionInfo
  ) => void;
  private readonly readyTimeoutMs: number;
  private capabilitiesCache: ServerCapabilities | null = null;
  private capabilitiesPromise: Promise<ServerCapabilities> | null = null;
  private readonly activeProxyRequestIds = new Set<string>();
  private activePluginCalls = 0;
  private readonly pluginCallWaiters: Array<{
    resolve: () => void;
    reject: (error: unknown) => void;
  }> = [];
  private destroyed = false;
  private sidecarPermanentlyExited = false;
  private sidecarStatus: SidecarStatusSnapshot;
  private readonly sidecarStatusListeners = new Set<
    (snapshot: SidecarStatusSnapshot) => void
  >();
  private readonly unlistenSidecarEvents: Array<() => void> = [];
  private readonly readyWaiters: Array<{
    resolve: (web: WebTransport) => void;
    reject: (error: Error) => void;
    timer: ReturnType<typeof setTimeout>;
  }> = [];

  constructor(options: ElectronTransportOptions = {}) {
    this.usesCustomWebTransport = Boolean(options.webTransport);
    this.readyTimeoutMs =
      typeof options.readyTimeoutMs === 'number' &&
      Number.isFinite(options.readyTimeoutMs) &&
      options.readyTimeoutMs > 0
        ? options.readyTimeoutMs
        : READY_WAIT_TIMEOUT_MS;
    if (options.webTransport) {
      this.web = options.webTransport;
    } else if (isValidBackendConnectionInfo(options.backend)) {
      this.web = new WebTransport({
        baseUrl: options.backend.baseUrl,
        token: options.backend.token,
      });
    } else {
      const liveBackend = readCurrentElectronBackend();
      this.web = liveBackend
        ? new WebTransport({
            baseUrl: liveBackend.baseUrl,
            token: liveBackend.token,
          })
        : null;
    }
    const initialStatus: ElectronSidecarStatus =
      typeof window !== 'undefined' && window.dimoDesktop
        ? (typeof window.dimoDesktop.getSidecarStatus === 'function'
            ? window.dimoDesktop.getSidecarStatus()
            : window.dimoDesktop.sidecarStatus) ??
          (this.web ? 'running' : 'stopped')
        : this.web
          ? 'running'
          : 'stopped';
    this.sidecarStatus = { status: initialStatus };
    this.shellOverride = options.shell;
    this.onReconfigure = options.onReconfigure;
    this.subscribeToSidecarLifecycle();
  }

  private emitSidecarStatus(next: SidecarStatusSnapshot): void {
    this.sidecarStatus = next;
    for (const listener of Array.from(this.sidecarStatusListeners)) {
      try {
        listener(next);
      } catch {
        // Isolate subscriber errors so all status listeners still receive updates.
      }
    }
  }

  getSidecarStatus(): SidecarStatusSnapshot {
    return this.sidecarStatus;
  }

  onSidecarStatusChange(
    listener: (snapshot: SidecarStatusSnapshot) => void
  ): () => void {
    this.sidecarStatusListeners.add(listener);
    return () => {
      this.sidecarStatusListeners.delete(listener);
    };
  }

  async restartSidecar(): Promise<ElectronBackendConnectionInfo> {
    if (this.destroyed) {
      throw new WebTransportError(
        'transport destroyed',
        'transport_closed',
        true
      );
    }
    const restartFn =
      typeof window !== 'undefined'
        ? window.dimoDesktop?.restartSidecar
        : undefined;
    if (typeof restartFn !== 'function') {
      throw new WebTransportError(
        'Sidecar manual restart is unavailable in this runtime',
        'sidecar_unavailable',
        false
      );
    }
    this.emitSidecarStatus({ status: 'restarting', willRestart: true });
    try {
      const backend = await restartFn();
      if (!this.destroyed && isValidBackendConnectionInfo(backend)) {
        this.applyBackend(backend);
        this.emitSidecarStatus({ status: 'running' });
      }
      return backend;
    } catch (error) {
      if (!this.destroyed) {
        this.emitSidecarStatus({
          status: this.web ? 'running' : 'stopped',
          willRestart: false,
          exhausted: !this.web,
        });
      }
      throw error;
    }
  }

  private acquirePluginCallSlot(): Promise<void> {
    if (this.destroyed) {
      return Promise.reject(
        new WebTransportError('transport destroyed', 'transport_closed', true)
      );
    }
    if (this.sidecarPermanentlyExited) {
      return Promise.reject(
        new WebTransportError(
          'dimo-server sidecar exited permanently',
          'sidecar_exited',
          false
        )
      );
    }
    if (this.activePluginCalls < MAX_CONCURRENT_PLUGIN_CALLS) {
      this.activePluginCalls += 1;
      return Promise.resolve();
    }
    return new Promise<void>((resolve, reject) => {
      this.pluginCallWaiters.push({ resolve, reject });
    });
  }

  private releasePluginCallSlot(): void {
    const next = this.pluginCallWaiters.shift();
    if (next) {
      next.resolve();
      return;
    }
    this.activePluginCalls = Math.max(0, this.activePluginCalls - 1);
  }

  private rejectPluginCallWaiters(error: Error): void {
    const waiters = this.pluginCallWaiters.splice(
      0,
      this.pluginCallWaiters.length
    );
    for (const waiter of waiters) {
      waiter.reject(error);
    }
  }

  private cancelActiveProxyRequests(): void {
    const hostRpc = !this.usesCustomWebTransport
      ? readElectronHostRpc()
      : undefined;
    if (hostRpc?.cancel && this.activeProxyRequestIds.size > 0) {
      for (const requestId of Array.from(this.activeProxyRequestIds)) {
        hostRpc.cancel(requestId);
      }
    }
    this.activeProxyRequestIds.clear();
  }

  private registerSidecarEvent(
    event: string,
    handler: (payload: unknown) => void,
    afterAttached?: () => void
  ): void {
    const shell = this.getShell();
    const listenPromise = shell?.events?.listen?.<unknown>(event, handler);
    if (!listenPromise) {
      return;
    }
    void listenPromise
      .then((unlisten) => {
        if (this.destroyed) {
          unlisten();
        } else {
          this.unlistenSidecarEvents.push(unlisten);
          afterAttached?.();
        }
      })
      .catch(() => {
        // Ignore listener setup failures in non-Electron test environments.
      });
  }

  private subscribeToSidecarLifecycle(): void {
    const handleBackendUpdate = (payload: unknown) => {
      if (this.destroyed) {
        return;
      }
      const nextBackend = extractBackendFromRestartPayload(payload);
      if (!nextBackend) {
        return;
      }
      this.applyBackend(nextBackend);
      this.emitSidecarStatus({ status: 'running' });
    };

    this.registerSidecarEvent(SIDECAR_READY_EVENT, handleBackendUpdate, () => {
      if (!this.web && !this.destroyed && !this.sidecarPermanentlyExited) {
        const liveBackend = readCurrentElectronBackend();
        if (liveBackend) {
          this.applyBackend(liveBackend);
          this.emitSidecarStatus({ status: 'running' });
        }
      }
    });
    this.registerSidecarEvent(SIDECAR_RESTARTED_EVENT, handleBackendUpdate);
    this.registerSidecarEvent(SIDECAR_EXITED_EVENT, (payload) => {
      if (this.destroyed) {
        return;
      }
      const exitInfo = (payload ?? {}) as SidecarExitedEventPayload;
      const willRestart = Boolean(exitInfo.willRestart);
      if (willRestart) {
        this.emitSidecarStatus({
          status: 'restarting',
          willRestart: true,
          code: exitInfo.code,
          signal: exitInfo.signal,
          attempt: exitInfo.attempt,
          maxAttempts: exitInfo.maxAttempts,
        });
        return;
      }
      const hadWeb = this.web !== null;
      this.sidecarPermanentlyExited = true;
      this.capabilitiesCache = null;
      this.capabilitiesPromise = null;
      this.cancelActiveProxyRequests();
      const exitError = new WebTransportError(
        hadWeb
          ? 'dimo-server sidecar exited permanently'
          : 'dimo-server sidecar exited before becoming ready',
        'sidecar_exited',
        false
      );
      this.rejectPluginCallWaiters(exitError);
      if (this.web) {
        const existingWeb = this.web;
        this.web = null;
        existingWeb.destroy();
      }
      this.rejectReadyWaiters(exitError);
      this.emitSidecarStatus({
        status: 'stopped',
        willRestart: false,
        code: exitInfo.code,
        signal: exitInfo.signal,
        attempt: exitInfo.attempt,
        maxAttempts: exitInfo.maxAttempts,
        exhausted: exitInfo.exhausted ?? true,
      });
    });
  }

  private resolveReadyWaiters(web: WebTransport): void {
    const waiters = this.readyWaiters.splice(0, this.readyWaiters.length);
    for (const waiter of waiters) {
      clearTimeout(waiter.timer);
      waiter.resolve(web);
    }
  }

  private rejectReadyWaiters(error: Error): void {
    const waiters = this.readyWaiters.splice(0, this.readyWaiters.length);
    for (const waiter of waiters) {
      clearTimeout(waiter.timer);
      waiter.reject(error);
    }
  }

  private applyBackend(backend: ElectronBackendConnectionInfo): WebTransport {
    this.sidecarPermanentlyExited = false;
    if (!this.web) {
      const created = new WebTransport({
        baseUrl: backend.baseUrl,
        token: backend.token,
      });
      this.web = created;
      this.onReconfigure?.(backend);
      this.resolveReadyWaiters(created);
      return created;
    }
    this.reconfigure(backend);
    return this.web;
  }

  private ensureWebTransport(): Promise<WebTransport> {
    if (this.web) {
      return Promise.resolve(this.web);
    }
    if (this.destroyed) {
      return Promise.reject(
        new Error('ElectronTransport was destroyed before sidecar became ready')
      );
    }
    if (this.sidecarPermanentlyExited) {
      return Promise.reject(
        new WebTransportError(
          'dimo-server sidecar exited permanently',
          'sidecar_exited',
          false
        )
      );
    }
    const liveBackend = readCurrentElectronBackend();
    if (liveBackend) {
      return Promise.resolve(this.applyBackend(liveBackend));
    }
    return new Promise<WebTransport>((resolve, reject) => {
      const waiter: {
        resolve: (web: WebTransport) => void;
        reject: (error: Error) => void;
        timer: ReturnType<typeof setTimeout>;
      } = {
        resolve,
        reject,
        timer: setTimeout(() => {
          const idx = this.readyWaiters.indexOf(waiter);
          if (idx >= 0) {
            this.readyWaiters.splice(idx, 1);
          }
          reject(
            new WebTransportError(
              `Timed out after ${this.readyTimeoutMs}ms waiting for dimo-server sidecar to become ready`,
              'sidecar_timeout',
              true
            )
          );
        }, this.readyTimeoutMs),
      };
      this.readyWaiters.push(waiter);
    });
  }

  reconfigure(backend: ElectronBackendConnectionInfo): void {
    if (this.destroyed) {
      return;
    }
    this.sidecarPermanentlyExited = false;
    this.capabilitiesCache = null;
    this.capabilitiesPromise = null;
    if (!this.web) {
      this.applyBackend(backend);
      return;
    }
    if (typeof this.web.reconfigure === 'function') {
      this.web.reconfigure({
        baseUrl: backend.baseUrl,
        token: backend.token,
      });
    }
    this.onReconfigure?.(backend);
  }

  private getShell() {
    return this.shellOverride ?? getDesktopShell();
  }

  private isServerHostCommand(command: string): boolean {
    return (
      HOST_COMMAND_SET.has(command) || !DESKTOP_SHELL_COMMAND_SET.has(command)
    );
  }

  get origin(): string {
    if (this.web) {
      return this.web.origin;
    }
    if (this.sidecarPermanentlyExited) {
      return '';
    }
    return readCurrentElectronBackend()?.baseUrl ?? '';
  }

  async call(
    command: string,
    args?: Record<string, unknown>,
    options?: { operationId?: string }
  ): Promise<unknown> {
    if (this.isServerHostCommand(command)) {
      const hostRpc = !this.usesCustomWebTransport
        ? readElectronHostRpc()
        : undefined;
      if (hostRpc && HOST_COMMAND_SET.has(command)) {
        if (this.destroyed) {
          throw new WebTransportError(
            'transport destroyed',
            'transport_closed',
            true
          );
        }
        if (this.sidecarPermanentlyExited) {
          throw new WebTransportError(
            'dimo-server sidecar exited permanently',
            'sidecar_exited',
            false
          );
        }
        const isolated = SLOW_ISOLATED_COMMANDS.has(command);
        if (isolated) {
          await this.acquirePluginCallSlot();
        }
        const requestId = randomUUID();
        this.activeProxyRequestIds.add(requestId);
        try {
          const response = await hostRpc.call({
            command,
            args,
            operationId: options?.operationId ?? randomUUID(),
            requestId,
          });
          if (!response.ok) {
            throw new WebTransportError(
              response.message,
              response.code,
              response.retryable,
              response.operationId,
              response.status,
              response.details
            );
          }
          let envelope: { data?: unknown } | null = null;
          try {
            const parsed: unknown = JSON.parse(response.bodyText);
            if (parsed && typeof parsed === 'object') {
              envelope = parsed as { data?: unknown };
            }
          } catch {
            envelope = null;
          }
          if (!envelope || !('data' in envelope)) {
            throw new WebTransportError(
              `Invalid JSON response from host command "${command}"`,
              'invalid_response',
              false,
              undefined,
              response.status
            );
          }
          return envelope.data;
        } finally {
          this.activeProxyRequestIds.delete(requestId);
          if (isolated) {
            this.releasePluginCallSlot();
          }
        }
      }
      const web = await this.ensureWebTransport();
      return web.call(command, args, options);
    }
    return this.getShell().invoke(command, args);
  }

  async requestJson<T>(
    path: string,
    init?: { method?: string; body?: unknown; timeoutMs?: number }
  ): Promise<T> {
    const web = await this.ensureWebTransport();
    return web.requestJson<T>(path, init);
  }

  async stream<T>(
    command: string,
    args: Record<string, unknown>,
    onMessage: (message: unknown) => void
  ): Promise<T> {
    if (this.isServerHostCommand(command)) {
      const web = await this.ensureWebTransport();
      const webStream = (web as BackendTransport).stream;
      if (typeof webStream === 'function') {
        return webStream.call(web, command, args, onMessage) as Promise<T>;
      }
    }
    const result = await this.call(command, args);
    if (result && typeof result === 'object' && 'events' in result) {
      const events = (result as { events?: unknown }).events;
      if (Array.isArray(events)) {
        for (const event of events) {
          onMessage(event);
        }
      }
    }
    return result as T;
  }

  getCachedCapabilities(): ServerCapabilities | null {
    if (this.capabilitiesCache) {
      return this.capabilitiesCache;
    }
    if (!this.usesCustomWebTransport) {
      const cached = readCachedElectronCapabilities();
      if (cached) {
        this.capabilitiesCache = cached;
        return cached;
      }
    }
    const webCached = this.web?.getCachedCapabilities?.();
    if (webCached) {
      const normalized = normalizeElectronCapabilities(webCached);
      this.capabilitiesCache = normalized;
      return normalized;
    }
    return null;
  }

  async capabilities(): Promise<ServerCapabilities> {
    if (this.sidecarPermanentlyExited) {
      throw new WebTransportError(
        'dimo-server sidecar exited permanently',
        'sidecar_exited',
        false
      );
    }
    if (this.capabilitiesCache) {
      return this.capabilitiesCache;
    }
    if (!this.usesCustomWebTransport) {
      const preloaded = readCachedElectronCapabilities();
      if (preloaded) {
        this.capabilitiesCache = preloaded;
        return preloaded;
      }
      if (this.capabilitiesPromise) {
        return this.capabilitiesPromise;
      }
      const hostRpc = readElectronHostRpc();
      if (typeof hostRpc?.capabilities === 'function') {
        const pending = hostRpc
          .capabilities()
          .then((serverCaps) => {
            const normalized = normalizeElectronCapabilities(
              serverCaps as ServerCapabilities
            );
            if (this.capabilitiesPromise === pending) {
              this.capabilitiesCache = normalized;
              this.capabilitiesPromise = null;
            }
            return normalized;
          })
          .catch((error: unknown) => {
            if (this.capabilitiesPromise === pending) {
              this.capabilitiesPromise = null;
            }
            throw error;
          });
        this.capabilitiesPromise = pending;
        return pending;
      }
    }
    const web = await this.ensureWebTransport();
    const serverCaps = await web.capabilities();
    const normalized = normalizeElectronCapabilities(serverCaps);
    this.capabilitiesCache = normalized;
    return normalized;
  }

  createDevicePairing(
    request: CreateDevicePairingRequest
  ): Promise<DevicePairingChallenge> {
    return this.getShell().invoke<DevicePairingChallenge>(
      'create_host_device_pairing',
      { request }
    );
  }

  subscribe(request: SubscriptionRequest): AsyncIterable<RemoteEvent> {
    if (this.web) {
      return this.web.subscribe(request);
    }
    const ensure = () => this.ensureWebTransport();
    return {
      async *[Symbol.asyncIterator]() {
        const web = await ensure();
        yield* web.subscribe(request);
      },
    };
  }

  async listen<T>(
    event: string,
    handler: (payload: T) => void
  ): Promise<() => void> {
    if (DUAL_BUS_EVENTS.has(event)) {
      let unsubscribed = false;
      const unlistenShell = await this.getShell().events.listen<T>(
        event,
        handler
      );
      let unlistenWeb: (() => void) | undefined;
      if (this.web) {
        unlistenWeb = await this.web
          .listen<T>(event, handler)
          .catch(() => undefined);
      } else {
        void this.ensureWebTransport()
          .then(async (web) => {
            if (unsubscribed || this.destroyed) {
              return;
            }
            const detach = await web
              .listen<T>(event, handler)
              .catch(() => undefined);
            if (unsubscribed || this.destroyed) {
              detach?.();
            } else {
              unlistenWeb = detach;
            }
          })
          .catch(() => undefined);
      }
      return () => {
        unsubscribed = true;
        unlistenShell();
        unlistenWeb?.();
      };
    }
    if (isServerHostEvent(event)) {
      const web = await this.ensureWebTransport();
      if (this.destroyed) {
        return () => undefined;
      }
      return web.listen<T>(event, handler);
    }
    return this.getShell().events.listen<T>(event, handler);
  }

  async emit(event: string, payload?: unknown): Promise<void> {
    await this.getShell().events.emit(event, payload);
  }

  artifactPreviewUrl(lease: {
    leaseId: string;
    capabilityToken: string;
    loopbackPort?: number;
  }): string {
    if (this.web) {
      return this.web.artifactPreviewUrl(lease);
    }
    if (this.sidecarPermanentlyExited) {
      throw new WebTransportError(
        'dimo-server sidecar exited permanently',
        'sidecar_exited',
        false
      );
    }
    const liveBackend = readCurrentElectronBackend();
    if (liveBackend) {
      return this.applyBackend(liveBackend).artifactPreviewUrl(lease);
    }
    throw new Error('Electron backend connection is still starting');
  }

  destroy(): void {
    if (this.destroyed) {
      return;
    }
    this.destroyed = true;
    this.capabilitiesCache = null;
    this.capabilitiesPromise = null;
    this.cancelActiveProxyRequests();
    this.rejectPluginCallWaiters(
      new WebTransportError('transport destroyed', 'transport_closed', true)
    );
    this.sidecarStatusListeners.clear();
    const listeners = this.unlistenSidecarEvents.splice(
      0,
      this.unlistenSidecarEvents.length
    );
    for (const unlisten of listeners) {
      unlisten();
    }
    this.rejectReadyWaiters(
      new Error('ElectronTransport was destroyed before sidecar became ready')
    );
    this.web?.destroy();
  }
}

let cachedBackendKey: string | null = null;
let cachedTransport: ElectronTransport | null = null;
let testTransportOverride: ElectronTransport | null = null;
let unloadTeardownAttached = false;

function handleWindowPageHide(event: PageTransitionEvent): void {
  if (event.persisted) {
    return;
  }
  disposeElectronBackendTransport();
}

function attachUnloadTeardown(): void {
  if (unloadTeardownAttached || typeof window === 'undefined') {
    return;
  }
  unloadTeardownAttached = true;
  window.addEventListener('pagehide', handleWindowPageHide);
}

export function disposeElectronBackendTransport(): void {
  if (unloadTeardownAttached && typeof window !== 'undefined') {
    window.removeEventListener('pagehide', handleWindowPageHide);
    unloadTeardownAttached = false;
  }
  cachedTransport?.destroy();
  cachedTransport = null;
  cachedBackendKey = null;
}

export function setElectronBackendTransportForTests(
  transport: ElectronTransport | null
): void {
  testTransportOverride = transport;
}

export function resetElectronBackendTransportForTests(): void {
  testTransportOverride = null;
  disposeElectronBackendTransport();
}

export function getCachedElectronBackendTransport(): ElectronTransport | null {
  return testTransportOverride ?? cachedTransport;
}

export function getElectronBackendTransport(): ElectronTransport {
  if (testTransportOverride) {
    return testTransportOverride;
  }
  if (!hasElectronDesktopRuntime()) {
    throw new Error(
      'Electron backend connection info is unavailable on window.dimoDesktop'
    );
  }
  const backend = readCurrentElectronBackend();
  if (!backend) {
    if (!isElectronSidecarStarting()) {
      throw new Error(
        'Electron backend connection info is unavailable on window.dimoDesktop'
      );
    }
    if (cachedTransport) {
      return cachedTransport;
    }
    cachedBackendKey = null;
    cachedTransport = new ElectronTransport({
      onReconfigure: (nextBackend) => {
        cachedBackendKey = `${nextBackend.baseUrl}|${nextBackend.token}`;
      },
    });
    attachUnloadTeardown();
    return cachedTransport;
  }
  const key = `${backend.baseUrl}|${backend.token}`;
  if (cachedTransport) {
    if (cachedBackendKey !== key) {
      cachedBackendKey = key;
      cachedTransport.reconfigure(backend);
    }
    return cachedTransport;
  }
  cachedBackendKey = key;
  cachedTransport = new ElectronTransport({
    backend,
    onReconfigure: (nextBackend) => {
      cachedBackendKey = `${nextBackend.baseUrl}|${nextBackend.token}`;
    },
  });
  attachUnloadTeardown();
  return cachedTransport;
}
