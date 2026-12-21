import { randomUUID } from 'node:crypto';

import type { ElectronBackendConnectionInfo } from '../shared/ipcContract';

export const REMOTE_HOST_EVENT_CHANNEL = 'dimo://remote-host-event';
export const REMOTE_SUBSCRIPTION_EVENT_CHANNEL =
  'dimo://remote-subscription-event';

const PROTOCOL_VERSION = '1';
const INITIAL_BACKOFF_MS = 250;
const MAX_BACKOFF_MS = 5_000;
const KEEPALIVE_INTERVAL_MS = 25_000;

export interface RemoteHostEventBridgeOptions {
  getConnection: () => ElectronBackendConnectionInfo;
  onRestored?: () => void;
  dispatchToLabels: (
    labels: readonly string[],
    event: string,
    payload: unknown
  ) => void;
  fetchImpl?: typeof fetch;
  WebSocketImpl?: typeof WebSocket;
  random?: () => number;
  logger?: Pick<Console, 'warn'>;
}

type WsServerFrame =
  | { type: 'pong' }
  | { type: 'ready' | 'detached'; subscription_id: string }
  | {
      type: 'error';
      error?: { code?: string; message?: string };
      code?: string;
      message?: string;
      subscription_id?: string | null;
    }
  | {
      type: 'event';
      subscription_id?: string;
      event?: {
        payload?: unknown;
      };
    };

function extractTargetLabels(payload: unknown): string[] {
  if (!payload || typeof payload !== 'object') {
    return [];
  }
  const record = payload as {
    targets?: unknown;
    windowLabel?: unknown;
  };
  const labels = new Set<string>();
  if (Array.isArray(record.targets)) {
    for (const item of record.targets) {
      if (typeof item === 'string' && item.trim().length > 0) {
        labels.add(item);
      }
    }
  }
  if (
    typeof record.windowLabel === 'string' &&
    record.windowLabel.trim().length > 0
  ) {
    labels.add(record.windowLabel);
  }
  return Array.from(labels);
}

/**
 * Bridges local sidecar `dimo://remote-host-event` and
 * `dimo://remote-subscription-event` HostEventBus channels to targeted
 * `host-*` / `settings-host-*` renderer windows over Electron IPC without
 * exposing local sidecar credentials to remote host windows.
 */
export class RemoteHostEventBridge {
  private readonly getConnection: () => ElectronBackendConnectionInfo;
  private readonly dispatchToLabels: RemoteHostEventBridgeOptions['dispatchToLabels'];
  private readonly fetchImpl: typeof fetch;
  private readonly WebSocketImpl: typeof WebSocket;
  private readonly random: () => number;
  private readonly logger: Pick<Console, 'warn'>;
  private readonly remoteHostSubscriptionId = randomUUID();
  private readonly remoteSubscriptionSubscriptionId = randomUUID();

  private running = false;
  private enabled = false;
  private readonly activeHostWindows = new Set<string>();
  private readonly onRestored?: () => void;
  private connectedOnce = false;
  private readonly ready = new Set<string>();
  private generation = 0;
  private socket: WebSocket | null = null;
  private reconnectTimer: NodeJS.Timeout | null = null;
  private pingTimer: NodeJS.Timeout | null = null;
  private awaitingPong = false;
  private backoffMs = INITIAL_BACKOFF_MS;

  constructor(options: RemoteHostEventBridgeOptions) {
    this.getConnection = options.getConnection;
    this.onRestored = options.onRestored;
    this.dispatchToLabels = options.dispatchToLabels;
    this.fetchImpl = options.fetchImpl ?? globalThis.fetch;
    this.WebSocketImpl = options.WebSocketImpl ?? WebSocket;
    this.random = options.random ?? Math.random;
    this.logger = options.logger ?? console;
  }

  /**
   * Marks the local sidecar as available for lazy remote host event bridging.
   * Connects immediately only when at least one remote host window is active.
   */
  enable(): void {
    this.enabled = true;
    if (this.activeHostWindows.size > 0) {
      this.start();
    }
  }

  /**
   * Marks the local sidecar as unavailable (shutdown or restart) and tears
   * down any active bridge connection while retaining registered host windows.
   */
  disable(): void {
    this.enabled = false;
    if (this.running) {
      this.stop();
    }
  }

  registerHostWindow(label: string): void {
    const trimmed = label.trim();
    if (!trimmed) {
      return;
    }
    this.activeHostWindows.add(trimmed);
    if (this.enabled && !this.running) {
      this.start();
    }
  }

  unregisterHostWindow(label: string): void {
    const trimmed = label.trim();
    if (!trimmed) {
      return;
    }
    this.activeHostWindows.delete(trimmed);
    if (this.activeHostWindows.size === 0) {
      if (this.running) {
        this.disconnectIdle();
      } else {
        this.connectedOnce = false;
        this.ready.clear();
      }
    }
  }

  isRunning(): boolean {
    return this.running;
  }

  start(): void {
    if (this.running) {
      return;
    }
    this.running = true;
    this.generation += 1;
    this.backoffMs = INITIAL_BACKOFF_MS;
    void this.connect(this.generation);
  }

  stop(): void {
    this.running = false;
    this.connectedOnce = true;
    this.generation += 1;
    this.clearReconnectTimer();
    this.stopKeepalive();
    this.closeCurrentSocket();
  }

  private disconnectIdle(): void {
    this.running = false;
    this.connectedOnce = false;
    this.ready.clear();
    this.generation += 1;
    this.clearReconnectTimer();
    this.stopKeepalive();
    this.closeCurrentSocket();
  }

  private clearReconnectTimer(): void {
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
  }

  private stopKeepalive(): void {
    if (this.pingTimer) {
      clearInterval(this.pingTimer);
      this.pingTimer = null;
    }
    this.awaitingPong = false;
  }

  private startKeepalive(ws: WebSocket): void {
    this.stopKeepalive();
    this.pingTimer = setInterval(() => {
      if (!this.running || this.socket !== ws) {
        this.stopKeepalive();
        return;
      }
      if (ws.readyState !== this.WebSocketImpl.OPEN) {
        return;
      }
      if (this.awaitingPong) {
        this.closeCurrentSocket();
        this.scheduleReconnect();
        return;
      }
      this.awaitingPong = true;
      this.sendJson(ws, { type: 'ping' });
    }, KEEPALIVE_INTERVAL_MS);
  }

  private closeCurrentSocket(): void {
    const existing = this.socket;
    if (!existing) {
      return;
    }
    this.socket = null;
    try {
      existing.close();
    } catch {
      // Ignore close errors during teardown or reconnect.
    }
  }

  private sendJson(ws: WebSocket, payload: unknown): void {
    if (ws.readyState !== this.WebSocketImpl.OPEN) {
      return;
    }
    try {
      ws.send(JSON.stringify(payload));
    } catch {
      // Close handler will trigger reconnect.
    }
  }

  private async acquireAuthSubprotocol(
    baseUrl: string,
    token: string
  ): Promise<string> {
    const normalizedBase = baseUrl.replace(/\/+$/, '');
    try {
      const response = await this.fetchImpl(
        `${normalizedBase}/api/v1/auth/ws-ticket`,
        {
          method: 'POST',
          headers: {
            Authorization: `Bearer ${token}`,
            'Content-Type': 'application/json',
            'x-dimo-protocol-version': PROTOCOL_VERSION,
          },
          body: '{}',
        }
      );
      if (response.ok) {
        const body = (await response.json()) as { ticket?: unknown };
        if (typeof body.ticket === 'string' && body.ticket.trim().length > 0) {
          return `dimo.ticket.${body.ticket.trim()}`;
        }
      }
      if (response.status === 404 || response.status === 405) {
        return `dimo.token.${token}`;
      }
      throw new Error(`ws-ticket returned HTTP ${response.status}`);
    } catch (error) {
      throw error instanceof Error ? error : new Error(String(error));
    }
  }

  private async connect(connectGeneration: number): Promise<void> {
    if (!this.running || connectGeneration !== this.generation) {
      return;
    }
    this.clearReconnectTimer();
    this.stopKeepalive();
    this.closeCurrentSocket();

    let conn: ElectronBackendConnectionInfo;
    try {
      conn = this.getConnection();
    } catch {
      this.scheduleReconnect();
      return;
    }

    let authSubprotocol: string;
    try {
      authSubprotocol = await this.acquireAuthSubprotocol(
        conn.baseUrl,
        conn.token
      );
    } catch {
      if (this.running && connectGeneration === this.generation) {
        this.scheduleReconnect();
      }
      return;
    }

    if (!this.running || connectGeneration !== this.generation) {
      return;
    }

    const wsUrl = `${conn.baseUrl.replace(/\/+$/, '').replace(/^http/i, 'ws')}/api/v1/ws`;
    let ws: WebSocket;
    try {
      ws = new this.WebSocketImpl(wsUrl, ['dimo.v1', authSubprotocol]);
    } catch {
      this.scheduleReconnect();
      return;
    }

    this.ready.clear();
    this.socket = ws;

    ws.addEventListener('open', () => {
      if (
        !this.running ||
        this.socket !== ws ||
        connectGeneration !== this.generation
      ) {
        return;
      }
      this.backoffMs = INITIAL_BACKOFF_MS;
      this.startKeepalive(ws);
      this.sendJson(ws, {
        type: 'attach',
        request: {
          resource: 'host_event',
          subscription_id: this.remoteHostSubscriptionId,
          channel: REMOTE_HOST_EVENT_CHANNEL,
          after_sequence: 0,
        },
      });
      this.sendJson(ws, {
        type: 'attach',
        request: {
          resource: 'host_event',
          subscription_id: this.remoteSubscriptionSubscriptionId,
          channel: REMOTE_SUBSCRIPTION_EVENT_CHANNEL,
          after_sequence: 0,
        },
      });
    });

    ws.addEventListener('message', (event) => {
      if (
        !this.running ||
        this.socket !== ws ||
        connectGeneration !== this.generation
      ) {
        return;
      }
      const text =
        typeof event.data === 'string' ? event.data : String(event.data ?? '');
      if (!text) {
        return;
      }
      this.handleMessage(text);
    });

    ws.addEventListener('close', () => {
      if (this.socket !== ws) {
        return;
      }
      this.socket = null;
      this.stopKeepalive();
      if (this.running && connectGeneration === this.generation) {
        this.scheduleReconnect();
      }
    });

    ws.addEventListener('error', () => {
      // `close` event follows and triggers reconnect.
    });
  }

  private handleMessage(raw: string): void {
    let frame: WsServerFrame;
    try {
      frame = JSON.parse(raw) as WsServerFrame;
    } catch {
      return;
    }
    if (!frame || typeof frame !== 'object') {
      return;
    }
    if (frame.type === 'pong') {
      this.awaitingPong = false;
      return;
    }
    if (frame.type === 'ready' || frame.type === 'detached') {
      if (frame.subscription_id !== this.remoteHostSubscriptionId &&
          frame.subscription_id !== this.remoteSubscriptionSubscriptionId) return;
      if (frame.type === 'detached') {
        this.closeCurrentSocket();
        this.scheduleReconnect();
        return;
      }
      if (this.ready.has(frame.subscription_id)) return;
      this.ready.add(frame.subscription_id);
      if (this.ready.size === 2) {
        if (this.connectedOnce) this.onRestored?.();
        this.connectedOnce = true;
      }
      return;
    }
    if (frame.type === 'error') {
      this.logger.warn(
        `[remoteHostEventBridge] Sidecar WS error (${frame.error?.code ?? frame.code ?? 'unknown'}): ${frame.error?.message ?? frame.message ?? 'unknown error'}`
      );
      return;
    }
    if (frame.type !== 'event') {
      return;
    }
    const channel =
      frame.subscription_id === this.remoteHostSubscriptionId
        ? REMOTE_HOST_EVENT_CHANNEL
        : frame.subscription_id === this.remoteSubscriptionSubscriptionId
          ? REMOTE_SUBSCRIPTION_EVENT_CHANNEL
          : null;
    if (!channel) {
      return;
    }
    const payload = frame.event?.payload;
    const targets = extractTargetLabels(payload);
    if (targets.length === 0) {
      return;
    }
    try {
      this.dispatchToLabels(targets, channel, payload);
    } catch (error) {
      this.logger.warn(
        `[remoteHostEventBridge] Failed to dispatch "${channel}" event:`,
        error
      );
    }
  }

  private scheduleReconnect(): void {
    if (!this.running || this.reconnectTimer) {
      return;
    }
    const rawRand = this.random();
    const clamped = Number.isFinite(rawRand)
      ? Math.min(1, Math.max(0, rawRand))
      : 0.5;
    const jitter = 0.8 + clamped * 0.4;
    const delayMs = Math.max(50, Math.round(this.backoffMs * jitter));
    this.backoffMs = Math.min(MAX_BACKOFF_MS, this.backoffMs * 2);
    const scheduledGeneration = this.generation;
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
      void this.connect(scheduledGeneration);
    }, delayMs);
  }
}
