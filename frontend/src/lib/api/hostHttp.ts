import { getBackendTransport } from '@/lib/transport';

function readElectronBackend(): { baseUrl: string } | null {
  if (typeof window === 'undefined') return null;
  const desktop = window.dimoDesktop;
  if (!desktop) return null;
  const info =
    typeof desktop.getBackend === 'function'
      ? desktop.getBackend()
      : desktop.backend;
  if (
    info &&
    typeof info.baseUrl === 'string' &&
    info.baseUrl.trim().length > 0
  ) {
    return {
      baseUrl: info.baseUrl.replace(/\/+$/, ''),
    };
  }
  return null;
}

export function resolveHostOrigin(): string {
  try {
    const origin = getBackendTransport().origin?.trim();
    if (origin) {
      return origin.replace(/\/+$/, '');
    }
  } catch {
    // Fall through to desktop bridge or browser origin.
  }

  const desktopBackend = readElectronBackend();
  if (desktopBackend) {
    return desktopBackend.baseUrl;
  }

  if (typeof window !== 'undefined' && window.location?.origin) {
    const locOrigin = window.location.origin.trim();
    if (locOrigin && locOrigin !== 'null') {
      return locOrigin.replace(/\/+$/, '');
    }
  }

  return 'http://127.0.0.1:3000';
}

export interface HostRequestInit {
  method?: string;
  body?: unknown;
  timeoutMs?: number;
}

export async function hostRequestJson<T>(
  path: string,
  init?: HostRequestInit
): Promise<T> {
  try {
    const transport = getBackendTransport();
    if (typeof transport.requestJson === 'function') {
      return await transport.requestJson<T>(path, init);
    }
  } catch (error) {
    // Only fall back to direct fetch when transport lookup itself fails;
    // propagate actual HTTP/transport errors returned by requestJson.
    const transport = (() => {
      try {
        return getBackendTransport();
      } catch {
        return null;
      }
    })();
    if (transport && typeof transport.requestJson === 'function') {
      throw error;
    }
  }

  const hostRpc =
    typeof window !== 'undefined' ? window.dimoDesktop?.hostRpc : undefined;
  if (typeof hostRpc?.requestJson === 'function') {
    const response = await hostRpc.requestJson({
      path,
      method: init?.method,
      body: init?.body,
      timeoutMs: init?.timeoutMs,
    });
    if (!response.ok) {
      throw new Error(
        response.message || `HTTP ${response.status ?? 'error'}`
      );
    }
    if (!response.bodyText.trim()) {
      return undefined as T;
    }
    return JSON.parse(response.bodyText) as T;
  }

  const desktopBackend = readElectronBackend();
  const baseUrl = desktopBackend ? desktopBackend.baseUrl : '';
  const headers: Record<string, string> = {};
  if (init?.body !== undefined) {
    headers['Content-Type'] = 'application/json';
  }

  const response = await fetch(`${baseUrl}${path}`, {
    method: init?.method ?? 'GET',
    headers,
    body: init?.body !== undefined ? JSON.stringify(init.body) : undefined,
  });

  if (!response.ok) {
    let message = `HTTP ${response.status}`;
    try {
      const payload = (await response.json()) as {
        message?: unknown;
        error_description?: unknown;
        error?: unknown;
      };
      if (typeof payload.message === 'string' && payload.message.trim()) {
        message = payload.message;
      } else if (
        typeof payload.error_description === 'string' &&
        payload.error_description.trim()
      ) {
        message = payload.error_description;
      } else if (typeof payload.error === 'string' && payload.error.trim()) {
        message = payload.error;
      }
    } catch {
      // Ignore non-JSON error payloads.
    }
    throw new Error(message);
  }

  const text = await response.text();
  if (!text.trim()) {
    return undefined as T;
  }
  return JSON.parse(text) as T;
}
