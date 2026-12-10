import { afterEach, describe, expect, it, vi } from 'vitest';

import {
  IPC_CHANNELS,
  SIDECAR_EXITED_EVENT,
  SIDECAR_READY_EVENT,
  SIDECAR_RESTARTED_EVENT,
  type ElectronPublicBackendInfo,
  type HostJsonResponse,
  type HostRpcProxyResponse,
} from '../shared/ipcContract';

const ipcMocks = vi.hoisted(() => ({
  sendSync: vi.fn(),
  invoke: vi.fn(),
  send: vi.fn(),
  onListeners: new Map<string, (...args: unknown[]) => void>(),
  executeInMainWorld: vi.fn(),
  exposeInMainWorld: vi.fn(),
}));

vi.mock('electron', () => ({
  contextBridge: {
    executeInMainWorld: ipcMocks.executeInMainWorld,
    exposeInMainWorld: ipcMocks.exposeInMainWorld,
  },
  ipcRenderer: {
    sendSync: ipcMocks.sendSync,
    invoke: ipcMocks.invoke,
    send: ipcMocks.send,
    on: vi.fn((channel: string, listener: (...args: unknown[]) => void) => {
      ipcMocks.onListeners.set(channel, listener);
    }),
    removeListener: vi.fn(),
  },
  webUtils: {
    getPathForFile: vi.fn(() => ''),
  },
}));

interface ExposedBridge {
  backend?: ElectronPublicBackendInfo & { token?: unknown };
  getBackend: () => (ElectronPublicBackendInfo & { token?: unknown }) | undefined;
  restartSidecar: () => Promise<ElectronPublicBackendInfo & { token?: unknown }>;
  reportSidecarStall: (report?: Record<string, unknown>) => Promise<unknown>;
  events: {
    listen: <T = unknown>(
      event: string,
      handler: (payload: T) => void
    ) => Promise<() => void>;
  };
  hostRpc: {
    call: (req: {
      command: string;
      args?: Record<string, unknown>;
      requestId?: string;
      operationId?: string;
      incarnation?: string;
    }) => Promise<HostRpcProxyResponse>;
    cancel: (requestId: string) => void;
    requestJson: (req: {
      path: string;
      method?: string;
      body?: unknown;
      incarnation?: string;
    }) => Promise<HostJsonResponse>;
    issueWsTicket: (options?: {
      e2eeSessionId?: string;
    }) => Promise<{ ticket: string; incarnation?: string }>;
    healthPing: (options?: {
      timeoutMs?: number;
    }) => Promise<{ ok: boolean; status?: number; incarnation?: string }>;
    capabilities: (options?: { forceRefresh?: boolean }) => Promise<{
      protocol_version: string;
      capabilities: string[];
    }>;
    fetchPluginArtifact: (urlOrPath: string) => Promise<
      | {
          ok: true;
          status: number;
          text: string;
          contentType?: string;
          incarnation?: string;
        }
      | {
          ok: false;
          status?: number;
          code: string;
          message: string;
          retryable: boolean;
          incarnation?: string;
        }
    >;
  };
}

describe('Preload scoped closure security & direct data-plane RPC', () => {
  const originalWindow = globalThis.window;
  const originalDocument = globalThis.document;
  const originalFetch = globalThis.fetch;

  afterEach(() => {
    ipcMocks.sendSync.mockReset();
    ipcMocks.invoke.mockReset();
    ipcMocks.send.mockReset();
    ipcMocks.onListeners.clear();
    ipcMocks.executeInMainWorld.mockReset();
    ipcMocks.exposeInMainWorld.mockReset();
    Object.defineProperty(globalThis, 'window', {
      value: originalWindow,
      configurable: true,
      writable: true,
    });
    Object.defineProperty(globalThis, 'document', {
      value: originalDocument,
      configurable: true,
      writable: true,
    });
    globalThis.fetch = originalFetch;
    vi.restoreAllMocks();
  });

  async function loadPreloadBridge(initialBootstrap: Record<string, unknown>) {
    Object.defineProperty(globalThis, 'window', {
      value: {
        addEventListener: vi.fn(),
        removeEventListener: vi.fn(),
      },
      configurable: true,
      writable: true,
    });
    Object.defineProperty(globalThis, 'document', {
      value: {
        addEventListener: vi.fn(),
        removeEventListener: vi.fn(),
        documentElement: { dataset: {} as Record<string, string> },
      },
      configurable: true,
      writable: true,
    });

    ipcMocks.sendSync.mockReturnValueOnce(initialBootstrap);

    let exposedBridge: ExposedBridge | undefined;
    ipcMocks.executeInMainWorld.mockImplementationOnce(
      (opts: { func: (...args: unknown[]) => void; args?: unknown[] }) => {
        const bridgeArg = opts.args?.[0] as ExposedBridge;
        const getBackendFn = opts.args?.[1] as ExposedBridge['getBackend'];
        const target: Record<string, unknown> = {};
        for (const key of Object.keys(bridgeArg)) {
          if (key !== 'backend' && key !== 'sidecarStatus') {
            target[key] = (bridgeArg as unknown as Record<string, unknown>)[key];
          }
        }
        Object.defineProperty(target, 'backend', {
          get: () => getBackendFn(),
          enumerable: true,
          configurable: false,
        });
        exposedBridge = target as unknown as ExposedBridge;
      }
    );

    vi.resetModules();
    await import('./index');
    expect(exposedBridge).toBeDefined();
    return exposedBridge!;
  }

  it('never exposes raw DIMO_DESKTOP_TOKEN on window.dimoDesktop, events, or restartSidecar, while executing direct fetch RPCs', async () => {
    const SECRET_1 = 'super-secret-desktop-bearer-token-incarnation-1';
    const SECRET_2 = 'super-secret-desktop-bearer-token-incarnation-2';

    const bridge = await loadPreloadBridge({
      platform: 'win32',
      windowLabel: 'main',
      appVersion: '0.5.5',
      gpuMode: 'hardware',
      sidecarStatus: 'running',
      backend: {
        baseUrl: 'https://127.0.0.1:41234',
        wsUrl: 'wss://127.0.0.1:41234/api/v1/ws',
        token: SECRET_1,
        incarnation: 'inc-1',
        protocolMode: 'h2-tls',
        effectiveScheme: 'https',
        dataDir: '/tmp/dimo',
      },
    });

    // 1. Token MUST NOT appear on window.dimoDesktop.backend or getBackend()
    expect(bridge.backend).toEqual({
      baseUrl: 'https://127.0.0.1:41234',
      wsUrl: 'wss://127.0.0.1:41234/api/v1/ws',
      incarnation: 'inc-1',
      protocolMode: 'h2-tls',
      effectiveScheme: 'https',
      dataDir: '/tmp/dimo',
    });
    expect('token' in (bridge.backend ?? {})).toBe(false);
    expect(bridge.backend?.token).toBeUndefined();
    expect('token' in (bridge.getBackend() ?? {})).toBe(false);
    expect(JSON.stringify(bridge.backend)).not.toContain(SECRET_1);

    // 2. Direct RPC call goes straight to fetch() with private bearer token and ZERO Main IPC proxy!
    const fetchCalls: Array<{ url: string; init?: RequestInit }> = [];
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      fetchCalls.push({ url, init });
      if (url.endsWith('/api/v1/call/get_projects')) {
        return new Response(JSON.stringify({ operation_id: 'op-1', data: ['p1'] }), {
          status: 200,
          headers: {
            'Content-Type': 'application/json',
            'x-dimo-incarnation': 'inc-1',
          },
        });
      }
      if (url.endsWith('/api/v1/auth/ws-ticket')) {
        return new Response(
          JSON.stringify({ ticket: 'one-time-ws-ticket', expires_at_ms: 999999 }),
          { status: 200, headers: { 'Content-Type': 'application/json' } }
        );
      }
      if (url.endsWith('/api/v1/health')) {
        return new Response(
          JSON.stringify({ status: 'ok', incarnation: 'inc-1' }),
          { status: 200, headers: { 'Content-Type': 'application/json' } }
        );
      }
      if (url.endsWith('/api/v1/host/connectivity/status')) {
        return new Response(JSON.stringify({ online: true }), {
          status: 200,
          headers: { 'Content-Type': 'application/json' },
        });
      }
      return new Response('not found', { status: 404 });
    }) as typeof fetch;

    const rpcRes = await bridge.hostRpc.call({
      command: 'get_projects',
      args: { limit: 5 },
      operationId: 'op-1',
      requestId: 'req-1',
      incarnation: 'inc-1',
    });
    expect(rpcRes).toEqual({
      ok: true,
      status: 200,
      bodyText: JSON.stringify({ operation_id: 'op-1', data: ['p1'] }),
      incarnation: 'inc-1',
    });
    // Zero Main IPC invoke for data-plane RPC!
    expect(ipcMocks.invoke).not.toHaveBeenCalled();
    expect(fetchCalls[0]?.url).toBe('https://127.0.0.1:41234/api/v1/call/get_projects');
    expect(
      (fetchCalls[0]?.init?.headers as Record<string, string>)?.Authorization
    ).toBe(`Bearer ${SECRET_1}`);

    // Disallowed command & unsafe JSON path rejected in preload before hitting network
    const badCmd = await bridge.hostRpc.call({ command: '../evil' });
    expect(badCmd).toMatchObject({ ok: false, status: 403, code: 'forbidden' });
    const badPath = await bridge.hostRpc.requestJson({
      path: 'https://evil.example/steal',
    });
    expect(badPath).toMatchObject({ ok: false, status: 400, code: 'bad_request' });

    // Scoped WS ticket issuance returns ONLY the one-time ticket, never the bearer token
    const wsTicket = await bridge.hostRpc.issueWsTicket();
    expect(wsTicket).toEqual({
      ticket: 'one-time-ws-ticket',
      expiresAtMs: 999999,
      incarnation: 'inc-1',
    });
    expect(JSON.stringify(wsTicket)).not.toContain(SECRET_1);

    // Direct JSON fetch & health ping work
    const jsonRes = await bridge.hostRpc.requestJson({
      path: '/api/v1/host/connectivity/status',
    });
    expect(jsonRes).toMatchObject({ ok: true, status: 200 });
    const pingRes = await bridge.hostRpc.healthPing({ timeoutMs: 2_000 });
    expect(pingRes).toEqual({ ok: true, status: 200, incarnation: 'inc-1' });

    // 3. sidecar-ready / sidecar-restarted events strip token before delivering to Main World listeners
    const receivedEvents: unknown[] = [];
    await bridge.events.listen(SIDECAR_RESTARTED_EVENT, (payload) => {
      receivedEvents.push(payload);
    });
    await bridge.events.listen(SIDECAR_READY_EVENT, (payload) => {
      receivedEvents.push(payload);
    });

    const eventsListener = ipcMocks.onListeners.get(IPC_CHANNELS.EVENTS_MESSAGE)!;
    eventsListener(
      {},
      {
        event: SIDECAR_RESTARTED_EVENT,
        payload: {
          backend: {
            baseUrl: 'https://127.0.0.1:41235',
            wsUrl: 'wss://127.0.0.1:41235/api/v1/ws',
            token: SECRET_2,
            incarnation: 'inc-2',
            protocolMode: 'h2-tls',
            effectiveScheme: 'https',
          },
          attempt: 1,
        },
      }
    );

    expect(receivedEvents).toHaveLength(1);
    expect(JSON.stringify(receivedEvents[0])).not.toContain(SECRET_2);
    expect(bridge.backend?.incarnation).toBe('inc-2');
    expect('token' in (bridge.backend ?? {})).toBe(false);

    // Stale incarnation request is rejected immediately
    const staleRpc = await bridge.hostRpc.call({
      command: 'get_projects',
      incarnation: 'inc-1',
    });
    expect(staleRpc).toMatchObject({
      ok: false,
      code: 'stale_incarnation',
      incarnation: 'inc-2',
    });

    // 4. restartSidecar returns sanitized public info without token
    ipcMocks.invoke.mockResolvedValueOnce({
      baseUrl: 'http://127.0.0.1:41236',
      wsUrl: 'ws://127.0.0.1:41236/api/v1/ws',
      token: 'secret-3',
      incarnation: 'inc-3',
      protocolMode: 'http1-fallback',
      effectiveScheme: 'http',
    });
    const restarted = await bridge.restartSidecar();
    expect(restarted).toEqual({
      baseUrl: 'http://127.0.0.1:41236',
      wsUrl: 'ws://127.0.0.1:41236/api/v1/ws',
      incarnation: 'inc-3',
      protocolMode: 'http1-fallback',
      effectiveScheme: 'http',
    });
    expect('token' in restarted).toBe(false);
    expect(JSON.stringify(restarted)).not.toContain('secret-3');
  });

  it('aborts in-flight direct calls and clears backend on SIDECAR_EXITED_EVENT with willRestart: true until SIDECAR_RESTARTED_EVENT arrives', async () => {
    const SECRET_OLD = 'old-incarnation-secret-token-value';
    const SECRET_NEW = 'new-incarnation-secret-token-value';
    const bridge = await loadPreloadBridge({
      platform: 'win32',
      windowLabel: 'main',
      appVersion: '0.5.5',
      gpuMode: 'hardware',
      sidecarStatus: 'running',
      backend: {
        baseUrl: 'https://127.0.0.1:41240',
        wsUrl: 'wss://127.0.0.1:41240/api/v1/ws',
        token: SECRET_OLD,
        incarnation: 'inc-old',
        protocolMode: 'h2-tls',
        effectiveScheme: 'https',
      },
    });

    let capturedSignal: AbortSignal | undefined;
    globalThis.fetch = vi.fn((input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.startsWith('https://127.0.0.1:41240/')) {
        capturedSignal = init?.signal ?? undefined;
        return new Promise<Response>((_resolve, reject) => {
          init?.signal?.addEventListener('abort', () => {
            reject(new DOMException('Aborted', 'AbortError'));
          });
        });
      }
      return Promise.resolve(
        new Response(JSON.stringify({ operation_id: 'op-new', data: { ok: true } }), {
          status: 200,
          headers: {
            'Content-Type': 'application/json',
            'x-dimo-incarnation': 'inc-new',
          },
        })
      );
    }) as typeof fetch;

    const inFlight = bridge.hostRpc.call({
      command: 'get_projects',
      requestId: 'req-inflight-1',
      incarnation: 'inc-old',
    });
    await Promise.resolve();
    expect(capturedSignal?.aborted).toBe(false);

    const eventsListener = ipcMocks.onListeners.get(IPC_CHANNELS.EVENTS_MESSAGE)!;
    eventsListener(
      {},
      {
        event: SIDECAR_EXITED_EVENT,
        payload: { willRestart: true, attempt: 1, maxAttempts: 5 },
      }
    );

    // Backend must be cleared immediately and in-flight call must abort with stale_incarnation.
    expect(bridge.backend).toBeUndefined();
    expect(bridge.getBackend()).toBeUndefined();
    expect(capturedSignal?.aborted).toBe(true);
    await expect(inFlight).resolves.toMatchObject({
      ok: false,
      code: 'stale_incarnation',
      retryable: true,
    });

    // Direct preload calls during restart return sidecar_unavailable (caller parks on readyWaiters).
    const duringRestart = await bridge.hostRpc.call({ command: 'get_projects' });
    expect(duringRestart).toMatchObject({
      ok: false,
      code: 'sidecar_unavailable',
      retryable: true,
    });

    // Once SIDECAR_RESTARTED_EVENT installs the replacement backend, calls succeed against the new incarnation.
    eventsListener(
      {},
      {
        event: SIDECAR_RESTARTED_EVENT,
        payload: {
          backend: {
            baseUrl: 'https://127.0.0.1:41241',
            wsUrl: 'wss://127.0.0.1:41241/api/v1/ws',
            token: SECRET_NEW,
            incarnation: 'inc-new',
            protocolMode: 'h2-tls',
            effectiveScheme: 'https',
          },
          attempt: 1,
        },
      }
    );
    expect(bridge.backend?.incarnation).toBe('inc-new');
    const recovered = await bridge.hostRpc.call({
      command: 'get_projects',
      incarnation: 'inc-new',
    });
    expect(recovered).toMatchObject({
      ok: true,
      status: 200,
      incarnation: 'inc-new',
    });
  });

  it('fetches authenticated runtime plugin artifacts via hostRpc.fetchPluginArtifact without exposing bearer tokens and blocks unsafe targets', async () => {
    const SECRET = 'plugin-artifact-secret-token-value';
    const bridge = await loadPreloadBridge({
      platform: 'win32',
      windowLabel: 'main',
      appVersion: '0.5.5',
      gpuMode: 'hardware',
      sidecarStatus: 'running',
      backend: {
        baseUrl: 'https://127.0.0.1:41250',
        wsUrl: 'wss://127.0.0.1:41250/api/v1/ws',
        token: SECRET,
        incarnation: 'inc-art',
        protocolMode: 'h2-tls',
        effectiveScheme: 'https',
      },
    });

    const fetched: Array<{ url: string; auth?: string }> = [];
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const headers = (init?.headers ?? {}) as Record<string, string>;
      fetched.push({ url: String(input), auth: headers.Authorization });
      return new Response('export const pluginOk = true;\n', {
        status: 200,
        headers: {
          'Content-Type': 'text/javascript; charset=utf-8',
          'x-dimo-incarnation': 'inc-art',
        },
      });
    }) as typeof fetch;

    // Supports http://127.0.0.1:<same-port> URLs (normalizing to pinned conn.baseUrl) and relative paths.
    const fromHttpUrl = await bridge.hostRpc.fetchPluginArtifact(
      'http://127.0.0.1:41250/api/v1/plugin-artifacts/demo.plugin/app/main.js?v=1'
    );
    expect(fromHttpUrl).toEqual({
      ok: true,
      status: 200,
      text: 'export const pluginOk = true;\n',
      contentType: 'text/javascript; charset=utf-8',
      incarnation: 'inc-art',
    });
    expect(fetched[0]).toEqual({
      url: 'https://127.0.0.1:41250/api/v1/plugin-artifacts/demo.plugin/app/main.js?v=1',
      auth: `Bearer ${SECRET}`,
    });

    const fromRelative = await bridge.hostRpc.fetchPluginArtifact(
      '/api/v1/plugin-artifacts/demo.plugin/app/chunk.js'
    );
    expect(fromRelative).toMatchObject({ ok: true, status: 200 });
    expect(fetched[1]?.url).toBe(
      'https://127.0.0.1:41250/api/v1/plugin-artifacts/demo.plugin/app/chunk.js'
    );

    // Rejects remote origins, different loopback ports, non-artifact API routes, and traversal.
    for (const unsafe of [
      'https://evil.example/api/v1/plugin-artifacts/demo/main.js',
      'http://127.0.0.1:9999/api/v1/plugin-artifacts/demo/main.js',
      '/api/v1/capabilities',
      '/api/v1/plugin-artifacts/demo/../../secret.txt',
      'https://127.0.0.1:41250/api/v1/call/get_projects',
    ]) {
      const rejected = await bridge.hostRpc.fetchPluginArtifact(unsafe);
      expect(rejected).toMatchObject({
        ok: false,
        status: 400,
        code: 'bad_request',
      });
    }
    expect(fetched).toHaveLength(2);
  });
});
