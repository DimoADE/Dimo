import { Fragment, type ReactNode } from 'react';

/**
 * Lightweight, phrasing-only Markdown renderer for single-line Bot/Group latest-message
 * previews inside `<button>` sidebar rows.
 *
 * Strips block-level Markdown markers (`### `, `> `, `- `, fenced code delimiters) and
 * renders inline formatting (`**bold**`, `*italic*`, `` `code` ``, `~~del~~`, `[label](url)`)
 * using phrasing elements only (`<strong>`, `<em>`, `<code>`, `<del>`) so single-line
 * `text-overflow: ellipsis` and HTML5 button accessibility stay intact, including when
 * backend preview truncation cuts a Markdown span mid-token.
 */
export function InlineMarkdownPreview({ text }: { text: string }) {
  const normalized = normalizeSingleLineMarkdown(text);
  if (!normalized) return null;
  return <>{parseInlineMarkdown(normalized, 0)}</>;
}

/**
 * Strips block-level Markdown prefixes (`### `, `> `, `- `, ` ```lang `) while preserving
 * optional leading sender prefixes such as `调研专家: ### 核心结论`.
 */
export function normalizeSingleLineMarkdown(raw: string): string {
  let text = raw.replace(/\r\n?|\n/g, ' ').trim();
  if (!text) return '';

  // Separate optional `<Sender>: ` prefix (e.g. Group chat previews) so block markers
  // immediately following the colon are cleaned too.
  let senderPrefix = '';
  const senderMatch = /^([^:\n]{1,36}[:：]\s+)(.+)$/.exec(text);
  if (senderMatch) {
    const candidatePrefix = senderMatch[1];
    const rest = senderMatch[2];
    if (
      !/^[#*>`[\]~-]/.test(candidatePrefix) &&
      !candidatePrefix.startsWith('http') &&
      /^(?:#{1,6}\s+|>\s+|[-*+]\s+|```)/.test(rest)
    ) {
      senderPrefix = candidatePrefix;
      text = rest;
    }
  }

  // Strip repeated leading block markers (e.g. `> ### Title`, `- **Item**`, `### Title`).
  let prev = '';
  while (text !== prev) {
    prev = text;
    text = text
      .replace(/^#{1,6}\s+/, '')
      .replace(/^>\s+/, '')
      .replace(/^[-*+]\s+(?=\S)/, '')
      .replace(/^\[[ xX]\]\s+/, '');
  }

  // Strip inline ATX heading markers introduced when multi-line messages are collapsed
  // into a single line (e.g. `结论已出 ### 下一步` -> `结论已出 · 下一步` or clean space).
  text = text.replace(/\s+#{1,6}\s+(?=\S)/g, ' ');

  // Convert fenced code blocks (` ```lang code ``` ` or truncated ` ```lang code… `)
  // into inline backtick spans so raw triple backticks never leak into previews.
  text = text.replace(
    /```[a-zA-Z0-9_+-]*\s*([\s\S]*?)```/g,
    (_m, inner: string) => {
      const trimmedInner = inner.trim();
      return trimmedInner ? `\`${trimmedInner}\`` : '';
    }
  );
  text = text.replace(/```[a-zA-Z0-9_+-]*\s*(.+)$/, (_m, inner: string) => {
    const trimmedInner = inner.trim();
    return trimmedInner ? `\`${trimmedInner}\`` : '';
  });

  // Remove standalone horizontal rules collapsed into the preview line.
  text = text.replace(/(?:^|\s)(?:---+|___+|\*\*\*+)(?=\s|$)/g, ' ');

  return `${senderPrefix}${text}`.replace(/\s{2,}/g, ' ').trim();
}

const MAX_PARSE_DEPTH = 4;

function isWordChar(ch: string | undefined): boolean {
  return Boolean(ch && /[A-Za-z0-9]/.test(ch));
}

function parseInlineMarkdown(input: string, depth: number): ReactNode[] {
  if (!input) return [];
  if (depth >= MAX_PARSE_DEPTH) return [input];

  const nodes: ReactNode[] = [];
  let plain = '';
  let i = 0;
  let key = 0;

  const flushPlain = () => {
    if (plain) {
      nodes.push(plain);
      plain = '';
    }
  };

  while (i < input.length) {
    const ch = input[i];

    // Backslash escape for Markdown punctuation
    if (
      ch === '\\' &&
      i + 1 < input.length &&
      /[\\`*_{}[\]()#+\-.!~]/.test(input[i + 1])
    ) {
      plain += input[i + 1];
      i += 2;
      continue;
    }

    // Inline code: `code` (also gracefully closes truncated trailing `code…`)
    if (ch === '`') {
      const close = input.indexOf('`', i + 1);
      if (close > i + 1) {
        flushPlain();
        nodes.push(
          <code key={key++} className="inline-markdown-preview-code">
            {input.slice(i + 1, close)}
          </code>
        );
        i = close + 1;
        continue;
      }
      if (close === -1 && i + 1 < input.length) {
        const rest = input.slice(i + 1);
        if (rest.trim()) {
          flushPlain();
          nodes.push(
            <code key={key++} className="inline-markdown-preview-code">
              {rest}
            </code>
          );
          i = input.length;
          continue;
        }
      }
    }

    // Image: ![alt](url) or truncated ![alt](url…
    if (ch === '!' && input[i + 1] === '[') {
      const closeBracket = input.indexOf(']', i + 2);
      if (closeBracket !== -1 && input[closeBracket + 1] === '(') {
        const closeParen = input.indexOf(')', closeBracket + 2);
        const alt = input.slice(i + 2, closeBracket).trim();
        flushPlain();
        if (alt) {
          nodes.push(<Fragment key={key++}>{alt}</Fragment>);
        }
        i = closeParen !== -1 ? closeParen + 1 : input.length;
        continue;
      }
    }

    // Link: [label](url) or truncated [label](url…
    if (ch === '[') {
      const closeBracket = findMatchingBracket(input, i);
      if (closeBracket > i + 1 && input[closeBracket + 1] === '(') {
        const closeParen = input.indexOf(')', closeBracket + 2);
        const label = input.slice(i + 1, closeBracket);
        flushPlain();
        nodes.push(
          <Fragment key={key++}>
            {parseInlineMarkdown(label, depth + 1)}
          </Fragment>
        );
        i = closeParen !== -1 ? closeParen + 1 : input.length;
        continue;
      }
    }

    // Bold + Italic: ***text*** or ___text___
    if (
      (input.startsWith('***', i) || input.startsWith('___', i)) &&
      (ch !== '_' || !isWordChar(input[i - 1]))
    ) {
      const delim = input.slice(i, i + 3);
      const close = input.indexOf(delim, i + 3);
      if (close > i + 3) {
        flushPlain();
        nodes.push(
          <strong key={key++} className="inline-markdown-preview-strong">
            <em>{parseInlineMarkdown(input.slice(i + 3, close), depth + 1)}</em>
          </strong>
        );
        i = close + 3;
        continue;
      }
    }

    // Bold: **text** or __text__ (gracefully closes truncated trailing **text…)
    if (
      (input.startsWith('**', i) || input.startsWith('__', i)) &&
      (ch !== '_' || !isWordChar(input[i - 1]))
    ) {
      const delim = input.slice(i, i + 2);
      const close = findClosingDelimiter(input, delim, i + 2, ch === '_');
      if (close > i + 2) {
        flushPlain();
        nodes.push(
          <strong key={key++} className="inline-markdown-preview-strong">
            {parseInlineMarkdown(input.slice(i + 2, close), depth + 1)}
          </strong>
        );
        i = close + 2;
        continue;
      }
      if (close === -1 && i + 2 < input.length && !/\s/.test(input[i + 2])) {
        const rest = input.slice(i + 2);
        flushPlain();
        nodes.push(
          <strong key={key++} className="inline-markdown-preview-strong">
            {parseInlineMarkdown(rest, depth + 1)}
          </strong>
        );
        i = input.length;
        continue;
      }
    }

    // Strikethrough: ~~text~~ (gracefully closes truncated trailing ~~text…)
    if (input.startsWith('~~', i)) {
      const close = input.indexOf('~~', i + 2);
      if (close > i + 2) {
        flushPlain();
        nodes.push(
          <del key={key++} className="inline-markdown-preview-del">
            {parseInlineMarkdown(input.slice(i + 2, close), depth + 1)}
          </del>
        );
        i = close + 2;
        continue;
      }
      if (close === -1 && i + 2 < input.length && !/\s/.test(input[i + 2])) {
        flushPlain();
        nodes.push(
          <del key={key++} className="inline-markdown-preview-del">
            {parseInlineMarkdown(input.slice(i + 2), depth + 1)}
          </del>
        );
        i = input.length;
        continue;
      }
    }

    // Italic: *text* or _text_ (respecting intraword underscores like bot_v2_chat)
    if (
      (ch === '*' || ch === '_') &&
      input[i + 1] !== ch &&
      i + 1 < input.length &&
      !/\s/.test(input[i + 1]) &&
      (ch !== '_' || !isWordChar(input[i - 1]))
    ) {
      const close = findClosingSingleDelimiter(input, ch, i + 1);
      if (close > i + 1) {
        flushPlain();
        nodes.push(
          <em key={key++} className="inline-markdown-preview-em">
            {parseInlineMarkdown(input.slice(i + 1, close), depth + 1)}
          </em>
        );
        i = close + 1;
        continue;
      }
    }

    plain += ch;
    i += 1;
  }

  flushPlain();
  return nodes;
}

function findMatchingBracket(input: string, openIdx: number): number {
  let depth = 0;
  for (let i = openIdx; i < input.length; i += 1) {
    if (input[i] === '\\') {
      i += 1;
      continue;
    }
    if (input[i] === '[') depth += 1;
    else if (input[i] === ']') {
      depth -= 1;
      if (depth === 0) return i;
    }
  }
  return -1;
}

function findClosingDelimiter(
  input: string,
  delim: string,
  startIdx: number,
  checkWordBoundary: boolean
): number {
  let idx = startIdx;
  while (idx < input.length) {
    const found = input.indexOf(delim, idx);
    if (found === -1) return -1;
    const after = input[found + delim.length];
    if (!checkWordBoundary || !isWordChar(after)) {
      return found;
    }
    idx = found + delim.length;
  }
  return -1;
}

function findClosingSingleDelimiter(
  input: string,
  delim: string,
  startIdx: number
): number {
  let idx = startIdx;
  while (idx < input.length) {
    if (input[idx] === '\\') {
      idx += 2;
      continue;
    }
    if (
      input[idx] === delim &&
      input[idx + 1] !== delim &&
      input[idx - 1] !== delim &&
      !/\s/.test(input[idx - 1])
    ) {
      if (delim !== '_' || !isWordChar(input[idx + 1])) {
        return idx;
      }
    }
    idx += 1;
  }
  return -1;
}
