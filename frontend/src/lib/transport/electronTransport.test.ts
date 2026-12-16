import { afterEach, describe, expect, it, vi } from 'vitest';

import type { DesktopShellBridge } from '@/lib/desktopShell';
import type { RemoteEvent, ServerCapabilities } from './backendTransport';
import {
  ElectronTransport,
  getElectronBackendTransport,
  resetElectronBackendTransportForTests,
  setElectronBackendTransportForTests,
} from './electronTransport';
import {
  electronRemoteDesktopBridge,
  resetRemoteDesktopMultiplexersForTests,
} from './remoteDesktopTransport';
import {
  configuredBackendTransport,
  getLocalDesktopTransport,
} from './transportRegistry';
import type { WebTransport } from './webTransport';

function createMockWebTransport(): {
  transport: WebTransport;
  emitWsEvent: (event: string, payload: unknown) => void;
} {
  const wsListeners = new Map<string, Set<(payload: unknown) => void>>();
  const transport = {
    environment: 'web',
    origin: 'http://127.0.0.1:4100',
    call: vi.fn(async (command: string, args?: Record<string, unknown>) => ({
      via: 'web',
      command,
      args,
    })),
    capabilities: vi.fn(
      async (): Promise<ServerCapabilities> => ({
        protocol_version: '1.0',
        server_version: '0.5.2',
        minimum_client_version: '0.5.0',
        capabilities: ['host_events'],
      })
    ),
    listen: vi.fn(
      async (event: string, handler: (payload: unknown) => void) => {
        let set = wsListeners.get(event);
        if (!set) {
          set = new Set();
          wsListeners.set(event, set);
        }
        set.add(handler);
        return () => {
          set?.delete(handler);
        };
      }
    ),
    subscribe: vi.fn(function* () {
      // empty async generator mock
    } as unknown as WebTransport['subscribe']),
    artifactPreviewUrl: vi.fn(
      (lease: { leaseId: string; capabilityToken: string }) =>
        `http://127.0.0.1:4100/api/v1/previews/${lease.leaseId}/c/${lease.capabilityToken}/`
    ),
    reconfigure: vi.fn(),
    destroy: vi.fn(),
  } as unknown as WebTransport;

  return {
    transport,
    emitWsEvent(event: string, payload: unknown) {
      for (const handler of wsListeners.get(event) ?? []) {
        handler(payload);
      }
    },
  };
}

function createMockShell(): {
  shell: DesktopShellBridge;
  emitIpcEvent: (event: string, payload: unknown) => void;
} {
  const ipcListeners = new Map<string, Set<(payload: unknown) => void>>();
  const shell = {
    kind: 'electron',
    invoke: vi.fn(async (command: string, args?: Record<string, unknown>) => ({
      via: 'shell',
      command,
      args,
    })),
    events: {
      listen: vi.fn(
        async (event: string, handler: (payload: unknown) => void) => {
          let set = ipcListeners.get(event);
          if (!set) {
            set = new Set();
            ipcListeners.set(event, set);
          }
          set.add(handler);
          return () => {
            set?.delete(handler);
          };
        }
      ),
      emit: vi.fn(async () => undefined),
    },
    getWindowLabel: () => 'main',
  } as unknown as DesktopShellBridge;

  return {
    shell,
    emitIpcEvent(event: string, payload: unknown) {
      for (const handler of ipcListeners.get(event) ?? []) {
        handler(payload);
      }
    },
  };
}

afterEach(() => {
  vi.unstubAllGlobals();
  delete (window as unknown as Record<string, unknown>).dimoDesktop;
  resetRemoteDesktopMultiplexersForTests();
  resetElectronBackendTransportForTests();
});

describe('ElectronTransport', () => {
  it('routes HOST_COMMANDS to WebTransport and DESKTOP_SHELL_COMMANDS to DesktopShell', async () => {
    const web = createMockWebTransport();
    const shell = createMockShell();
    const transport = new ElectronTransport({
      backend: { baseUrl: 'http://127.0.0.1:4100', token: 'a'.repeat(64) },
      webTransport: web.transport,
      shell: shell.shell,
    });

    const hostResult = await transport.call('agent_connect', { id: 'a1' });
    expect(hostResult).toEqual({
      via: 'web',
      command: 'agent_connect',
      args: { id: 'a1' },
    });
    expect(shell.shell.invoke).not.toHaveBeenCalled();

    const shellResult = await transport.call('host_client_status', {});
    expect(shellResult).toEqual({
      via: 'shell',
      command: 'host_client_status',
      args: {},
    });
    expect(web.transport.call).toHaveBeenCalledTimes(1);
    expect(shell.shell.invoke).toHaveBeenCalledWith('host_client_status', {});
  });

  it('partitions server HostEventBus channels, shell-only events, and dual-bus theme-changed', async () => {
    const web = createMockWebTransport();
    const shell = createMockShell();
    const transport = new ElectronTransport({
      backend: { baseUrl: 'http://127.0.0.1:4100', token: 'a'.repeat(64) },
      webTransport: web.transport,
      shell: shell.shell,
    });

    const serverReceived: unknown[] = [];
    const unlistenServer = await transport.listen(
      'host-client-changed',
      (payload) => {
        serverReceived.push(payload);
      }
    );
    const browserReceived: unknown[] = [];
    const unlistenBrowser = await transport.listen(
      'browser:event',
      (payload) => {
        browserReceived.push(payload);
      }
    );

    const themeReceived: unknown[] = [];
    const unlistenTheme = await transport.listen('theme-changed', (payload) => {
      themeReceived.push(payload);
    });
    const toastReceived: unknown[] = [];
    const unlistenToast = await transport.listen('desktop-toast', (payload) => {
      toastReceived.push(payload);
    });

    expect(web.transport.listen).toHaveBeenCalledWith(
      'host-client-changed',
      expect.any(Function)
    );
    expect(web.transport.listen).toHaveBeenCalledWith(
      'browser:event',
      expect.any(Function)
    );
    expect(web.transport.listen).toHaveBeenCalledWith(
      'theme-changed',
      expect.any(Function)
    );
    expect(web.transport.listen).not.toHaveBeenCalledWith(
      'desktop-toast',
      expect.any(Function)
    );

    expect(shell.shell.events.listen).toHaveBeenCalledWith(
      'theme-changed',
      expect.any(Function)
    );
    expect(shell.shell.events.listen).toHaveBeenCalledWith(
      'desktop-toast',
      expect.any(Function)
    );
    expect(shell.shell.events.listen).not.toHaveBeenCalledWith(
      'host-client-changed',
      expect.any(Function)
    );

    web.emitWsEvent('host-client-changed', { source: 'ws' });
    shell.emitIpcEvent('host-client-changed', { source: 'ipc-ignored' });
    web.emitWsEvent('browser:event', { tabId: 't1' });
    shell.emitIpcEvent('theme-changed', { theme: 'DARK' });
    web.emitWsEvent('theme-changed', { theme: 'LIGHT' });
    shell.emitIpcEvent('desktop-toast', { title: 'Hi' });

    expect(serverReceived).toEqual([{ source: 'ws' }]);
    expect(browserReceived).toEqual([{ tabId: 't1' }]);
    expect(themeReceived).toEqual([{ theme: 'DARK' }, { theme: 'LIGHT' }]);
    expect(toastReceived).toEqual([{ title: 'Hi' }]);

    unlistenServer();
    unlistenBrowser();
    unlistenTheme();
    unlistenToast();

    web.emitWsEvent('host-client-changed', { source: 'ws-after' });
    shell.emitIpcEvent('theme-changed', { theme: 'SYSTEM' });
    web.emitWsEvent('theme-changed', { theme: 'DARK' });
    expect(serverReceived).toEqual([{ source: 'ws' }]);
    expect(themeReceived).toEqual([{ theme: 'DARK' }, { theme: 'LIGHT' }]);
  });

  it('delegates server host stream() calls to WebTransport.stream when available and falls back otherwise', async () => {
    const web = createMockWebTransport();
    const webStream = vi.fn(
      async (
        command: string,
        args: Record<string, unknown>,
        onMessage: (message: unknown) => void
      ) => {
        onMessage({ delta: 'hello' });
        return { streamed: true, command, args };
      }
    );
    (web.transport as unknown as { stream?: typeof webStream }).stream =
      webStream;

    const shell = createMockShell();
    const transport = new ElectronTransport({
      backend: { baseUrl: 'http://127.0.0.1:4100', token: 'a'.repeat(64) },
      webTransport: web.transport,
      shell: shell.shell,
    });

    const hostMessages: unknown[] = [];
    const hostRes = await transport.stream(
      'agent_connect',
      { id: 'a1' },
      (msg) => hostMessages.push(msg)
    );
    expect(webStream).toHaveBeenCalledWith(
      'agent_connect',
      { id: 'a1' },
      expect.any(Function)
    );
    expect(hostMessages).toEqual([{ delta: 'hello' }]);
    expect(hostRes).toEqual({
      streamed: true,
      command: 'agent_connect',
      args: { id: 'a1' },
    });

    const shellInvoke = shell.shell.invoke as ReturnType<typeof vi.fn>;
    shellInvoke.mockResolvedValueOnce({ events: [{ step: 1 }], done: true });
    const shellMessages: unknown[] = [];
    const shellRes = await transport.stream('host_client_status', {}, (msg) =>
      shellMessages.push(msg)
    );
    expect(shellMessages).toEqual([{ step: 1 }]);
    expect(shellRes).toEqual({ events: [{ step: 1 }], done: true });
  });

  it('delegates emit, capabilities, and artifactPreviewUrl', async () => {
    const web = createMockWebTransport();
    const shell = createMockShell();
    const transport = new ElectronTransport({
      backend: { baseUrl: 'http://127.0.0.1:4100', token: 'a'.repeat(64) },
      webTransport: web.transport,
      shell: shell.shell,
    });

    await transport.emit('dimo:test', { ok: true });
    expect(shell.shell.events.emit).toHaveBeenCalledWith('dimo:test', {
      ok: true,
    });

    const caps = await transport.capabilities();
    expect(caps.protocol_version).toBe('1.0');
    expect(caps.capabilities).toContain('desktop.electron');
    expect(
      transport.artifactPreviewUrl({ leaseId: 'L1', capabilityToken: 'T1' })
    ).toContain('/api/v1/previews/L1/c/T1/');
  });

  it('routes createDevicePairing through desktop shell and partitions connectivity recovery events', async () => {
    const web = createMockWebTransport();
    const shell = createMockShell();
    const challenge = {
      pairing_id: 'pair-1',
      pairing_token: 'K7M2NPQX',
      connection_code: 'K7M2NPQX',
      expires_at: '2026-12-01T00:00:00Z',
      requested_scopes: ['conversation.read'],
      invitation: 'dimo-pairing:{}',
      reachability: [{ origin: 'http://192.168.1.20:17891', kind: 'lan' }],
    };
    (shell.shell.invoke as ReturnType<typeof vi.fn>).mockResolvedValueOnce(
      challenge
    );

    const transport = new ElectronTransport({
      backend: { baseUrl: 'http://127.0.0.1:4100', token: 'a'.repeat(64) },
      webTransport: web.transport,
      shell: shell.shell,
    });

    const result = await transport.createDevicePairing({
      preset: 'workstation',
      ttl_seconds: 604800,
    });
    expect(result).toEqual(challenge);
    expect(shell.shell.invoke).toHaveBeenCalledWith(
      'create_host_device_pairing',
      {
        request: { preset: 'workstation', ttl_seconds: 604800 },
      }
    );

    const resumeEvents: unknown[] = [];
    const rejectEvents: unknown[] = [];
    await transport.listen('system-power-resumed', (p) => resumeEvents.push(p));
    await transport.listen('host-tunnel-lease-rejected', (p) =>
      rejectEvents.push(p)
    );

    expect(shell.shell.events.listen).toHaveBeenCalledWith(
      'system-power-resumed',
      expect.any(Function)
    );
    expect(web.transport.listen).not.toHaveBeenCalledWith(
      'system-power-resumed',
      expect.any(Function)
    );
    expect(web.transport.listen).toHaveBeenCalledWith(
      'host-tunnel-lease-rejected',
      expect.any(Function)
    );
    expect(shell.shell.events.listen).not.toHaveBeenCalledWith(
      'host-tunnel-lease-rejected',
      expect.any(Function)
    );

    shell.emitIpcEvent('system-power-resumed', { at: 1 });
    web.emitWsEvent('host-tunnel-lease-rejected', { reason: 'lease_expired' });
    expect(resumeEvents).toEqual([{ at: 1 }]);
    expect(rejectEvents).toEqual([{ reason: 'lease_expired' }]);
  });
});

describe('getLocalDesktopTransport & electronRemoteDesktopBridge', () => {
  it('selects ElectronTransport automatically when window.dimoDesktop.backend is present and forwards origin', () => {
    const tauriDefault = getLocalDesktopTransport();
    expect(tauriDefault.environment).toBe('desktop');
    expect(tauriDefault).not.toBeInstanceOf(ElectronTransport);

    (window as unknown as Record<string, unknown>).dimoDesktop = {
      platform: 'win32',
      getWindowLabel: () => 'main',
      getAppVersion: async () => '0.5.2',
      backend: {
        baseUrl: 'http://127.0.0.1:43210',
        token: 'b'.repeat(64),
        protocolVersion: '1.0',
      },
      invoke: vi.fn(),
      events: { listen: vi.fn(async () => () => undefined), emit: vi.fn() },
      window: {},
      dialog: {},
      fs: {},
      path: {},
      shell: {},
      assets: { convertFileSrc: (p: string) => p },
      updater: {},
    };
    resetElectronBackendTransportForTests();

    const electronTransport = getLocalDesktopTransport();
    expect(electronTransport).toBeInstanceOf(ElectronTransport);
    expect(electronTransport.environment).toBe('desktop');
    expect(configuredBackendTransport.origin).toBe('http://127.0.0.1:43210');
  });

  it('filters remote host events, normalizes sequence to bigint, and handles subscription close/error via electronRemoteDesktopBridge', async () => {
    const web = createMockWebTransport();
    const shell = createMockShell();
    const shellInvoke = shell.shell.invoke as ReturnType<typeof vi.fn>;
    shellInvoke.mockImplementation(async () => ({ ok: true }));

    (window as unknown as Record<string, unknown>).dimoDesktop = {
      platform: 'win32',
      getWindowLabel: () => 'host-abc',
      getAppVersion: async () => '0.5.2',
      backend: {
        baseUrl: 'http://127.0.0.1:43210',
        token: 'c'.repeat(64),
        protocolVersion: '1.0',
      },
      invoke: shellInvoke,
      events: shell.shell.events,
      window: {},
      dialog: {},
      fs: {},
      path: {},
      shell: {},
      assets: { convertFileSrc: (p: string) => p },
      updater: {},
    };

    const transport = new ElectronTransport({
      backend: { baseUrl: 'http://127.0.0.1:43210', token: 'c'.repeat(64) },
      webTransport: web.transport,
      shell: shell.shell,
    });
    setElectronBackendTransportForTests(transport);

    const received: unknown[] = [];
    const unlisten = await electronRemoteDesktopBridge.listen(
      'profile-1',
      'workspace-updated',
      (payload) => received.push(payload)
    );

    // Wrong target window is ignored
    shell.emitIpcEvent('dimo://remote-host-event', {
      windowLabel: 'host-other',
      targets: ['host-other'],
      channel: 'remote-desktop:profile-1:workspace-updated',
      payload: { ignored: true },
    });
    // Matching target window is delivered
    shell.emitIpcEvent('dimo://remote-host-event', {
      windowLabel: 'host-abc',
      targets: ['host-abc', 'settings-host-abc'],
      channel: 'remote-desktop:profile-1:workspace-updated',
      payload: { workspaceId: 'ws-1' },
    });
    expect(received).toEqual([{ workspaceId: 'ws-1' }]);
    unlisten();
    expect(shellInvoke).toHaveBeenCalledWith(
      'remote_desktop_cancel_subscription',
      expect.objectContaining({ subscriptionId: expect.any(String) })
    );

    // Subscription stream normalizes JSON number sequence to bigint and closes on subscription_closed
    const stream = electronRemoteDesktopBridge.subscribe('profile-1', {
      subscription_id: 'sub-req-1',
      resource: 'host_event',
      channel: 'test',
      after_sequence: 0n,
    });
    const iter = stream[Symbol.asyncIterator]();
    const firstPromise = iter.next();
    await vi.waitFor(() => {
      expect(shellInvoke).toHaveBeenCalledWith(
        'remote_desktop_subscribe',
        expect.objectContaining({ profileId: 'profile-1' })
      );
    });
    const subCall = shellInvoke.mock.calls.find(
      (call) => call[0] === 'remote_desktop_subscribe'
    );
    const subId = (subCall?.[1] as { subscriptionId: string } | undefined)
      ?.subscriptionId;
    expect(subId).toBeTruthy();

    shell.emitIpcEvent('dimo://remote-subscription-event', {
      subscriptionId: subId,
      event: {
        kind: 'host_event',
        payload: { hello: 'world' },
        sequence: 1,
      },
    });
    const expectedEvent: RemoteEvent = {
      kind: 'host_event',
      payload: { hello: 'world' },
      sequence: 1n,
    };
    expect(await firstPromise).toEqual({ value: expectedEvent, done: false });

    const donePromise = iter.next();
    shell.emitIpcEvent('dimo://remote-subscription-event', {
      subscriptionId: subId,
      event: { kind: 'subscription_closed', payload: null, sequence: 0 },
    });
    expect(await donePromise).toEqual({ value: undefined, done: true });

    // Subscription stream rejects on subscription_error
    const errStream = electronRemoteDesktopBridge.subscribe('profile-1', {
      subscription_id: 'sub-req-err',
      resource: 'host_event',
      channel: 'test-err',
      after_sequence: 0n,
    });
    const errIter = errStream[Symbol.asyncIterator]();
    const errPromise = errIter.next();
    await vi.waitFor(() => {
      expect(
        shellInvoke.mock.calls.filter(
          (call) => call[0] === 'remote_desktop_subscribe'
        ).length
      ).toBe(2);
    });
    const errSubCall = shellInvoke.mock.calls.filter(
      (call) => call[0] === 'remote_desktop_subscribe'
    )[1];
    const errSubId = (errSubCall?.[1] as { subscriptionId: string } | undefined)
      ?.subscriptionId;
    shell.emitIpcEvent('dimo://remote-subscription-event', {
      subscriptionId: errSubId,
      event: {
        kind: 'subscription_error',
        payload: { message: 'Remote host rejected subscription' },
        sequence: 0,
      },
    });
    await expect(errPromise).rejects.toThrow(
      'Remote host rejected subscription'
    );
  });

  it('rotates WebTransport baseUrl/token and reconnects active sockets on sidecar-restarted', async () => {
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
      open() {
        this.readyState = MockWebSocket.OPEN;
        this.onopen?.();
      }
      close() {
        this.readyState = 3;
        this.onclose?.();
      }
    }

    vi.stubGlobal('WebSocket', MockWebSocket);
    let ticketCounter = 0;
    const fetchMock = vi.fn().mockImplementation(async (input: unknown) => {
      const url = String(input);
      if (url.endsWith('/api/v1/auth/ws-ticket')) {
        ticketCounter += 1;
        return {
          ok: true,
          status: 200,
          json: async () => ({
            ticket: `ws-ticket-${ticketCounter}`,
            expires_at_ms: Date.now() + 60_000,
          }),
        };
      }
      return {
        ok: true,
        status: 200,
        json: async () => ({ operation_id: 'op-1', data: { recovered: true } }),
      };
    });
    vi.stubGlobal('fetch', fetchMock);

    const shell = createMockShell();
    let liveBackend = {
      baseUrl: 'http://127.0.0.1:43210',
      incarnation: 'inc-1',
    };

    const issueWsTicket = vi.fn(async () => {
      ticketCounter += 1;
      return {
        ticket: `ws-ticket-${ticketCounter}`,
        expiresAtMs: Date.now() + 60_000,
        incarnation: liveBackend.incarnation,
      };
    });

    (window as unknown as Record<string, unknown>).dimoDesktop = {
      platform: 'win32',
      getWindowLabel: () => 'main',
      getAppVersion: async () => '0.5.2',
      get backend() {
        return liveBackend;
      },
      getBackend: () => liveBackend,
      hostRpc: {
        call: vi.fn(async () => ({
          ok: true,
          status: 200,
          bodyText: JSON.stringify({
            operation_id: 'op-1',
            data: { recovered: true },
          }),
          incarnation: liveBackend.incarnation,
        })),
        issueWsTicket,
      },
      invoke: shell.shell.invoke,
      events: shell.shell.events,
      window: {},
      dialog: {},
      fs: {},
      path: {},
      shell: {},
      assets: { convertFileSrc: (p: string) => p },
      updater: {},
    };

    const transport = getElectronBackendTransport();
    expect(transport.origin).toBe('http://127.0.0.1:43210');

    const unlisten = await transport.listen('plugin-updates-changed', () => {});
    await vi.waitFor(() => {
      expect(MockWebSocket.instances).toHaveLength(1);
    });
    const oldSocket = MockWebSocket.instances[0]!;
    expect(oldSocket.url).toBe('ws://127.0.0.1:43210/api/v1/ws');
    oldSocket.open();

    // Preload updates liveBackend before broadcasting sidecar-restarted.
    liveBackend = {
      baseUrl: 'http://127.0.0.1:45555',
      incarnation: 'inc-2',
    };
    shell.emitIpcEvent('sidecar-restarted', {
      backend: liveBackend,
      attempt: 1,
    });

    expect(transport.origin).toBe('http://127.0.0.1:45555');
    // Cached singleton identity is preserved for existing React/mux holders.
    expect(getElectronBackendTransport()).toBe(transport);
    expect(oldSocket.readyState).toBe(3);
    await vi.waitFor(() => {
      expect(MockWebSocket.instances).toHaveLength(2);
    });
    const newSocket = MockWebSocket.instances[1]!;
    expect(newSocket.url).toBe('ws://127.0.0.1:45555/api/v1/ws');
    expect(newSocket.protocols).not.toEqual(oldSocket.protocols);

    newSocket.open();
    expect(
      newSocket.sent.some((frame) => {
        const parsed = JSON.parse(frame);
        return (
          parsed.type === 'attach' &&
          parsed.request?.channel === 'plugin-updates-changed'
        );
      })
    ).toBe(true);

    await expect(transport.call('get_projects', {})).resolves.toEqual({
      recovered: true,
    });
    expect(fetchMock).not.toHaveBeenCalled();

    // Also supports fallback to dimoDesktop.getBackend() when payload lacks inline backend.
    liveBackend = {
      baseUrl: 'http://127.0.0.1:46666',
      incarnation: 'inc-3',
    };
    shell.emitIpcEvent('sidecar-restarted', { attempt: 2 });
    expect(transport.origin).toBe('http://127.0.0.1:46666');
    await vi.waitFor(() => {
      expect(MockWebSocket.instances).toHaveLength(3);
    });
    expect(MockWebSocket.instances[2]!.url).toBe(
      'ws://127.0.0.1:46666/api/v1/ws'
    );

    // pagehide tears down the cached transport and detaches sidecar-restarted listener.
    window.dispatchEvent(new Event('pagehide'));
    expect(MockWebSocket.instances[2]!.readyState).toBe(3);
    liveBackend = {
      baseUrl: 'http://127.0.0.1:47777',
      incarnation: 'inc-4',
    };
    shell.emitIpcEvent('sidecar-restarted', {
      backend: liveBackend,
      attempt: 3,
    });
    expect(MockWebSocket.instances).toHaveLength(3);

    unlisten();
  });

  it('queues server host calls until sidecar-ready while letting desktop shell commands run immediately', async () => {
    const fetchMock = vi.fn().mockResolvedValue({
      ok: true,
      status: 200,
      json: async () => ({
        operation_id: 'op-ready',
        data: { projects: ['p-ready'] },
      }),
    });
    vi.stubGlobal('fetch', fetchMock);

    const shell = createMockShell();
    const shellInvoke = shell.shell.invoke as ReturnType<typeof vi.fn>;
    shellInvoke.mockResolvedValue({ shown: true });

    const sidecarState: {
      backend?: { baseUrl: string; token: string; dataDir?: string };
      status: 'starting' | 'running' | 'restarting' | 'stopped';
    } = {
      status: 'starting',
    };

    (window as unknown as Record<string, unknown>).dimoDesktop = {
      platform: 'win32',
      getWindowLabel: () => 'main',
      getAppVersion: async () => '0.5.4',
      get backend() {
        return sidecarState.backend;
      },
      getBackend: () => sidecarState.backend,
      get sidecarStatus() {
        return sidecarState.status;
      },
      getSidecarStatus: () => sidecarState.status,
      invoke: shellInvoke,
      events: shell.shell.events,
      window: {},
      dialog: {},
      fs: {},
      path: {},
      shell: {},
      assets: { convertFileSrc: (p: string) => p },
      updater: {},
    };
    resetElectronBackendTransportForTests();

    const transport = getLocalDesktopTransport();
    expect(transport).toBeInstanceOf(ElectronTransport);
    expect(transport.origin).toBe('');

    // DESKTOP_SHELL_COMMANDS execute immediately without waiting for sidecar-ready.
    const revealResult = await transport.call('reveal_main_window');
    expect(revealResult).toEqual({ shown: true });
    expect(shellInvoke).toHaveBeenCalledWith('reveal_main_window');

    // Server host command queues cleanly until sidecar-ready fires.
    let resolved = false;
    const hostCallPromise = transport.call('get_projects', {}).then((res) => {
      resolved = true;
      return res;
    });
    await Promise.resolve();
    expect(resolved).toBe(false);
    expect(fetchMock).not.toHaveBeenCalled();

    sidecarState.backend = {
      baseUrl: 'http://127.0.0.1:47770',
      token: 'ready-sidecar-token',
    };
    sidecarState.status = 'running';
    shell.emitIpcEvent('sidecar-ready', { backend: sidecarState.backend });

    await expect(hostCallPromise).resolves.toEqual({ projects: ['p-ready'] });
    expect(transport.origin).toBe('http://127.0.0.1:47770');
    expect(fetchMock).toHaveBeenCalledWith(
      'http://127.0.0.1:47770/api/v1/call/get_projects',
      expect.objectContaining({
        method: 'POST',
      })
    );
  });

  it('rejects queued host calls cleanly if sidecar exits fatally before sidecar-ready', async () => {
    const shell = createMockShell();
    const transport = new ElectronTransport({
      backend: null,
      shell: shell.shell,
    });
    await Promise.resolve();

    const pendingCall = transport.call('get_projects', {});
    shell.emitIpcEvent('sidecar-exited', { willRestart: false });

    await expect(pendingCall).rejects.toThrow(
      'dimo-server sidecar exited before becoming ready'
    );
    transport.destroy();
  });

  it('routes allowlisted local HOST_COMMANDS through window.dimoDesktop.hostRpc without touching Chromium fetch', async () => {
    const fetchMock = vi.fn();
    vi.stubGlobal('fetch', fetchMock);

    const shell = createMockShell();
    const hostRpcCall = vi.fn(
      async (req: { command: string; args?: Record<string, unknown> }) => {
        if (req.command === 'get_projects') {
          return {
            ok: true,
            status: 200,
            bodyText: JSON.stringify({
              operation_id: 'op-ipc-1',
              data: [{ id: 'proj-ipc', name: 'IPC Project' }],
            }),
          };
        }
        return {
          ok: false,
          status: 409,
          code: 'conflict',
          message: 'Workspace locked',
          retryable: true,
          operationId: 'op-ipc-err',
          details: { reason: 'busy' },
        };
      }
    );
    const hostRpcCancel = vi.fn();
    const hostRpcCapabilities = vi.fn(async () => ({
      protocol_version: '1.0',
      server_version: '0.5.4',
      minimum_client_version: '0.5.0',
      capabilities: ['application.call', 'desktop.electron', 'plugin.read'],
    }));
    const preloadedCaps: ServerCapabilities = {
      protocol_version: '1.0',
      server_version: '0.5.4',
      minimum_client_version: '0.5.0',
      capabilities: ['application.call', 'desktop.electron'],
    };

    (window as unknown as Record<string, unknown>).dimoDesktop = {
      platform: 'win32',
      getWindowLabel: () => 'settings',
      getAppVersion: async () => '0.5.4',
      backend: { baseUrl: 'http://127.0.0.1:41234', token: 'a'.repeat(64) },
      getBackend: () => ({
        baseUrl: 'http://127.0.0.1:41234',
        token: 'a'.repeat(64),
      }),
      getCachedCapabilities: () => preloadedCaps,
      hostRpc: {
        call: hostRpcCall,
        cancel: hostRpcCancel,
        capabilities: hostRpcCapabilities,
      },
      invoke: shell.shell.invoke,
      events: shell.shell.events,
      window: {},
      dialog: {},
      fs: {},
      path: {},
      shell: {},
      assets: { convertFileSrc: (p: string) => p },
      updater: {},
    };

    const transport = new ElectronTransport({
      backend: { baseUrl: 'http://127.0.0.1:41234', token: 'a'.repeat(64) },
      shell: shell.shell,
    });

    // Synchronous cached capabilities read from preload bootstrap
    expect(transport.getCachedCapabilities()).toEqual(preloadedCaps);

    // Local HOST_COMMAND routes via IPC hostRpc, not browser fetch
    await expect(
      transport.call('get_projects', { includeArchived: false })
    ).resolves.toEqual([{ id: 'proj-ipc', name: 'IPC Project' }]);
    expect(hostRpcCall).toHaveBeenCalledWith(
      expect.objectContaining({
        command: 'get_projects',
        args: { includeArchived: false },
        requestId: expect.any(String),
        operationId: expect.any(String),
      })
    );
    expect(fetchMock).not.toHaveBeenCalled();

    // Non-ok IPC proxy response maps cleanly to WebTransportError with structured details
    await expect(transport.call('conversation_list', {})).rejects.toMatchObject(
      {
        name: 'WebTransportError',
        code: 'conflict',
        message: 'Workspace locked',
        retryable: true,
        operationId: 'op-ipc-err',
        status: 409,
        details: { reason: 'busy' },
      }
    );

    // capabilities() returns preloaded sync cache with 0 IPC round-trips
    const cachedCaps = await transport.capabilities();
    expect(cachedCaps).toEqual(preloadedCaps);
    expect(hostRpcCapabilities).toHaveBeenCalledTimes(0);

    // Sidecar restart (reconfigure) invalidates cached capabilities; concurrent callers deduplicate to 1 IPC call
    (
      window as unknown as {
        dimoDesktop: { getCachedCapabilities: () => ServerCapabilities | null };
      }
    ).dimoDesktop.getCachedCapabilities = () => null;
    transport.reconfigure({
      baseUrl: 'http://127.0.0.1:41235',
      token: 'b'.repeat(64),
    });
    const [capsA, capsB] = await Promise.all([
      transport.capabilities(),
      transport.capabilities(),
    ]);
    expect(hostRpcCapabilities).toHaveBeenCalledTimes(1);
    expect(capsA).toEqual(capsB);
    expect(capsA.capabilities).toContain('plugin.read');
    expect(transport.getCachedCapabilities()).toEqual(capsA);
    expect(fetchMock).not.toHaveBeenCalled();

    transport.destroy();
  });

  it('cancels all in-flight hostRpc proxy requests when ElectronTransport.destroy() is called', async () => {
    const shell = createMockShell();
    const cancelledRequestIds: string[] = [];
    const seenRequestIds: string[] = [];

    (window as unknown as Record<string, unknown>).dimoDesktop = {
      platform: 'win32',
      getWindowLabel: () => 'settings',
      getAppVersion: async () => '0.5.4',
      backend: { baseUrl: 'http://127.0.0.1:41234', token: 'a'.repeat(64) },
      getBackend: () => ({
        baseUrl: 'http://127.0.0.1:41234',
        token: 'a'.repeat(64),
      }),
      getCachedCapabilities: () => null,
      hostRpc: {
        call: vi.fn((req: { requestId: string }) => {
          seenRequestIds.push(req.requestId);
          return new Promise(() => {});
        }),
        cancel: vi.fn((requestId: string) => {
          cancelledRequestIds.push(requestId);
        }),
        capabilities: vi.fn(),
      },
      invoke: shell.shell.invoke,
      events: shell.shell.events,
      window: {},
      dialog: {},
      fs: {},
      path: {},
      shell: {},
      assets: { convertFileSrc: (p: string) => p },
      updater: {},
    };

    const transport = new ElectronTransport({
      backend: { baseUrl: 'http://127.0.0.1:41234', token: 'a'.repeat(64) },
      shell: shell.shell,
    });

    void transport.call('get_projects', {});
    void transport.call('conversation_list', {});
    await Promise.resolve();

    expect(seenRequestIds).toHaveLength(2);
    transport.destroy();
    expect(cancelledRequestIds).toEqual(seenRequestIds);
  });

  it('destroys active WebTransport immediately and cancels in-flight hostRpc when SIDECAR_EXITED_EVENT fires with willRestart: false', async () => {
    const shell = createMockShell();
    const cancelledRequestIds: string[] = [];
    const seenRequestIds: string[] = [];
    const wsInstances: Array<{ close: ReturnType<typeof vi.fn> }> = [];

    const OriginalWebSocket = globalThis.WebSocket;
    class StubWebSocket {
      static readonly OPEN = 1;
      readyState = 1;
      onopen: (() => void) | null = null;
      onmessage: ((ev: { data: string }) => void) | null = null;
      onerror: (() => void) | null = null;
      onclose: (() => void) | null = null;
      close = vi.fn(() => {
        this.readyState = 3;
      });
      send = vi.fn();
      constructor(_url: string) {
        wsInstances.push(this);
      }
    }
    vi.stubGlobal('WebSocket', StubWebSocket);
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => ({
        ok: true,
        status: 200,
        json: async () => ({
          ticket: 'ws-ticket-permanent-exit',
          expires_at_ms: Date.now() + 60_000,
        }),
      }))
    );

    try {
      (window as unknown as Record<string, unknown>).dimoDesktop = {
        platform: 'win32',
        getWindowLabel: () => 'main',
        getAppVersion: async () => '0.5.4',
        backend: { baseUrl: 'http://127.0.0.1:41234', token: 'a'.repeat(64) },
        getBackend: () => ({
          baseUrl: 'http://127.0.0.1:41234',
          token: 'a'.repeat(64),
        }),
        getCachedCapabilities: () => null,
        hostRpc: {
          call: vi.fn((req: { requestId: string }) => {
            seenRequestIds.push(req.requestId);
            return new Promise(() => {});
          }),
          cancel: vi.fn((requestId: string) => {
            cancelledRequestIds.push(requestId);
          }),
          capabilities: vi.fn(),
        },
        invoke: shell.shell.invoke,
        events: shell.shell.events,
        window: {},
        dialog: {},
        fs: {},
        path: {},
        shell: {},
        assets: { convertFileSrc: (p: string) => p },
        updater: {},
      };

      const transport = new ElectronTransport({
        backend: { baseUrl: 'http://127.0.0.1:41234', token: 'a'.repeat(64) },
        shell: shell.shell,
      });

      // Open a server host event listener so WebTransport creates an active WebSocket
      const unlisten = await transport.listen(
        'plugin-updates-changed',
        () => {}
      );
      await vi.waitFor(() => {
        expect(wsInstances).toHaveLength(1);
      });

      // Start an in-flight IPC hostRpc call
      void transport.call('get_projects', {});
      await Promise.resolve();
      expect(seenRequestIds).toHaveLength(1);

      // Transient exit with willRestart: true must NOT permanently tear down the transport
      shell.emitIpcEvent('sidecar-exited', { willRestart: true });
      expect(wsInstances[0]!.close).not.toHaveBeenCalled();
      expect(cancelledRequestIds).toHaveLength(0);

      // Permanent exit with willRestart: false MUST destroy active WebTransport and cancel in-flight calls
      shell.emitIpcEvent('sidecar-exited', { willRestart: false });
      expect(wsInstances[0]!.close).toHaveBeenCalled();
      expect(cancelledRequestIds).toEqual(seenRequestIds);

      // Subsequent calls and capabilities() reject immediately with non-retryable sidecar_exited error
      await expect(transport.call('get_projects', {})).rejects.toMatchObject({
        name: 'WebTransportError',
        code: 'sidecar_exited',
        retryable: false,
      });
      await expect(transport.capabilities()).rejects.toMatchObject({
        name: 'WebTransportError',
        code: 'sidecar_exited',
        retryable: false,
      });
      expect(
        (
          window as unknown as {
            dimoDesktop: {
              hostRpc: { capabilities: ReturnType<typeof vi.fn> };
            };
          }
        ).dimoDesktop.hostRpc.capabilities
      ).not.toHaveBeenCalled();

      unlisten();
      transport.destroy();
    } finally {
      (globalThis as unknown as { WebSocket: unknown }).WebSocket =
        OriginalWebSocket;
    }
  });

  it('maps malformed or non-envelope JSON in hostRpc responses to a structured WebTransportError', async () => {
    const shell = createMockShell();
    const hostRpcCall = vi
      .fn()
      .mockResolvedValueOnce({
        ok: true,
        status: 200,
        bodyText: 'not-valid-json{{{',
      })
      .mockResolvedValueOnce({
        ok: true,
        status: 200,
        bodyText: JSON.stringify({ unexpected: 'shape' }),
      });

    (window as unknown as Record<string, unknown>).dimoDesktop = {
      platform: 'win32',
      getWindowLabel: () => 'main',
      getAppVersion: async () => '0.5.4',
      backend: { baseUrl: 'http://127.0.0.1:41234', token: 'a'.repeat(64) },
      getBackend: () => ({
        baseUrl: 'http://127.0.0.1:41234',
        token: 'a'.repeat(64),
      }),
      getCachedCapabilities: () => null,
      hostRpc: {
        call: hostRpcCall,
        cancel: vi.fn(),
        capabilities: vi.fn(),
      },
      invoke: shell.shell.invoke,
      events: shell.shell.events,
      window: {},
      dialog: {},
      fs: {},
      path: {},
      shell: {},
      assets: { convertFileSrc: (p: string) => p },
      updater: {},
    };

    const transport = new ElectronTransport({
      backend: { baseUrl: 'http://127.0.0.1:41234', token: 'a'.repeat(64) },
      shell: shell.shell,
    });

    await expect(transport.call('get_projects', {})).rejects.toMatchObject({
      name: 'WebTransportError',
      code: 'invalid_response',
      retryable: false,
      status: 200,
    });

    await expect(transport.call('get_projects', {})).rejects.toMatchObject({
      name: 'WebTransportError',
      code: 'invalid_response',
      retryable: false,
      status: 200,
    });

    transport.destroy();
  });

  it('caps concurrent SLOW_ISOLATED_COMMANDS at MAX_CONCURRENT_PLUGIN_CALLS (2) on the IPC hostRpc path', async () => {
    const shell = createMockShell();
    const pendingResolvers: Array<() => void> = [];
    const startedCommands: string[] = [];

    const hostRpcCall = vi.fn(
      (req: { command: string }) =>
        new Promise<{ ok: true; status: number; bodyText: string }>(
          (resolve) => {
            startedCommands.push(req.command);
            if (req.command === 'get_projects') {
              resolve({
                ok: true,
                status: 200,
                bodyText: JSON.stringify({ data: ['fast'] }),
              });
              return;
            }
            pendingResolvers.push(() =>
              resolve({
                ok: true,
                status: 200,
                bodyText: JSON.stringify({ data: { ok: true } }),
              })
            );
          }
        )
    );

    (window as unknown as Record<string, unknown>).dimoDesktop = {
      platform: 'win32',
      getWindowLabel: () => 'main',
      getAppVersion: async () => '0.5.5',
      backend: { baseUrl: 'http://127.0.0.1:41234', token: 'a'.repeat(64) },
      getBackend: () => ({
        baseUrl: 'http://127.0.0.1:41234',
        token: 'a'.repeat(64),
      }),
      getCachedCapabilities: () => null,
      hostRpc: {
        call: hostRpcCall,
        cancel: vi.fn(),
        capabilities: vi.fn(),
      },
      invoke: shell.shell.invoke,
      events: shell.shell.events,
      window: {},
      dialog: {},
      fs: {},
      path: {},
      shell: {},
      assets: { convertFileSrc: (p: string) => p },
      updater: {},
    };

    const transport = new ElectronTransport({
      backend: { baseUrl: 'http://127.0.0.1:41234', token: 'a'.repeat(64) },
      shell: shell.shell,
    });

    const p1 = transport.call('plugin_invoke_contribution', { id: 1 });
    const p2 = transport.call('plugin_command_invoke', { id: 2 });
    const p3 = transport.call('conversation_ensure_session_controls', {
      id: 3,
    });

    // Only 2 slow isolated commands may run concurrently; the 3rd waits.
    await Promise.resolve();
    expect(startedCommands).toEqual([
      'plugin_invoke_contribution',
      'plugin_command_invoke',
    ]);

    // Non-isolated fast commands bypass the plugin concurrency queue.
    const fast = await transport.call('get_projects', {});
    expect(fast).toEqual(['fast']);

    // Completing one slow call releases the queued 3rd call.
    pendingResolvers.shift()!();
    await p1;
    await Promise.resolve();
    expect(startedCommands).toContain('conversation_ensure_session_controls');

    pendingResolvers.shift()!();
    pendingResolvers.shift()!();
    await Promise.all([p2, p3]);
    transport.destroy();
  });

  it('times out ensureWebTransport readyWaiters instead of hanging forever', async () => {
    vi.useFakeTimers();
    try {
      const shell = createMockShell();
      (window as unknown as Record<string, unknown>).dimoDesktop = {
        platform: 'win32',
        getWindowLabel: () => 'main',
        getAppVersion: async () => '0.5.5',
        backend: undefined,
        getBackend: () => undefined,
        sidecarStatus: 'starting',
        getSidecarStatus: () => 'starting',
        invoke: shell.shell.invoke,
        events: shell.shell.events,
      };

      const transport = new ElectronTransport({
        shell: shell.shell,
        readyTimeoutMs: 120,
      });

      const pendingCall = transport.requestJson('/api/v1/health');
      const expectation = expect(pendingCall).rejects.toMatchObject({
        name: 'WebTransportError',
        code: 'sidecar_timeout',
        retryable: true,
      });

      await vi.advanceTimersByTimeAsync(120);
      await expectation;
      transport.destroy();
    } finally {
      vi.useRealTimers();
    }
  });

  it('exposes restartSidecar() and notifies onSidecarStatusChange listeners across lifecycle transitions', async () => {
    const shell = createMockShell();
    const restartSidecar = vi.fn(async () => ({
      baseUrl: 'http://127.0.0.1:41999',
      token: 'z'.repeat(64),
    }));

    (window as unknown as Record<string, unknown>).dimoDesktop = {
      platform: 'win32',
      getWindowLabel: () => 'main',
      getAppVersion: async () => '0.5.5',
      backend: { baseUrl: 'http://127.0.0.1:41234', token: 'a'.repeat(64) },
      getBackend: () => ({
        baseUrl: 'http://127.0.0.1:41234',
        token: 'a'.repeat(64),
      }),
      sidecarStatus: 'running',
      getSidecarStatus: () => 'running',
      restartSidecar,
      invoke: shell.shell.invoke,
      events: shell.shell.events,
    };

    const transport = new ElectronTransport({
      backend: { baseUrl: 'http://127.0.0.1:41234', token: 'a'.repeat(64) },
      shell: shell.shell,
    });

    const statuses: string[] = [];
    const unsubscribe = transport.onSidecarStatusChange((snapshot) => {
      statuses.push(snapshot.status);
    });

    // Wait for async shell event listeners to attach.
    await Promise.resolve();
    await Promise.resolve();

    shell.emitIpcEvent('sidecar-exited', { willRestart: true, attempt: 1 });
    shell.emitIpcEvent('sidecar-exited', {
      willRestart: false,
      code: 1,
      exhausted: true,
    });

    const restarted = await transport.restartSidecar();
    expect(restartSidecar).toHaveBeenCalledTimes(1);
    expect(restarted.baseUrl).toBe('http://127.0.0.1:41999');
    expect(transport.origin).toBe('http://127.0.0.1:41999');
    expect(statuses).toEqual([
      'restarting',
      'stopped',
      'restarting',
      'running',
    ]);

    unsubscribe();
    transport.destroy();
  });

  it('parks early-boot hostRpc.call() and hostRpc.requestJson() until sidecar-ready instead of failing with sidecar_unavailable', async () => {
    const shell = createMockShell();
    const state: {
      backend?: { baseUrl: string; incarnation: string };
      status: 'starting' | 'running' | 'restarting' | 'stopped';
    } = {
      status: 'starting',
    };

    const hostRpcCall = vi.fn(
      async (req: { command: string; incarnation?: string }) => {
        if (!state.backend) {
          return {
            ok: false as const,
            code: 'sidecar_unavailable',
            message: 'dimo-server sidecar is unavailable',
            retryable: true,
          };
        }
        return {
          ok: true as const,
          status: 200,
          bodyText: JSON.stringify({
            operation_id: 'op-boot-1',
            data: { cmd: req.command, incarnation: req.incarnation },
          }),
          incarnation: state.backend.incarnation,
        };
      }
    );
    const hostRpcRequestJson = vi.fn(
      async (req: { path: string; incarnation?: string }) => {
        if (!state.backend) {
          return {
            ok: false as const,
            code: 'sidecar_unavailable',
            message: 'dimo-server sidecar is unavailable',
            retryable: true,
          };
        }
        return {
          ok: true as const,
          status: 200,
          bodyText: JSON.stringify({
            path: req.path,
            incarnation: req.incarnation,
          }),
          incarnation: state.backend.incarnation,
        };
      }
    );

    (window as unknown as Record<string, unknown>).dimoDesktop = {
      platform: 'win32',
      getWindowLabel: () => 'main',
      getAppVersion: async () => '0.5.5',
      get backend() {
        return state.backend;
      },
      getBackend: () => state.backend,
      get sidecarStatus() {
        return state.status;
      },
      getSidecarStatus: () => state.status,
      hostRpc: {
        call: hostRpcCall,
        cancel: vi.fn(),
        requestJson: hostRpcRequestJson,
      },
      invoke: shell.shell.invoke,
      events: shell.shell.events,
    };

    const transport = new ElectronTransport({ shell: shell.shell });
    await Promise.resolve();

    let callSettled = false;
    let jsonSettled = false;
    const callPromise = transport.call('get_projects', {}).then((res) => {
      callSettled = true;
      return res;
    });
    const jsonPromise = transport
      .requestJson<{ path: string; incarnation: string }>('/api/v1/health')
      .then((res) => {
        jsonSettled = true;
        return res;
      });

    await Promise.resolve();
    await Promise.resolve();
    expect(callSettled).toBe(false);
    expect(jsonSettled).toBe(false);
    expect(hostRpcCall).not.toHaveBeenCalled();
    expect(hostRpcRequestJson).not.toHaveBeenCalled();

    state.backend = {
      baseUrl: 'https://127.0.0.1:48100',
      incarnation: 'inc-boot-1',
    };
    state.status = 'running';
    shell.emitIpcEvent('sidecar-ready', { backend: state.backend });

    await expect(callPromise).resolves.toEqual({
      cmd: 'get_projects',
      incarnation: 'inc-boot-1',
    });
    await expect(jsonPromise).resolves.toEqual({
      path: '/api/v1/health',
      incarnation: 'inc-boot-1',
    });
    expect(hostRpcCall).toHaveBeenCalledTimes(1);
    expect(hostRpcRequestJson).toHaveBeenCalledTimes(1);

    transport.destroy();
  });

  it('parks hostRpc.call() and hostRpc.requestJson() during auto-restart and resumes on the new incarnation after sidecar-restarted', async () => {
    const shell = createMockShell();
    const state: {
      backend?: { baseUrl: string; incarnation: string };
      status: 'starting' | 'running' | 'restarting' | 'stopped';
    } = {
      backend: {
        baseUrl: 'https://127.0.0.1:48200',
        incarnation: 'inc-1',
      },
      status: 'running',
    };

    const hostRpcCall = vi.fn(
      async (req: { command: string; incarnation?: string }) => {
        if (!state.backend) {
          return {
            ok: false as const,
            code: 'sidecar_unavailable',
            message: 'dimo-server sidecar is unavailable',
            retryable: true,
          };
        }
        return {
          ok: true as const,
          status: 200,
          bodyText: JSON.stringify({
            operation_id: 'op-restart',
            data: { cmd: req.command, incarnation: req.incarnation },
          }),
          incarnation: state.backend.incarnation,
        };
      }
    );
    const hostRpcRequestJson = vi.fn(
      async (req: { path: string; incarnation?: string }) => {
        if (!state.backend) {
          return {
            ok: false as const,
            code: 'sidecar_unavailable',
            message: 'dimo-server sidecar is unavailable',
            retryable: true,
          };
        }
        return {
          ok: true as const,
          status: 200,
          bodyText: JSON.stringify({
            path: req.path,
            incarnation: req.incarnation,
          }),
          incarnation: state.backend.incarnation,
        };
      }
    );

    (window as unknown as Record<string, unknown>).dimoDesktop = {
      platform: 'win32',
      getWindowLabel: () => 'main',
      getAppVersion: async () => '0.5.5',
      get backend() {
        return state.backend;
      },
      getBackend: () => state.backend,
      get sidecarStatus() {
        return state.status;
      },
      getSidecarStatus: () => state.status,
      hostRpc: {
        call: hostRpcCall,
        cancel: vi.fn(),
        requestJson: hostRpcRequestJson,
      },
      invoke: shell.shell.invoke,
      events: shell.shell.events,
    };

    const transport = new ElectronTransport({
      backend: state.backend,
      shell: shell.shell,
    });
    await Promise.resolve();

    // Simulate Preload handling SIDECAR_EXITED_EVENT with willRestart: true
    state.backend = undefined;
    state.status = 'restarting';
    shell.emitIpcEvent('sidecar-exited', { willRestart: true, attempt: 1 });

    let callSettled = false;
    let jsonSettled = false;
    const parkedCall = transport.call('get_projects', {}).then((res) => {
      callSettled = true;
      return res;
    });
    const parkedJson = transport
      .requestJson<{ path: string; incarnation: string }>('/api/v1/health')
      .then((res) => {
        jsonSettled = true;
        return res;
      });

    await Promise.resolve();
    await Promise.resolve();
    expect(callSettled).toBe(false);
    expect(jsonSettled).toBe(false);
    expect(hostRpcCall).not.toHaveBeenCalled();
    expect(hostRpcRequestJson).not.toHaveBeenCalled();

    // Replacement sidecar comes online with inc-2
    state.backend = {
      baseUrl: 'https://127.0.0.1:48201',
      incarnation: 'inc-2',
    };
    state.status = 'running';
    shell.emitIpcEvent('sidecar-restarted', {
      backend: state.backend,
      attempt: 1,
    });

    await expect(parkedCall).resolves.toEqual({
      cmd: 'get_projects',
      incarnation: 'inc-2',
    });
    await expect(parkedJson).resolves.toEqual({
      path: '/api/v1/health',
      incarnation: 'inc-2',
    });
    expect(transport.getIncarnation()).toBe('inc-2');

    transport.destroy();
  });
});
