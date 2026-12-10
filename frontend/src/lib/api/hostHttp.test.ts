import { afterEach, describe, expect, it, vi } from 'vitest';

import { hostRequestJson, resolveHostOrigin } from './hostHttp';

vi.mock('@/lib/transport', () => ({
  getBackendTransport: vi.fn(),
}));

import { getBackendTransport } from '@/lib/transport';

describe('hostHttp tokenless Electron Preload compatibility', () => {
  afterEach(() => {
    delete (window as unknown as Record<string, unknown>).dimoDesktop;
    vi.unstubAllGlobals();
    vi.resetAllMocks();
  });

  it('resolveHostOrigin returns Electron baseUrl even when window.dimoDesktop.backend omits token', () => {
    vi.mocked(getBackendTransport).mockImplementation(() => {
      throw new Error('transport not ready');
    });

    (window as unknown as Record<string, unknown>).dimoDesktop = {
      backend: {
        baseUrl: 'https://127.0.0.1:44123/',
        wsUrl: 'wss://127.0.0.1:44123/api/v1/ws',
        incarnation: 'inc-1',
        protocolMode: 'h2-tls',
        effectiveScheme: 'https',
      },
      getBackend: () => ({
        baseUrl: 'https://127.0.0.1:44123/',
        wsUrl: 'wss://127.0.0.1:44123/api/v1/ws',
        incarnation: 'inc-1',
        protocolMode: 'h2-tls',
        effectiveScheme: 'https',
      }),
    };

    expect(resolveHostOrigin()).toBe('https://127.0.0.1:44123');
  });

  it('hostRequestJson delegates fallback to window.dimoDesktop.hostRpc.requestJson without touching window.fetch', async () => {
    vi.mocked(getBackendTransport).mockImplementation(() => {
      throw new Error('transport unavailable');
    });
    const fetchMock = vi.fn();
    vi.stubGlobal('fetch', fetchMock);

    const requestJson = vi.fn(async () => ({
      ok: true as const,
      status: 200,
      bodyText: JSON.stringify({ healthy: true }),
      incarnation: 'inc-1',
    }));

    (window as unknown as Record<string, unknown>).dimoDesktop = {
      backend: {
        baseUrl: 'https://127.0.0.1:44123',
        incarnation: 'inc-1',
      },
      hostRpc: {
        call: vi.fn(),
        requestJson,
      },
    };

    const result = await hostRequestJson<{ healthy: boolean }>(
      '/api/v1/health',
      { method: 'GET', timeoutMs: 3_000 }
    );
    expect(result).toEqual({ healthy: true });
    expect(requestJson).toHaveBeenCalledWith({
      path: '/api/v1/health',
      method: 'GET',
      body: undefined,
      timeoutMs: 3_000,
    });
    expect(fetchMock).not.toHaveBeenCalled();
  });
});
