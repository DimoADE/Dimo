import { memo, useCallback, useMemo, useState } from 'react';
import { Eye } from 'lucide-react';
import { CodeBlock } from '../CodeBlock';
import {
  extractHtmlDocumentTitle,
} from '@/lib/conversation-rendering/visuals/splitMessageVisualSegments';
import { isCompleteHtmlDocument } from '@/lib/conversation-rendering/visuals/visualShell';
import { InlineVisualBlock } from './InlineVisualBlock';

export type HtmlCodeBlockProps = {
  code: string;
  language?: string | null;
  title?: string;
  workspacePath?: string | null;
  isStreaming?: boolean;
  deferHighlight?: boolean;
};

/**
 * Dual-mode fenced `html` / `htm` code block:
 * - While streaming, renders syntax-highlighted source code (zero iframe reload thrash).
 * - Once settled, complete HTML documents (`<!DOCTYPE html>` / `<html>`) default
 *   to interactive sandboxed Preview with a 1-click Source button; smaller HTML
 *   fragments default to readable Code with a 1-click Preview button.
 */
export const HtmlCodeBlock = memo(function HtmlCodeBlock({
  code,
  language,
  title,
  workspacePath,
  isStreaming = false,
  deferHighlight = false,
}: HtmlCodeBlockProps) {
  const [userMode, setUserMode] = useState<'code' | 'preview' | null>(null);

  const isCompleteDoc = useMemo(() => isCompleteHtmlDocument(code), [code]);
  const effectiveMode: 'code' | 'preview' = isStreaming
    ? 'code'
    : (userMode ?? (isCompleteDoc ? 'preview' : 'code'));

  const handleShowPreview = useCallback(() => setUserMode('preview'), []);
  const handleShowSource = useCallback(() => setUserMode('code'), []);

  const resolvedTitle = useMemo(
    () => title?.trim() || extractHtmlDocumentTitle(code) || 'HTML 预览',
    [code, title]
  );

  if (effectiveMode === 'preview') {
    return (
      <InlineVisualBlock
        code={code}
        title={resolvedTitle}
        workspacePath={workspacePath}
        standalone={false}
        onShowSource={handleShowSource}
      />
    );
  }

  const className = language ? `language-${language}` : 'language-html';
  return (
    <CodeBlock
      className={className}
      value={code}
      title={title}
      isStreaming={isStreaming}
      deferHighlight={deferHighlight}
      headerExtra={
        !isStreaming ? (
          <button
            type="button"
            className="conv-md-codeblock-action conv-md-codeblock-preview-btn"
            onClick={handleShowPreview}
            title="预览 HTML"
            aria-label="预览 HTML"
            data-testid="html-codeblock-preview-toggle"
          >
            <Eye className="h-3.5 w-3.5" aria-hidden="true" />
            <span>预览</span>
          </button>
        ) : null
      }
    />
  );
});
