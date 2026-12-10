import { EventEmitter } from 'node:events';

import { afterEach, describe, expect, it, vi } from 'vitest';

const clearStorageDataMock = vi.fn().mockResolvedValue(undefined);
const clearCacheMock = vi.fn().mockResolvedValue(undefined);
const clearAuthCacheMock = vi.fn().mockResolvedValue(undefined);
const headlessWindows: Array<{
  destroyed: boolean;
  destroy: ReturnType<typeof vi.fn>;
  webContents: EventEmitter & {
    id: number;
    isDestroyed: () => boolean;
    loadURL: ReturnType<typeof vi.fn>;
    getURL: () => string;
    getTitle: () => string;
    isLoading: () => boolean;
    executeJavaScript: ReturnType<typeof vi.fn>;
    setWindowOpenHandler: ReturnType<typeof vi.fn>;
    session: Record<string, unknown>;
  };
}> = [];

vi.mock('electron', () => {
  const BrowserWindowMock = vi.fn(() => {
    const wcEmitter = new EventEmitter();
    let destroyed = false;
    const wc = Object.assign(wcEmitter, {
      id: 700 + headlessWindows.length,
      isDestroyed: () => destroyed,
      loadURL: vi.fn(async () => undefined),
      getURL: () => 'https://example.com',
      getTitle: () => 'Example',
      isLoading: () => false,
      executeJavaScript: vi.fn(async () => 'ok'),
      setWindowOpenHandler: vi.fn(),
      setZoomFactor: vi.fn(),
      session: {
        on: vi.fn(),
        webRequest: { onBeforeRequest: vi.fn() },
      },
    });
    const destroy = vi.fn(() => {
      destroyed = true;
      wcEmitter.emit('destroyed');
    });
    const record = { destroyed: false, destroy, webContents: wc };
    headlessWindows.push(record);
    return {
      isDestroyed: () => destroyed,
      destroy,
      loadURL: vi.fn(async () => undefined),
      setSize: vi.fn(),
      webContents: wc,
      on: vi.fn(),
      once: vi.fn(),
    };
  });

  return {
    BrowserWindow: BrowserWindowMock,
    session: {
      fromPartition: vi.fn(() => ({
        clearStorageData: clearStorageDataMock,
        clearCache: clearCacheMock,
        clearAuthCache: clearAuthCacheMock,
        on: vi.fn(),
        webRequest: { onBeforeRequest: vi.fn() },
      })),
    },
    shell: {
      openExternal: vi.fn().mockResolvedValue(undefined),
    },
    webContents: {
      fromId: vi.fn((id: number) => {
        const match = headlessWindows.find((win) => win.webContents.id === id);
        return match ? match.webContents : null;
      }),
    },
  };
});

import type { WebContents } from 'electron';

import {
  CDP_EVAL_TIMEOUT_MS,
  CdpTimeoutError,
  evaluateExpression,
  injectScript,
} from './cdp';
import { ElectronBrowserController } from './controller';
import { NativeTabsRpcClient } from './nativeTabsRpc';

afterEach(() => {
  vi.useRealTimers();
  vi.clearAllMocks();
  headlessWindows.length = 0;
});

describe('CDP hard timeout & activeRpcs slot release', () => {
  it('enforces 15s default hard timeout on evaluateExpression and injectScript', async () => {
    vi.useFakeTimers();
    expect(CDP_EVAL_TIMEOUT_MS).toBe(15_000);

    const hungWc = {
      isDestroyed: () => false,
      executeJavaScript: vi.fn(() => new Promise(() => undefined)),
    } as unknown as WebContents;

    const evalPromise = evaluateExpression(hungWc, 'while(true){}');
    const evalExpectation = expect(evalPromise).rejects.toMatchObject({
      name: 'CdpTimeoutError',
      code: 'browser_timeout',
    });
    await vi.advanceTimersByTimeAsync(CDP_EVAL_TIMEOUT_MS);
    await evalExpectation;

    const injectPromise = injectScript(hungWc, 'alert("hung")');
    const injectExpectation = expect(injectPromise).rejects.toBeInstanceOf(
      CdpTimeoutError
    );
    await vi.advanceTimersByTimeAsync(CDP_EVAL_TIMEOUT_MS);
    await injectExpectation;
  });

  it('releases NativeTabsRpcClient activeRpcs slots after CDP timeout so subsequent RPCs never hit browser_busy', async () => {
    vi.useFakeTimers();

    const OriginalWebSocket = globalThis.WebSocket;
    const sentMessages: Array<Record<string, unknown>> = [];
    let activeSocket: {
      readyState: number;
      send: ReturnType<typeof vi.fn>;
      close: ReturnType<typeof vi.fn>;
      emit: (event: string, data?: unknown) => void;
    } | null = null;

    class MockWebSocket {
      static readonly OPEN = 1;
      static readonly CLOSED = 3;
      readyState = 1;
      private readonly listeners = new Map<
        string,
        Set<(ev: { data?: unknown }) => void>
      >();

      send = vi.fn((raw: string) => {
        sentMessages.push(JSON.parse(raw) as Record<string, unknown>);
      });

      close = vi.fn(() => {
        this.readyState = 3;
      });

      constructor() {
        activeSocket = {
          readyState: this.readyState,
          send: this.send,
          close: this.close,
          emit: (event: string, data?: unknown) => {
            for (const handler of this.listeners.get(event) ?? []) {
              handler({ data });
            }
          },
        };
      }

      addEventListener(event: string, handler: (ev: { data?: unknown }) => void) {
        let set = this.listeners.get(event);
        if (!set) {
          set = new Set();
          this.listeners.set(event, set);
        }
        set.add(handler);
      }
    }

    (globalThis as unknown as { WebSocket: unknown }).WebSocket = MockWebSocket;

    try {
      const hungWc = {
        isDestroyed: () => false,
        executeJavaScript: vi.fn(() => new Promise(() => undefined)),
      } as unknown as WebContents;

      const controller = {
        handleRpc: vi.fn(async (method: string) => {
          if (method === 'eval') {
            return evaluateExpression(hungWc, 'hung()');
          }
          return 'healthy-result';
        }),
      } as unknown as ElectronBrowserController;

      const client = new NativeTabsRpcClient({
        getConnection: () => ({
          baseUrl: 'http://127.0.0.1:41234',
          token: 'a'.repeat(64),
        }),
        controller,
        maxConcurrentRpcs: 1,
        maxQueuedRpcs: 0,
      });

      client.start();
      activeSocket!.emit('open');

      // Send a hung eval RPC that consumes the only activeRpcs slot.
      activeSocket!.emit(
        'message',
        JSON.stringify({
          type: 'rpc_request',
          id: 1,
          method: 'eval',
          params: { tabId: 'tab-1', expression: 'hung()' },
        })
      );
      expect(client.getActiveRpcCount()).toBe(1);

      // Advance past 15s hard CDP timeout.
      await vi.advanceTimersByTimeAsync(CDP_EVAL_TIMEOUT_MS + 10);

      expect(client.getActiveRpcCount()).toBe(0);
      const timeoutReply = sentMessages.find(
        (msg) => msg.type === 'rpc_response' && msg.id === 1
      );
      expect(timeoutReply).toMatchObject({
        type: 'rpc_response',
        id: 1,
        ok: false,
        code: 'browser_timeout',
      });

      // Subsequent RPC succeeds cleanly instead of failing with browser_busy.
      activeSocket!.emit(
        'message',
        JSON.stringify({
          type: 'rpc_request',
          id: 2,
          method: 'current_url',
          params: { tabId: 'tab-1' },
        })
      );
      await vi.advanceTimersByTimeAsync(0);

      const secondReply = sentMessages.find(
        (msg) => msg.type === 'rpc_response' && msg.id === 2
      );
      expect(secondReply).toEqual({
        type: 'rpc_response',
        id: 2,
        ok: true,
        result: 'healthy-result',
      });

      client.stop();
    } finally {
      (globalThis as unknown as { WebSocket: unknown }).WebSocket =
        OriginalWebSocket;
    }
  });
});

describe('ElectronBrowserController sidecar-restart tab reconciliation', () => {
  it('destroys orphaned headless BrowserWindows and clears stale tabs without wiping persistent profiles', async () => {
    const controller = new ElectronBrowserController({
      onEvent: vi.fn(),
    });

    // Open a persistent tab and force creation of a headless window via eval.
    await controller.handleRpc('open', {
      tabId: 'tab-orphan-1',
      url: 'https://example.com',
      profileId: 'default',
    });
    const evalResult = await controller.handleRpc('eval', {
      tabId: 'tab-orphan-1',
      expression: '1+1',
    });
    expect(evalResult).toBe('ok');
    expect(headlessWindows).toHaveLength(1);
    expect(headlessWindows[0]!.destroy).not.toHaveBeenCalled();

    // Simulate dimo-server restart reconciliation.
    const reconciled = controller.reconcileAfterSidecarRestart();
    expect(reconciled).toBe(1);
    expect(headlessWindows[0]!.destroy).toHaveBeenCalledTimes(1);

    // Persistent profile storage must NOT be wiped on sidecar restart.
    expect(clearStorageDataMock).not.toHaveBeenCalled();
    expect(clearCacheMock).not.toHaveBeenCalled();

    // Stale tab ID is gone so controller and new dimo-server are in sync.
    await expect(
      controller.handleRpc('current_url', { tabId: 'tab-orphan-1' })
    ).rejects.toMatchObject({ code: 'browser_no_such_tab' });

    controller.destroy();
  });
});
