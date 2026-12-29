import type { SanitizedMcpAppCsp } from '@/lib/api/sessionMcp';

export const MCP_APP_PROTOCOL_VERSION = '2026-01-26';
export const MCP_APP_MIN_HEIGHT_PX = 140;
export const MCP_APP_DEFAULT_HEIGHT_PX = 320;
export const MCP_APP_MAX_HEIGHT_PX = 720;

export interface McpAppDescriptor {
  serverName: string | null;
  resourceUri: string;
  inlineHtml?: string | null;
  title?: string | null;
  prefersBorder: boolean;
  toolName?: string | null;
  toolInput?: unknown;
  toolResult?: unknown;
}

function asObj(value: unknown): Record<string, unknown> | null {
  return value && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function nonEmptyString(value: unknown): string | null {
  if (typeof value !== 'string') return null;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : null;
}

function readUiResourceUri(
  meta: Record<string, unknown> | null
): string | null {
  if (!meta) return null;
  const ui = asObj(meta.ui);
  const candidate =
    nonEmptyString(ui?.resourceUri) ??
    nonEmptyString(ui?.resource_uri) ??
    nonEmptyString(meta['ui/resourceUri']) ??
    nonEmptyString(asObj(meta.mcpApp)?.resourceUri) ??
    nonEmptyString(asObj(meta.mcp_app)?.resource_uri);
  if (!candidate || !candidate.startsWith('ui://')) {
    return null;
  }
  return candidate;
}

function findInlineUiResource(
  result: unknown
): { uri: string; html: string; title?: string | null } | null {
  const rec = asObj(result);
  if (!rec) return null;
  const content = Array.isArray(rec.content)
    ? rec.content
    : Array.isArray(rec.value)
      ? rec.value
      : null;
  if (!content) return null;
  for (const item of content) {
    const obj = asObj(item);
    if (!obj) continue;
    const resource = asObj(obj.resource) ?? obj;
    const uri = nonEmptyString(resource.uri);
    const mimeType =
      nonEmptyString(resource.mimeType ?? resource.mime_type) ?? '';
    const text = nonEmptyString(resource.text);
    if (
      uri &&
      uri.startsWith('ui://') &&
      text &&
      (mimeType === '' || mimeType.toLowerCase().startsWith('text/html'))
    ) {
      return {
        uri,
        html: text,
        title: nonEmptyString(resource.title ?? resource.name),
      };
    }
  }
  return null;
}

/**
 * Extracts an MCP App descriptor (`ui://...` interactive UI view) from tool call
 * metadata or structured tool result payloads.
 */
export function extractMcpAppDescriptor(params: {
  meta?: unknown;
  result?: unknown;
  toolName?: string | null;
  serverName?: string | null;
  toolInput?: unknown;
}): McpAppDescriptor | null {
  const metaObj = asObj(params.meta);
  const resultObj = asObj(params.result);
  const resultMeta = asObj(resultObj?._meta ?? resultObj?.meta);
  const resultValueObj = asObj(resultObj?.value);
  const resultValueMeta = asObj(resultValueObj?._meta ?? resultValueObj?.meta);

  const inline =
    findInlineUiResource(params.result) ??
    findInlineUiResource(resultObj?.value);

  const resourceUri =
    readUiResourceUri(metaObj) ??
    readUiResourceUri(resultMeta) ??
    readUiResourceUri(resultValueMeta) ??
    inline?.uri ??
    null;

  if (!resourceUri) {
    return null;
  }

  const uiMeta =
    asObj(metaObj?.ui) ?? asObj(resultMeta?.ui) ?? asObj(resultValueMeta?.ui);
  const prefersBorder =
    typeof uiMeta?.prefersBorder === 'boolean' ? uiMeta.prefersBorder : true;
  const title =
    nonEmptyString(uiMeta?.title) ??
    inline?.title ??
    nonEmptyString(params.toolName) ??
    resourceUri;

  return {
    serverName: nonEmptyString(params.serverName),
    resourceUri,
    inlineHtml: inline?.html ?? null,
    title,
    prefersBorder,
    toolName: nonEmptyString(params.toolName),
    toolInput: params.toolInput,
    toolResult: params.result,
  };
}

export function clampMcpAppHeight(rawHeight: unknown): number {
  const n = typeof rawHeight === 'number' ? rawHeight : Number(rawHeight);
  if (!Number.isFinite(n) || n <= 0) {
    return MCP_APP_DEFAULT_HEIGHT_PX;
  }
  return Math.max(
    MCP_APP_MIN_HEIGHT_PX,
    Math.min(MCP_APP_MAX_HEIGHT_PX, Math.round(n))
  );
}

export function isAllowedExternalUrl(rawUrl: string): boolean {
  try {
    const parsed = new URL(rawUrl);
    return parsed.protocol === 'https:' || parsed.protocol === 'http:';
  } catch {
    return false;
  }
}

export function buildMcpAppCspPolicy(csp?: SanitizedMcpAppCsp | null): string {
  const connectSrc = ["'none'", ...(csp?.connectDomains ?? [])].join(' ');
  const resourceDomains = (csp?.resourceDomains ?? []).join(' ');
  const imgSrc = ["'self'", 'data:', 'blob:', resourceDomains]
    .filter(Boolean)
    .join(' ');
  const styleSrc = ["'unsafe-inline'", resourceDomains]
    .filter(Boolean)
    .join(' ');
  const scriptSrc = ["'unsafe-inline'", resourceDomains]
    .filter(Boolean)
    .join(' ');
  const frameSrc =
    csp?.frameDomains && csp.frameDomains.length > 0
      ? csp.frameDomains.join(' ')
      : "'none'";
  const baseUri =
    csp?.baseUriDomains && csp.baseUriDomains.length > 0
      ? csp.baseUriDomains.join(' ')
      : "'none'";

  return [
    `default-src 'none'`,
    `script-src ${scriptSrc}`,
    `style-src ${styleSrc}`,
    `img-src ${imgSrc}`,
    `font-src data: ${resourceDomains}`.trim(),
    `connect-src ${connectSrc}`,
    `frame-src ${frameSrc}`,
    `base-uri ${baseUri}`,
    `form-action 'none'`,
  ].join('; ');
}

/**
 * Strips any `<base>` elements and injects a strict Content-Security-Policy
 * `<meta>` tag at the start of `<head>` before rendering inside a sandboxed iframe.
 */
export function sanitizeMcpAppHtml(
  html: string,
  csp?: SanitizedMcpAppCsp | null
): string {
  const withoutBase = html.replace(/<base\b[^>]*>/gi, '');
  const policy = buildMcpAppCspPolicy(csp).replace(/"/g, '&quot;');
  const cspTag = `<meta http-equiv="Content-Security-Policy" content="${policy}">`;
  if (/<head\b[^>]*>/i.test(withoutBase)) {
    return withoutBase.replace(
      /<head\b[^>]*>/i,
      (match) => `${match}${cspTag}`
    );
  }
  return `<!doctype html><html><head>${cspTag}</head><body>${withoutBase}</body></html>`;
}

export function buildMcpAppHostContext(): {
  theme: 'dark' | 'light';
  displayMode: 'inline';
  styles: { variables: Record<string, string> };
} {
  const isDark =
    typeof document !== 'undefined' &&
    document.documentElement.classList.contains('dark');
  const variables: Record<string, string> = {};
  if (typeof document !== 'undefined' && typeof window !== 'undefined') {
    const computed = window.getComputedStyle(document.documentElement);
    for (const token of [
      '--background',
      '--foreground',
      '--card',
      '--border',
      '--primary',
      '--muted',
      '--muted-foreground',
    ]) {
      const value = computed.getPropertyValue(token).trim();
      if (value) {
        variables[token] = value;
      }
    }
  }
  return {
    theme: isDark ? 'dark' : 'light',
    displayMode: 'inline',
    styles: { variables },
  };
}
