export type ParsedVisualDirective = {
  file: string;
  title?: string;
};

export const VISUAL_DIRECTIVE_NAME = 'dimo-visual';
export const MAX_VISUALS_PER_MESSAGE = 8;

const VISUAL_DIRECTIVE_PREFIX_RE = /^\s*::dimo-visual\b/;
const VISUAL_DIRECTIVE_LINE_RE = /^\s*::dimo-visual\{([^{}\r\n]*)\}\s*$/;
const ATTR_PAIR_RE =
  /([a-zA-Z_][\w-]*)\s*=\s*(?:"([^"\\]*(?:\\.[^"\\]*)*)"|'([^'\\]*(?:\\.[^'\\]*)*)'|([^\s"']+))/g;
const HTML_EXT_RE = /\.(?:html|htm)$/i;
const DISALLOWED_SCHEME_RE = /^(?:[a-z][a-z0-9+.-]*:|\/\/)/i;

function unescapeQuoted(raw: string): string {
  return raw.replace(/\\(["'\\])/g, '$1');
}

function hasControlChars(value: string): boolean {
  for (let i = 0; i < value.length; i += 1) {
    const code = value.charCodeAt(i);
    if (code <= 0x1f || code === 0x7f) return true;
  }
  return false;
}

/**
 * Validates that a visual directive `file` attribute is a safe workspace-relative
 * HTML path (no URI schemes, no absolute drive/root paths, no parent traversal,
 * no control characters, and ending in `.html` or `.htm`).
 */
export function normalizeVisualDirectiveFile(raw: string): string | null {
  const trimmed = raw.trim().replaceAll('\\', '/');
  if (!trimmed || trimmed.length > 512) return null;
  if (hasControlChars(trimmed)) return null;
  if (DISALLOWED_SCHEME_RE.test(trimmed)) return null;
  if (trimmed.startsWith('/')) return null;

  const withoutDotPrefix = trimmed.replace(/^(?:\.\/)+/, '');
  if (!withoutDotPrefix) return null;

  const segments = withoutDotPrefix.split('/');
  const normalizedSegments: string[] = [];
  for (const segment of segments) {
    if (!segment || segment === '.') continue;
    if (segment === '..') return null;
    normalizedSegments.push(segment);
  }
  if (normalizedSegments.length === 0) return null;

  const normalized = normalizedSegments.join('/');
  if (!HTML_EXT_RE.test(normalized)) return null;
  return normalized;
}

/**
 * Parses a standalone `::dimo-visual{file="..." title="..."}` line.
 * Returns `null` if the line does not strictly conform to the directive grammar
 * or references an unsafe/non-HTML file path.
 */
export function parseVisualDirectiveLine(
  line: string
): ParsedVisualDirective | null {
  const match = line.match(VISUAL_DIRECTIVE_LINE_RE);
  if (!match) return null;

  const attrBody = match[1].trim();
  if (!attrBody) return null;

  const attrs = new Map<string, string>();
  let cursor = 0;
  ATTR_PAIR_RE.lastIndex = 0;
  while (cursor < attrBody.length) {
    while (cursor < attrBody.length && /\s/.test(attrBody[cursor])) {
      cursor += 1;
    }
    if (cursor >= attrBody.length) break;
    ATTR_PAIR_RE.lastIndex = cursor;
    const attrMatch = ATTR_PAIR_RE.exec(attrBody);
    if (!attrMatch || attrMatch.index !== cursor) {
      return null;
    }
    const key = attrMatch[1].toLowerCase();
    const rawValue =
      attrMatch[2] !== undefined
        ? unescapeQuoted(attrMatch[2])
        : attrMatch[3] !== undefined
          ? unescapeQuoted(attrMatch[3])
          : (attrMatch[4] ?? '');
    attrs.set(key, rawValue);
    cursor = ATTR_PAIR_RE.lastIndex;
  }

  const rawFile = attrs.get('file');
  if (!rawFile) return null;

  const file = normalizeVisualDirectiveFile(rawFile);
  if (!file) return null;

  const rawTitle = attrs.get('title')?.trim();
  return rawTitle ? { file, title: rawTitle.slice(0, 160) } : { file };
}

/**
 * Hides an incomplete trailing `::dimo-visual...` directive line while tokens
 * are still streaming so raw directive syntax does not flicker in the transcript.
 */
export function withoutPendingVisualDirectiveTail(text: string): string {
  if (!text) return text;
  const lastNewline = text.lastIndexOf('\n');
  const tailLine = lastNewline === -1 ? text : text.slice(lastNewline + 1);
  if (!tailLine.trim()) return text;

  const trimmedTail = tailLine.trimStart();
  const isPartialPrefix =
    trimmedTail.startsWith(':') &&
    `::${VISUAL_DIRECTIVE_NAME}`.startsWith(trimmedTail);
  const isUnclosedDirective =
    VISUAL_DIRECTIVE_PREFIX_RE.test(tailLine) &&
    parseVisualDirectiveLine(tailLine) === null &&
    !tailLine.includes('}');

  if (!isPartialPrefix && !isUnclosedDirective) {
    return text;
  }
  return lastNewline === -1 ? '' : text.slice(0, lastNewline);
}

/**
 * Strips standalone visual directives for plain-text previews and summaries,
 * preserving directive lines inside fenced code blocks untouched.
 */
export function stripVisualDirectiveLines(text: string): string {
  if (!text.includes(`::${VISUAL_DIRECTIVE_NAME}`)) return text;
  const lines = text.split('\n');
  const output: string[] = [];
  let inFence = false;
  let fenceChar = '';
  let fenceLen = 0;

  for (const line of lines) {
    const trimmed = line.trimStart();
    if (!inFence) {
      const open = trimmed.match(/^(`{3,}|~{3,})/);
      if (open) {
        inFence = true;
        fenceChar = open[1][0];
        fenceLen = open[1].length;
        output.push(line);
        continue;
      }
      if (parseVisualDirectiveLine(line)) {
        continue;
      }
      output.push(line);
    } else {
      const closeRe = new RegExp(`^${fenceChar}{${fenceLen},}\\s*$`);
      if (closeRe.test(trimmed)) {
        inFence = false;
      }
      output.push(line);
    }
  }
  return output
    .join('\n')
    .replace(/\n{3,}/g, '\n\n')
    .trim();
}
