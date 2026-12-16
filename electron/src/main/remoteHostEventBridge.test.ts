import { describe, expect, it, vi } from 'vitest';

import {
  REMOTE_HOST_EVENT_CHANNEL,
  REMOTE_SUBSCRIPTION_EVENT_CHANNEL,
  RemoteHostEventBridge,
} from './remoteHostEventBridge';

class FakeWebSocket {
  static readonly OPEN = 1;
  static readonly CLOSED = 3;

  readonly url: string;
  readonly protocols: string | string[] | undefined;
  readyState = FakeWebSocket.OPEN;
  readonly sent: string[] = [];
  private readonly listeners = new Map<string, Set<(event: unknown) => void>>();

  constructor(url: string, protocols?: string | string[]) {
    this.url = url;
    this.protocols = protocols;
    FakeWebSocket.instances.push(this);
  }

  static instances: FakeWebSocket[] = [];

  addEventListener(type: string, listener: (event: unknown) => void): void {
    let set = this.listeners.get(type);
    if (!set) {
      set = new Set();
      this.listeners.set(type, set);
    }
    set.add(listener);
  }

  send(data: string): void {
    this.sent.push(data);
  }

  close(): void {
    this.readyState = FakeWebSocket.CLOSED;
    this.emit('close', {});
  }

  emit(type: string, event: unknown): void {
    for (const listener of this.listeners.get(type) ?? []) {
      listener(event);
    }
  }
}

describe('RemoteHostEventBridge', () => {
  it('subscribes to remote event channels and forwards targeted envelopes only', async () => {
    FakeWebSocket.instances = [];
    const dispatchToLabels = vi.fn();
    const onRestored = vi.fn();
    const fetchImpl = vi.fn().mockResolvedValue({
      ok: true,
      status: 200,
      json: async () => ({ ticket: 'ticket-123' }),
    });

    const bridge = new RemoteHostEventBridge({
      getConnection: () => ({
        baseUrl: 'http://127.0.0.1:43210',
        token: 'secret-token',
        port: 43210,
      }),
      dispatchToLabels,
      onRestored,
      fetchImpl: fetchImpl as unknown as typeof fetch,
      WebSocketImpl: FakeWebSocket as unknown as typeof WebSocket,
    });

    bridge.start();
    await vi.waitFor(() => {
      expect(FakeWebSocket.instances.length).toBe(1);
    });

    const ws = FakeWebSocket.instances[0];
    expect(ws.url).toBe('ws://127.0.0.1:43210/api/v1/ws');
    expect(ws.protocols).toEqual(['dimo.v1', 'dimo.ticket.ticket-123']);

    ws.emit('open', {});
    const attaches = ws.sent.map((raw) => JSON.parse(raw)) as Array<{
      type: string;
      request: {
        resource: string;
        subscription_id: string;
        channel: string;
        after_sequence: number;
      };
    }>;
    expect(attaches).toHaveLength(2);
    const uuidPattern =
      /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
    expect(attaches[0].request.channel).toBe(REMOTE_HOST_EVENT_CHANNEL);
    expect(attaches[0].request.subscription_id).toMatch(uuidPattern);
    expect(attaches[1].request.channel).toBe(REMOTE_SUBSCRIPTION_EVENT_CHANNEL);
    expect(attaches[1].request.subscription_id).toMatch(uuidPattern);

    const hostSubId = attaches[0].request.subscription_id;
    const subSubId = attaches[1].request.subscription_id;

    const hostPayload = {
      windowLabel: 'host-prof-1',
      targets: ['host-prof-1', 'settings-host-prof-1'],
      channel: 'remote-desktop:active-host-client:conversation-events:conv-1',
      payload: { kind: 'turn_completed' },
    };
    ws.emit('message', {
      data: JSON.stringify({
        type: 'event',
        subscription_id: hostSubId,
        event: { payload: hostPayload },
      }),
    });

    expect(dispatchToLabels).toHaveBeenCalledWith(
      ['host-prof-1', 'settings-host-prof-1'],
      REMOTE_HOST_EVENT_CHANNEL,
      hostPayload
    );

    const subPayload = {
      windowLabel: 'host-prof-2',
      targets: ['host-prof-2'],
      subscriptionId: 'sub-99',
      event: { kind: 'patch', sequence: 4, payload: { ok: true } },
    };
    ws.emit('message', {
      data: JSON.stringify({
        type: 'event',
        subscription_id: subSubId,
        event: { payload: subPayload },
      }),
    });

    expect(dispatchToLabels).toHaveBeenCalledWith(
      ['host-prof-2'],
      REMOTE_SUBSCRIPTION_EVENT_CHANNEL,
      subPayload
    );

    bridge.stop();
    bridge.start();
    await vi.waitFor(() => expect(FakeWebSocket.instances).toHaveLength(2));
    const next = FakeWebSocket.instances[1];
    next.emit('open', {});
    const ready = (subscription_id: string) => next.emit('message', {
      data: JSON.stringify({ type: 'ready', subscription_id }),
    });
    ready(hostSubId);
    expect(onRestored).not.toHaveBeenCalled();
    ready(subSubId);
    ready(subSubId);
    expect(onRestored).toHaveBeenCalledOnce();
    bridge.stop();
  });
});
