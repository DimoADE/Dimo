const BOLD_HEADING_LINE_RE = /^\s*\*\*([^*\r\n]+)\*\*[ \t]*\r?$/gm;

function stripInlineMarkdown(raw: string): string {
  return raw
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/^[ \t]*(?:#{1,6}|[-*+]|\d+\.)[ \t]+/gm, '')
    .replace(/`+|\*\*|~~/g, '')
    .replace(/(^|[^\w*])[*_]([^*_\n]+)[*_](?![\w*])/g, '$1$2')
    .replace(/\s+/g, ' ')
    .trim();
}

/**
 * Extract a concise single-line live thought preview from streaming reasoning
 * markdown (benchmarked against T3Code's `liveThoughtLine`):
 * - Prefers the latest standalone bold section heading (`**Analyzing files**`)
 *   when present so multi-section reasoning reflects the active step.
 * - Falls back to the first sentence (CJK `。！？` and ASCII `.?!` aware).
 */
export function extractLiveThoughtLine(markdown: string): string {
  if (!markdown) return '';

  let latestHeading: string | undefined;
  BOLD_HEADING_LINE_RE.lastIndex = 0;
  let match: RegExpExecArray | null;
  while ((match = BOLD_HEADING_LINE_RE.exec(markdown)) !== null) {
    const candidate = match[1]?.trim();
    if (candidate) {
      latestHeading = candidate;
    }
  }
  if (latestHeading !== undefined) {
    return stripInlineMarkdown(latestHeading);
  }

  const paragraphs = markdown
    .split(/\r?\n[ \t]*\r?\n+/)
    .map((paragraph) => stripInlineMarkdown(paragraph))
    .filter(Boolean);
  const text = paragraphs.at(-1) ?? '';
  if (!text) return '';
  // CJK sentences end in full-width marks with no space after them.
  const end = /[.?!]["'”’)]?(?=\s)|[。！？]["'”’）」』]?/.exec(text);
  return end ? text.slice(0, end.index + end[0].length) : text;
}
