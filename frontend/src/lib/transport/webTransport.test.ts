import { afterEach, describe, expect, it, vi } from 'vitest';

import { invokeAsResult } from '@/lib/api/base';
import {
  AAD_REQ,
  AAD_RESP,
  AAD_WS,
  base64ToBytes,
  buildE2eeV2Transcript,
  bytesToBase64,
  bytesToBase64Url,
  decryptE2eePayload,
  deriveAesGcmKeyFromSharedSecret,
  encryptE2eePayload,
  HEADER_E2EE,
  HEADER_E2EE_CLIENT_PUB,
  HEADER_E2EE_HOST_ID,
  HEADER_E2EE_HOST_PUB,
  HEADER_E2EE_SERVER_PUB,
  HEADER_E2EE_SERVER_SIG,
  HEADER_E2EE_SESSION,
  HEADER_E2EE_TS,
  HEADER_E2EE_VERSION,
} from '@/lib/connectivity/webE2ee';
import { mountBackendTransport } from './transportRegistry';
import {
  DEFAULT_CALL_REQUEST_TIMEOUT_MS,
  MAX_ASYNC_EVENT_QUEUE_SIZE,
  MAX_CONCURRENT_PLUGIN_CALLS,
  onWebTransportReconnected,
  STREAM_RECONNECT_EVENT_KIND,
  StreamOverflowError,
  WEB_SOCKET_KEEPALIVE_MS,
  WebTransport,
  WebTransportError,
} from './webTransport';

function createWsTicketFetchMock(
  fallback?: (input: RequestInfo | URL, init?: RequestInit) => Promise<unknown>
) {
  let ticketCounter = 0;
  return vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input);
    if (url.endsWith('/api/v1/auth/ws-ticket')) {
      ticketCounter += 1;
      return {
        ok: true,
        status: 200,
        headers: new Headers({ 'content-type': 'application/json' }),
        json: async () => ({
          ticket: `ws-ticket-${ticketCounter}`,
          expires_at_ms: Date.now() + 30_000,
        }),
        text: async () =>
          JSON.stringify({
            ticket: `ws-ticket-${ticketCounter}`,
            expires_at_ms: Date.now() + 30_000,
          }),
      };
    }
    if (fallback) {
      return fallback(input, init);
    }
    return {
      ok: true,
      status: 200,
      headers: new Headers({ 'content-type': 'application/json' }),
      json: async () => ({ operation_id: 'op-default', data: {} }),
      text: async () => JSON.stringify({ operation_id: 'op-default', data: {} }),
    };
  });
}

async function flushMicrotasks(rounds = 8): Promise<void> {
  for (let i = 0; i < rounds; i += 1) {
    await Promise.resolve();
  }
}

class MockWebSocket {
  static readonly OPEN = 1;
  static instances: MockWebSocket[] = [];

  readonly sent: string[] = [];
  readyState = 0;
  onopen: (() => void) | null = null;
  onmessage: ((event: { data: string }) => void) | null = null;
  onclose: (() => void) | null = null;
  onerror: (() => void) | null = null;

  constructor(
    readonly url: string,
    readonly protocols?: string | string[]
  ) {
    MockWebSocket.instances.push(this);
  }

  send(data: string) {
    this.sent.push(data);
  }

  close() {
    if (this.readyState === 3) {
      return;
    }
    this.readyState = 3;
    this.onclose?.();
  }

  open() {
    this.readyState = MockWebSocket.OPEN;
    this.onopen?.();
  }

  message(frame: unknown) {
    this.onmessage?.({ data: JSON.stringify(frame) });
  }

  drop() {
    this.readyState = 3;
    this.onclose?.();
  }
}

describe('WebTransport', () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.useRealTimers();
    MockWebSocket.instances = [];
  });

  it('performs an authenticated application call', async () => {
    const fetchMock = vi.fn().mockResolvedValue({
      ok: true,
      status: 200,
      json: async () => ({
        operation_id: '0195d6f4-8c37-7b28-a982-6a9e60142f55',
        data: [{ title: 'Remote conversation' }],
      }),
    });
    vi.stubGlobal('fetch', fetchMock);
    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'remote-secret',
    });

    await expect(
      transport.call('conversation_list', { workspaceId: 'workspace-1' })
    ).resolves.toEqual([{ title: 'Remote conversation' }]);
    expect(fetchMock).toHaveBeenCalledWith(
      'http://127.0.0.1:17891/api/v1/call/conversation_list',
      expect.objectContaining({
        method: 'POST',
        headers: expect.objectContaining({
          Authorization: 'Bearer remote-secret',
          'Content-Type': 'application/json',
          'X-Dimo-Protocol-Version': '1.0',
        }),
      })
    );
    const body = JSON.parse(fetchMock.mock.calls[0]?.[1]?.body as string);
    expect(body.operation_id).toMatch(
      /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
    );
    expect(body.args).toEqual({ workspaceId: 'workspace-1' });
  });

  it('preserves the stable remote error envelope including structured details', async () => {
    const details = { type: 'force_push_required', branch: 'main' };
    vi.stubGlobal(
      'fetch',
      vi.fn().mockResolvedValue({
        ok: false,
        status: 409,
        json: async () => ({
          code: 'conflict',
          message: 'Automation Engine is owned by another host',
          retryable: true,
          operation_id: '0195d6f4-8c37-7b28-a982-6a9e60142f55',
          details,
        }),
      })
    );
    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'remote-secret',
    });

    await expect(transport.call('automation_run_now')).rejects.toMatchObject({
      name: 'WebTransportError',
      code: 'conflict',
      message: 'Automation Engine is owned by another host',
      retryable: true,
      operationId: '0195d6f4-8c37-7b28-a982-6a9e60142f55',
      status: 409,
      details,
    });
  });

  it('preserves structured details on WebTransportError when constructed directly', () => {
    const details = { type: 'cli_not_logged_in' };
    const error = new WebTransportError(
      'GitHub CLI not logged in',
      'pr_error',
      false,
      'op-1',
      422,
      details
    );
    expect(error.details).toEqual(details);
    expect('details' in error).toBe(true);
  });

  it('populates typed Result.error in invokeAsResult from WebTransportError.details', async () => {
    const details = { type: 'force_push_required' };
    vi.stubGlobal(
      'fetch',
      vi.fn().mockResolvedValue({
        ok: false,
        status: 409,
        json: async () => ({
          code: 'push_error',
          message: 'Remote branch has diverged',
          retryable: false,
          operation_id: '0195d6f4-8c37-7b28-a982-6a9e60142f55',
          details,
        }),
      })
    );
    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'remote-secret',
    });
    const unmount = mountBackendTransport(transport);
    try {
      const result = await invokeAsResult<void, { type: string }>(
        'push_workspace_branch',
        { workspaceId: 'ws-1' }
      );
      expect(result).toEqual({
        success: false,
        error: { type: 'force_push_required' },
        message: 'Remote branch has diverged',
      });
    } finally {
      unmount();
    }
  });

  it('creates a device pairing challenge without putting either token in the URL', async () => {
    const fetchMock = vi.fn().mockResolvedValue({
      ok: true,
      status: 201,
      json: async () => ({
        pairing_id: '0195d6f4-8c37-7b28-a982-6a9e60142f55',
        pairing_token: 'pair-once-secret',
        expires_at: '2026-07-31T05:05:00Z',
        requested_scopes: ['conversation.read', 'conversation.question'],
      }),
    });
    vi.stubGlobal('fetch', fetchMock);
    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'remote-secret',
    });

    await expect(
      transport.createDevicePairing({
        requested_scopes: ['conversation.read', 'conversation.question'],
      })
    ).resolves.toMatchObject({ pairing_token: 'pair-once-secret' });

    const [url, init] = fetchMock.mock.calls[0] as [string, RequestInit];
    expect(url).toBe('http://127.0.0.1:17891/api/v1/auth/pairings');
    expect(url).not.toContain('remote-secret');
    expect(url).not.toContain('pair-once-secret');
    expect(init.headers).toEqual(
      expect.objectContaining({ Authorization: 'Bearer remote-secret' })
    );
    expect(JSON.parse(init.body as string)).toEqual({
      requested_scopes: ['conversation.read', 'conversation.question'],
    });
  });

  it('multiplexes subscriptions and reconnects from each durable cursor', async () => {
    vi.useFakeTimers();
    vi.stubGlobal('WebSocket', MockWebSocket);
    vi.stubGlobal('fetch', createWsTicketFetchMock());
    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'remote-secret',
    });
    const first = transport
      .subscribe({
        subscription_id: '0195d6f4-8c37-7b28-a982-6a9e60142f51',
        resource: 'conversation',
        conversation_id: '0195d6f4-8c37-7b28-a982-6a9e60142f52',
        after_sequence: 0n,
      })
      [Symbol.asyncIterator]();
    const second = transport
      .subscribe({
        subscription_id: '0195d6f4-8c37-7b28-a982-6a9e60142f53',
        resource: 'conversation',
        conversation_id: '0195d6f4-8c37-7b28-a982-6a9e60142f54',
        after_sequence: 5n,
      })
      [Symbol.asyncIterator]();
    const firstEvent = first.next();
    const secondEvent = second.next();
    await flushMicrotasks();

    expect(MockWebSocket.instances).toHaveLength(1);
    const socket = MockWebSocket.instances[0]!;
    expect(socket.url).toBe('ws://127.0.0.1:17891/api/v1/ws');
    expect(socket.url).not.toContain('remote-secret');
    expect(socket.protocols).toEqual([
      'dimo.v1',
      expect.stringMatching(/^dimo\.ticket\./),
    ]);
    socket.open();
    const attaches = socket.sent.map((frame) => JSON.parse(frame));
    expect(attaches).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          type: 'attach',
          request: expect.objectContaining({
            subscription_id: '0195d6f4-8c37-7b28-a982-6a9e60142f51',
            after_sequence: 0,
          }),
        }),
        expect.objectContaining({
          type: 'attach',
          request: expect.objectContaining({
            subscription_id: '0195d6f4-8c37-7b28-a982-6a9e60142f53',
            after_sequence: 5,
          }),
        }),
      ])
    );

    socket.message({
      type: 'event',
      subscription_id: '0195d6f4-8c37-7b28-a982-6a9e60142f53',
      event: { sequence: 6, kind: 'second', payload: {} },
    });
    socket.message({
      type: 'event',
      subscription_id: '0195d6f4-8c37-7b28-a982-6a9e60142f51',
      event: { sequence: 1, kind: 'first', payload: {} },
    });
    await expect(firstEvent).resolves.toEqual({
      done: false,
      value: { sequence: 1n, kind: 'first', payload: {} },
    });
    await expect(secondEvent).resolves.toEqual({
      done: false,
      value: { sequence: 6n, kind: 'second', payload: {} },
    });

    socket.drop();
    await vi.advanceTimersByTimeAsync(350);
    await flushMicrotasks();
    expect(MockWebSocket.instances).toHaveLength(2);
    const reconnected = MockWebSocket.instances[1]!;
    reconnected.open();
    const reattaches = reconnected.sent.map((frame) => JSON.parse(frame));
    expect(reattaches).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          request: expect.objectContaining({ after_sequence: 1 }),
        }),
        expect.objectContaining({
          request: expect.objectContaining({ after_sequence: 6 }),
        }),
      ])
    );

    await first.return?.();
    await second.return?.();
    transport.destroy();
  });

  it('receives Host invalidations and notifications after the Host restarts', async () => {
    vi.useFakeTimers();
    vi.stubGlobal('WebSocket', MockWebSocket);
    vi.stubGlobal('fetch', createWsTicketFetchMock());
    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'remote-secret',
    });
    const changed = vi.fn();
    const available = vi.fn();
    const stopChanged = await transport.listen(
      'plugin-updates-changed',
      changed
    );
    const stopAvailable = await transport.listen(
      'plugin-updates-available',
      available
    );
    await flushMicrotasks();
    const socket = MockWebSocket.instances[0]!;
    socket.open();
    const attachments = socket.sent.map((frame) => JSON.parse(frame));
    for (const { request } of attachments) {
      socket.message({
        type: 'event',
        subscription_id: request.subscription_id,
        event: { sequence: 99, kind: request.channel, payload: 'before' },
      });
    }
    await vi.advanceTimersByTimeAsync(0);
    expect(changed).toHaveBeenCalledWith('before');
    expect(available).toHaveBeenCalledWith('before');
    socket.drop();
    await vi.advanceTimersByTimeAsync(350);
    await flushMicrotasks();
    const reconnected = MockWebSocket.instances[1]!;
    reconnected.open();
    reconnected.message({
      type: 'snapshot',
      subscription_id: attachments[0].request.subscription_id,
      snapshot: { through_sequence: 1, payload: 'after' },
    });
    reconnected.message({
      type: 'event',
      subscription_id: attachments[1].request.subscription_id,
      event: {
        sequence: 2,
        kind: 'plugin-updates-available',
        payload: 'after',
      },
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(changed).toHaveBeenLastCalledWith('after');
    expect(available).toHaveBeenLastCalledWith('after');
    stopChanged();
    stopAvailable();
    transport.destroy();
  });

  it('resets patch_stream cursor on reconnect so post-restart patches are not dropped', async () => {
    vi.useFakeTimers();
    vi.stubGlobal('WebSocket', MockWebSocket);
    vi.stubGlobal('fetch', createWsTicketFetchMock());
    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'remote-secret',
    });
    const stream = transport
      .subscribe({
        subscription_id: '0195d6f4-8c37-7b28-a982-6a9e60142f59',
        resource: 'patch_stream',
        stream: 'projects',
        args: {},
      })
      [Symbol.asyncIterator]();

    const firstEvent = stream.next();
    await flushMicrotasks();
    const socket = MockWebSocket.instances[0]!;
    socket.open();
    const attach = JSON.parse(socket.sent[0]!);
    socket.message({
      type: 'event',
      subscription_id: attach.request.subscription_id,
      event: {
        sequence: 42,
        kind: 'patch',
        payload: [{ op: 'add', path: '/projects/1', value: {} }],
      },
    });
    await expect(firstEvent).resolves.toEqual({
      done: false,
      value: {
        sequence: 42n,
        kind: 'patch',
        payload: [{ op: 'add', path: '/projects/1', value: {} }],
      },
    });

    socket.drop();
    await vi.advanceTimersByTimeAsync(350);
    await flushMicrotasks();
    const reconnected = MockWebSocket.instances[1]!;
    reconnected.open();
    const reattach = JSON.parse(reconnected.sent[0]!);
    expect(reattach.request.after_sequence).toBe(0);

    await stream.return?.();
    transport.destroy();
  });

  it('keeps an idle socket alive and reconnects after a missed pong', async () => {
    vi.useFakeTimers();
    vi.stubGlobal('WebSocket', MockWebSocket);
    vi.stubGlobal('fetch', createWsTicketFetchMock());
    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'remote-secret',
    });
    const iterator = transport
      .subscribe({
        subscription_id: '0195d6f4-8c37-7b28-a982-6a9e60142f51',
        resource: 'conversation',
        conversation_id: '0195d6f4-8c37-7b28-a982-6a9e60142f52',
        after_sequence: 0n,
      })
      [Symbol.asyncIterator]();
    const pending = iterator.next();
    await flushMicrotasks();
    const socket = MockWebSocket.instances[0]!;
    socket.open();

    vi.advanceTimersByTime(WEB_SOCKET_KEEPALIVE_MS);
    expect(JSON.parse(socket.sent.at(-1) ?? '{}')).toEqual({ type: 'ping' });
    socket.message({ type: 'pong' });

    vi.advanceTimersByTime(WEB_SOCKET_KEEPALIVE_MS);
    expect(JSON.parse(socket.sent.at(-1) ?? '{}')).toEqual({ type: 'ping' });
    vi.advanceTimersByTime(WEB_SOCKET_KEEPALIVE_MS);
    expect(socket.readyState).toBe(3);
    await vi.advanceTimersByTimeAsync(350);
    await flushMicrotasks();
    expect(MockWebSocket.instances).toHaveLength(2);
    MockWebSocket.instances[1]!.open();

    transport.destroy();
    await pending;
  });

  it('generates RFC 4122 v4 operation_id and subscription_id in HTTP insecure contexts where crypto.randomUUID is undefined', async () => {
    const originalRandomUUID = globalThis.crypto.randomUUID;
    const originalSecureContext = Object.getOwnPropertyDescriptor(
      globalThis,
      'isSecureContext'
    );
    Object.defineProperty(globalThis.crypto, 'randomUUID', {
      value: undefined,
      configurable: true,
      writable: true,
    });
    Object.defineProperty(globalThis, 'isSecureContext', {
      value: false,
      configurable: true,
      writable: true,
    });

    try {
      const fetchMock = createWsTicketFetchMock(async () => ({
        ok: true,
        status: 200,
        json: async () => ({
          operation_id: '0195d6f4-8c37-7b28-a982-6a9e60142f55',
          data: [{ id: 'proj-1', name: 'Demo' }],
        }),
      }));
      vi.stubGlobal('fetch', fetchMock);
      vi.stubGlobal('WebSocket', MockWebSocket);

      const transport = new WebTransport({
        baseUrl: 'http://192.168.1.10:17891',
        token: 'lan-token',
      });

      await expect(transport.call('get_projects', {})).resolves.toEqual([
        { id: 'proj-1', name: 'Demo' },
      ]);
      const body = JSON.parse(fetchMock.mock.calls[0]?.[1]?.body as string);
      expect(body.operation_id).toMatch(
        /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
      );

      const unlisten = await transport.listen(
        'browser-screenshot-request',
        () => {}
      );
      await flushMicrotasks();
      const socket = MockWebSocket.instances[0]!;
      socket.open();
      const subFrame = JSON.parse(socket.sent[0] ?? '{}');
      expect(subFrame.type).toBe('attach');
      expect(subFrame.request?.subscription_id).toMatch(
        /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
      );

      unlisten();
      transport.destroy();
    } finally {
      Object.defineProperty(globalThis.crypto, 'randomUUID', {
        value: originalRandomUUID,
        configurable: true,
        writable: true,
      });
      if (originalSecureContext) {
        Object.defineProperty(
          globalThis,
          'isSecureContext',
          originalSecureContext
        );
      } else {
        delete (globalThis as { isSecureContext?: boolean }).isSecureContext;
      }
    }
  });

  it('rejects awaiting subscription next() when server sends error or detached', async () => {
    vi.stubGlobal('WebSocket', MockWebSocket);
    vi.stubGlobal('fetch', createWsTicketFetchMock());
    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'remote-secret',
    });

    const errIter = transport
      .subscribe({
        subscription_id: 'sub-error-1',
        resource: 'conversation',
        conversation_id: 'conv-1',
        after_sequence: 0n,
      })
      [Symbol.asyncIterator]();
    const detachIter = transport
      .subscribe({
        subscription_id: 'sub-detach-1',
        resource: 'patch_stream',
        stream: 'diff',
        args: {},
      })
      [Symbol.asyncIterator]();

    const pendingErr = errIter.next();
    const pendingDetach = detachIter.next();
    await flushMicrotasks();
    const socket = MockWebSocket.instances[0]!;
    socket.open();

    socket.message({
      type: 'error',
      subscription_id: 'sub-error-1',
      error: { code: 'internal', message: 'Stream crashed', retryable: true },
    });
    socket.message({
      type: 'detached',
      subscription_id: 'sub-detach-1',
      reason: 'upstream_closed',
    });

    await expect(pendingErr).rejects.toBeInstanceOf(WebTransportError);
    await expect(pendingErr).rejects.toMatchObject({
      code: 'internal',
      message: 'Stream crashed',
      retryable: true,
    });
    await expect(pendingDetach).rejects.toBeInstanceOf(WebTransportError);
    await expect(pendingDetach).rejects.toMatchObject({
      code: 'subscription_detached',
      retryable: true,
    });

    transport.destroy();
  });

  it('surfaces and reconnects listenHostEvent when the subscription errors', async () => {
    vi.useFakeTimers();
    vi.stubGlobal('WebSocket', MockWebSocket);
    vi.stubGlobal('fetch', createWsTicketFetchMock());
    const warnSpy = vi.spyOn(console, 'warn').mockImplementation(() => {});
    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'remote-secret',
    });
    const received: unknown[] = [];

    const stop = await transport.listen('projects-changed', (payload) => {
      received.push(payload);
    });
    await flushMicrotasks();
    const socket = MockWebSocket.instances[0]!;
    socket.open();
    const firstSubId = JSON.parse(socket.sent[0]!).request.subscription_id;

    socket.message({
      type: 'error',
      subscription_id: firstSubId,
      error: { code: 'internal', message: 'Temporary error', retryable: true },
    });

    await vi.advanceTimersByTimeAsync(0);
    expect(warnSpy).toHaveBeenCalled();

    await vi.advanceTimersByTimeAsync(650);
    const secondAttach = socket.sent
      .map((raw) => JSON.parse(raw))
      .find(
        (frame) =>
          frame.type === 'attach' &&
          frame.request.subscription_id !== firstSubId
      );
    expect(secondAttach).toBeDefined();

    socket.message({
      type: 'event',
      subscription_id: secondAttach.request.subscription_id,
      event: { sequence: 1, kind: 'projects-changed', payload: 'recovered' },
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(received).toEqual(['recovered']);

    stop();
    warnSpy.mockRestore();
    transport.destroy();
  });

  it('invokes onAuthError on HTTP 401 responses', async () => {
    const onAuthError = vi.fn();
    vi.stubGlobal(
      'fetch',
      vi.fn().mockResolvedValue({
        ok: false,
        status: 401,
        json: async () => ({
          code: 'unauthorized',
          message: 'Invalid token',
          retryable: false,
        }),
      })
    );
    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'bad-token',
      onAuthError,
    });

    await expect(transport.capabilities()).rejects.toMatchObject({
      name: 'WebTransportError',
      status: 401,
      code: 'unauthorized',
    });
    expect(onAuthError).toHaveBeenCalledTimes(1);
  });

  it('rotates baseUrl and token on reconfigure() and immediately reconnects active subscriptions', async () => {
    vi.useFakeTimers();
    vi.stubGlobal('WebSocket', MockWebSocket);
    const fetchMock = createWsTicketFetchMock(async () => ({
      ok: true,
      status: 200,
      json: async () => ({ operation_id: 'op-1', data: { ok: true } }),
    }));
    vi.stubGlobal('fetch', fetchMock);

    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:4100/',
      token: 'old-token',
    });
    const received: unknown[] = [];
    const stop = await transport.listen('projects-changed', (payload) => {
      received.push(payload);
    });
    await flushMicrotasks();

    expect(MockWebSocket.instances).toHaveLength(1);
    const initialSocket = MockWebSocket.instances[0]!;
    expect(initialSocket.url).toBe('ws://127.0.0.1:4100/api/v1/ws');
    initialSocket.open();

    // Rotate to a newly restarted sidecar port and token.
    transport.reconfigure({
      baseUrl: 'http://127.0.0.1:4200/',
      token: 'new-token',
    });
    await flushMicrotasks();

    expect(transport.origin).toBe('http://127.0.0.1:4200');
    expect(initialSocket.readyState).toBe(3);
    expect(MockWebSocket.instances).toHaveLength(2);
    const nextSocket = MockWebSocket.instances[1]!;
    expect(nextSocket.url).toBe('ws://127.0.0.1:4200/api/v1/ws');
    expect(nextSocket.protocols).not.toEqual(initialSocket.protocols);

    nextSocket.open();
    const reattach = JSON.parse(nextSocket.sent[0] ?? '{}');
    expect(reattach.type).toBe('attach');
    expect(reattach.request.channel).toBe('projects-changed');
    expect(reattach.request.after_sequence).toBe(0);

    nextSocket.message({
      type: 'event',
      subscription_id: reattach.request.subscription_id,
      event: {
        sequence: 1,
        kind: 'projects-changed',
        payload: 'after-restart',
      },
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(received).toEqual(['after-restart']);

    await transport.call('get_projects', {});
    expect(fetchMock).toHaveBeenCalledWith(
      'http://127.0.0.1:4200/api/v1/call/get_projects',
      expect.objectContaining({
        headers: expect.objectContaining({
          Authorization: 'Bearer new-token',
        }),
      })
    );

    stop();
    transport.destroy();
  });

  it('resets pingTimer in probeOrReconnect() so an imminent keepalive tick does not false-disconnect a healthy socket', async () => {
    vi.useFakeTimers();
    vi.stubGlobal('WebSocket', MockWebSocket);
    vi.stubGlobal('fetch', createWsTicketFetchMock());
    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'remote-secret',
    });
    const iterator = transport
      .subscribe({
        subscription_id: '0195d6f4-8c37-7b28-a982-6a9e60142f77',
        resource: 'conversation',
        conversation_id: '0195d6f4-8c37-7b28-a982-6a9e60142f78',
        after_sequence: 0n,
      })
      [Symbol.asyncIterator]();
    const pending = iterator.next();
    await flushMicrotasks();
    const socket = MockWebSocket.instances[0]!;
    socket.open();

    // Advance to 1ms before the scheduled keepalive interval tick.
    vi.advanceTimersByTime(WEB_SOCKET_KEEPALIVE_MS - 1);
    const pingsBeforeProbe = socket.sent.filter(
      (frame) => JSON.parse(frame).type === 'ping'
    ).length;
    expect(pingsBeforeProbe).toBe(0);

    // Trigger probeOrReconnect() via the browser 'online' event.
    window.dispatchEvent(new Event('online'));
    expect(JSON.parse(socket.sent.at(-1) ?? '{}')).toEqual({ type: 'ping' });

    // Advance past when the OLD keepalive timer would have fired; the healthy
    // socket must remain OPEN because pingTimer was reset for a full interval.
    vi.advanceTimersByTime(10);
    expect(socket.readyState).toBe(MockWebSocket.OPEN);
    expect(MockWebSocket.instances).toHaveLength(1);

    // Delivering pong before the new full interval expires keeps the socket alive.
    socket.message({ type: 'pong' });
    vi.advanceTimersByTime(WEB_SOCKET_KEEPALIVE_MS);
    expect(socket.readyState).toBe(MockWebSocket.OPEN);
    expect(JSON.parse(socket.sent.at(-1) ?? '{}')).toEqual({ type: 'ping' });

    transport.destroy();
    await pending;
  });

  it('recovers cleanly when socket.send() throws InvalidStateError', async () => {
    vi.useFakeTimers();
    vi.stubGlobal('WebSocket', MockWebSocket);
    vi.stubGlobal('fetch', createWsTicketFetchMock());
    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'remote-secret',
    });
    const iterator = transport
      .subscribe({
        subscription_id: 'sub-send-err',
        resource: 'conversation',
        conversation_id: 'conv-send-err',
        after_sequence: 0n,
      })
      [Symbol.asyncIterator]();
    const pending = iterator.next();
    await flushMicrotasks();
    const socket = MockWebSocket.instances[0]!;
    socket.open();

    socket.send = () => {
      throw new DOMException('Socket is closing', 'InvalidStateError');
    };

    expect(() => {
      vi.advanceTimersByTime(WEB_SOCKET_KEEPALIVE_MS);
    }).not.toThrow();
    expect(socket.readyState).toBe(3);

    await vi.advanceTimersByTimeAsync(350);
    await flushMicrotasks();
    expect(MockWebSocket.instances).toHaveLength(2);

    transport.destroy();
    await pending;
  });

  it('aborts stalled HTTP requests after requestTimeoutMs with a retryable timeout error', async () => {
    vi.useFakeTimers();
    const fetchMock = vi.fn(
      (_url: string, init?: RequestInit) =>
        new Promise((_resolve, reject) => {
          init?.signal?.addEventListener('abort', () => {
            reject(
              new DOMException('The operation was aborted.', 'AbortError')
            );
          });
        })
    );
    vi.stubGlobal('fetch', fetchMock);

    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'remote-secret',
      requestTimeoutMs: 2_000,
    });

    const callPromise = transport.call('slow_command', {});
    const expectation = expect(callPromise).rejects.toMatchObject({
      name: 'WebTransportError',
      code: 'request_timeout',
      retryable: true,
    });
    await vi.advanceTimersByTimeAsync(2_000);
    await expectation;
  });

  it('deduplicates and caches capabilities() until reconfigure() and does not cache failures', async () => {
    let resolveFirst!: (value: unknown) => void;
    const fetchMock = vi
      .fn()
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveFirst = resolve;
          })
      )
      .mockResolvedValueOnce({
        ok: true,
        status: 200,
        json: async () => ({
          protocol_version: '1.0',
          capabilities: ['desktop.electron'],
        }),
      });
    vi.stubGlobal('fetch', fetchMock);

    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'secret-1',
    });

    const p1 = transport.capabilities();
    const p2 = transport.capabilities();
    expect(fetchMock).toHaveBeenCalledTimes(1);

    resolveFirst({
      ok: true,
      status: 200,
      json: async () => ({
        protocol_version: '1.0',
        capabilities: ['desktop.electron'],
      }),
    });

    const [r1, r2] = await Promise.all([p1, p2]);
    expect(r1).toEqual(r2);

    // Cached subsequent call does not refetch
    await transport.capabilities();
    expect(fetchMock).toHaveBeenCalledTimes(1);

    // reconfigure() invalidates the cache
    transport.reconfigure({
      baseUrl: 'http://127.0.0.1:17892',
      token: 'secret-2',
    });
    await transport.capabilities();
    expect(fetchMock).toHaveBeenCalledTimes(2);
  });

  it('caps concurrent plugin RPC calls without blocking capabilities or core commands', async () => {
    const pluginResolvers: Array<(value: unknown) => void> = [];
    const fetchMock = vi.fn((url: string) => {
      if (url.endsWith('/api/v1/capabilities')) {
        return Promise.resolve({
          ok: true,
          status: 200,
          json: async () => ({
            protocol_version: '1.0',
            capabilities: ['desktop.electron'],
          }),
        });
      }
      if (url.endsWith('/api/v1/call/conversation_list')) {
        return Promise.resolve({
          ok: true,
          status: 200,
          json: async () => ({
            operation_id: 'op-core',
            data: [{ id: 'conv-1' }],
          }),
        });
      }
      return new Promise((resolve) => {
        pluginResolvers.push(resolve);
      });
    });
    vi.stubGlobal('fetch', fetchMock);

    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'secret-1',
    });

    // Fire 6 hanging plugin calls simultaneously (Chromium HTTP/1.1 per-origin limit).
    const pluginPromises = Array.from({ length: 6 }, (_, idx) =>
      transport.call('plugin_invoke_contribution', {
        pluginId: 'dimo.browser',
        idx,
      })
    );
    await Promise.resolve();

    // Only MAX_CONCURRENT_PLUGIN_CALLS sockets are consumed by plugin RPCs.
    expect(pluginResolvers).toHaveLength(MAX_CONCURRENT_PLUGIN_CALLS);

    // Core capabilities and conversation_list execute immediately without waiting.
    await expect(transport.capabilities()).resolves.toMatchObject({
      capabilities: ['desktop.electron'],
    });
    await expect(
      transport.call('conversation_list', { workspaceId: 'ws-1' })
    ).resolves.toEqual([{ id: 'conv-1' }]);

    // Resolve each active plugin RPC and verify the queued calls drain cleanly.
    for (let idx = 0; idx < 6; idx += 1) {
      while (pluginResolvers.length <= idx) {
        await Promise.resolve();
      }
      pluginResolvers[idx]!({
        ok: true,
        status: 200,
        json: async () => ({
          operation_id: `op-plugin-${idx}`,
          data: { idx },
        }),
      });
      await Promise.resolve();
      await Promise.resolve();
    }

    await expect(Promise.all(pluginPromises)).resolves.toEqual([
      { idx: 0 },
      { idx: 1 },
      { idx: 2 },
      { idx: 3 },
      { idx: 4 },
      { idx: 5 },
    ]);
  });

  it('rejects queued plugin RPC calls when transport is destroyed', async () => {
    const fetchMock = vi.fn(() => new Promise(() => {}));
    vi.stubGlobal('fetch', fetchMock);

    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'secret-1',
    });

    // Saturate the plugin bulkhead slots.
    for (let idx = 0; idx < MAX_CONCURRENT_PLUGIN_CALLS; idx += 1) {
      void transport.call('plugin_command_invoke', { idx });
    }
    const queued = transport.call('plugin_invoke_contribution', {
      queued: true,
    });
    await Promise.resolve();

    transport.destroy();

    await expect(queued).rejects.toMatchObject({
      name: 'WebTransportError',
      code: 'transport_closed',
      retryable: true,
    });
  });

  it('isolates slow conversation_ensure_session_controls and conversation_rebind_session calls so capabilities never starve', async () => {
    const slowResolvers: Array<(value: unknown) => void> = [];
    const fetchMock = vi.fn((url: string) => {
      if (url.endsWith('/api/v1/capabilities')) {
        return Promise.resolve({
          ok: true,
          status: 200,
          json: async () => ({
            protocol_version: '1.0',
            server_version: '0.5.4',
            minimum_client_version: '0.5.0',
            capabilities: ['application.call', 'plugin.read'],
          }),
        });
      }
      return new Promise((resolve) => {
        slowResolvers.push(resolve);
      });
    });
    vi.stubGlobal('fetch', fetchMock);

    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'secret-1',
    });

    expect(transport.getCachedCapabilities()).toBeNull();

    // Fire 6 hanging session bind / rebind calls simultaneously.
    const slowPromises = [
      transport.call('conversation_ensure_session_controls', { id: 'c1' }),
      transport.call('conversation_ensure_session_controls', { id: 'c2' }),
      transport.call('conversation_ensure_session_controls', { id: 'c3' }),
      transport.call('conversation_ensure_session_controls', { id: 'c4' }),
      transport.call('conversation_rebind_session', { id: 'c5' }),
      transport.call('conversation_rebind_session', { id: 'c6' }),
    ];
    await Promise.resolve();

    // Bulkhead caps active slow requests to MAX_CONCURRENT_PLUGIN_CALLS (2).
    expect(slowResolvers).toHaveLength(MAX_CONCURRENT_PLUGIN_CALLS);

    // /api/v1/capabilities bypasses the slow bulkhead and resolves immediately.
    const caps = await transport.capabilities();
    expect(caps.capabilities).toEqual(['application.call', 'plugin.read']);
    expect(transport.getCachedCapabilities()).toEqual(caps);

    // Reconfigure clears cached capabilities.
    transport.reconfigure({
      baseUrl: 'http://127.0.0.1:17892',
      token: 'secret-2',
    });
    expect(transport.getCachedCapabilities()).toBeNull();

    // Clean up queued calls cleanly on destroy (queued items 2..5 reject with transport_closed).
    transport.destroy();
    await Promise.all(
      slowPromises.slice(MAX_CONCURRENT_PLUGIN_CALLS).map((p) =>
        expect(p).rejects.toMatchObject({
          name: 'WebTransportError',
          code: 'transport_closed',
          retryable: true,
        })
      )
    );
  });

  async function createMockE2eeV2Host(hostId: string) {
    const edKeyPair = (await globalThis.crypto.subtle.generateKey(
      { name: 'Ed25519' } as AlgorithmIdentifier,
      true,
      ['sign', 'verify']
    )) as CryptoKeyPair;
    const hostPubRaw = new Uint8Array(
      await globalThis.crypto.subtle.exportKey('raw', edKeyPair.publicKey)
    );
    const hostPubB64Url = bytesToBase64Url(hostPubRaw);
    const sessions = new Map<string, CryptoKey>();
    let sessionSeq = 0;

    async function handleHandshake(init?: RequestInit): Promise<Response> {
      const reqHeaders = new Headers(init?.headers);
      const clientPubB64 = reqHeaders.get(HEADER_E2EE_CLIENT_PUB) ?? '';
      const clientPubBytes = base64ToBytes(clientPubB64);
      const serverEcdh = (await globalThis.crypto.subtle.generateKey(
        { name: 'ECDH', namedCurve: 'P-256' },
        true,
        ['deriveBits']
      )) as CryptoKeyPair;
      const serverPubRaw = new Uint8Array(
        await globalThis.crypto.subtle.exportKey('raw', serverEcdh.publicKey)
      );
      const serverPubB64 = bytesToBase64(serverPubRaw);
      const clientPubKey = await globalThis.crypto.subtle.importKey(
        'raw',
        clientPubBytes.buffer.slice(
          clientPubBytes.byteOffset,
          clientPubBytes.byteOffset + clientPubBytes.byteLength
        ) as ArrayBuffer,
        { name: 'ECDH', namedCurve: 'P-256' },
        false,
        []
      );
      const sharedBits = await globalThis.crypto.subtle.deriveBits(
        { name: 'ECDH', public: clientPubKey },
        serverEcdh.privateKey,
        256
      );
      const aesKey = await deriveAesGcmKeyFromSharedSecret(sharedBits);
      sessionSeq += 1;
      const sessionId = `sess-${hostId}-${sessionSeq}`;
      sessions.set(sessionId, aesKey);

      const nowSec = Math.floor(Date.now() / 1000);
      const transcript = buildE2eeV2Transcript({
        hostId,
        sessionId,
        clientPubB64,
        serverPubB64,
        unixTs: nowSec,
      });
      const msgBytes = new TextEncoder().encode(transcript);
      const sigBuf = await globalThis.crypto.subtle.sign(
        { name: 'Ed25519' } as AlgorithmIdentifier,
        edKeyPair.privateKey,
        msgBytes.buffer.slice(
          msgBytes.byteOffset,
          msgBytes.byteOffset + msgBytes.byteLength
        ) as ArrayBuffer
      );
      const sigB64Url = bytesToBase64Url(new Uint8Array(sigBuf));

      return new Response(null, {
        status: 204,
        headers: {
          [HEADER_E2EE_SESSION]: sessionId,
          [HEADER_E2EE_SERVER_PUB]: serverPubB64,
          [HEADER_E2EE_VERSION]: 'v2',
          [HEADER_E2EE_HOST_ID]: hostId,
          [HEADER_E2EE_HOST_PUB]: hostPubB64Url,
          [HEADER_E2EE_TS]: String(nowSec),
          [HEADER_E2EE_SERVER_SIG]: sigB64Url,
        },
      });
    }

    async function decryptRequest(
      init?: RequestInit
    ): Promise<{ sessionId: string; key: CryptoKey; body: string }> {
      const headers = new Headers(init?.headers);
      const sessionId = headers.get(HEADER_E2EE_SESSION) ?? '';
      const key = sessions.get(sessionId);
      if (!key) {
        throw new Error(`Unknown E2EE session: ${sessionId}`);
      }
      const cipherText = typeof init?.body === 'string' ? init.body : '';
      const plainBytes = cipherText
        ? await decryptE2eePayload(key, AAD_REQ, cipherText)
        : new Uint8Array();
      return {
        sessionId,
        key,
        body: new TextDecoder().decode(plainBytes),
      };
    }

    async function encryptJsonResponse(
      key: CryptoKey,
      payload: unknown,
      status = 200
    ): Promise<Response> {
      const encoded = await encryptE2eePayload(
        key,
        AAD_RESP,
        new TextEncoder().encode(JSON.stringify(payload))
      );
      return new Response(encoded, {
        status,
        headers: {
          [HEADER_E2EE]: 'v1',
          'content-type': 'text/plain; charset=utf-8',
        },
      });
    }

    return {
      hostPubB64Url,
      sessions,
      handleHandshake,
      decryptRequest,
      encryptJsonResponse,
    };
  }

  it('exchanges POST /api/v1/auth/ws-ticket over E2EE v2, pins hostIdentityPubkey, and opens WS with dimo.ticket.*', async () => {
    vi.stubGlobal('WebSocket', MockWebSocket);
    const host = await createMockE2eeV2Host('host_secure_1');
    const pinned: string[] = [];
    let receivedTicketReqBody: Record<string, unknown> | null = null;

    const fetchMock = vi.fn(
      async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = String(input);
        if (url.endsWith('/api/v1/e2ee/handshake')) {
          return host.handleHandshake(init);
        }
        if (url.endsWith('/api/v1/auth/ws-ticket')) {
          const decrypted = await host.decryptRequest(init);
          receivedTicketReqBody = JSON.parse(decrypted.body) as Record<
            string,
            unknown
          >;
          return host.encryptJsonResponse(decrypted.key, {
            ticket: 'one-time-ws-ticket-xyz',
            expires_at_ms: Date.now() + 30_000,
          });
        }
        return new Response('not found', { status: 404 });
      }
    );
    vi.stubGlobal('fetch', fetchMock);

    const transport = new WebTransport({
      baseUrl: 'https://secure.example.com/dimo',
      token: 'device-token-secret',
      hostId: 'host_secure_1',
      onHostIdentityPinned: (pubkey) => pinned.push(pubkey),
    });

    const iter = transport
      .subscribe({
        subscription_id: 'sub-e2ee-ticket-1',
        resource: 'conversation',
        conversation_id: 'conv-e2ee-1',
        after_sequence: 0n,
      })
      [Symbol.asyncIterator]();
    const pending = iter.next();

    await vi.waitFor(() => {
      expect(MockWebSocket.instances).toHaveLength(1);
    });

    expect(pinned).toEqual([host.hostPubB64Url]);
    expect(transport.getPinnedHostIdentityPubkey()).toBe(host.hostPubB64Url);
    expect(transport.getSecurityFloor()).toBe('e2ee_required');
    expect(receivedTicketReqBody).toEqual({
      e2ee_session_id: 'sess-host_secure_1-1',
    });

    const socket = MockWebSocket.instances[0]!;
    expect(socket.url).toBe('wss://secure.example.com/dimo/api/v1/ws');
    expect(socket.protocols).toEqual([
      'dimo.v1',
      'dimo.ticket.one-time-ws-ticket-xyz',
      'dimo.e2ee.sess-host_secure_1-1',
    ]);

    transport.destroy();
    await pending;
  });

  it('falls back to dimo.token.* ONLY when /api/v1/auth/ws-ticket returns HTTP 404 or 405', async () => {
    vi.stubGlobal('WebSocket', MockWebSocket);

    for (const status of [404, 405] as const) {
      MockWebSocket.instances = [];
      vi.stubGlobal(
        'fetch',
        vi.fn(async () => ({
          ok: false,
          status,
          headers: new Headers({ 'content-type': 'application/json' }),
          json: async () => ({
            code: 'not_found',
            message: 'Legacy server without ws-ticket',
            retryable: false,
          }),
          text: async () =>
            JSON.stringify({
              code: 'not_found',
              message: 'Legacy server without ws-ticket',
              retryable: false,
            }),
        }))
      );

      const transport = new WebTransport({
        baseUrl: 'http://127.0.0.1:17891',
        token: 'legacy-token',
      });
      const iter = transport
        .subscribe({
          subscription_id: `sub-legacy-${status}`,
          resource: 'conversation',
          conversation_id: 'conv-legacy',
          after_sequence: 0n,
        })
        [Symbol.asyncIterator]();
      const pending = iter.next();
      await flushMicrotasks();

      expect(MockWebSocket.instances).toHaveLength(1);
      expect(MockWebSocket.instances[0]!.protocols).toEqual([
        'dimo.v1',
        expect.stringMatching(/^dimo\.token\./),
      ]);

      transport.destroy();
      await pending;
    }
  });

  it('does NOT fall back to dimo.token.* when /api/v1/auth/ws-ticket returns HTTP 401 or 403', async () => {
    vi.stubGlobal('WebSocket', MockWebSocket);

    for (const status of [401, 403] as const) {
      MockWebSocket.instances = [];
      const onAuthError = vi.fn();
      vi.stubGlobal(
        'fetch',
        vi.fn(async () => ({
          ok: false,
          status,
          headers: new Headers({ 'content-type': 'application/json' }),
          json: async () => ({
            code: status === 401 ? 'unauthorized' : 'forbidden',
            message: status === 401 ? 'Expired credential' : 'Forbidden',
            retryable: false,
          }),
          text: async () =>
            JSON.stringify({
              code: status === 401 ? 'unauthorized' : 'forbidden',
              message: status === 401 ? 'Expired credential' : 'Forbidden',
              retryable: false,
            }),
        }))
      );

      const transport = new WebTransport({
        baseUrl: 'http://127.0.0.1:17891',
        token: 'revoked-token',
        onAuthError,
      });
      const iter = transport
        .subscribe({
          subscription_id: `sub-auth-${status}`,
          resource: 'conversation',
          conversation_id: 'conv-auth',
          after_sequence: 0n,
        })
        [Symbol.asyncIterator]();
      const pending = iter.next();
      await flushMicrotasks();

      expect(MockWebSocket.instances).toHaveLength(0);
      if (status === 401) {
        expect(onAuthError).toHaveBeenCalledTimes(1);
      }

      transport.destroy();
      await pending;
    }
  });

  it('triggers Active Route Failover after 2 consecutive WS failures, notifies onRouteChange, and preserves cursors', async () => {
    const realSetTimeout = globalThis.setTimeout;
    vi.useFakeTimers({
      toFake: ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval'],
    });
    vi.stubGlobal('WebSocket', MockWebSocket);
    const host = await createMockE2eeV2Host('host_failover');
    const routeChanges: Array<{ baseUrl: string; routeKind: string }> = [];
    let primaryHealthy = true;

    const yieldToEventLoop = async () => {
      await new Promise<void>((resolve) => realSetTimeout(resolve, 10));
      await flushMicrotasks();
    };

    const fetchMock = vi.fn(
      async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = String(input);
        // Primary LAN endpoint (becomes dead after first drop)
        if (url.startsWith('http://192.168.1.20:17891')) {
          if (url.endsWith('/health')) {
            return new Response('unreachable', { status: 503 });
          }
          if (url.endsWith('/api/v1/e2ee/handshake')) {
            if (!primaryHealthy) {
              throw new TypeError('Failed to fetch');
            }
            return host.handleHandshake(init);
          }
          if (url.endsWith('/api/v1/auth/ws-ticket')) {
            if (!primaryHealthy) {
              throw new TypeError('Failed to fetch');
            }
            const decrypted = await host.decryptRequest(init);
            return host.encryptJsonResponse(decrypted.key, {
              ticket: 'ticket-lan-1',
              expires_at_ms: Date.now() + 30_000,
            });
          }
        }
        // Fallback direct HTTPS endpoint (healthy)
        if (url.startsWith('https://box.example.com/dimo')) {
          if (url.endsWith('/health')) {
            return new Response(
              JSON.stringify({
                status: 'ok',
                host_id: 'host_failover',
                name: 'Box',
                host_identity_pubkey: host.hostPubB64Url,
              }),
              {
                status: 200,
                headers: { 'content-type': 'application/json' },
              }
            );
          }
          if (url.endsWith('/api/v1/e2ee/handshake')) {
            return host.handleHandshake(init);
          }
          if (url.endsWith('/api/v1/auth/ws-ticket')) {
            const decrypted = await host.decryptRequest(init);
            return host.encryptJsonResponse(decrypted.key, {
              ticket: 'ticket-direct-2',
              expires_at_ms: Date.now() + 30_000,
            });
          }
        }
        return new Response('not found', { status: 404 });
      }
    );
    vi.stubGlobal('fetch', fetchMock);

    const transport = new WebTransport({
      baseUrl: 'http://192.168.1.20:17891',
      token: 'failover-token',
      hostId: 'host_failover',
      endpoints: [
        'http://192.168.1.20:17891',
        'https://box.example.com/dimo',
      ],
      onRouteChange: (info) => routeChanges.push(info),
    });

    const iter = transport
      .subscribe({
        subscription_id: 'sub-failover-1',
        resource: 'conversation',
        conversation_id: 'conv-failover-1',
        after_sequence: 0n,
      })
      [Symbol.asyncIterator]();
    const firstEventPromise = iter.next();

    for (let i = 0; i < 50 && MockWebSocket.instances.length < 1; i += 1) {
      await yieldToEventLoop();
    }
    expect(MockWebSocket.instances).toHaveLength(1);
    const firstSocket = MockWebSocket.instances[0]!;
    expect(firstSocket.url).toBe('ws://192.168.1.20:17891/api/v1/ws');
    firstSocket.open();

    // Deliver an encrypted event on the primary socket so cursor advances to 3.
    const firstKey = host.sessions.get('sess-host_failover-1')!;
    const encryptedEvent = await encryptE2eePayload(
      firstKey,
      AAD_WS,
      new TextEncoder().encode(
        JSON.stringify({
          type: 'event',
          subscription_id: 'sub-failover-1',
          event: { sequence: 3, kind: 'delta', payload: { text: 'hi' } },
        })
      )
    );
    firstSocket.onmessage?.({
      data: JSON.stringify({ type: 'e2ee', d: encryptedEvent }),
    });
    await expect(firstEventPromise).resolves.toEqual({
      done: false,
      value: { sequence: 3n, kind: 'delta', payload: { text: 'hi' } },
    });

    // Primary LAN dies: failure #1 (socket drops), then reconnect backoff fires and failure #2 occurs -> triggers failover!
    primaryHealthy = false;
    firstSocket.drop();
    for (let i = 0; i < 60 && MockWebSocket.instances.length < 2; i += 1) {
      await vi.advanceTimersByTimeAsync(50);
      await yieldToEventLoop();
    }
    expect(MockWebSocket.instances).toHaveLength(2);

    expect(transport.origin).toBe('https://box.example.com/dimo');
    expect(routeChanges).toEqual([
      { baseUrl: 'https://box.example.com/dimo', routeKind: 'direct' },
    ]);

    const secondSocket = MockWebSocket.instances[1]!;
    expect(secondSocket.url).toBe('wss://box.example.com/dimo/api/v1/ws');
    expect(secondSocket.protocols).toEqual([
      'dimo.v1',
      'dimo.ticket.ticket-direct-2',
      'dimo.e2ee.sess-host_failover-2',
    ]);
    secondSocket.open();
    for (let i = 0; i < 40 && secondSocket.sent.length < 1; i += 1) {
      await yieldToEventLoop();
    }
    expect(secondSocket.sent.length).toBeGreaterThanOrEqual(1);

    // Decrypt the re-attach frame and verify cursor 3 was preserved across route failover!
    const secondKey = host.sessions.get('sess-host_failover-2')!;
    const encryptedEnvelope = JSON.parse(secondSocket.sent[0]!) as {
      type: string;
      d: string;
    };
    expect(encryptedEnvelope.type).toBe('e2ee');
    const decryptedAttachBytes = await decryptE2eePayload(
      secondKey,
      AAD_WS,
      encryptedEnvelope.d
    );
    const reattach = JSON.parse(new TextDecoder().decode(decryptedAttachBytes));
    expect(reattach).toMatchObject({
      type: 'attach',
      request: {
        subscription_id: 'sub-failover-1',
        after_sequence: 3,
      },
    });

    transport.destroy();
  });

  it('triggers Active Route Failover when browser online event fires while disconnected', async () => {
    vi.useFakeTimers();
    vi.stubGlobal('WebSocket', MockWebSocket);
    const routeChanges: Array<{ baseUrl: string; routeKind: string }> = [];

    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url === 'http://127.0.0.1:17891/api/v1/auth/ws-ticket') {
        return new Response(
          JSON.stringify({ ticket: 't-1', expires_at_ms: Date.now() + 30_000 }),
          { status: 200, headers: { 'content-type': 'application/json' } }
        );
      }
      if (url === 'http://127.0.0.1:17891/health') {
        return new Response('down', { status: 503 });
      }
      if (url === 'http://127.0.0.1:17892/health') {
        return new Response(
          JSON.stringify({ status: 'ok', host_id: 'host_local' }),
          { status: 200, headers: { 'content-type': 'application/json' } }
        );
      }
      if (url === 'http://127.0.0.1:17892/api/v1/auth/ws-ticket') {
        return new Response(
          JSON.stringify({ ticket: 't-2', expires_at_ms: Date.now() + 30_000 }),
          { status: 200, headers: { 'content-type': 'application/json' } }
        );
      }
      return new Response('not found', { status: 404 });
    });
    vi.stubGlobal('fetch', fetchMock);

    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'local-token',
      endpoints: ['http://127.0.0.1:17891', 'http://127.0.0.1:17892'],
      onRouteChange: (info) => routeChanges.push(info),
    });

    const iter = transport
      .subscribe({
        subscription_id: 'sub-online-1',
        resource: 'conversation',
        conversation_id: 'conv-online-1',
        after_sequence: 0n,
      })
      [Symbol.asyncIterator]();
    const pending = iter.next();
    await flushMicrotasks();

    expect(MockWebSocket.instances).toHaveLength(1);
    const sock1 = MockWebSocket.instances[0]!;
    sock1.open();
    // Drop once (only 1 failure, so waiting on reconnect timer)
    sock1.drop();

    // Browser fires 'online' while disconnected -> triggers immediate failover!
    window.dispatchEvent(new Event('online'));
    await vi.advanceTimersByTimeAsync(100);
    await flushMicrotasks();

    expect(transport.origin).toBe('http://127.0.0.1:17892');
    expect(routeChanges).toEqual([
      { baseUrl: 'http://127.0.0.1:17892', routeKind: 'direct' },
    ]);
    expect(MockWebSocket.instances).toHaveLength(2);
    expect(MockWebSocket.instances[1]!.url).toBe(
      'ws://127.0.0.1:17892/api/v1/ws'
    );

    transport.destroy();
    await pending;
  });

  it('blocks plaintext fallback when securityFloor is e2ee_required or origin is a relay', async () => {
    const requestedUrls: string[] = [];
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL) => {
        const url = String(input);
        requestedUrls.push(url);
        if (url.endsWith('/api/v1/e2ee/handshake')) {
          return new Response('e2ee unavailable', { status: 500 });
        }
        return new Response(
          JSON.stringify({ operation_id: 'op-1', data: 'leaked-plaintext' }),
          { status: 200, headers: { 'content-type': 'application/json' } }
        );
      })
    );

    const floorTransport = new WebTransport({
      baseUrl: 'https://secure.example.com/dimo',
      token: 'secret-token',
      securityFloor: 'e2ee_required',
    });

    await expect(floorTransport.call('get_projects', {})).rejects.toMatchObject(
      {
        name: 'WebTransportError',
        code: 'e2ee_handshake_failed',
      }
    );
    expect(
      requestedUrls.some((u) => u.includes('/api/v1/call/get_projects'))
    ).toBe(false);

    requestedUrls.length = 0;
    const relayTransport = new WebTransport({
      baseUrl: 'https://relay.dimo-ai.com/t/host_1',
      token: 'secret-token',
    });

    await expect(relayTransport.call('get_projects', {})).rejects.toMatchObject(
      {
        name: 'WebTransportError',
        code: 'e2ee_handshake_failed',
      }
    );
    expect(
      requestedUrls.some((u) => u.includes('/api/v1/call/get_projects'))
    ).toBe(false);
  });

  it('reconnects immediately on missed pong even when socket.close() stays stuck in CLOSING without firing onclose', async () => {
    vi.useFakeTimers();

    class StuckClosingWebSocket extends MockWebSocket {
      static readonly CLOSING = 2;
      static readonly CLOSED = 3;

      override close() {
        // Simulate Chromium holding readyState === CLOSING (2) for 30-120s
        // without firing onclose on a dead TCP link.
        this.readyState = 2;
      }
    }

    vi.stubGlobal('WebSocket', StuckClosingWebSocket);
    vi.stubGlobal('fetch', createWsTicketFetchMock());
    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'remote-secret',
    });

    const iterator = transport
      .subscribe({
        subscription_id: 'sub-closing-pong-1',
        resource: 'conversation',
        conversation_id: 'conv-closing-1',
        after_sequence: 0n,
      })
      [Symbol.asyncIterator]();
    const pending = iterator.next();
    await flushMicrotasks();

    expect(MockWebSocket.instances).toHaveLength(1);
    const first = MockWebSocket.instances[0]!;
    first.open();

    // First keepalive sends ping; second keepalive sees missed pong.
    vi.advanceTimersByTime(WEB_SOCKET_KEEPALIVE_MS);
    vi.advanceTimersByTime(WEB_SOCKET_KEEPALIVE_MS);

    // Socket is stuck in CLOSING (2) and its handlers were detached.
    expect(first.readyState).toBe(2);
    expect(first.onclose).toBeNull();
    expect(first.onerror).toBeNull();

    // Transport must still reconnect immediately (after initial 300ms backoff),
    // without waiting 30-120s for first.onclose.
    await vi.advanceTimersByTimeAsync(350);
    await flushMicrotasks();
    expect(MockWebSocket.instances).toHaveLength(2);
    MockWebSocket.instances[1]!.open();

    transport.destroy();
    await pending;
  });

  it('reconnects immediately on socket.onerror even when socket.close() stays stuck in CLOSING', async () => {
    vi.useFakeTimers();

    class StuckClosingWebSocket extends MockWebSocket {
      static readonly CLOSING = 2;
      static readonly CLOSED = 3;

      override close() {
        this.readyState = 2;
      }
    }

    vi.stubGlobal('WebSocket', StuckClosingWebSocket);
    vi.stubGlobal('fetch', createWsTicketFetchMock());
    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'remote-secret',
    });

    const iterator = transport
      .subscribe({
        subscription_id: 'sub-closing-err-1',
        resource: 'conversation',
        conversation_id: 'conv-closing-2',
        after_sequence: 0n,
      })
      [Symbol.asyncIterator]();
    const pending = iterator.next();
    await flushMicrotasks();

    const first = MockWebSocket.instances[0]!;
    first.open();
    first.onerror?.();

    expect(first.readyState).toBe(2);
    expect(first.onclose).toBeNull();

    await vi.advanceTimersByTimeAsync(350);
    await flushMicrotasks();
    expect(MockWebSocket.instances).toHaveLength(2);

    transport.destroy();
    await pending;
  });

  it('wraps malformed JSON responses in a retryable WebTransportError instead of throwing raw SyntaxError', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => ({
        ok: true,
        status: 200,
        headers: new Headers({ 'content-type': 'application/json' }),
        text: async () => '<html>502 Bad Gateway</html>',
        json: async () => {
          throw new SyntaxError('Unexpected token <');
        },
      }))
    );

    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'remote-secret',
    });

    await expect(transport.call('get_projects', {})).rejects.toMatchObject({
      name: 'WebTransportError',
      code: 'invalid_json',
      retryable: true,
    });
  });

  it('recovers via keepalive when an open socket silently enters CLOSING in the active foreground without visibilitychange/online', async () => {
    vi.useFakeTimers();

    class StuckClosingWebSocket extends MockWebSocket {
      static readonly CLOSING = 2;
      static readonly CLOSED = 3;

      override close() {
        this.readyState = 2;
      }
    }

    vi.stubGlobal('WebSocket', StuckClosingWebSocket);
    vi.stubGlobal('fetch', createWsTicketFetchMock());
    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'remote-secret',
    });

    const iterator = transport
      .subscribe({
        subscription_id: 'sub-keepalive-closing-1',
        resource: 'conversation',
        conversation_id: 'conv-keepalive-closing',
        after_sequence: 0n,
      })
      [Symbol.asyncIterator]();
    const pending = iterator.next();
    await flushMicrotasks();

    expect(MockWebSocket.instances).toHaveLength(1);
    const first = MockWebSocket.instances[0]!;
    first.open();

    // Socket transitions to CLOSING (2) without firing onclose/onerror and without any visibility/online event.
    first.readyState = 2;

    // A single keepalive tick must detect CLOSING and trigger handleBrokenSocket -> reconnect.
    vi.advanceTimersByTime(WEB_SOCKET_KEEPALIVE_MS);
    expect(first.onclose).toBeNull();
    expect(first.onerror).toBeNull();

    await vi.advanceTimersByTimeAsync(450);
    await flushMicrotasks();
    expect(MockWebSocket.instances).toHaveLength(2);
    MockWebSocket.instances[1]!.open();

    transport.destroy();
    await pending;
  });

  it('recovers immediately in connectSocket/subscribe when the existing socket is stuck in CLOSING without waiting for visibilitychange/online', async () => {
    vi.useFakeTimers();

    class StuckClosingWebSocket extends MockWebSocket {
      static readonly CLOSING = 2;
      static readonly CLOSED = 3;

      override close() {
        this.readyState = 2;
      }
    }

    vi.stubGlobal('WebSocket', StuckClosingWebSocket);
    vi.stubGlobal('fetch', createWsTicketFetchMock());
    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'remote-secret',
    });

    const iter1 = transport
      .subscribe({
        subscription_id: 'sub-connect-closing-1',
        resource: 'conversation',
        conversation_id: 'conv-connect-closing-1',
        after_sequence: 0n,
      })
      [Symbol.asyncIterator]();
    const pending1 = iter1.next();
    await flushMicrotasks();

    expect(MockWebSocket.instances).toHaveLength(1);
    const first = MockWebSocket.instances[0]!;
    first.open();

    // Socket silently enters CLOSING (2) without firing onclose.
    first.readyState = 2;

    // A new subscribe() calls connectSocket(), which must detach the CLOSING socket and open a fresh one immediately.
    const iter2 = transport
      .subscribe({
        subscription_id: 'sub-connect-closing-2',
        resource: 'conversation',
        conversation_id: 'conv-connect-closing-2',
        after_sequence: 0n,
      })
      [Symbol.asyncIterator]();
    const pending2 = iter2.next();
    await flushMicrotasks();

    expect(first.onclose).toBeNull();
    expect(MockWebSocket.instances).toHaveLength(2);
    MockWebSocket.instances[1]!.open();

    transport.destroy();
    await Promise.all([pending1, pending2]);
  });

  it('notifies onReconnected hooks and emits synthetic reconnect event to patch_stream on WS reconnect', async () => {
    vi.useFakeTimers();
    vi.stubGlobal('WebSocket', MockWebSocket);
    vi.stubGlobal('fetch', createWsTicketFetchMock());
    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'remote-secret',
    });

    const instanceReconnectSpy = vi.fn();
    const globalReconnectSpy = vi.fn();
    const unsubInstance = transport.onReconnected(instanceReconnectSpy);
    const unsubGlobal = onWebTransportReconnected(globalReconnectSpy);

    const stream = transport
      .subscribe({
        subscription_id: 'sub-reconnect-signal',
        resource: 'patch_stream',
        stream: 'projects',
        args: {},
      })
      [Symbol.asyncIterator]();

    const firstNext = stream.next();
    await flushMicrotasks();
    const socket1 = MockWebSocket.instances[0]!;
    socket1.open();

    // Initial connect must NOT fire reconnect listeners or synthetic reconnect event.
    expect(instanceReconnectSpy).not.toHaveBeenCalled();
    expect(globalReconnectSpy).not.toHaveBeenCalled();

    socket1.message({
      type: 'event',
      subscription_id: 'sub-reconnect-signal',
      event: { sequence: 10, kind: 'patch', payload: 'Ready' },
    });
    await expect(firstNext).resolves.toEqual({
      done: false,
      value: { sequence: 10n, kind: 'patch', payload: 'Ready' },
    });

    // Drop and reconnect.
    const afterReconnect = stream.next();
    socket1.drop();
    await vi.advanceTimersByTimeAsync(350);
    await flushMicrotasks();
    expect(MockWebSocket.instances).toHaveLength(2);
    const socket2 = MockWebSocket.instances[1]!;
    socket2.open();

    expect(instanceReconnectSpy).toHaveBeenCalledTimes(1);
    expect(globalReconnectSpy).toHaveBeenCalledTimes(1);
    expect(globalReconnectSpy).toHaveBeenCalledWith(transport);
    await expect(afterReconnect).resolves.toEqual({
      done: false,
      value: { sequence: 0n, kind: STREAM_RECONNECT_EVENT_KIND, payload: null },
    });

    unsubInstance();
    unsubGlobal();
    await stream.return?.();
    transport.destroy();
  });

  it('rejects with retryable StreamOverflowError and detaches instead of silently dropping patches on queue overflow', async () => {
    vi.stubGlobal('WebSocket', MockWebSocket);
    vi.stubGlobal('fetch', createWsTicketFetchMock());
    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'remote-secret',
    });

    const stream = transport
      .subscribe({
        subscription_id: 'sub-overflow-1',
        resource: 'patch_stream',
        stream: 'projects',
        args: {},
      })
      [Symbol.asyncIterator]();

    // Prime subscription without pulling from queue.
    const firstPull = stream.next();
    await flushMicrotasks();
    const socket = MockWebSocket.instances[0]!;
    socket.open();

    // First message satisfies the single awaiting waiter `firstPull`.
    socket.message({
      type: 'event',
      subscription_id: 'sub-overflow-1',
      event: { sequence: 1, kind: 'patch', payload: { JsonPatch: [] } },
    });
    await expect(firstPull).resolves.toMatchObject({
      done: false,
      value: { sequence: 1n },
    });

    // Push MAX_ASYNC_EVENT_QUEUE_SIZE unread patches (fills capacity), then 1 more to overflow.
    for (let seq = 2; seq <= MAX_ASYNC_EVENT_QUEUE_SIZE + 2; seq += 1) {
      socket.message({
        type: 'event',
        subscription_id: 'sub-overflow-1',
        event: { sequence: seq, kind: 'patch', payload: { JsonPatch: [] } },
      });
    }

    // Server must be told to detach the overflowed subscription.
    const detachFrame = socket.sent
      .map((raw) => JSON.parse(raw))
      .find(
        (frame) =>
          frame.type === 'detach' && frame.subscription_id === 'sub-overflow-1'
      );
    expect(detachFrame).toBeDefined();

    // Next pull must immediately surface retryable StreamOverflowError instead of broken patches.
    await expect(stream.next()).rejects.toBeInstanceOf(StreamOverflowError);

    transport.destroy();
  });

  it('applies default 30s timeout to WebTransport.call while allowing per-call override and long-running opt-out', async () => {
    vi.useFakeTimers();
    const fetchMock = vi.fn(
      (_url: string, init?: RequestInit) =>
        new Promise((_resolve, reject) => {
          init?.signal?.addEventListener('abort', () => {
            reject(
              new DOMException('The operation was aborted.', 'AbortError')
            );
          });
        })
    );
    vi.stubGlobal('fetch', fetchMock);

    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'remote-secret',
    });

    // Default call times out at DEFAULT_CALL_REQUEST_TIMEOUT_MS (30s).
    const defaultCall = transport.call('conversation_list', {});
    const defaultExpect = expect(defaultCall).rejects.toMatchObject({
      name: 'WebTransportError',
      code: 'request_timeout',
      retryable: true,
    });
    await vi.advanceTimersByTimeAsync(DEFAULT_CALL_REQUEST_TIMEOUT_MS);
    await defaultExpect;

    // Per-call timeoutMs override takes precedence.
    const shortCall = transport.call(
      'conversation_list',
      {},
      { timeoutMs: 500 }
    );
    const shortExpect = expect(shortCall).rejects.toMatchObject({
      code: 'request_timeout',
    });
    await vi.advanceTimersByTimeAsync(500);
    await shortExpect;

    // Explicit `timeoutMs: null` opts out of default 30s timeout.
    let settled = false;
    const untimedCall = transport
      .call('conversation_list', {}, { timeoutMs: null })
      .finally(() => {
        settled = true;
      });
    await vi.advanceTimersByTimeAsync(DEFAULT_CALL_REQUEST_TIMEOUT_MS * 2);
    expect(settled).toBe(false);
    void untimedCall;
  });

  it('preserves x-dimo-incarnation across E2EE response decryption and triggers stale incarnation mismatch cleanly', async () => {
    const host = await createMockE2eeV2Host('host_incarnation_e2ee');
    let serverIncarnation = 'inc-e2ee-1';

    const fetchMock = vi.fn(
      async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = String(input);
        if (url.endsWith('/api/v1/e2ee/handshake')) {
          return host.handleHandshake(init);
        }
        if (url.endsWith('/api/v1/call/get_projects')) {
          const decrypted = await host.decryptRequest(init);
          const encoded = await encryptE2eePayload(
            decrypted.key,
            AAD_RESP,
            new TextEncoder().encode(
              JSON.stringify({
                operation_id: 'op-e2ee-inc',
                data: ['p1'],
              })
            )
          );
          return new Response(encoded, {
            status: 200,
            headers: {
              [HEADER_E2EE]: 'v2',
              'content-type': 'text/plain; charset=utf-8',
              'x-dimo-incarnation': serverIncarnation,
            },
          });
        }
        return new Response('not found', { status: 404 });
      }
    );
    vi.stubGlobal('fetch', fetchMock);

    const transport = new WebTransport({
      baseUrl: 'https://secure.example.com/dimo',
      token: 'device-token-secret',
      hostId: 'host_incarnation_e2ee',
      incarnation: 'inc-e2ee-1',
    });

    // Matching incarnation succeeds through E2EE decryption.
    await expect(transport.call('get_projects', {})).resolves.toEqual(['p1']);

    // Server restarts with a new incarnation: decrypted response retains x-dimo-incarnation,
    // so IncarnationGuard detects the mismatch instead of silently accepting stale output.
    serverIncarnation = 'inc-e2ee-2';
    await expect(transport.call('get_projects', {})).rejects.toMatchObject({
      name: 'WebTransportError',
      code: 'stale_incarnation',
      retryable: true,
    });

    transport.destroy();
  });

  it('multiplexes concurrent host_event listeners on the same channel with ref-counted attach/detach and re-attach', async () => {
    vi.stubGlobal('WebSocket', MockWebSocket);
    vi.stubGlobal('fetch', createWsTicketFetchMock());
    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'remote-secret',
    });

    const received1: unknown[] = [];
    const received2: unknown[] = [];
    const received3: unknown[] = [];
    const sharedHandler = vi.fn((payload: unknown) => received3.push(payload));

    const [unlisten1, unlisten2, unlisten3a, unlisten3b] = await Promise.all([
      transport.listen('agent-events', (payload) => received1.push(payload)),
      transport.listen('agent-events', (payload) => received2.push(payload)),
      transport.listen('agent-events', sharedHandler),
      transport.listen('agent-events', sharedHandler),
    ]);
    await flushMicrotasks();

    expect(MockWebSocket.instances).toHaveLength(1);
    const socket = MockWebSocket.instances[0]!;
    socket.open();

    const parsedFrames = () => socket.sent.map((raw) => JSON.parse(raw));
    const initialAttaches = parsedFrames().filter((f) => f.type === 'attach');
    expect(initialAttaches).toHaveLength(1);
    expect(initialAttaches[0].request.channel).toBe('agent-events');
    const firstSubId = initialAttaches[0].request.subscription_id as string;

    socket.message({
      type: 'event',
      subscription_id: firstSubId,
      event: { sequence: 1, kind: 'agent-events', payload: { seq: 1 } },
    });
    await flushMicrotasks();

    expect(received1).toEqual([{ seq: 1 }]);
    expect(received2).toEqual([{ seq: 1 }]);
    expect(received3).toEqual([{ seq: 1 }, { seq: 1 }]);

    // Unsubscribing 1 of 4 (plus an idempotent repeat call) must NOT send detach.
    unlisten1();
    unlisten1();
    expect(parsedFrames().filter((f) => f.type === 'detach')).toHaveLength(0);

    // Removing one registration of the duplicate callback keeps the other active.
    unlisten3a();
    expect(parsedFrames().filter((f) => f.type === 'detach')).toHaveLength(0);

    socket.message({
      type: 'event',
      subscription_id: firstSubId,
      event: { sequence: 2, kind: 'agent-events', payload: { seq: 2 } },
    });
    await flushMicrotasks();

    expect(received1).toEqual([{ seq: 1 }]);
    expect(received2).toEqual([{ seq: 1 }, { seq: 2 }]);
    expect(received3).toEqual([{ seq: 1 }, { seq: 1 }, { seq: 2 }]);

    // Unsubscribing remaining listeners sends exactly 1 detach on the final one.
    unlisten2();
    expect(parsedFrames().filter((f) => f.type === 'detach')).toHaveLength(0);

    unlisten3b();
    const detaches = parsedFrames().filter((f) => f.type === 'detach');
    expect(detaches).toHaveLength(1);
    expect(detaches[0].subscription_id).toBe(firstSubId);

    // Re-subscribing after full detach sends a fresh attach with a new subscription_id.
    const receivedAfterReattach: unknown[] = [];
    const reattachPromise = transport.listen('agent-events', (payload) => {
      receivedAfterReattach.push(payload);
    });
    const allAttaches = parsedFrames().filter((f) => f.type === 'attach');
    expect(allAttaches).toHaveLength(2);
    const secondSubId = allAttaches[1].request.subscription_id as string;
    expect(secondSubId).not.toBe(firstSubId);

    socket.message({ type: 'ready', subscription_id: secondSubId });
    const unlistenReattached = await reattachPromise;

    socket.message({
      type: 'event',
      subscription_id: secondSubId,
      event: { sequence: 1, kind: 'agent-events', payload: { seq: 3 } },
    });
    await flushMicrotasks();
    expect(receivedAfterReattach).toEqual([{ seq: 3 }]);

    unlistenReattached();
    transport.destroy();
  });

  it('deduplicates concurrent in-flight attach on an open socket and survives caller 1 unsubscribing before caller 2 resolves', async () => {
    vi.stubGlobal('WebSocket', MockWebSocket);
    vi.stubGlobal('fetch', createWsTicketFetchMock());
    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'remote-secret',
    });

    // Establish an already-open socket via an unrelated anchor channel.
    const stopAnchor = await transport.listen('anchor-channel', () => {});
    await flushMicrotasks();
    const socket = MockWebSocket.instances[0]!;
    socket.open();
    const anchorAttach = JSON.parse(socket.sent[0]!);
    socket.message({
      type: 'ready',
      subscription_id: anchorAttach.request.subscription_id,
    });

    const received1: unknown[] = [];
    const received2: unknown[] = [];
    const received3: unknown[] = [];

    // Three concurrent callers subscribe while the socket is OPEN before `ready` arrives.
    const p1 = transport.listen('conversation-events:c1', (p) =>
      received1.push(p)
    );
    const p2 = transport.listen('conversation-events:c1', (p) =>
      received2.push(p)
    );
    const p3 = transport.listen('conversation-events:c1', (p) =>
      received3.push(p)
    );

    const channelAttaches = socket.sent
      .map((raw) => JSON.parse(raw))
      .filter(
        (f) =>
          f.type === 'attach' && f.request.channel === 'conversation-events:c1'
      );
    expect(channelAttaches).toHaveLength(1);
    const subId = channelAttaches[0].request.subscription_id as string;

    // Caller 1 immediately unsubscribes in its first `.then()` before p2/p3 continuations run.
    let unlisten1Ran = false;
    const p1Unsubscribed = p1.then((unlisten1) => {
      unlisten1();
      unlisten1Ran = true;
    });

    socket.message({ type: 'ready', subscription_id: subId });
    await p1Unsubscribed;
    const [unlisten2, unlisten3] = await Promise.all([p2, p3]);
    expect(unlisten1Ran).toBe(true);

    // Must NOT have sent detach while callers 2 and 3 remain active.
    const detachesSoFar = socket.sent
      .map((raw) => JSON.parse(raw))
      .filter((f) => f.type === 'detach' && f.subscription_id === subId);
    expect(detachesSoFar).toHaveLength(0);

    socket.message({
      type: 'event',
      subscription_id: subId,
      event: {
        sequence: 1,
        kind: 'conversation-events:c1',
        payload: 'msg-1',
      },
    });
    await flushMicrotasks();

    expect(received1).toEqual([]);
    expect(received2).toEqual(['msg-1']);
    expect(received3).toEqual(['msg-1']);

    unlisten2();
    unlisten3();
    const finalDetaches = socket.sent
      .map((raw) => JSON.parse(raw))
      .filter((f) => f.type === 'detach' && f.subscription_id === subId);
    expect(finalDetaches).toHaveLength(1);

    stopAnchor();
    transport.destroy();
  });

  it('isolates throwing listeners and handles unsubscribes during event dispatch safely', async () => {
    vi.stubGlobal('WebSocket', MockWebSocket);
    vi.stubGlobal('fetch', createWsTicketFetchMock());
    const errorSpy = vi.spyOn(console, 'error').mockImplementation(() => {});
    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'remote-secret',
    });

    const received2: unknown[] = [];
    const received3: unknown[] = [];
    const siblingStop: { unlisten2?: () => void } = {};

    const unlisten1 = await transport.listen('dispatch-safety', (payload) => {
      // Unsubscribe sibling 2 mid-dispatch and throw — sibling 3 must still receive payload.
      siblingStop.unlisten2?.();
      throw new Error(`listener failure for ${String(payload)}`);
    });
    siblingStop.unlisten2 = await transport.listen(
      'dispatch-safety',
      (payload) => {
        received2.push(payload);
      }
    );
    const unlisten3 = await transport.listen('dispatch-safety', (payload) => {
      received3.push(payload);
    });
    await flushMicrotasks();

    const socket = MockWebSocket.instances[0]!;
    socket.open();
    const subId = JSON.parse(socket.sent[0]!).request.subscription_id as string;

    socket.message({
      type: 'event',
      subscription_id: subId,
      event: { sequence: 1, kind: 'dispatch-safety', payload: 'first' },
    });
    await flushMicrotasks();

    expect(errorSpy).toHaveBeenCalledTimes(1);
    expect(received2).toEqual([]);
    expect(received3).toEqual(['first']);

    // Subscription must still be healthy after a listener threw.
    unlisten1();
    socket.message({
      type: 'event',
      subscription_id: subId,
      event: { sequence: 2, kind: 'dispatch-safety', payload: 'second' },
    });
    await flushMicrotasks();
    expect(received3).toEqual(['first', 'second']);

    // Last listener unsubscribing during dispatch sends detach cleanly.
    const unlistenSelf = await transport.listen('dispatch-safety', () => {
      unlisten3?.();
      unlistenSelf();
    });
    socket.message({
      type: 'event',
      subscription_id: subId,
      event: { sequence: 3, kind: 'dispatch-safety', payload: 'third' },
    });
    await flushMicrotasks();

    const detaches = socket.sent
      .map((raw) => JSON.parse(raw))
      .filter((f) => f.type === 'detach' && f.subscription_id === subId);
    expect(detaches).toHaveLength(1);

    errorSpy.mockRestore();
    transport.destroy();
  });

  it('re-attaches each active unique host_event channel only once after socket reconnect', async () => {
    vi.useFakeTimers();
    vi.stubGlobal('WebSocket', MockWebSocket);
    vi.stubGlobal('fetch', createWsTicketFetchMock());
    const transport = new WebTransport({
      baseUrl: 'http://127.0.0.1:17891',
      token: 'remote-secret',
    });

    const a1 = vi.fn();
    const a2 = vi.fn();
    const a3 = vi.fn();
    const b1 = vi.fn();
    const b2 = vi.fn();

    const stops = await Promise.all([
      transport.listen('agent-events', a1),
      transport.listen('agent-events', a2),
      transport.listen('agent-events', a3),
      transport.listen('projects-changed', b1),
      transport.listen('projects-changed', b2),
    ]);
    await flushMicrotasks();

    const socket1 = MockWebSocket.instances[0]!;
    socket1.open();
    const initialAttaches = socket1.sent
      .map((raw) => JSON.parse(raw))
      .filter((f) => f.type === 'attach');
    expect(initialAttaches).toHaveLength(2);

    socket1.drop();
    await vi.advanceTimersByTimeAsync(350);
    await flushMicrotasks();

    expect(MockWebSocket.instances).toHaveLength(2);
    const socket2 = MockWebSocket.instances[1]!;
    socket2.open();

    const reattaches = socket2.sent
      .map((raw) => JSON.parse(raw))
      .filter((f) => f.type === 'attach');
    expect(reattaches).toHaveLength(2);
    const agentAttach = reattaches.find(
      (f) => f.request.channel === 'agent-events'
    );
    const projectsAttach = reattaches.find(
      (f) => f.request.channel === 'projects-changed'
    );
    expect(agentAttach).toBeDefined();
    expect(projectsAttach).toBeDefined();

    socket2.message({
      type: 'event',
      subscription_id: agentAttach.request.subscription_id,
      event: { sequence: 1, kind: 'agent-events', payload: 'reconnected-a' },
    });
    socket2.message({
      type: 'event',
      subscription_id: projectsAttach.request.subscription_id,
      event: {
        sequence: 1,
        kind: 'projects-changed',
        payload: 'reconnected-b',
      },
    });
    await vi.advanceTimersByTimeAsync(0);

    expect(a1).toHaveBeenCalledWith('reconnected-a');
    expect(a2).toHaveBeenCalledWith('reconnected-a');
    expect(a3).toHaveBeenCalledWith('reconnected-a');
    expect(b1).toHaveBeenCalledWith('reconnected-b');
    expect(b2).toHaveBeenCalledWith('reconnected-b');

    for (const stop of stops) {
      stop();
    }
    transport.destroy();
  });
});
