import { normalizeFilePath } from '@/utils/filePaths';

export const MAX_LOCAL_VISUAL_IMAGE_BYTES = 5 * 1024 * 1024;
export const MAX_LOCAL_VISUAL_IMAGES = 16;

const IMAGE_EXT_RE = /\.(?:png|jpe?g|gif|webp|svg|avif|bmp|ico)$/i;
const SKIP_URL_RE = /^(?:https?:|data:|blob:|mailto:|tel:|javascript:|#|\/\/)/i;

const IMG_ATTR_RE =
  /(<(?:img|image|source)\b[^>]*?\b(?:src|href|xlink:href)\s*=\s*)(["'])([^"']+)\2/gi;
const CSS_URL_RE = /(url\(\s*)(["']?)([^"')]+)\2(\s*\))/gi;
const ANCHOR_HREF_RE = /<a\b[^>]*?\bhref\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))/gi;

const BROKEN_IMAGE_PLACEHOLDER_SVG =
  'data:image/svg+xml,' +
  encodeURIComponent(
    '<svg xmlns="http://www.w3.org/2000/svg" width="120" height="80" viewBox="0 0 120 80" fill="none">' +
      '<rect x="1" y="1" width="118" height="78" rx="6" stroke="currentColor" stroke-opacity="0.25" stroke-dasharray="4 4"/>' +
      '<path d="M44 52l11-12 9 9 7-8 11 11" stroke="currentColor" stroke-opacity="0.45" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>' +
      '<circle cx="48" cy="31" r="4" stroke="currentColor" stroke-opacity="0.45" stroke-width="2"/>' +
      '</svg>'
  );

export type LocalBinaryAsset = {
  data_base64: string;
  mime_type: string;
  too_large?: boolean;
};

export type LocalBinaryAssetLoader = (
  resolvedPath: string,
  maxBytes: number
) => Promise<LocalBinaryAsset>;

export type InlineVisualImagesResult = {
  html: string;
  hasInlinedLocalImages: boolean;
  staticAllowedLinks: Set<string>;
};

function dirnamePosix(normalizedPath: string): string {
  const idx = normalizedPath.lastIndexOf('/');
  return idx === -1 ? '' : normalizedPath.slice(0, idx);
}

function joinAndNormalizePath(baseDir: string, relativeRef: string): string {
  const combined = baseDir ? `${baseDir}/${relativeRef}` : relativeRef;
  const isAbsoluteUnix = combined.startsWith('/');
  const driveMatch = combined.match(/^([a-zA-Z]:)\/(.*)$/);
  const prefix = driveMatch ? `${driveMatch[1]}/` : isAbsoluteUnix ? '/' : '';
  const body = driveMatch
    ? driveMatch[2]
    : isAbsoluteUnix
      ? combined.slice(1)
      : combined;

  const stack: string[] = [];
  for (const part of body.split('/')) {
    if (!part || part === '.') continue;
    if (part === '..') {
      if (stack.length > 0) stack.pop();
      continue;
    }
    stack.push(part);
  }
  return `${prefix}${stack.join('/')}`;
}

function isInsideRoot(candidate: string, root: string): boolean {
  const normCandidate = normalizeFilePath(candidate).replace(/\/+$/, '');
  const normRoot = normalizeFilePath(root).replace(/\/+$/, '');
  if (!normRoot) return true;
  const lowerCandidate = normCandidate.toLowerCase();
  const lowerRoot = normRoot.toLowerCase();
  return (
    lowerCandidate === lowerRoot ||
    lowerCandidate.startsWith(`${lowerRoot}/`)
  );
}

/**
 * Resolves a local image reference found inside a visual HTML file against the
 * HTML file's directory, ensuring the resolved target stays within `workspacePath`
 * (when provided) and has a supported image extension.
 */
function hasControlChars(value: string): boolean {
  for (let i = 0; i < value.length; i += 1) {
    const code = value.charCodeAt(i);
    if (code <= 0x1f || code === 0x7f) return true;
  }
  return false;
}

export function resolveLocalVisualImagePath(
  rawRef: string,
  htmlFilePath: string,
  workspacePath?: string | null
): string | null {
  const cleaned = rawRef.trim().split(/[?#]/, 1)[0]?.trim() ?? '';
  if (!cleaned || SKIP_URL_RE.test(cleaned)) return null;
  if (hasControlChars(cleaned)) return null;

  let decoded = cleaned;
  try {
    decoded = decodeURIComponent(cleaned);
  } catch {
    decoded = cleaned;
  }
  const normalizedRef = decoded.replaceAll('\\', '/');
  if (!IMAGE_EXT_RE.test(normalizedRef)) return null;

  const normHtmlFile = normalizeFilePath(htmlFilePath);
  const baseDir = dirnamePosix(normHtmlFile);

  const isExplicitAbsolute =
    normalizedRef.startsWith('/') || /^[a-zA-Z]:\//.test(normalizedRef);
  const candidate = isExplicitAbsolute
    ? joinAndNormalizePath('', normalizedRef)
    : joinAndNormalizePath(baseDir, normalizedRef);

  if (workspacePath && !isInsideRoot(candidate, workspacePath)) {
    return null;
  }
  return candidate;
}

/**
 * Statically extracts all `http:` / `https:` URLs present in `<a href="...">`
 * attributes so `isolated` CSP mode can restrict host link-opening strictly to
 * links present in the static source markup.
 */
export function extractStaticAnchorUrls(html: string): Set<string> {
  const urls = new Set<string>();
  ANCHOR_HREF_RE.lastIndex = 0;
  let match: RegExpExecArray | null;
  while ((match = ANCHOR_HREF_RE.exec(html)) !== null) {
    const raw = (match[1] ?? match[2] ?? match[3] ?? '').trim();
    if (!raw) continue;
    try {
      const parsed = new URL(raw);
      if (parsed.protocol === 'http:' || parsed.protocol === 'https:') {
        urls.add(parsed.href);
      }
    } catch {
      // Ignore relative or invalid URLs.
    }
  }
  return urls;
}

/**
 * Scans a workspace HTML document for local image references (HTML attributes
 * and CSS `url(...)`), loads them via `loadAsset`, and rewrites them to inline
 * `data:` URIs. Returns `hasInlinedLocalImages: true` whenever any local image
 * reference was found so callers can automatically downgrade the iframe CSP to
 * fail-closed `isolated` mode.
 */
export async function inlineLocalVisualImages(options: {
  html: string;
  htmlFilePath?: string | null;
  workspacePath?: string | null;
  loadAsset?: LocalBinaryAssetLoader;
}): Promise<InlineVisualImagesResult> {
  const { html, htmlFilePath, workspacePath, loadAsset } = options;
  const staticAllowedLinks = extractStaticAnchorUrls(html);

  if (!html || !htmlFilePath || !loadAsset) {
    return {
      html,
      hasInlinedLocalImages: false,
      staticAllowedLinks,
    };
  }

  const refsToResolve = new Map<string, string>();
  const collectRef = (rawRef: string) => {
    if (refsToResolve.size >= MAX_LOCAL_VISUAL_IMAGES) return;
    if (refsToResolve.has(rawRef)) return;
    const resolved = resolveLocalVisualImagePath(
      rawRef,
      htmlFilePath,
      workspacePath
    );
    if (resolved) {
      refsToResolve.set(rawRef, resolved);
    }
  };

  IMG_ATTR_RE.lastIndex = 0;
  let match: RegExpExecArray | null;
  while ((match = IMG_ATTR_RE.exec(html)) !== null) {
    collectRef(match[3]);
  }
  CSS_URL_RE.lastIndex = 0;
  while ((match = CSS_URL_RE.exec(html)) !== null) {
    collectRef(match[3]);
  }

  if (refsToResolve.size === 0) {
    return {
      html,
      hasInlinedLocalImages: false,
      staticAllowedLinks,
    };
  }

  const replacements = new Map<string, string>();
  await Promise.all(
    Array.from(refsToResolve.entries()).map(async ([rawRef, resolvedPath]) => {
      try {
        const asset = await loadAsset(
          resolvedPath,
          MAX_LOCAL_VISUAL_IMAGE_BYTES
        );
        if (
          asset &&
          !asset.too_large &&
          asset.data_base64 &&
          /^image\/[a-z0-9.+-]+$/i.test(asset.mime_type)
        ) {
          replacements.set(
            rawRef,
            `data:${asset.mime_type};base64,${asset.data_base64}`
          );
          return;
        }
      } catch {
        // Fall through to safe placeholder so failed reads never leak raw paths.
      }
      replacements.set(rawRef, BROKEN_IMAGE_PLACEHOLDER_SVG);
    })
  );

  const rewrittenAttrs = html.replace(
    IMG_ATTR_RE,
    (full, prefix: string, quote: string, rawRef: string) => {
      const replacement = replacements.get(rawRef);
      return replacement ? `${prefix}${quote}${replacement}${quote}` : full;
    }
  );
  const rewrittenAll = rewrittenAttrs.replace(
    CSS_URL_RE,
    (full, prefix: string, quote: string, rawRef: string, suffix: string) => {
      const replacement = replacements.get(rawRef);
      if (!replacement) return full;
      const safeQuote = quote || '"';
      return `${prefix}${safeQuote}${replacement}${safeQuote}${suffix}`;
    }
  );

  return {
    html: rewrittenAll,
    hasInlinedLocalImages: true,
    staticAllowedLinks,
  };
}
