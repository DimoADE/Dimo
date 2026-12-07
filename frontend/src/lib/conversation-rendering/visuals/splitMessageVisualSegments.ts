import { resolveMarkdownWorkspacePathTarget } from '@/components/NormalizedConversation/MarkdownResourceLink';
import { deriveRelativeFilePath, normalizeFilePath } from '@/utils/filePaths';
import {
  MAX_VISUALS_PER_MESSAGE,
  parseVisualDirectiveLine,
  withoutPendingVisualDirectiveTail,
} from './visualDirective';

export type MessageVisualSegment = {
  kind: 'visual';
  source: 'directive' | 'file-link';
  filePath: string;
  displayPath: string;
  title: string;
};

export type MessageMarkdownSegment = {
  kind: 'markdown';
  text: string;
};

export type MessageContentSegment =
  | MessageMarkdownSegment
  | MessageVisualSegment;

const MARKDOWN_LINK_RE = /(!?)\[([^\]]*)\]\(([^)\r\n]+)\)/g;
const HTML_EXT_RE = /\.(?:html|htm)$/i;

function isLocalHtmlFilePath(filePath: string): boolean {
  return HTML_EXT_RE.test(filePath.trim());
}

function shortContentHash(input: string): string {
  let hash = 2166136261;
  for (let index = 0; index < input.length; index += 1) {
    hash ^= input.charCodeAt(index);
    hash = Math.imul(hash, 16777619);
  }
  return (hash >>> 0).toString(36).slice(0, 8).padStart(6, '0');
}

export function extractHtmlDocumentTitle(code: string): string | null {
  const titleMatch = code.match(/<title[^>]*>([\s\S]*?)<\/title>/i);
  if (titleMatch?.[1]) {
    const cleaned = titleMatch[1].replace(/\s+/g, ' ').trim();
    if (cleaned) return cleaned;
  }
  const h1Match = code.match(/<h1[^>]*>([\s\S]*?)<\/h1>/i);
  if (h1Match?.[1]) {
    const cleaned = h1Match[1]
      .replace(/<[^>]+>/g, '')
      .replace(/\s+/g, ' ')
      .trim();
    if (cleaned) return cleaned;
  }
  return null;
}

function sanitizeFileSlug(raw: string): string {
  const slug = raw
    .toLowerCase()
    .replace(/[^a-z0-9\u4e00-\u9fa5_-]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 36);
  return slug || 'visual-preview';
}

export function buildGeneratedVisualPath(
  code: string,
  workspacePath?: string | null,
  explicitHint?: string | null
): { filePath: string; displayPath: string; title: string } {
  const trimmedHint = explicitHint?.trim() ?? '';
  if (trimmedHint && isLocalHtmlFilePath(trimmedHint)) {
    const resolved = resolveMarkdownWorkspacePathTarget(
      trimmedHint,
      trimmedHint,
      workspacePath
    );
    if (resolved && resolved.nodeType === 'file') {
      const fileName =
        resolved.displayPath.split(/[\\/]/).pop() ?? resolved.displayPath;
      return {
        filePath: resolved.path,
        displayPath: resolved.displayPath,
        title: fileName,
      };
    }
  }

  const extractedTitle = extractHtmlDocumentTitle(code);
  const slug = sanitizeFileSlug(extractedTitle ?? 'preview');
  const hash = shortContentHash(code);
  const fileName = `${slug}-${hash}.html`;
  const relativePath = `.vibe-images/html-previews/${fileName}`;
  const baseRoot = workspacePath ? normalizeFilePath(workspacePath) : '';
  const filePath = baseRoot
    ? `${baseRoot.replace(/\/+$/, '')}/${relativePath}`
    : relativePath;

  return {
    filePath,
    displayPath: relativePath,
    title: extractedTitle ? `${extractedTitle} (${fileName})` : fileName,
  };
}

function resolveDirectiveFileTarget(
  relativeFile: string,
  workspacePath?: string | null
): { filePath: string; displayPath: string } {
  const normalizedBase = workspacePath
    ? normalizeFilePath(workspacePath).replace(/\/+$/, '')
    : '';
  const filePath = normalizedBase
    ? `${normalizedBase}/${relativeFile}`
    : relativeFile;
  return {
    filePath,
    displayPath: relativeFile,
  };
}

function normalizeDisplayPath(
  resolvedPath: string,
  fallbackDisplayPath: string,
  workspacePath?: string | null
): string {
  const derived = deriveRelativeFilePath(resolvedPath, workspacePath ?? null);
  return derived || fallbackDisplayPath || resolvedPath;
}

function extractStandaloneLinkedHtmlVisuals(
  line: string,
  workspacePath?: string | null
): MessageVisualSegment[] {
  const results: MessageVisualSegment[] = [];
  const seen = new Set<string>();

  MARKDOWN_LINK_RE.lastIndex = 0;
  let match: RegExpExecArray | null;
  while ((match = MARKDOWN_LINK_RE.exec(line)) !== null) {
    const isImage = match[1] === '!';
    if (isImage) continue;

    const label = match[2].trim();
    const rawTarget = match[3].trim();
    const cleanTarget = rawTarget.replace(/^<|>$/g, '').trim();
    if (!cleanTarget) continue;

    const resolved = resolveMarkdownWorkspacePathTarget(
      cleanTarget,
      label,
      workspacePath
    );
    if (
      !resolved ||
      resolved.nodeType !== 'file' ||
      !isLocalHtmlFilePath(resolved.path)
    ) {
      continue;
    }

    const dedupeKey = normalizeFilePath(resolved.path).toLowerCase();
    if (seen.has(dedupeKey)) continue;
    seen.add(dedupeKey);

    const displayPath = normalizeDisplayPath(
      resolved.path,
      resolved.displayPath,
      workspacePath
    );
    const fileName = displayPath.split(/[\\/]/).pop() ?? displayPath;

    results.push({
      kind: 'visual',
      source: 'file-link',
      filePath: resolved.path,
      displayPath,
      title: label && !label.includes('://') ? label : fileName,
    });
  }

  return results;
}

/**
 * Splits a markdown message into alternating `markdown` and standalone `visual`
 * segments:
 * - Explicit `::dimo-visual{file="..." title="..."}` directive lines (outside
 *   fenced code blocks) become inline visuals flush with the reply stream.
 * - Workspace `.html` / `.htm` markdown links (outside fenced code blocks)
 *   attach a live visual preview immediately beneath their paragraph while
 *   keeping the link text intact.
 * - Fenced ```` ```html ```` code blocks remain in the markdown stream so
 *   `AstryxMarkdown` can render them with a dual-mode Code/Preview switcher
 *   instead of stripping access to the HTML source.
 * - During streaming, incomplete trailing `::dimo-visual...` directive lines
 *   are suppressed until closed.
 */
export function splitMessageVisualSegments(
  value: string,
  options?: { workspacePath?: string | null; isStreaming?: boolean }
): MessageContentSegment[] {
  if (!value) return [];

  const workspacePath = options?.workspacePath;
  const input = options?.isStreaming
    ? withoutPendingVisualDirectiveTail(value)
    : value;
  if (!input) return [];

  const lines = input.match(/[^\n]*(?:\n|$)/g) ?? [];
  const segments: MessageContentSegment[] = [];
  let markdownBuffer = '';
  let visualCount = 0;
  const seenFileLinks = new Set<string>();

  let inFence = false;
  let fenceChar = '';
  let fenceLen = 0;

  const flushMarkdown = () => {
    const trimmed = markdownBuffer.trim();
    if (trimmed) {
      segments.push({ kind: 'markdown', text: trimmed });
    }
    markdownBuffer = '';
  };

  for (const rawLine of lines) {
    if (rawLine === '') continue;
    const lineNoNl = rawLine.endsWith('\n') ? rawLine.slice(0, -1) : rawLine;
    const trimmedStart = lineNoNl.trimStart();

    if (!inFence) {
      const openFence = trimmedStart.match(/^(`{3,}|~{3,})/);
      if (openFence) {
        inFence = true;
        fenceChar = openFence[1][0];
        fenceLen = openFence[1].length;
        markdownBuffer += rawLine;
        continue;
      }

      const directive = parseVisualDirectiveLine(lineNoNl);
      if (directive) {
        if (visualCount < MAX_VISUALS_PER_MESSAGE) {
          flushMarkdown();
          const target = resolveDirectiveFileTarget(
            directive.file,
            workspacePath
          );
          const fileName =
            target.displayPath.split(/[\\/]/).pop() ?? target.displayPath;
          segments.push({
            kind: 'visual',
            source: 'directive',
            filePath: target.filePath,
            displayPath: target.displayPath,
            title: directive.title ?? fileName,
          });
          visualCount += 1;
        }
        continue;
      }

      markdownBuffer += rawLine;

      if (
        !options?.isStreaming &&
        visualCount < MAX_VISUALS_PER_MESSAGE &&
        lineNoNl.includes('](') &&
        /\.htm/i.test(lineNoNl)
      ) {
        const linked = extractStandaloneLinkedHtmlVisuals(
          lineNoNl,
          workspacePath
        ).filter((item) => {
          const key = normalizeFilePath(item.filePath).toLowerCase();
          if (seenFileLinks.has(key)) return false;
          seenFileLinks.add(key);
          return true;
        });

        if (linked.length > 0) {
          flushMarkdown();
          for (const item of linked) {
            if (visualCount >= MAX_VISUALS_PER_MESSAGE) break;
            segments.push(item);
            visualCount += 1;
          }
        }
      }
    } else {
      const closeRe = new RegExp(`^${fenceChar}{${fenceLen},}\\s*$`);
      if (closeRe.test(trimmedStart)) {
        inFence = false;
      }
      markdownBuffer += rawLine;
    }
  }

  flushMarkdown();
  return segments;
}
