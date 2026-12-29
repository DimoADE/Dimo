import { act, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';

import '@/i18n';
import {
  AAD_RESP,
  base64ToBytes,
  buildE2eeV2Transcript,
  bytesToBase64,
  bytesToBase64Url,
  clearAllSavedWebHosts,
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
  listSavedWebHosts,
} from '@/lib/connectivity';
import { useBackendTransport } from '@/lib/transport';
import {
  disconnectWebSession,
  WebTransportBootstrap,
} from './WebTransportBootstrap';

function ConnectedApp() {
  const transport = useBackendTransport();
  return <div>Connected via {transport.environment}</div>;
}

function jsonFetch(payload: unknown) {
  return {
    ok: true,
    headers: {
      get: (name: string) =>
        name.toLowerCase() === 'content-type' ? 'application/json' : null,
    },
    json: async () => payload,
  };
}

describe('WebTransportBootstrap', () => {
  afterEach(async () => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
    window.sessionStorage.clear();
    window.localStorage.clear();
    await clearAllSavedWebHosts();
    window.history.replaceState({}, '', '/');
  });

  it('persists the authenticated session in tab sessionStorage without using localStorage or URL', async () => {
    const user = userEvent.setup();
    const localStorageSpy = vi.spyOn(window.localStorage, 'setItem');
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL) => {
        const url = String(input);
        if (url.endsWith('/health')) {
          return jsonFetch({ status: 'ok' });
        }
        return jsonFetch({
          server_version: '1.0.0',
          protocol_version: '1.0',
          minimum_client_version: '0.1.0',
          capabilities: ['conversation.read'],
        });
      })
    );
    render(
      <WebTransportBootstrap>
        <ConnectedApp />
      </WebTransportBootstrap>
    );

    await user.type(
      screen.getByLabelText(/^(Connection code|连接码)/),
      'one-time-server-token'
    );
    await user.click(screen.getByRole('button', { name: /^(Connect|连接)$/ }));

    expect(await screen.findByText('Connected via web')).toBeInTheDocument();
    expect(localStorageSpy).not.toHaveBeenCalled();
    expect(window.sessionStorage.getItem('dimo.web_session')).toBe(
      JSON.stringify({
        baseUrl: window.location.origin,
        token: 'one-time-server-token',
      })
    );
    expect(window.location.href).not.toContain('one-time-server-token');
  });

  it('redeems an 8-character connection code for a device credential', async () => {
    const user = userEvent.setup();
    const fetchMock = vi.fn(
      async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = String(input);
        if (url.endsWith('/health')) {
          return jsonFetch({ status: 'ok' });
        }
        if (url.endsWith('/api/v1/auth/pairings/redeem')) {
          expect(init?.method).toBe('POST');
          expect(JSON.parse(String(init?.body))).toEqual({
            pairing_token: 'K7M2NPQX',
            device_name: expect.stringMatching(/Web/),
          });
          return jsonFetch({
            access_token: 'vbx_device_secret',
          });
        }
        expect(new Headers(init?.headers).get('Authorization')).toBe(
          'Bearer vbx_device_secret'
        );
        return jsonFetch({
          server_version: '1.0.0',
          protocol_version: '1.0',
          minimum_client_version: '0.1.0',
          capabilities: ['conversation.read'],
        });
      }
    );
    vi.stubGlobal('fetch', fetchMock);
    render(
      <WebTransportBootstrap>
        <ConnectedApp />
      </WebTransportBootstrap>
    );

    await user.type(
      screen.getByLabelText(/^(Connection code|连接码)/),
      'k7m2-npqx'
    );
    await user.click(screen.getByRole('button', { name: /^(Connect|连接)$/ }));

    expect(await screen.findByText('Connected via web')).toBeInTheDocument();
  });

  it('prefills the Host URL from the host query', () => {
    window.history.replaceState({}, '', '?host=http://127.0.0.1:17891');
    render(
      <WebTransportBootstrap>
        <ConnectedApp />
      </WebTransportBootstrap>
    );

    expect(
      screen.getByDisplayValue('http://127.0.0.1:17891')
    ).toBeInTheDocument();
  });

  it('does not treat the Vite page origin as a Host', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => ({
        ok: true,
        headers: {
          get: () => 'text/html',
        },
        json: async () => ({}),
      }))
    );
    render(
      <WebTransportBootstrap>
        <ConnectedApp />
      </WebTransportBootstrap>
    );

    expect(
      await screen.findByRole('textbox', { name: /Host|主机地址/ })
    ).toHaveValue('');
  });

  it('renders concise description, single field labels without duplicate required badges, and standard inputs', () => {
    const { container } = render(
      <WebTransportBootstrap>
        <ConnectedApp />
      </WebTransportBootstrap>
    );

    expect(
      screen.getByText(/^(Enter connection code|输入连接码)$/)
    ).toBeInTheDocument();
    expect(screen.queryByText(/Required/)).not.toBeInTheDocument();
    expect(screen.getAllByText(/^(Host|主机地址)$/)).toHaveLength(1);
    expect(screen.getAllByText(/^(Connection code|连接码)$/)).toHaveLength(1);
    expect(container.querySelector('.astryx-text-input')).toBeNull();
    expect(container.querySelector('.web-connect')).not.toBeNull();
  });

  it('restores and auto-reconnects from sessionStorage on reload', async () => {
    window.sessionStorage.setItem(
      'dimo.web_session',
      JSON.stringify({
        baseUrl: 'http://127.0.0.1:17891',
        token: 'saved-device-token',
      })
    );
    const fetchMock = vi.fn(
      async (input: RequestInfo | URL, init?: RequestInit) => {
        expect(String(input)).toBe(
          'http://127.0.0.1:17891/api/v1/capabilities'
        );
        expect(new Headers(init?.headers).get('Authorization')).toBe(
          'Bearer saved-device-token'
        );
        return jsonFetch({
          server_version: '1.0.0',
          protocol_version: '1.0',
          minimum_client_version: '0.1.0',
          capabilities: ['conversation.read'],
        });
      }
    );
    vi.stubGlobal('fetch', fetchMock);

    render(
      <WebTransportBootstrap>
        <ConnectedApp />
      </WebTransportBootstrap>
    );

    expect(await screen.findByText('Connected via web')).toBeInTheDocument();
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  it('clears sessionStorage and shows an error when restored token fails with 401', async () => {
    window.sessionStorage.setItem(
      'dimo.web_session',
      JSON.stringify({
        baseUrl: 'http://127.0.0.1:17891',
        token: 'revoked-token',
      })
    );
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => ({
        ok: false,
        status: 401,
        headers: { get: () => 'application/json' },
        json: async () => ({
          code: 'unauthorized',
          message: 'Session token expired',
          retryable: false,
        }),
      }))
    );

    render(
      <WebTransportBootstrap>
        <ConnectedApp />
      </WebTransportBootstrap>
    );

    expect(await screen.findByRole('alert')).toHaveTextContent(
      'Session token expired'
    );
    expect(window.sessionStorage.getItem('dimo.web_session')).toBeNull();
  });

  it('clears sessionStorage and disconnects on explicit disconnectWebSession()', async () => {
    window.sessionStorage.setItem(
      'dimo.web_session',
      JSON.stringify({
        baseUrl: 'http://127.0.0.1:17891',
        token: 'active-token',
      })
    );
    vi.stubGlobal(
      'fetch',
      vi.fn(async () =>
        jsonFetch({
          server_version: '1.0.0',
          protocol_version: '1.0',
          minimum_client_version: '0.1.0',
          capabilities: ['conversation.read'],
        })
      )
    );

    render(
      <WebTransportBootstrap>
        <ConnectedApp />
      </WebTransportBootstrap>
    );

    expect(await screen.findByText('Connected via web')).toBeInTheDocument();

    act(() => {
      disconnectWebSession();
    });

    await waitFor(() => {
      expect(
        screen.getByRole('button', { name: /^(Connect|连接)$/ })
      ).toBeInTheDocument();
    });
    expect(window.sessionStorage.getItem('dimo.web_session')).toBeNull();
  });

  it('offers Dimo Account sign-in on the connect screen when signed out', async () => {
    const user = userEvent.setup();
    const openSpy = vi.spyOn(window, 'open').mockReturnValue(null);
    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL) => {
        const url = String(input);
        if (url.includes('/api/auth/desktop/start')) {
          return jsonFetch({
            requestId: 'req-web-1',
            verifier: 'ver-web-1',
            userCode: 'WXYZ-1234',
            verifyUrl: 'https://dimo.test/desktop/authorize?request=req-web-1',
            expiresIn: 300,
            interval: 60,
          });
        }
        return jsonFetch({ status: 'ok' });
      })
    );

    render(
      <WebTransportBootstrap>
        <ConnectedApp />
      </WebTransportBootstrap>
    );

    const signInButton = await screen.findByRole('button', {
      name: /(Sign in with Dimo|登录 Dimo 账号)/,
    });
    await user.click(signInButton);

    expect(await screen.findByText('WXYZ-1234')).toBeInTheDocument();
    expect(openSpy).toHaveBeenCalledWith(
      'https://dimo.test/desktop/authorize?request=req-web-1',
      '_blank',
      'noopener,noreferrer'
    );
  });

  it('pins hostIdentityPubkey and securityFloor e2ee_required into webHostStore after E2EE v2 connect', async () => {
    const user = userEvent.setup();
    const edKeyPair = (await globalThis.crypto.subtle.generateKey(
      { name: 'Ed25519' } as AlgorithmIdentifier,
      true,
      ['sign', 'verify']
    )) as CryptoKeyPair;
    const hostPubB64Url = bytesToBase64Url(
      new Uint8Array(
        await globalThis.crypto.subtle.exportKey('raw', edKeyPair.publicKey)
      )
    );
    const sessions = new Map<string, CryptoKey>();

    vi.stubGlobal(
      'fetch',
      vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const url = String(input);
        if (url === 'https://remote-box.example.com/health') {
          return jsonFetch({
            status: 'ok',
            host_id: 'host_v2_boot',
            name: 'Remote V2 Box',
            host_identity_pubkey: hostPubB64Url,
          });
        }
        if (url === 'https://remote-box.example.com/api/v1/e2ee/handshake') {
          const clientPubB64 =
            new Headers(init?.headers).get(HEADER_E2EE_CLIENT_PUB) ?? '';
          const clientPubBytes = base64ToBytes(clientPubB64);
          const serverEcdh = (await globalThis.crypto.subtle.generateKey(
            { name: 'ECDH', namedCurve: 'P-256' },
            true,
            ['deriveBits']
          )) as CryptoKeyPair;
          const serverPubB64 = bytesToBase64(
            new Uint8Array(
              await globalThis.crypto.subtle.exportKey(
                'raw',
                serverEcdh.publicKey
              )
            )
          );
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
          const sessionId = 'sess-boot-v2';
          sessions.set(sessionId, aesKey);
          const nowSec = Math.floor(Date.now() / 1000);
          const msgBytes = new TextEncoder().encode(
            buildE2eeV2Transcript({
              hostId: 'host_v2_boot',
              sessionId,
              clientPubB64,
              serverPubB64,
              unixTs: nowSec,
            })
          );
          const sigBuf = await globalThis.crypto.subtle.sign(
            { name: 'Ed25519' } as AlgorithmIdentifier,
            edKeyPair.privateKey,
            msgBytes.buffer.slice(
              msgBytes.byteOffset,
              msgBytes.byteOffset + msgBytes.byteLength
            ) as ArrayBuffer
          );
          return new Response(null, {
            status: 204,
            headers: {
              [HEADER_E2EE_SESSION]: sessionId,
              [HEADER_E2EE_SERVER_PUB]: serverPubB64,
              [HEADER_E2EE_VERSION]: 'v2',
              [HEADER_E2EE_HOST_ID]: 'host_v2_boot',
              [HEADER_E2EE_HOST_PUB]: hostPubB64Url,
              [HEADER_E2EE_TS]: String(nowSec),
              [HEADER_E2EE_SERVER_SIG]: bytesToBase64Url(
                new Uint8Array(sigBuf)
              ),
            },
          });
        }
        if (url === 'https://remote-box.example.com/api/v1/capabilities') {
          const sessionId =
            new Headers(init?.headers).get(HEADER_E2EE_SESSION) ?? '';
          const key = sessions.get(sessionId)!;
          const encrypted = await encryptE2eePayload(
            key,
            AAD_RESP,
            new TextEncoder().encode(
              JSON.stringify({
                server_version: '1.0.0',
                protocol_version: '1.0',
                minimum_client_version: '0.1.0',
                capabilities: ['conversation.read'],
              })
            )
          );
          return new Response(encrypted, {
            status: 200,
            headers: {
              [HEADER_E2EE]: 'v1',
              'content-type': 'text/plain; charset=utf-8',
            },
          });
        }
        return new Response('not found', { status: 404 });
      })
    );

    window.history.replaceState({}, '', '?host=https://remote-box.example.com');
    render(
      <WebTransportBootstrap>
        <ConnectedApp />
      </WebTransportBootstrap>
    );

    await user.type(
      screen.getByLabelText(/^(Connection code|连接码)/),
      'v2-remote-secret-token'
    );
    await user.click(screen.getByRole('button', { name: /^(Connect|连接)$/ }));

    expect(await screen.findByText('Connected via web')).toBeInTheDocument();

    const savedHosts = await listSavedWebHosts();
    expect(savedHosts).toHaveLength(1);
    expect(savedHosts[0]).toMatchObject({
      hostId: 'host_v2_boot',
      origin: 'https://remote-box.example.com',
      hostIdentityPubkey: hostPubB64Url,
      securityFloor: 'e2ee_required',
    });

    const storedSession = JSON.parse(
      window.sessionStorage.getItem('dimo.web_session') ?? '{}'
    );
    expect(storedSession).toMatchObject({
      baseUrl: 'https://remote-box.example.com',
      hostId: 'host_v2_boot',
      hostIdentityPubkey: hostPubB64Url,
      securityFloor: 'e2ee_required',
    });
  });
});
