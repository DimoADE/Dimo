import React, { useEffect, useMemo, useRef } from 'react';
import { useTranslation } from 'react-i18next';
import { Brain, ChevronDown } from 'lucide-react';
import { useExpandable } from '@/stores/useExpandableStore';
import { AstryxMarkdown } from './AstryxMarkdown';
import { extractLiveThoughtLine } from './liveThoughtLine';
import { cn } from '@/lib/utils';
import { useNestedWheel } from './nestedScroll';
import { PixelGridLoader } from '@/components/ui/pixel-grid-loader';

const FOLLOW_BOTTOM_THRESHOLD_PX = 16;

export const ThinkingEntry: React.FC<{
  content: string;
  expansionKey: string;
  taskAttemptId?: string;
  taskId?: string;
  workspacePath?: string | null;
  count?: number;
  isStreaming?: boolean;
  onExpandedChange?: (expanded: boolean) => void;
  elapsedMs?: number;
}> = ({
  content,
  expansionKey,
  taskAttemptId,
  taskId,
  workspacePath,
  count = 1,
  isStreaming = false,
  onExpandedChange,
}) => {
  const { t } = useTranslation(['conversation']);
  const contentRef = useRef<HTMLDivElement | null>(null);
  const followLiveRef = useRef(true);
  const [expanded, toggle] = useExpandable(`thinking:${expansionKey}`, false);

  const livePreview = useMemo(
    () => (isStreaming && !expanded ? extractLiveThoughtLine(content) : ''),
    [content, expanded, isStreaming]
  );

  useNestedWheel(contentRef, { enabled: expanded });

  useEffect(() => {
    if (!expanded || !isStreaming) {
      followLiveRef.current = true;
      return;
    }
    const el = contentRef.current;
    if (!el || !followLiveRef.current) return;
    el.scrollTop = el.scrollHeight;
  }, [content, expanded, isStreaming]);

  const handleContentScroll = () => {
    const el = contentRef.current;
    if (!el) return;
    const distanceFromBottom = el.scrollHeight - el.clientHeight - el.scrollTop;
    followLiveRef.current = distanceFromBottom <= FOLLOW_BOTTOM_THRESHOLD_PX;
  };

  return (
    <div
      className={cn('conv-thinking', isStreaming && 'conv-thinking-streaming')}
    >
      <button
        type="button"
        className="conv-thinking-header"
        onClick={() => {
          const next = !expanded;
          followLiveRef.current = true;
          toggle(next);
          onExpandedChange?.(next);
        }}
        aria-expanded={expanded}
        aria-label={expanded ? t('thinking.collapse') : t('thinking.expand')}
      >
        {isStreaming ? (
          <PixelGridLoader size="sm" />
        ) : (
          <Brain
            aria-hidden="true"
            className="conv-thinking-icon h-3.5 w-3.5 shrink-0"
          />
        )}
        <span
          className={cn(
            'conv-thinking-label',
            isStreaming && 'conv-shimmer-text'
          )}
        >
          {isStreaming ? t('thinking.streaming') : t('thinking.label')}
        </span>
        {livePreview ? (
          <span
            className="conv-thinking-preview"
            data-testid="thinking-live-preview"
          >
            {livePreview}
          </span>
        ) : null}
        {count > 1 ? (
          <span className="conv-thinking-count">{count}</span>
        ) : null}
        <ChevronDown
          className={cn(
            'size-3.5 shrink-0 conv-thinking-chevron',
            expanded && 'is-expanded'
          )}
        />
      </button>
      {expanded ? (
        <div
          ref={contentRef}
          className="conv-thinking-content"
          data-nested-scroll=""
          onScroll={handleContentScroll}
        >
          <AstryxMarkdown
            value={content}
            taskAttemptId={taskAttemptId}
            taskId={taskId}
            workspacePath={workspacePath}
            isStreaming={isStreaming}
            streamingId={`thinking:${expansionKey}`}
          />
        </div>
      ) : null}
    </div>
  );
};
