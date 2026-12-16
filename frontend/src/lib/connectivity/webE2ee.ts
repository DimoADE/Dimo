/**
 * Browser WebCrypto E2EE v1/v2 client matching `crates/server/src/e2ee.rs`
 * and `crates/server/src/host/connectivity/e2ee_client.rs`.
 *
 * Uses ephemeral ECDH P-256 + HKDF-SHA256 + AES-256-GCM so relays and
 * untrusted network intermediaries only observe opaque AEAD ciphertexts.
 * E2EE v2 authenticates the ephemeral handshake transcript with the Host's
 * long-term Ed25519 identity key to prevent relay/MITM key substitution.
 */

import { safeBase64ToBytes } from '@/lib/safeDecode';

export const HEADER_E2EE = 'x-dimo-e2ee';
export const HEADER_E2EE_CLIENT_PUB = 'x-dimo-e2ee-client-pub';
export const HEADER_E2EE_SERVER_PUB = 'x-dimo-e2ee-server-pub';
export const HEADER_E2EE_SESSION = 'x-dimo-e2ee-session';
export const HEADER_E2EE_AUTH = 'x-dimo-e2ee-auth';
export const HEADER_E2EE_VERSION = 'x-dimo-e2ee-version';
export const HEADER_E2EE_HOST_ID = 'x-dimo-e2ee-host-id';
export const HEADER_E2EE_HOST_PUB = 'x-dimo-e2ee-host-pub';
export const HEADER_E2EE_TS = 'x-dimo-e2ee-ts';
export const HEADER_E2EE_SERVER_SIG = 'x-dimo-e2ee-server-sig';
export const E2EE_VERSION = 'v1';
export const E2EE_V2_VERSION = 'v2';
export const E2EE_V2_MAX_SKEW_SECONDS = 120;

export type SecurityFloor = 'plaintext_allowed' | 'e2ee_required';

export class E2eeHostIdentityMismatchError extends Error {
  readonly code = 'e2ee_host_identity_mismatch' as const;
  constructor(message: string) {
    super(message);
    this.name = 'E2eeHostIdentityMismatchError';
  }
}

export class E2eeSignatureError extends Error {
  readonly code = 'e2ee_signature_invalid' as const;
  constructor(message: string) {
    super(message);
    this.name = 'E2eeSignatureError';
  }
}

export class E2eeDowngradeError extends Error {
  readonly code = 'e2ee_downgrade_blocked' as const;
  constructor(message: string) {
    super(message);
    this.name = 'E2eeDowngradeError';
  }
}

export function isE2eeVerificationError(
  err: unknown
): err is
  | E2eeHostIdentityMismatchError
  | E2eeSignatureError
  | E2eeDowngradeError {
  return (
    err instanceof E2eeHostIdentityMismatchError ||
    err instanceof E2eeSignatureError ||
    err instanceof E2eeDowngradeError
  );
}

const TEXT_ENCODER = new TextEncoder();
const TEXT_DECODER = new TextDecoder();

export const HKDF_SALT = TEXT_ENCODER.encode('dimo-e2ee-v1-salt');
export const HKDF_INFO = TEXT_ENCODER.encode('dimo-e2ee-v1-aes256gcm');

export const AAD_AUTH = TEXT_ENCODER.encode('dimo-e2ee-auth-v1');
export const AAD_REQ = TEXT_ENCODER.encode('dimo-e2ee-req-v1');
export const AAD_RESP = TEXT_ENCODER.encode('dimo-e2ee-resp-v1');
export const AAD_WS = TEXT_ENCODER.encode('dimo-e2ee-ws-v1');

export interface WebE2eeSession {
  sessionId: string;
  key: CryptoKey;
  clientPubB64: string;
  serverPubB64: string;
  version?: 'v1' | 'v2';
  hostId?: string;
  hostIdentityPubkey?: string;
}

export interface WebE2eeHandshakeOptions {
  fetchImpl?: typeof fetch;
  signal?: AbortSignal;
  expectedHostId?: string;
  expectedHostPubkey?: string;
  nowSec?: number;
}

export function hasSubtleCrypto(): boolean {
  if (
    typeof globalThis !== 'undefined' &&
    'isSecureContext' in globalThis &&
    globalThis.isSecureContext === false
  ) {
    return false;
  }
  return (
    typeof globalThis !== 'undefined' &&
    typeof globalThis.crypto !== 'undefined' &&
    typeof globalThis.crypto.subtle !== 'undefined'
  );
}

export function isLoopbackOrigin(origin: string): boolean {
  try {
    const url = new URL(origin);
    const host = url.hostname.toLowerCase();
    return (
      host === 'localhost' ||
      host === '127.0.0.1' ||
      host === '::1' ||
      host === '[::1]' ||
      host.endsWith('.localhost')
    );
  } catch {
    return false;
  }
}

export function isRelayOrigin(origin: string): boolean {
  try {
    const url = new URL(origin);
    return url.pathname.startsWith('/t/');
  } catch {
    return origin.includes('/t/');
  }
}

export function isE2eeMandatory(
  origin: string,
  options?: {
    securityFloor?: SecurityFloor;
    hostIdentityPubkey?: string | null;
  }
): boolean {
  return (
    isRelayOrigin(origin) ||
    options?.securityFloor === 'e2ee_required' ||
    Boolean(options?.hostIdentityPubkey?.trim())
  );
}

export function shouldUseWebE2ee(origin: string): boolean {
  if (isLoopbackOrigin(origin)) return false;
  return hasSubtleCrypto();
}

export function bytesToBase64(bytes: Uint8Array): string {
  let binary = '';
  const chunkSize = 0x8000;
  for (let offset = 0; offset < bytes.length; offset += chunkSize) {
    const slice = bytes.subarray(offset, offset + chunkSize);
    binary += String.fromCharCode(...slice);
  }
  return btoa(binary);
}

export function base64ToBytes(encoded: string): Uint8Array {
  const normalized = encoded.trim().replace(/-/g, '+').replace(/_/g, '/');
  const padLen = (4 - (normalized.length % 4)) % 4;
  const padded = normalized + '='.repeat(padLen);
  const out = safeBase64ToBytes(padded);
  if (!out) {
    throw new Error('Invalid base64 encoding');
  }
  return out;
}

export function bytesToBase64Url(bytes: Uint8Array): string {
  return bytesToBase64(bytes)
    .replace(/\+/g, '-')
    .replace(/\//g, '_')
    .replace(/=+$/g, '');
}

function toArrayBuffer(bytes: Uint8Array): ArrayBuffer {
  return bytes.buffer.slice(
    bytes.byteOffset,
    bytes.byteOffset + bytes.byteLength
  ) as ArrayBuffer;
}

export async function deriveAesGcmKeyFromSharedSecret(
  sharedSecret: ArrayBuffer | Uint8Array
): Promise<CryptoKey> {
  const secretBuffer =
    sharedSecret instanceof Uint8Array
      ? toArrayBuffer(sharedSecret)
      : sharedSecret;
  const hkdfKey = await globalThis.crypto.subtle.importKey(
    'raw',
    secretBuffer,
    { name: 'HKDF' },
    false,
    ['deriveKey']
  );
  return globalThis.crypto.subtle.deriveKey(
    {
      name: 'HKDF',
      hash: 'SHA-256',
      salt: toArrayBuffer(HKDF_SALT),
      info: toArrayBuffer(HKDF_INFO),
    },
    hkdfKey,
    { name: 'AES-GCM', length: 256 },
    false,
    ['encrypt', 'decrypt']
  );
}

export async function encryptE2eePayload(
  key: CryptoKey,
  aad: Uint8Array,
  plaintext: Uint8Array
): Promise<string> {
  const nonce = new Uint8Array(12);
  globalThis.crypto.getRandomValues(nonce);
  const cipherBuffer = await globalThis.crypto.subtle.encrypt(
    {
      name: 'AES-GCM',
      iv: toArrayBuffer(nonce),
      additionalData: toArrayBuffer(aad),
      tagLength: 128,
    },
    key,
    toArrayBuffer(plaintext)
  );
  const cipherBytes = new Uint8Array(cipherBuffer);
  const combined = new Uint8Array(nonce.length + cipherBytes.length);
  combined.set(nonce, 0);
  combined.set(cipherBytes, nonce.length);
  return bytesToBase64(combined);
}

export async function decryptE2eePayload(
  key: CryptoKey,
  aad: Uint8Array,
  encoded: string
): Promise<Uint8Array> {
  const raw = base64ToBytes(encoded);
  if (raw.length < 12 + 16) {
    throw new Error('E2EE payload too short');
  }
  const nonce = raw.subarray(0, 12);
  const ciphertext = raw.subarray(12);
  const plainBuffer = await globalThis.crypto.subtle.decrypt(
    {
      name: 'AES-GCM',
      iv: toArrayBuffer(nonce),
      additionalData: toArrayBuffer(aad),
      tagLength: 128,
    },
    key,
    toArrayBuffer(ciphertext)
  );
  return new Uint8Array(plainBuffer);
}

export function buildE2eeV2Transcript(params: {
  hostId: string;
  sessionId: string;
  clientPubB64: string;
  serverPubB64: string;
  unixTs: number | string;
}): string {
  return `dimo-e2ee-v2.${params.hostId}.${params.sessionId}.${params.clientPubB64}.${params.serverPubB64}.${params.unixTs}`;
}

function constantTimeEqual(a: Uint8Array, b: Uint8Array): boolean {
  if (a.length !== b.length) return false;
  let diff = 0;
  for (let i = 0; i < a.length; i += 1) {
    diff |= a[i]! ^ b[i]!;
  }
  return diff === 0;
}

export function hostPubkeysEqual(a: string, b: string): boolean {
  try {
    const aBytes = base64ToBytes(a);
    const bBytes = base64ToBytes(b);
    return aBytes.length === 32 && constantTimeEqual(aBytes, bBytes);
  } catch {
    return false;
  }
}

export async function handshakeWebE2ee(
  baseUrl: string,
  options?: WebE2eeHandshakeOptions
): Promise<WebE2eeSession> {
  if (!hasSubtleCrypto()) {
    throw new Error('WebCrypto subtle API unavailable in this browser context');
  }
  const fetchFn = options?.fetchImpl ?? globalThis.fetch.bind(globalThis);
  const keyPair = (await globalThis.crypto.subtle.generateKey(
    { name: 'ECDH', namedCurve: 'P-256' },
    true,
    ['deriveBits']
  )) as CryptoKeyPair;

  const clientPubRaw = new Uint8Array(
    await globalThis.crypto.subtle.exportKey('raw', keyPair.publicKey)
  );
  const clientPubB64 = bytesToBase64(clientPubRaw);

  const cleanBase = baseUrl.trim().replace(/\/+$/, '');
  let handshakeUrl = `${cleanBase}/api/v1/e2ee/handshake`;
  const request = {
    method: 'GET',
    headers: { [HEADER_E2EE_CLIENT_PUB]: clientPubB64 },
    signal: options?.signal,
    cache: 'no-store' as const,
  };
  let response = await fetchFn(handshakeUrl, request);

  // Older Hosts and reverse proxies may expose handshake headers on /health.
  if (response.status === 404 || response.status === 405) {
    handshakeUrl = `${cleanBase}/health`;
    response = await fetchFn(handshakeUrl, request);
  }

  if (!response.ok) {
    throw new Error(
      `E2EE handshake returned HTTP ${response.status} at ${handshakeUrl}`
    );
  }

  const sessionId = response.headers.get(HEADER_E2EE_SESSION)?.trim() ?? '';
  const serverPubB64 =
    response.headers.get(HEADER_E2EE_SERVER_PUB)?.trim() ?? '';
  if (!sessionId || !serverPubB64) {
    throw new Error('Remote Host did not return E2EE handshake headers');
  }

  const serverPubBytes = base64ToBytes(serverPubB64);
  if (serverPubBytes.length !== 65 || serverPubBytes[0] !== 0x04) {
    throw new Error('Invalid server P-256 public key');
  }

  const versionHeader =
    response.headers.get(HEADER_E2EE_VERSION)?.trim().toLowerCase() ?? '';
  const serverSigHeader =
    response.headers.get(HEADER_E2EE_SERVER_SIG)?.trim() ?? '';
  const isV2 =
    versionHeader === E2EE_V2_VERSION || Boolean(serverSigHeader);

  let version: 'v1' | 'v2' = 'v1';
  let verifiedHostId: string | undefined;
  let verifiedHostPubkey: string | undefined;

  if (isV2) {
    const hostId = response.headers.get(HEADER_E2EE_HOST_ID)?.trim() ?? '';
    const hostPubHeader =
      response.headers.get(HEADER_E2EE_HOST_PUB)?.trim() ?? '';
    const tsRaw = response.headers.get(HEADER_E2EE_TS)?.trim() ?? '';
    const serverSig = serverSigHeader;

    if (!hostPubHeader || !tsRaw || !serverSig) {
      throw new E2eeSignatureError(
        'E2EE v2 handshake response missing required authentication headers'
      );
    }

    if (!/^-?\d+$/.test(tsRaw)) {
      throw new E2eeSignatureError(
        `Invalid E2EE v2 handshake timestamp "${tsRaw}"`
      );
    }
    const ts = Number(tsRaw);
    if (!Number.isSafeInteger(ts)) {
      throw new E2eeSignatureError(
        `Invalid E2EE v2 handshake timestamp "${tsRaw}"`
      );
    }
    const nowSec = options?.nowSec ?? Math.floor(Date.now() / 1000);
    if (Math.abs(nowSec - ts) > E2EE_V2_MAX_SKEW_SECONDS) {
      throw new E2eeSignatureError(
        `E2EE v2 handshake timestamp skew (${Math.abs(nowSec - ts)}s) exceeds ${E2EE_V2_MAX_SKEW_SECONDS}s`
      );
    }

    const expectedHostId = options?.expectedHostId?.trim();
    if (expectedHostId && hostId && hostId !== expectedHostId) {
      throw new E2eeHostIdentityMismatchError(
        `E2EE v2 host ID mismatch: expected "${expectedHostId}", got "${hostId}"`
      );
    }

    let hostPubBytes: Uint8Array;
    try {
      hostPubBytes = base64ToBytes(hostPubHeader);
    } catch {
      throw new E2eeSignatureError(
        'Invalid base64 encoding for E2EE v2 host public key'
      );
    }
    if (hostPubBytes.length !== 32) {
      throw new E2eeSignatureError(
        `Invalid E2EE v2 Ed25519 host public key length (${hostPubBytes.length})`
      );
    }

    const expectedHostPubkey = options?.expectedHostPubkey?.trim();
    if (expectedHostPubkey) {
      let expectedPubBytes: Uint8Array;
      try {
        expectedPubBytes = base64ToBytes(expectedHostPubkey);
      } catch {
        throw new E2eeHostIdentityMismatchError(
          'Invalid expected host identity public key'
        );
      }
      if (
        expectedPubBytes.length !== 32 ||
        !constantTimeEqual(expectedPubBytes, hostPubBytes)
      ) {
        throw new E2eeHostIdentityMismatchError(
          'E2EE v2 host identity public key mismatch (possible MITM)'
        );
      }
    }

    let sigBytes: Uint8Array;
    try {
      sigBytes = base64ToBytes(serverSig);
    } catch {
      throw new E2eeSignatureError(
        'Invalid base64 encoding for E2EE v2 server signature'
      );
    }
    if (sigBytes.length !== 64) {
      throw new E2eeSignatureError(
        `Invalid E2EE v2 Ed25519 signature length (${sigBytes.length})`
      );
    }

    const transcript = buildE2eeV2Transcript({
      hostId,
      sessionId,
      clientPubB64,
      serverPubB64,
      unixTs: tsRaw,
    });
    const msgBytes = TEXT_ENCODER.encode(transcript);

    let signatureValid = false;
    try {
      const verifyKey = await globalThis.crypto.subtle.importKey(
        'raw',
        toArrayBuffer(hostPubBytes),
        { name: 'Ed25519' } as AlgorithmIdentifier,
        false,
        ['verify']
      );
      signatureValid = await globalThis.crypto.subtle.verify(
        { name: 'Ed25519' } as AlgorithmIdentifier,
        verifyKey,
        toArrayBuffer(sigBytes),
        toArrayBuffer(msgBytes)
      );
    } catch (err) {
      throw new E2eeSignatureError(
        `E2EE v2 Ed25519 verification error: ${
          err instanceof Error ? err.message : String(err)
        }`
      );
    }

    if (!signatureValid) {
      throw new E2eeSignatureError(
        'E2EE v2 Ed25519 handshake signature verification failed'
      );
    }

    version = 'v2';
    verifiedHostId = hostId || undefined;
    verifiedHostPubkey = bytesToBase64Url(hostPubBytes);
  } else if (options?.expectedHostPubkey?.trim()) {
    throw new E2eeDowngradeError(
      'Cannot downgrade pinned E2EE v2 Host to unsigned E2EE v1 handshake'
    );
  }

  const serverPubKey = await globalThis.crypto.subtle.importKey(
    'raw',
    toArrayBuffer(serverPubBytes),
    { name: 'ECDH', namedCurve: 'P-256' },
    false,
    []
  );
  const sharedBits = await globalThis.crypto.subtle.deriveBits(
    { name: 'ECDH', public: serverPubKey },
    keyPair.privateKey,
    256
  );
  const key = await deriveAesGcmKeyFromSharedSecret(sharedBits);

  return {
    sessionId,
    key,
    clientPubB64,
    serverPubB64,
    version,
    ...(verifiedHostId ? { hostId: verifiedHostId } : {}),
    ...(verifiedHostPubkey ? { hostIdentityPubkey: verifiedHostPubkey } : {}),
  };
}

export async function performWebE2eeHandshake(
  origin: string,
  fetchImpl?: typeof fetch,
  options?: Omit<WebE2eeHandshakeOptions, 'fetchImpl'>
): Promise<WebE2eeSession> {
  return handshakeWebE2ee(origin, {
    ...options,
    fetchImpl,
  });
}

export async function buildEncryptedRequestHeaders(
  session: WebE2eeSession,
  bearerToken?: string
): Promise<Record<string, string>> {
  const headers: Record<string, string> = {
    [HEADER_E2EE]: E2EE_VERSION,
    [HEADER_E2EE_SESSION]: session.sessionId,
    [HEADER_E2EE_CLIENT_PUB]: session.clientPubB64,
    'Content-Type': 'text/plain; charset=utf-8',
  };
  if (bearerToken) {
    headers[HEADER_E2EE_AUTH] = await encryptE2eePayload(
      session.key,
      AAD_AUTH,
      TEXT_ENCODER.encode(`Bearer ${bearerToken}`)
    );
  }
  return headers;
}

export async function encryptRequestBody(
  session: WebE2eeSession,
  plaintext: string
): Promise<string> {
  return encryptE2eePayload(
    session.key,
    AAD_REQ,
    TEXT_ENCODER.encode(plaintext)
  );
}

export async function decryptResponseBodyText(
  session: WebE2eeSession,
  response: Response
): Promise<string> {
  const raw = await response.text();
  const headerVal = response.headers?.get(HEADER_E2EE)?.toLowerCase();
  const isEncrypted =
    headerVal === E2EE_VERSION || headerVal === E2EE_V2_VERSION;
  if (!isEncrypted || !raw.trim()) {
    return raw;
  }
  const plainBytes = await decryptE2eePayload(
    session.key,
    AAD_RESP,
    raw.trim()
  );
  return TEXT_DECODER.decode(plainBytes);
}

export async function encryptWsFrame(
  session: WebE2eeSession,
  plaintextJson: string
): Promise<string> {
  const cipher = await encryptE2eePayload(
    session.key,
    AAD_WS,
    TEXT_ENCODER.encode(plaintextJson)
  );
  return JSON.stringify({ type: 'e2ee', d: cipher });
}

export async function decryptWsFrame(
  session: WebE2eeSession,
  wireText: string
): Promise<string> {
  const parsed = JSON.parse(wireText) as { type?: unknown; d?: unknown };
  if (parsed?.type === 'e2ee' && typeof parsed.d === 'string') {
    const plainBytes = await decryptE2eePayload(session.key, AAD_WS, parsed.d);
    return TEXT_DECODER.decode(plainBytes);
  }
  throw new Error('Expected encrypted E2EE WebSocket frame');
}

export function wsE2eeSubprotocol(session: WebE2eeSession): string {
  return `dimo.e2ee.${session.sessionId}`;
}
