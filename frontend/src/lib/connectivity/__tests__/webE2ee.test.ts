import { describe, expect, it } from 'vitest';

import {
  AAD_RESP,
  buildE2eeV2Transcript,
  buildEncryptedRequestHeaders,
  bytesToBase64Url,
  decryptResponseBodyText,
  decryptWsFrame,
  E2eeDowngradeError,
  E2eeHostIdentityMismatchError,
  E2eeSignatureError,
  encryptRequestBody,
  encryptWsFrame,
  handshakeWebE2ee,
  HEADER_E2EE,
  HEADER_E2EE_CLIENT_PUB,
  HEADER_E2EE_HOST_ID,
  HEADER_E2EE_HOST_PUB,
  HEADER_E2EE_SERVER_PUB,
  HEADER_E2EE_SERVER_SIG,
  HEADER_E2EE_SESSION,
  HEADER_E2EE_TS,
  HEADER_E2EE_VERSION,
  HKDF_INFO,
  HKDF_SALT,
  isLoopbackOrigin,
  isRelayOrigin,
  performWebE2eeHandshake,
  shouldUseWebE2ee,
  type WebE2eeSession,
} from '../webE2ee';

async function createTestSession(): Promise<{
  session: WebE2eeSession;
  rawAesKey: CryptoKey;
}> {
  const keyBytes = new Uint8Array(32);
  crypto.getRandomValues(keyBytes);
  const rawAesKey = await crypto.subtle.importKey(
    'raw',
    keyBytes,
    { name: 'AES-GCM', length: 256 },
    false,
    ['encrypt', 'decrypt']
  );
  return {
    session: {
      sessionId: 'sess_test_1234',
      key: rawAesKey,
      clientPubB64: 'Y2xpZW50',
      serverPubB64: 'c2VydmVy',
    },
    rawAesKey,
  };
}

async function createSimulatedV2Host(options?: {
  hostId?: string;
  sessionId?: string;
  unixTs?: number;
  tamperServerPub?: boolean;
  overrideHostPubHeader?: string;
  overrideSigHeader?: string;
}) {
  const hostId = options?.hostId ?? 'host_v2_alpha';
  const sessionId = options?.sessionId ?? 'srv_sess_v2_01';
  const unixTs = options?.unixTs ?? Math.floor(Date.now() / 1000);

  const identityKeyPair = (await crypto.subtle.generateKey(
    { name: 'Ed25519' } as AlgorithmIdentifier,
    true,
    ['sign', 'verify']
  )) as CryptoKeyPair;
  const hostPubRaw = new Uint8Array(
    await crypto.subtle.exportKey('raw', identityKeyPair.publicKey)
  );
  const hostPubB64Url = bytesToBase64Url(hostPubRaw);

  const ecdhKeyPair = (await crypto.subtle.generateKey(
    { name: 'ECDH', namedCurve: 'P-256' },
    true,
    ['deriveBits']
  )) as CryptoKeyPair;
  const serverPubRaw = new Uint8Array(
    await crypto.subtle.exportKey('raw', ecdhKeyPair.publicKey)
  );
  const serverPubB64 = Buffer.from(serverPubRaw).toString('base64');

  // Optional attacker key for MITM server_pub substitution test
  const attackerKeyPair = (await crypto.subtle.generateKey(
    { name: 'ECDH', namedCurve: 'P-256' },
    true,
    ['deriveBits']
  )) as CryptoKeyPair;
  const attackerPubRaw = new Uint8Array(
    await crypto.subtle.exportKey('raw', attackerKeyPair.publicKey)
  );
  const attackerPubB64 = Buffer.from(attackerPubRaw).toString('base64');

  const fetchImpl: typeof fetch = async (_input, init) => {
    const reqHeaders = new Headers(init?.headers);
    const clientPubB64 = reqHeaders.get(HEADER_E2EE_CLIENT_PUB) ?? '';
    const transcript = buildE2eeV2Transcript({
      hostId,
      sessionId,
      clientPubB64,
      serverPubB64,
      unixTs,
    });
    const sigBuffer = await crypto.subtle.sign(
      { name: 'Ed25519' } as AlgorithmIdentifier,
      identityKeyPair.privateKey,
      new TextEncoder().encode(transcript)
    );
    const sigB64Url = bytesToBase64Url(new Uint8Array(sigBuffer));

    return new Response(JSON.stringify({ status: 'ok' }), {
      status: 200,
      headers: {
        'content-type': 'application/json',
        [HEADER_E2EE]: 'v1',
        [HEADER_E2EE_SESSION]: sessionId,
        [HEADER_E2EE_SERVER_PUB]: options?.tamperServerPub
          ? attackerPubB64
          : serverPubB64,
        [HEADER_E2EE_VERSION]: 'v2',
        [HEADER_E2EE_HOST_ID]: hostId,
        [HEADER_E2EE_HOST_PUB]: options?.overrideHostPubHeader ?? hostPubB64Url,
        [HEADER_E2EE_TS]: String(unixTs),
        [HEADER_E2EE_SERVER_SIG]: options?.overrideSigHeader ?? sigB64Url,
      },
    });
  };

  return {
    hostId,
    sessionId,
    unixTs,
    hostPubB64Url,
    fetchImpl,
  };
}

describe('webE2ee', () => {
  it('detects loopback and relay origins accurately', () => {
    expect(isLoopbackOrigin('http://127.0.0.1:17891')).toBe(true);
    expect(isLoopbackOrigin('http://localhost:17891')).toBe(true);
    expect(isLoopbackOrigin('http://[::1]:17891')).toBe(true);
    expect(isLoopbackOrigin('https://relay.dimo-ai.com/t/host_1')).toBe(false);
    expect(isLoopbackOrigin('https://box.example.com/dimo')).toBe(false);

    expect(isRelayOrigin('https://relay.dimo-ai.com/t/host_1')).toBe(true);
    expect(isRelayOrigin('https://vps.example.com/t/abc')).toBe(true);
    expect(isRelayOrigin('https://box.example.com/dimo')).toBe(false);

    expect(shouldUseWebE2ee('http://127.0.0.1:17891')).toBe(false);
    expect(shouldUseWebE2ee('https://relay.dimo-ai.com/t/host_1')).toBe(true);
    expect(shouldUseWebE2ee('https://box.example.com/dimo')).toBe(true);
  });

  it('encrypts auth header and request body and decrypts encrypted HTTP response', async () => {
    const { session, rawAesKey } = await createTestSession();

    const headers = await buildEncryptedRequestHeaders(
      session,
      'Bearer secret-token-123'
    );
    expect(headers[HEADER_E2EE_SESSION]).toBe('sess_test_1234');
    expect(headers['x-dimo-e2ee-auth']).toBeTruthy();
    expect(headers['Authorization']).toBeUndefined();

    const encBody = await encryptRequestBody(
      session,
      JSON.stringify({ hello: 'world' })
    );
    expect(encBody.length).toBeGreaterThan(20);

    // Simulate server encrypting response with AAD_RESP
    const nonce = new Uint8Array(12);
    crypto.getRandomValues(nonce);
    const plaintext = new TextEncoder().encode(JSON.stringify({ ok: true }));
    const ciphertext = new Uint8Array(
      await crypto.subtle.encrypt(
        {
          name: 'AES-GCM',
          iv: nonce,
          additionalData: AAD_RESP,
        },
        rawAesKey,
        plaintext
      )
    );
    const combined = new Uint8Array(12 + ciphertext.byteLength);
    combined.set(nonce, 0);
    combined.set(ciphertext, 12);

    const mockResponse = new Response(
      Buffer.from(combined).toString('base64'),
      {
        status: 200,
        headers: { [HEADER_E2EE]: 'v1' },
      }
    );
    const decrypted = await decryptResponseBodyText(session, mockResponse);
    expect(JSON.parse(decrypted)).toEqual({ ok: true });
  });

  it('round-trips encrypted WebSocket frames', async () => {
    const { session } = await createTestSession();
    const payload = JSON.stringify({ type: 'ping', seq: 42 });
    const frame = await encryptWsFrame(session, payload);
    const decoded = await decryptWsFrame(session, frame);
    expect(decoded).toBe(payload);
  });

  it('derives matching ECDH P-256 + HKDF-SHA256 session keys with a simulated legacy v1 Host', async () => {
    const serverKeyPair = await crypto.subtle.generateKey(
      { name: 'ECDH', namedCurve: 'P-256' },
      true,
      ['deriveBits']
    );
    const serverRawPub = new Uint8Array(
      await crypto.subtle.exportKey('raw', serverKeyPair.publicKey)
    );
    const serverPubB64 = Buffer.from(serverRawPub).toString('base64');

    let capturedClientPubB64 = '';
    const fetchImpl: typeof fetch = async (_input, init) => {
      const headers = new Headers(init?.headers);
      capturedClientPubB64 = headers.get(HEADER_E2EE_CLIENT_PUB) ?? '';
      return new Response(JSON.stringify({ status: 'ok' }), {
        status: 200,
        headers: {
          'content-type': 'application/json',
          [HEADER_E2EE]: 'v1',
          [HEADER_E2EE_SESSION]: 'srv_sess_99',
          [HEADER_E2EE_SERVER_PUB]: serverPubB64,
        },
      });
    };

    const clientSession = await handshakeWebE2ee(
      'https://relay.dimo-ai.com/t/h1',
      { fetchImpl }
    );
    expect(clientSession.sessionId).toBe('srv_sess_99');
    expect(clientSession.version).toBe('v1');

    // Derive server-side AES key using client's public key
    const clientPubBytes = new Uint8Array(
      Buffer.from(capturedClientPubB64, 'base64')
    );
    const clientPubKey = await crypto.subtle.importKey(
      'raw',
      clientPubBytes,
      { name: 'ECDH', namedCurve: 'P-256' },
      false,
      []
    );
    const sharedBits = await crypto.subtle.deriveBits(
      { name: 'ECDH', public: clientPubKey },
      serverKeyPair.privateKey,
      256
    );
    const hkdfKey = await crypto.subtle.importKey(
      'raw',
      sharedBits,
      'HKDF',
      false,
      ['deriveKey']
    );
    const serverAesKey = await crypto.subtle.deriveKey(
      {
        name: 'HKDF',
        hash: 'SHA-256',
        salt: HKDF_SALT,
        info: HKDF_INFO,
      },
      hkdfKey,
      { name: 'AES-GCM', length: 256 },
      false,
      ['encrypt', 'decrypt']
    );

    const frame = await encryptWsFrame(clientSession, 'hello-from-client');
    const decodedByServer = await decryptWsFrame(
      {
        sessionId: 'srv_sess_99',
        key: serverAesKey,
        clientPubB64: capturedClientPubB64,
        serverPubB64,
      },
      frame
    );
    expect(decodedByServer).toBe('hello-from-client');
  });

  it('verifies valid E2EE v2 Ed25519 handshake transcript and returns host identity', async () => {
    const nowSec = 1_760_000_000;
    const host = await createSimulatedV2Host({
      hostId: 'host_verified_1',
      unixTs: nowSec,
    });

    const session = await performWebE2eeHandshake(
      'https://relay.dimo-ai.com/t/host_verified_1',
      host.fetchImpl,
      {
        expectedHostId: 'host_verified_1',
        expectedHostPubkey: host.hostPubB64Url,
        nowSec,
      }
    );

    expect(session.version).toBe('v2');
    expect(session.hostId).toBe('host_verified_1');
    expect(session.hostIdentityPubkey).toBe(host.hostPubB64Url);
    expect(session.sessionId).toBe(host.sessionId);
  });

  it('blocks MITM when server_pub is tampered in E2EE v2 handshake', async () => {
    const nowSec = 1_760_000_000;
    const host = await createSimulatedV2Host({
      unixTs: nowSec,
      tamperServerPub: true,
    });

    await expect(
      performWebE2eeHandshake(
        'https://relay.dimo-ai.com/t/host_v2_alpha',
        host.fetchImpl,
        { nowSec }
      )
    ).rejects.toBeInstanceOf(E2eeSignatureError);
  });

  it('rejects E2EE v2 handshake when timestamp skew exceeds 120 seconds', async () => {
    const nowSec = 1_760_000_000;
    const host = await createSimulatedV2Host({
      unixTs: nowSec - 121,
    });

    await expect(
      performWebE2eeHandshake(
        'https://relay.dimo-ai.com/t/host_v2_alpha',
        host.fetchImpl,
        { nowSec }
      )
    ).rejects.toBeInstanceOf(E2eeSignatureError);
  });

  it('rejects E2EE v2 handshake on pinned host pubkey or hostId mismatch', async () => {
    const nowSec = 1_760_000_000;
    const host = await createSimulatedV2Host({
      hostId: 'host_actual',
      unixTs: nowSec,
    });
    const otherKeyPair = (await crypto.subtle.generateKey(
      { name: 'Ed25519' } as AlgorithmIdentifier,
      true,
      ['sign', 'verify']
    )) as CryptoKeyPair;
    const otherPubRaw = new Uint8Array(
      await crypto.subtle.exportKey('raw', otherKeyPair.publicKey)
    );
    const otherPubB64Url = bytesToBase64Url(otherPubRaw);

    await expect(
      performWebE2eeHandshake(
        'https://relay.dimo-ai.com/t/host_actual',
        host.fetchImpl,
        {
          expectedHostPubkey: otherPubB64Url,
          nowSec,
        }
      )
    ).rejects.toBeInstanceOf(E2eeHostIdentityMismatchError);

    await expect(
      performWebE2eeHandshake(
        'https://relay.dimo-ai.com/t/host_actual',
        host.fetchImpl,
        {
          expectedHostId: 'host_expected',
          nowSec,
        }
      )
    ).rejects.toBeInstanceOf(E2eeHostIdentityMismatchError);
  });

  it('blocks downgrade from pinned v2 host to unsigned v1 handshake', async () => {
    const serverKeyPair = await crypto.subtle.generateKey(
      { name: 'ECDH', namedCurve: 'P-256' },
      true,
      ['deriveBits']
    );
    const serverRawPub = new Uint8Array(
      await crypto.subtle.exportKey('raw', serverKeyPair.publicKey)
    );
    const serverPubB64 = Buffer.from(serverRawPub).toString('base64');

    const v1Fetch: typeof fetch = async () =>
      new Response(JSON.stringify({ status: 'ok' }), {
        status: 200,
        headers: {
          'content-type': 'application/json',
          [HEADER_E2EE]: 'v1',
          [HEADER_E2EE_SESSION]: 'v1_sess',
          [HEADER_E2EE_SERVER_PUB]: serverPubB64,
        },
      });

    const pinnedPub = bytesToBase64Url(new Uint8Array(32).fill(7));

    await expect(
      performWebE2eeHandshake('https://relay.dimo-ai.com/t/h1', v1Fetch, {
        expectedHostPubkey: pinnedPub,
      })
    ).rejects.toBeInstanceOf(E2eeDowngradeError);
  });

  it('retries the signed handshake on /health when the dedicated route is absent', async () => {
    const host = await createSimulatedV2Host({
      hostId: 'host_health_fallback',
    });
    const requestedUrls: string[] = [];
    const fetchImpl: typeof fetch = async (input, init) => {
      const url = String(input);
      requestedUrls.push(url);
      if (url.endsWith('/api/v1/e2ee/handshake')) {
        return new Response(null, { status: 404 });
      }
      return host.fetchImpl(input, init);
    };

    const session = await handshakeWebE2ee(
      'https://relay.dimo-ai.com/t/host_health_fallback',
      {
        fetchImpl,
        expectedHostId: host.hostId,
        expectedHostPubkey: host.hostPubB64Url,
      }
    );

    expect(requestedUrls).toEqual([
      'https://relay.dimo-ai.com/t/host_health_fallback/api/v1/e2ee/handshake',
      'https://relay.dimo-ai.com/t/host_health_fallback/health',
    ]);
    expect(session.hostId).toBe(host.hostId);
    expect(session.hostIdentityPubkey).toBe(host.hostPubB64Url);
  });
});
