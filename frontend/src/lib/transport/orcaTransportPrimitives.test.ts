import { afterEach, describe, expect, it, vi } from 'vitest';

import {
  ChannelBudget,
  DEFAULT_STALL_PING_TIMEOUT_MS,
  DEFAULT_STALL_SILENCE_MS,
  IncarnationGuard,
  ReconnectConvergence,
  StaleIncarnationError,
  StallWatch,
  classifyCommandChannel,
} from './orcaTransportPrimitives';
import {
  ElectronTransport,
  resetElectronBackendTransportForTests,
} from './electronTransport';
import { WebTransport, WebTransportError } from './webTransport';

describe('Orca Transport Governance Primitives', () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
    delete (window as unknown as Record<string, unknown>).dimoDesktop;
    resetElectronBackendTransportForTests();
  });

  describe('1. IncarnationGuard (generation isolation)', () => {
    it('rejects stale responses from a previous sidecar incarnation immediately upon sidecar restart', () => {
      const epochChanges: Array<{ epoch: number; inc: string | null }> = [];
      const guard = new IncarnationGuard({
        initialIncarnation: 'inc-1',
        onEpochChanged: (epoch, inc) => epochChanges.push({ epoch, inc }),
      });

      const stamp1 = guard.capture();
      expect(guard.isCurrent(stamp1, 'inc-1')).toBe(true);
      expect(() => guard.assertCurrent(stamp1, 'inc-1')).not.toThrow();

      // Sidecar restarts with new incarnation -> previous stamp is immediately stale
      expect(guard.setIncarnation('inc-2')).toBe(true);
      expect(epochChanges).toEqual([{ epoch: 1, inc: 'inc-2' }]);
      expect(guard.isCurrent(stamp1)).toBe(false);
      expect(() => guard.assertCurrent(stamp1, 'inc-1')).toThrow(
        StaleIncarnationError
      );

      // Even a response carrying old incarnation header under a fresh stamp is rejected
      const stamp2 = guard.capture();
      expect(guard.isCurrent(stamp2, 'inc-1')).toBe(false);
      expect(guard.isCurrent(stamp2, 'inc-2')).toBe(true);
    });

    it('rejects in-flight ElectronTransport RPC when sidecar restarts with a new incarnation', async () => {
      let resolveInFlight!: (res: {
        ok: true;
        status: number;
        bodyText: string;
        incarnation?: string;
      }) => void;
      const sidecarListeners = new Map<
        string,
        Set<(payload: unknown) => void>
      >();
      const cancelSpy = vi.fn();

      (window as unknown as Record<string, unknown>).dimoDesktop = {
        platform: 'win32',
        getWindowLabel: () => 'main',
        getAppVersion: async () => '0.5.5',
        getSidecarStatus: () => 'running',
        getBackend: () => ({
          baseUrl: 'https://127.0.0.1:41234',
          wsUrl: 'wss://127.0.0.1:41234/api/v1/ws',
          incarnation: 'inc-1',
          protocolMode: 'h2-tls',
          effectiveScheme: 'https',
        }),
        hostRpc: {
          call: vi.fn(
            () =>
              new Promise<{
                ok: true;
                status: number;
                bodyText: string;
                incarnation?: string;
              }>((resolve) => {
                resolveInFlight = resolve;
              })
          ),
          cancel: cancelSpy,
          healthPing: vi.fn(async () => ({ ok: true, status: 200 })),
        },
        events: {
          listen: vi.fn(
            async (event: string, handler: (payload: unknown) => void) => {
              let set = sidecarListeners.get(event);
              if (!set) {
                set = new Set();
                sidecarListeners.set(event, set);
              }
              set.add(handler);
              return () => set?.delete(handler);
            }
          ),
          emit: vi.fn(async () => undefined),
        },
        invoke: vi.fn(),
        window: {},
        dialog: {},
        fs: {},
        path: {},
        shell: {},
        assets: { convertFileSrc: (p: string) => p },
        updater: {},
      };

      const transport = new ElectronTransport();
      // Confirm raw bearer token is NEVER exposed on window.dimoDesktop
      expect('token' in (window.dimoDesktop!.getBackend!() ?? {})).toBe(false);

      const pendingCall = transport.call('get_projects', {});
      await Promise.resolve();

      // Sidecar restarts with a new incarnation while the RPC is in-flight
      for (const handler of sidecarListeners.get('sidecar-restarted') ?? []) {
        handler({
          backend: {
            baseUrl: 'https://127.0.0.1:41235',
            wsUrl: 'wss://127.0.0.1:41235/api/v1/ws',
            incarnation: 'inc-2',
            protocolMode: 'h2-tls',
            effectiveScheme: 'https',
          },
          attempt: 1,
        });
      }

      // Old request was cancelled and its late response from inc-1 is rejected as stale_incarnation
      expect(cancelSpy).toHaveBeenCalledTimes(1);
      resolveInFlight({
        ok: true,
        status: 200,
        bodyText: JSON.stringify({ operation_id: 'op-1', data: ['stale'] }),
        incarnation: 'inc-1',
      });

      await expect(pendingCall).rejects.toMatchObject({
        code: 'stale_incarnation',
        retryable: true,
      });
      transport.destroy();
    });
  });

  describe('2. ChannelBudget (per-channel concurrency quotas)', () => {
    it('caps bulk commands at <= 2 without starving interactive clicks or abort/control signals', async () => {
      expect(classifyCommandChannel('plugin_invoke_contribution')).toBe('bulk');
      expect(classifyCommandChannel('conversation_export')).toBe('bulk');
      expect(classifyCommandChannel('get_projects')).toBe('interactive');
      expect(classifyCommandChannel('conversation_cancel_turn')).toBe(
        'control'
      );

      const budget = new ChannelBudget({ bulk: 2, interactive: 8, control: 4 });

      // Saturate the bulk channel (2 active + 1 queued)
      const releaseBulk1 = await budget.acquire('bulk');
      const releaseBulk2 = await budget.acquire('bulk');
      let bulk3Acquired = false;
      const bulk3Promise = budget.acquire('bulk').then((release) => {
        bulk3Acquired = true;
        return release;
      });
      await Promise.resolve();
      expect(bulk3Acquired).toBe(false);
      expect(budget.getStats().bulk).toEqual({ active: 2, queued: 1, max: 2 });

      // Interactive and control channels acquire IMMEDIATELY with zero starvation!
      const releaseInteractive = await budget.acquire('interactive');
      const releaseControl = await budget.acquire('control');
      expect(budget.getStats().interactive.active).toBe(1);
      expect(budget.getStats().control.active).toBe(1);
      expect(bulk3Acquired).toBe(false);

      releaseInteractive();
      releaseControl();
      releaseBulk1();
      const releaseBulk3 = await bulk3Promise;
      expect(bulk3Acquired).toBe(true);
      releaseBulk2();
      releaseBulk3();
      expect(budget.getStats().bulk).toEqual({ active: 0, queued: 0, max: 2 });
    });

    it('supports AbortSignal while waiting in a saturated channel queue without leaking slots', async () => {
      const budget = new ChannelBudget({ bulk: 1 });
      const release1 = await budget.acquire('bulk');

      const controller = new AbortController();
      const queued = budget.acquire('bulk', controller.signal);
      controller.abort(new Error('cancelled-by-user'));
      await expect(queued).rejects.toThrow('cancelled-by-user');

      release1();
      expect(budget.getStats().bulk).toEqual({ active: 0, queued: 0, max: 1 });
    });
  });

  describe('3. Zero-Idle StallWatch (0 probes idle; 30s silence + 5s failed ping -> self-heal)', () => {
    it('sends 0 heartbeats while idle and triggers Main self-heal after 30s silence + 5s failed health ping', async () => {
      vi.useFakeTimers();

      const pingHealth = vi.fn(
        () =>
          new Promise<boolean>(() => {
            // Never resolves -> triggers 5s ping timeout
          })
      );
      const onStallDetected = vi.fn();

      const watch = new StallWatch({
        stallSilenceMs: DEFAULT_STALL_SILENCE_MS,
        pingTimeoutMs: DEFAULT_STALL_PING_TIMEOUT_MS,
        pingHealth,
        onStallDetected,
      });

      // 1. Completely idle for 10 minutes -> 0 timers armed, 0 pings sent!
      expect(watch.isArmed()).toBe(false);
      await vi.advanceTimersByTimeAsync(10 * 60_000);
      expect(pingHealth).not.toHaveBeenCalled();
      expect(onStallDetected).not.toHaveBeenCalled();

      // 2. Start a request that finishes quickly -> timer disarmed, 0 pings sent!
      const finishFast = watch.beginRequest();
      expect(watch.isArmed()).toBe(true);
      await vi.advanceTimersByTimeAsync(10_000);
      finishFast();
      expect(watch.isArmed()).toBe(false);
      await vi.advanceTimersByTimeAsync(120_000);
      expect(pingHealth).not.toHaveBeenCalled();
      expect(onStallDetected).not.toHaveBeenCalled();

      // 3. Start an in-flight request that stays silent for 30s -> fires 5s health ping -> triggers stall!
      const finishStalled = watch.beginRequest();
      await vi.advanceTimersByTimeAsync(29_999);
      expect(pingHealth).not.toHaveBeenCalled();

      await vi.advanceTimersByTimeAsync(1);
      expect(pingHealth).toHaveBeenCalledTimes(1);
      expect(pingHealth).toHaveBeenCalledWith(5_000);
      expect(onStallDetected).not.toHaveBeenCalled();

      // After 5s ping timeout expires -> stall detected!
      await vi.advanceTimersByTimeAsync(5_000);
      expect(onStallDetected).toHaveBeenCalledTimes(1);
      expect(onStallDetected).toHaveBeenCalledWith({
        inFlightCount: 1,
        silentMs: 35_000,
        reason: 'health_ping_timeout',
      });

      finishStalled();
      watch.destroy();
    });

    it('reports stall to Electron Main (reportSidecarStall) from ElectronTransport when an RPC hangs and health ping fails', async () => {
      vi.useFakeTimers();

      const reportSidecarStall = vi.fn(async () => ({
        triggeredRestart: true,
        incarnation: 'inc-healed',
      }));
      const healthPing = vi.fn(async () => ({ ok: false, status: 503 }));

      (window as unknown as Record<string, unknown>).dimoDesktop = {
        platform: 'win32',
        getWindowLabel: () => 'main',
        getAppVersion: async () => '0.5.5',
        getSidecarStatus: () => 'running',
        getBackend: () => ({
          baseUrl: 'https://127.0.0.1:41234',
          wsUrl: 'wss://127.0.0.1:41234/api/v1/ws',
          incarnation: 'inc-hung-1',
          protocolMode: 'h2-tls',
          effectiveScheme: 'https',
        }),
        reportSidecarStall,
        hostRpc: {
          call: vi.fn(
            () =>
              new Promise(() => {
                // Simulates wedged RPC
              })
          ),
          cancel: vi.fn(),
          healthPing,
        },
        events: {
          listen: vi.fn(async () => () => undefined),
          emit: vi.fn(async () => undefined),
        },
        invoke: vi.fn(),
        window: {},
        dialog: {},
        fs: {},
        path: {},
        shell: {},
        assets: { convertFileSrc: (p: string) => p },
        updater: {},
      };

      const transport = new ElectronTransport();

      // Idle for 2 minutes -> zero health pings!
      await vi.advanceTimersByTimeAsync(120_000);
      expect(healthPing).not.toHaveBeenCalled();
      expect(reportSidecarStall).not.toHaveBeenCalled();

      // Fire a wedged RPC -> after 30s silence, StallWatch fires healthPing (fails immediately) -> reports stall to Main!
      void transport.call('get_projects', {}).catch(() => undefined);
      await vi.advanceTimersByTimeAsync(30_000);

      expect(healthPing).toHaveBeenCalledTimes(1);
      expect(reportSidecarStall).toHaveBeenCalledTimes(1);
      expect(reportSidecarStall).toHaveBeenCalledWith(
        expect.objectContaining({
          reason: 'health_ping_failed',
          inFlightCount: 1,
          incarnation: 'inc-hung-1',
        })
      );

      transport.destroy();
    });
  });

  describe('4. ReconnectConvergence (connectionGeneration explicit convergence)', () => {
    it('deduplicates concurrent reconnect attempts and increments connectionGeneration monotonically', async () => {
      const convergence = new ReconnectConvergence();
      expect(convergence.getGeneration()).toBe(0);

      const startedGenerations: number[] = [];
      let finishFirst!: () => void;

      const p1 = convergence.converge((gen) => {
        startedGenerations.push(gen);
        return new Promise<void>((resolve) => {
          finishFirst = resolve;
        });
      });
      // Concurrent reconnect trigger while generation 1 is still connecting -> deduplicated!
      const p2 = convergence.converge((gen) => {
        startedGenerations.push(gen);
        return Promise.resolve();
      });

      expect(p1).toBe(p2);
      expect(startedGenerations).toEqual([1]);
      expect(convergence.getGeneration()).toBe(1);
      expect(convergence.isCurrent(1)).toBe(true);

      finishFirst();
      await p1;

      // Subsequent reconnect bumps generation monotonically to 2; generation 1 is now stale
      await convergence.converge((gen) => {
        startedGenerations.push(gen);
        return Promise.resolve();
      });
      expect(startedGenerations).toEqual([1, 2]);
      expect(convergence.getGeneration()).toBe(2);
      expect(convergence.isCurrent(1)).toBe(false);
      expect(convergence.isCurrent(2)).toBe(true);
    });

    it('WebTransport uses scoped Preload issueWsTicket without holding raw bearer token and bumps connectionGeneration on reconnect', async () => {
      const createdSockets: Array<{
        url: string;
        protocols: string[];
        readyState: number;
        send: ReturnType<typeof vi.fn>;
        close: ReturnType<typeof vi.fn>;
        onopen?: () => void;
        onmessage?: (event: { data: string }) => void;
        onclose?: () => void;
      }> = [];

      class FakeWebSocket {
        static OPEN = 1;
        static CLOSING = 2;
        static CLOSED = 3;
        readyState = 0;
        send = vi.fn();
        close = vi.fn(() => {
          this.readyState = FakeWebSocket.CLOSED;
        });
        onopen?: () => void;
        onmessage?: (event: { data: string }) => void;
        onerror?: () => void;
        onclose?: () => void;

        constructor(
          public url: string,
          public protocols: string[]
        ) {
          createdSockets.push(this);
        }
      }

      vi.stubGlobal('WebSocket', FakeWebSocket);

      let ticketCounter = 0;
      const issueWsTicket = vi.fn(async () => ({
        ticket: `scoped-ticket-${++ticketCounter}`,
        incarnation: 'inc-1',
      }));

      const transport = new WebTransport({
        baseUrl: 'https://127.0.0.1:41234',
        token: '',
        incarnation: 'inc-1',
        issueWsTicket,
      });

      const reconnectGenerations: number[] = [];
      transport.onReconnected((gen) => reconnectGenerations.push(gen));

      const iter = transport
        .subscribe({
          subscription_id: 'sub-1',
          resource: 'host_event',
          channel: 'workspace-updated',
          after_sequence: 0n,
        } as Parameters<WebTransport['subscribe']>[0])
        [Symbol.asyncIterator]();

      const nextPromise = iter.next();
      await vi.waitFor(() => expect(createdSockets).toHaveLength(1));

      expect(issueWsTicket).toHaveBeenCalledTimes(1);
      expect(createdSockets[0]!.url).toBe('wss://127.0.0.1:41234/api/v1/ws');
      expect(createdSockets[0]!.protocols).toEqual([
        'dimo.v1',
        'dimo.ticket.scoped-ticket-1',
      ]);
      expect(transport.getConnectionGeneration()).toBe(1);

      // Open initial socket
      createdSockets[0]!.readyState = FakeWebSocket.OPEN;
      createdSockets[0]!.onopen?.();
      expect(reconnectGenerations).toEqual([]);

      // Reconfigure (sidecar restart) -> invalidates old socket, opens generation 3 with fresh ticket
      transport.reconfigure({
        baseUrl: 'https://127.0.0.1:41235',
        incarnation: 'inc-2',
      });
      await vi.waitFor(() => expect(createdSockets).toHaveLength(2));

      const newGen = transport.getConnectionGeneration();
      expect(newGen).toBeGreaterThan(1);

      // Late frame arriving on the superseded socket MUST be ignored!
      createdSockets[0]!.onmessage?.({
        data: JSON.stringify({
          type: 'event',
          subscription_id: 'sub-1',
          event: { sequence: 1, kind: 'stale', payload: { stale: true } },
        }),
      });

      // Open new socket & send fresh event
      createdSockets[1]!.readyState = FakeWebSocket.OPEN;
      createdSockets[1]!.onopen?.();
      expect(reconnectGenerations).toEqual([newGen]);

      createdSockets[1]!.onmessage?.({
        data: JSON.stringify({
          type: 'event',
          subscription_id: 'sub-1',
          event: { sequence: 1, kind: 'fresh', payload: { fresh: true } },
        }),
      });

      const firstReceived = await nextPromise;
      expect(firstReceived.done).toBe(false);
      expect(firstReceived.value?.payload).toEqual({ fresh: true });

      await iter.return?.();
      transport.destroy();
    });

    it('WebTransport rejects stale RPC responses when reconfigured mid-flight', async () => {
      let resolveFetch!: (res: Response) => void;
      vi.stubGlobal(
        'fetch',
        vi.fn(
          () =>
            new Promise<Response>((resolve) => {
              resolveFetch = resolve;
            })
        )
      );

      const transport = new WebTransport({
        baseUrl: 'http://127.0.0.1:41234',
        token: 'tok-1',
        incarnation: 'inc-1',
      });

      const pending = transport.call('get_projects', {});
      await Promise.resolve();

      transport.reconfigure({
        baseUrl: 'http://127.0.0.1:41235',
        token: 'tok-2',
        incarnation: 'inc-2',
      });

      resolveFetch(
        new Response(JSON.stringify({ operation_id: 'op-1', data: ['old'] }), {
          status: 200,
          headers: {
            'Content-Type': 'application/json',
            'x-dimo-incarnation': 'inc-1',
          },
        })
      );

      await expect(pending).rejects.toBeInstanceOf(WebTransportError);
      await expect(pending).rejects.toMatchObject({
        code: 'stale_incarnation',
      });

      transport.destroy();
    });
  });
});
