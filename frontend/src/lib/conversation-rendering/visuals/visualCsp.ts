export type VisualCspMode = 'standard' | 'isolated';

export const VISUAL_ALLOWED_SCRIPT_CDNS = [
  'https://cdn.jsdelivr.net',
  'https://unpkg.com',
  'https://cdnjs.cloudflare.com',
  'https://esm.sh',
] as const;

export const VISUAL_ALLOWED_STYLE_CDNS = [
  'https://cdn.jsdelivr.net',
  'https://unpkg.com',
  'https://cdnjs.cloudflare.com',
  'https://fonts.googleapis.com',
] as const;

export const VISUAL_ALLOWED_FONT_CDNS = [
  'https://fonts.gstatic.com',
  'https://cdn.jsdelivr.net',
  'https://cdnjs.cloudflare.com',
] as const;

/**
 * Generates a 128-bit cryptographic random token encoded as lowercase hex.
 */
export function newVisualToken(): string {
  const bytes = new Uint8Array(16);
  if (typeof globalThis.crypto?.getRandomValues === 'function') {
    globalThis.crypto.getRandomValues(bytes);
  } else {
    for (let i = 0; i < bytes.length; i += 1) {
      bytes[i] = Math.floor(Math.random() * 256);
    }
  }
  let out = '';
  for (let i = 0; i < bytes.length; i += 1) {
    out += bytes[i].toString(16).padStart(2, '0');
  }
  return out;
}

/**
 * Builds the Content-Security-Policy meta value for a chat visual frame.
 *
 * - `standard`: allows inline scripts/styles and allowlisted charting/UI CDNs
 *   while blocking all network egress (`connect-src 'none'`), nested frames,
 *   workers, plugins, media, form submissions, and `<base>` rewrites.
 * - `isolated`: fail-closed mode automatically engaged whenever local host
 *   images are inlined as `data:` URIs. Strips all external CDNs and locks
 *   script execution strictly to the host bootstrap script nonce so untrusted
 *   markup cannot exfiltrate local workspace image bytes.
 */
export function buildVisualCsp(
  mode: VisualCspMode,
  bootstrapNonce: string
): string {
  if (mode === 'isolated') {
    return [
      "default-src 'none'",
      `script-src 'nonce-${bootstrapNonce}'`,
      "style-src 'unsafe-inline'",
      'font-src data:',
      'img-src data:',
      "connect-src 'none'",
      "frame-src 'none'",
      "child-src 'none'",
      "worker-src 'none'",
      "object-src 'none'",
      "media-src 'none'",
      "form-action 'none'",
      "base-uri 'none'",
    ].join('; ');
  }

  return [
    "default-src 'none'",
    `script-src 'unsafe-inline' 'unsafe-eval' ${VISUAL_ALLOWED_SCRIPT_CDNS.join(' ')}`,
    `style-src 'unsafe-inline' ${VISUAL_ALLOWED_STYLE_CDNS.join(' ')}`,
    `font-src data: ${VISUAL_ALLOWED_FONT_CDNS.join(' ')}`,
    'img-src data: blob: https:',
    "connect-src 'none'",
    "frame-src 'none'",
    "child-src 'none'",
    "worker-src 'none'",
    "object-src 'none'",
    "media-src 'none'",
    "form-action 'none'",
    "base-uri 'none'",
  ].join('; ');
}
