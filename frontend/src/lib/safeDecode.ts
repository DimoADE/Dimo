/**
 * Centralized defensive wrappers for URI, Base64, and JSON decoding.
 *
 * All `decodeURIComponent` and `atob` calls in `frontend/src/` route through
 * this module so malformed payloads degrade safely instead of crashing React.
 */

export function safeDecodeURIComponent(
  value: string,
  fallback: string = value
): string {
  try {
    return decodeURIComponent(value);
  } catch {
    return fallback;
  }
}

export function tryDecodeURIComponent(value: string): string | null {
  try {
    return decodeURIComponent(value);
  } catch {
    return null;
  }
}

export function safeAtob(value: string): string | null {
  try {
    return atob(value);
  } catch {
    return null;
  }
}

export function safeBase64ToBytes(value: string): Uint8Array | null {
  const binary = safeAtob(value);
  if (binary === null) {
    return null;
  }
  const bytes = new Uint8Array(binary.length);
  for (let index = 0; index < binary.length; index += 1) {
    bytes[index] = binary.charCodeAt(index);
  }
  return bytes;
}

export type SafeJsonParseResult<T> =
  | { ok: true; value: T }
  | { ok: false; error: Error };

export function safeJsonParse<T = unknown>(
  raw: string
): SafeJsonParseResult<T> {
  try {
    return { ok: true, value: JSON.parse(raw) as T };
  } catch (error) {
    return {
      ok: false,
      error: error instanceof Error ? error : new Error(String(error)),
    };
  }
}
