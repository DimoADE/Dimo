/**
 * Shared HTTP transport, secret resolution, media normalization, async polling,
 * error redaction, and explicit `mock-demo` PNG/SVG synthesis for `dimo.draw`.
 *
 * Pure ESM (.mjs) using only Node built-ins (`node:buffer`, `node:zlib`).
 */

import { Buffer } from 'node:buffer';
import { deflateSync } from 'node:zlib';
import { getPresetByProtocol, resolveDimensions } from './catalog.mjs';

export const DEFAULT_TIMEOUT_MS = 120_000;
export const DEFAULT_TEST_TIMEOUT_MS = 15_000;

export const PROTOCOL_ENV_VARS = Object.freeze({
  'openai-images': ['OPENAI_API_KEY'],
  'openai-compatible': ['OPENAI_API_KEY', 'DIMO_DRAW_API_KEY'],
  'google-gemini-image': ['GEMINI_API_KEY', 'GOOGLE_API_KEY'],
  'bfl-flux': ['BFL_API_KEY'],
  'volcengine-ark': ['ARK_API_KEY', 'VOLCENGINE_ARK_API_KEY'],
  'dashscope-wanx': ['DASHSCOPE_API_KEY'],
  'xai-imagine': ['XAI_API_KEY'],
  ideogram: ['IDEOGRAM_API_KEY'],
  recraft: ['RECRAFT_API_KEY'],
  'stability-v2': ['STABILITY_API_KEY'],
  'fal-ai': ['FAL_KEY'],
  replicate: ['REPLICATE_API_TOKEN'],
  'openrouter-image': ['OPENROUTER_API_KEY'],
  'comfyui-local': [],
  'sd-webui-local': [],
  'mock-demo': [],
});

const LOCAL_PROTOCOLS = new Set(['comfyui-local', 'sd-webui-local', 'mock-demo']);

/**
 * Structured provider error that NEVER exposes raw API keys or secrets.
 */
export class DrawProviderError extends Error {
  constructor({
    code = 'PROVIDER_ERROR',
    status = 0,
    message = 'Image generation request failed.',
    retryable = false,
    action = '',
    protocol = '',
    cause,
  } = {}) {
    super(message, cause ? { cause } : undefined);
    this.name = 'DrawProviderError';
    this.code = code;
    this.status = status;
    this.retryable = Boolean(retryable);
    this.action = action;
    this.protocol = protocol;
  }

  toJSON() {
    return {
      name: this.name,
      code: this.code,
      status: this.status,
      message: this.message,
      retryable: this.retryable,
      action: this.action,
      protocol: this.protocol,
    };
  }
}

export function redactSecret(text, secret) {
  let out = String(text ?? '');
  if (secret && typeof secret === 'string' && secret.length >= 4) {
    out = out.split(secret).join('***');
  }
  out = out.replace(/(Bearer|Key|Api-Key)\s+[A-Za-z0-9._\-+/=]{8,}/gi, '$1 ***');
  out = out.replace(/sk-[A-Za-z0-9_\-]{12,}/g, 'sk-***');
  return out;
}

export function stripTrailingSlash(url) {
  return String(url ?? '').trim().replace(/\/+$/, '');
}

export function isLocalOrNoAuth(profile) {
  return LOCAL_PROTOCOLS.has(profile?.protocol) || profile?.authType === 'none';
}

/**
 * Resolve API key for a provider profile:
 * 1. Pre-resolved `profile.apiKey`
 * 2. `secretsClient.get(profile.secretRef)`
 * 3. Protocol environment variable fallback
 */
export async function resolveProfileApiKey(profile, secretsClient = null, env = process.env) {
  if (!profile || typeof profile !== 'object') return '';
  if (profile.protocol === 'mock-demo') return '';

  if (typeof profile.apiKey === 'string' && profile.apiKey.trim()) {
    return profile.apiKey.trim();
  }

  const secretRef = typeof profile.secretRef === 'string' ? profile.secretRef.trim() : '';
  if (secretRef && secretsClient && typeof secretsClient.get === 'function') {
    try {
      const raw = await secretsClient.get(secretRef);
      const val = typeof raw === 'string'
        ? raw
        : raw && typeof raw === 'object' && typeof raw.value === 'string'
          ? raw.value
          : '';
      if (val.trim()) return val.trim();
    } catch {
      // Fall through to env fallback without leaking secret store internals.
    }
  }

  if (env && typeof env === 'object') {
    const vars = PROTOCOL_ENV_VARS[profile.protocol] ?? getPresetByProtocol(profile.protocol)?.envVars ?? [];
    for (const keyName of vars) {
      const candidate = env[keyName];
      if (typeof candidate === 'string' && candidate.trim()) {
        return candidate.trim();
      }
    }
  }

  return '';
}

export function assertApiKeyPresent(profile, apiKey) {
  if (isLocalOrNoAuth(profile)) return;
  if (!apiKey) {
    const envHint = (PROTOCOL_ENV_VARS[profile.protocol] ?? []).join(' / ');
    throw new DrawProviderError({
      code: 'MISSING_API_KEY',
      status: 0,
      protocol: profile.protocol,
      retryable: false,
      action: 'configure_api_key',
      message: envHint
        ? `No API key configured for "${profile.name || profile.protocol}". Configure it in plugin settings or set ${envHint}.`
        : `No API key configured for "${profile.name || profile.protocol}". Configure it in plugin settings.`,
    });
  }
}

export function classifyHttpError(status, bodyText, protocol, secret) {
  const safeBody = redactSecret(bodyText, secret).slice(0, 320);
  const lower = safeBody.toLowerCase();

  if (status === 401 || status === 403) {
    return new DrawProviderError({
      code: 'AUTH_ERROR', status, protocol, retryable: false, action: 'check_api_key',
      message: `Authentication failed (${status}) for ${protocol}${safeBody ? `: ${safeBody}` : ''}`,
    });
  }
  if (status === 429) {
    return new DrawProviderError({
      code: 'RATE_LIMITED', status, protocol, retryable: true, action: 'retry_later',
      message: `Rate limit exceeded (429) for ${protocol}${safeBody ? `: ${safeBody}` : ''}`,
    });
  }
  if (lower.includes('content_policy') || lower.includes('safety') || lower.includes('moderated')) {
    return new DrawProviderError({
      code: 'CONTENT_POLICY', status, protocol, retryable: false, action: 'revise_prompt',
      message: `Request rejected by content moderation (${status}) on ${protocol}${safeBody ? `: ${safeBody}` : ''}`,
    });
  }
  if (status >= 500) {
    return new DrawProviderError({
      code: 'UPSTREAM_ERROR', status, protocol, retryable: true, action: 'retry_later',
      message: `Upstream provider error (${status}) on ${protocol}${safeBody ? `: ${safeBody}` : ''}`,
    });
  }
  return new DrawProviderError({
    code: 'BAD_REQUEST', status, protocol, retryable: false, action: 'adjust_parameters',
    message: `Provider rejected request (${status}) on ${protocol}${safeBody ? `: ${safeBody}` : ''}`,
  });
}

export function createAbortHelper(signal, timeoutMs) {
  const controller = new AbortController();
  let timedOut = false;
  const onParentAbort = () => controller.abort(signal.reason);

  if (signal) {
    if (signal.aborted) controller.abort(signal.reason);
    else signal.addEventListener('abort', onParentAbort, { once: true });
  }
  const timer = timeoutMs > 0
    ? setTimeout(() => {
        timedOut = true;
        controller.abort(new Error(`Request timed out after ${timeoutMs}ms`));
      }, timeoutMs)
    : null;

  return {
    signal: controller.signal,
    isTimedOut: () => timedOut,
    cleanup() {
      if (timer) clearTimeout(timer);
      if (signal) signal.removeEventListener('abort', onParentAbort);
    },
  };
}

export async function doFetch(ctx, url, init = {}) {
  const { fetchImpl, protocol, apiKey, signal, extraHeaders } = ctx;
  const headers = { ...(extraHeaders ?? {}), ...(init.headers ?? {}) };
  try {
    return await fetchImpl(url, { ...init, headers, signal });
  } catch (err) {
    if (signal?.aborted) {
      const timedOut = Boolean(ctx.isTimedOut?.());
      throw new DrawProviderError({
        code: timedOut ? 'TIMEOUT' : 'ABORTED',
        status: 0,
        protocol,
        retryable: timedOut,
        action: timedOut ? 'increase_timeout_or_retry' : 'cancelled',
        message: timedOut ? `Request to ${protocol} timed out.` : `Request to ${protocol} was aborted.`,
        cause: err,
      });
    }
    throw new DrawProviderError({
      code: 'NETWORK_ERROR',
      status: 0,
      protocol,
      retryable: true,
      action: 'check_network_or_base_url',
      message: `Network error calling ${protocol}: ${redactSecret(err?.message || String(err), apiKey)}`,
      cause: err,
    });
  }
}

export async function requestJson(ctx, url, init = {}) {
  const res = await doFetch(ctx, url, init);
  const text = await res.text();
  if (!res.ok) throw classifyHttpError(res.status, text, ctx.protocol, ctx.apiKey);
  if (!text.trim()) return {};
  try {
    return JSON.parse(text);
  } catch (err) {
    throw new DrawProviderError({
      code: 'UPSTREAM_ERROR', status: res.status, protocol: ctx.protocol,
      retryable: true, action: 'retry_later',
      message: `Invalid JSON response from ${ctx.protocol}: ${redactSecret(text.slice(0, 160), ctx.apiKey)}`,
      cause: err,
    });
  }
}

export function detectMimeFromBytes(bytes, fallback = 'image/png') {
  if (!bytes || bytes.length < 4) return fallback;
  if (bytes[0] === 0x89 && bytes[1] === 0x50 && bytes[2] === 0x4e && bytes[3] === 0x47) return 'image/png';
  if (bytes[0] === 0xff && bytes[1] === 0xd8) return 'image/jpeg';
  if (bytes[0] === 0x52 && bytes[1] === 0x49 && bytes[2] === 0x46 && bytes[3] === 0x46) return 'image/webp';
  const head = Buffer.from(bytes.subarray(0, Math.min(bytes.length, 96))).toString('utf8').trimStart();
  if (head.startsWith('<svg') || head.startsWith('<?xml')) return 'image/svg+xml';
  return fallback;
}

function guessMimeFromUrl(url, fallback = 'image/png') {
  const clean = String(url ?? '').split('?')[0].toLowerCase();
  if (clean.endsWith('.svg')) return 'image/svg+xml';
  if (clean.endsWith('.webp')) return 'image/webp';
  if (clean.endsWith('.jpg') || clean.endsWith('.jpeg')) return 'image/jpeg';
  if (clean.endsWith('.png')) return 'image/png';
  return fallback;
}

export function decodeDataUri(uri) {
  const match = /^data:([^;,]+)?(;base64)?,(.*)$/is.exec(String(uri ?? '').trim());
  if (!match) return null;
  const mimeType = match[1] || 'image/png';
  const bytes = match[2]
    ? Buffer.from(match[3], 'base64')
    : Buffer.from(decodeURIComponent(match[3]), 'utf8');
  return { bytes, mimeType };
}

export async function downloadImage(ctx, url, { headers = {}, fallbackMime = 'image/png', seed, revisedPrompt, width, height } = {}) {
  const inline = decodeDataUri(url);
  if (inline) {
    return {
      bytes: inline.bytes,
      mimeType: detectMimeFromBytes(inline.bytes, inline.mimeType),
      width, height, seed, revisedPrompt,
    };
  }
  ctx.onProgress({ stage: 'downloading' });
  const res = await doFetch(ctx, url, { method: 'GET', headers });
  if (!res.ok) {
    throw classifyHttpError(res.status, await res.text().catch(() => ''), ctx.protocol, ctx.apiKey);
  }
  const bytes = Buffer.from(await res.arrayBuffer());
  const headerMime = (res.headers.get('content-type') || '').split(';')[0].trim();
  const mimeType = headerMime.startsWith('image/')
    ? headerMime
    : detectMimeFromBytes(bytes, guessMimeFromUrl(url, fallbackMime));
  return { bytes, mimeType, width, height, seed, revisedPrompt };
}

async function resolveBinaryInput(item, readBlob) {
  if (!item) return null;
  if (item.bytes instanceof Uint8Array) {
    return { bytes: Buffer.from(item.bytes), mimeType: item.mimeType || detectMimeFromBytes(item.bytes) };
  }
  if (typeof item.base64 === 'string' && item.base64.trim()) {
    const decoded = decodeDataUri(item.base64);
    if (decoded) return decoded;
    const bytes = Buffer.from(item.base64.trim(), 'base64');
    return { bytes, mimeType: item.mimeType || detectMimeFromBytes(bytes) };
  }
  if (typeof item.blobId === 'string' && item.blobId && typeof readBlob === 'function') {
    const loaded = await readBlob(item.blobId);
    if (loaded instanceof Uint8Array) {
      return { bytes: Buffer.from(loaded), mimeType: item.mimeType || detectMimeFromBytes(loaded) };
    }
    if (loaded?.bytes instanceof Uint8Array) {
      return { bytes: Buffer.from(loaded.bytes), mimeType: loaded.mimeType || item.mimeType || detectMimeFromBytes(loaded.bytes) };
    }
  }
  return null;
}

export async function loadRequestMedia(req, readBlob) {
  const references = [];
  if (Array.isArray(req.references)) {
    for (const ref of req.references) {
      const bin = await resolveBinaryInput(ref, readBlob);
      if (bin) references.push({ ...bin, role: ref.role || 'source' });
    }
  }
  const mask = await resolveBinaryInput(
    req.maskBytes || req.maskBase64 || req.maskBlobId
      ? { bytes: req.maskBytes, base64: req.maskBase64, blobId: req.maskBlobId, mimeType: 'image/png' }
      : null,
    readBlob,
  );
  const annotatedPreview = await resolveBinaryInput(
    req.annotatedPreviewBytes || req.annotatedPreviewBase64 || req.annotatedPreviewBlobId
      ? { bytes: req.annotatedPreviewBytes, base64: req.annotatedPreviewBase64, blobId: req.annotatedPreviewBlobId, mimeType: 'image/png' }
      : null,
    readBlob,
  );
  const source = references.find((r) => r.role === 'source') ?? references[0] ?? null;
  return { source, references, mask, annotatedPreview };
}

export function toDataUri(bin) {
  return bin ? `data:${bin.mimeType || 'image/png'};base64,${Buffer.from(bin.bytes).toString('base64')}` : '';
}

export function toBlob(bin) {
  return new Blob([bin.bytes], { type: bin.mimeType || 'image/png' });
}

async function sleepAbortable(ms, signal) {
  if (ms <= 0) return;
  await new Promise((resolve, reject) => {
    if (signal?.aborted) { reject(signal.reason || new Error('Aborted')); return; }
    const timer = setTimeout(() => {
      if (signal) signal.removeEventListener('abort', onAbort);
      resolve();
    }, ms);
    const onAbort = () => { clearTimeout(timer); reject(signal.reason || new Error('Aborted')); };
    if (signal) signal.addEventListener('abort', onAbort, { once: true });
  });
}

export async function pollUntilDone(ctx, checkFn, { maxAttempts = 120 } = {}) {
  const baseInterval = Number.isFinite(ctx.pollIntervalMs) ? ctx.pollIntervalMs : 1200;
  for (let attempt = 1; attempt <= maxAttempts; attempt += 1) {
    if (ctx.signal?.aborted) {
      const timedOut = Boolean(ctx.isTimedOut?.());
      throw new DrawProviderError({
        code: timedOut ? 'TIMEOUT' : 'ABORTED', status: 0, protocol: ctx.protocol,
        retryable: timedOut, action: timedOut ? 'increase_timeout_or_retry' : 'cancelled',
        message: timedOut ? `Polling timed out on ${ctx.protocol}.` : `Polling aborted on ${ctx.protocol}.`,
      });
    }
    ctx.onProgress({ stage: 'polling', percent: Math.min(92, Math.round((attempt / 20) * 80)) });
    const outcome = await checkFn(attempt);
    if (outcome?.done) return outcome.value;
    try {
      await sleepAbortable(Math.min(baseInterval * Math.min(attempt, 3), baseInterval * 4), ctx.signal);
    } catch {
      const timedOut = Boolean(ctx.isTimedOut?.());
      throw new DrawProviderError({
        code: timedOut ? 'TIMEOUT' : 'ABORTED', status: 0, protocol: ctx.protocol,
        retryable: timedOut, action: timedOut ? 'increase_timeout_or_retry' : 'cancelled',
        message: timedOut ? `Polling timed out on ${ctx.protocol}.` : `Polling aborted on ${ctx.protocol}.`,
      });
    }
  }
  throw new DrawProviderError({
    code: 'TIMEOUT', status: 0, protocol: ctx.protocol,
    retryable: true, action: 'increase_timeout_or_retry',
    message: `Async generation on ${ctx.protocol} exceeded maximum polling attempts.`,
  });
}

export async function extractOpenAiLikeData(ctx, payload, dims, fallbackMime = 'image/png') {
  const list = Array.isArray(payload?.data) ? payload.data : [];
  const results = [];
  for (const item of list) {
    if (item?.b64_json) {
      const bytes = Buffer.from(item.b64_json, 'base64');
      results.push({
        bytes, mimeType: detectMimeFromBytes(bytes, fallbackMime),
        width: dims.width, height: dims.height, revisedPrompt: item.revised_prompt,
      });
    } else if (item?.url) {
      results.push(
        await downloadImage(ctx, item.url, {
          fallbackMime, revisedPrompt: item.revised_prompt, width: dims.width, height: dims.height,
        }),
      );
    }
  }
  if (results.length === 0) {
    throw new DrawProviderError({
      code: 'EMPTY_OUTPUT', status: 200, protocol: ctx.protocol,
      retryable: true, action: 'retry_or_change_model',
      message: `${ctx.protocol} returned an empty image list.`,
    });
  }
  return results;
}

export async function probeEndpoint(ctx, url, headers, { acceptNonAuthErrors = false } = {}) {
  const startedAt = Date.now();
  try {
    const res = await doFetch(ctx, url, { method: 'GET', headers });
    const latencyMs = Date.now() - startedAt;
    if (res.status === 401 || res.status === 403) {
      return { ok: false, latencyMs, status: res.status, code: 'AUTH_ERROR', message: `Authentication failed (${res.status}).` };
    }
    if (res.ok || (acceptNonAuthErrors && res.status >= 400 && res.status < 500)) {
      return { ok: true, latencyMs, status: res.status, message: 'Connected' };
    }
    const body = redactSecret(await res.text().catch(() => ''), ctx.apiKey).slice(0, 200);
    return {
      ok: false, latencyMs, status: res.status,
      code: res.status >= 500 ? 'UPSTREAM_ERROR' : 'BAD_REQUEST',
      message: `HTTP ${res.status}${body ? `: ${body}` : ''}`,
    };
  } catch (err) {
    return {
      ok: false, latencyMs: Date.now() - startedAt,
      status: err?.status || 0, code: err?.code || 'NETWORK_ERROR',
      message: redactSecret(err?.message || String(err), ctx.apiKey),
    };
  }
}

/* Explicit deterministic `mock-demo` adapter (never used as silent fallback) */

const CRC_TABLE = new Uint32Array(256);
for (let n = 0; n < 256; n += 1) {
  let c = n;
  for (let k = 0; k < 8; k += 1) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  CRC_TABLE[n] = c >>> 0;
}

function pngChunk(type, data) {
  const typeBuf = Buffer.from(type, 'ascii');
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const body = Buffer.concat([typeBuf, data]);
  let c = 0xffffffff;
  for (let i = 0; i < body.length; i += 1) c = CRC_TABLE[(c ^ body[i]) & 0xff] ^ (c >>> 8);
  const crcBuf = Buffer.alloc(4);
  crcBuf.writeUInt32BE((c ^ 0xffffffff) >>> 0, 0);
  return Buffer.concat([len, body, crcBuf]);
}

function buildDeterministicPng(width, height, seedHash) {
  const w = Math.max(8, Math.min(64, width));
  const h = Math.max(8, Math.min(64, height));
  const raw = Buffer.alloc((w * 4 + 1) * h);
  const r0 = 60 + (seedHash % 140);
  const g0 = 70 + ((seedHash >> 4) % 130);
  const b0 = 90 + ((seedHash >> 8) % 130);
  for (let y = 0; y < h; y += 1) {
    const row = y * (w * 4 + 1);
    raw[row] = 0;
    for (let x = 0; x < w; x += 1) {
      const px = row + 1 + x * 4;
      raw[px] = (r0 + Math.round((x / w) * 40)) & 0xff;
      raw[px + 1] = (g0 + Math.round((y / h) * 40)) & 0xff;
      raw[px + 2] = b0 & 0xff;
      raw[px + 3] = 255;
    }
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(w, 0);
  ihdr.writeUInt32BE(h, 4);
  ihdr[8] = 8;
  ihdr[9] = 6;
  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    pngChunk('IHDR', ihdr),
    pngChunk('IDAT', deflateSync(raw)),
    pngChunk('IEND', Buffer.alloc(0)),
  ]);
}

function hashString(str) {
  let h = 2166136261;
  for (let i = 0; i < str.length; i += 1) {
    h ^= str.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return h >>> 0;
}

export const mockDemoAdapter = {
  protocol: 'mock-demo',
  async testConnection() {
    return { ok: true, latencyMs: 1, status: 200, message: 'Mock preview adapter ready' };
  },
  async execute(_profile, model, req, ctx) {
    const dims = resolveDimensions(req.ratio, req.resolution);
    const count = Math.max(1, req.count || 1);
    ctx.onProgress({ stage: 'submitting', percent: 50 });
    const images = [];
    for (let i = 0; i < count; i += 1) {
      const seed = (req.seed ?? 1000) + i;
      const hash = hashString(`${model?.id || 'mock'}:${req.prompt}:${seed}`);
      if (model?.capabilities?.vectorSvg) {
        const hex = (hash & 0xffffff).toString(16).padStart(6, '0');
        const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${dims.width}" height="${dims.height}" viewBox="0 0 ${dims.width} ${dims.height}"><rect width="100%" height="100%" fill="#${hex}"/></svg>`;
        images.push({ bytes: Buffer.from(svg, 'utf8'), mimeType: 'image/svg+xml', width: dims.width, height: dims.height, seed });
      } else {
        images.push({ bytes: buildDeterministicPng(32, 32, hash), mimeType: 'image/png', width: dims.width, height: dims.height, seed });
      }
    }
    return images;
  },
};
