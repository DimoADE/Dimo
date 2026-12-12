import {
  useCallback,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from 'react';
import { ChevronDown, ChevronUp } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { useExpandable } from '@/stores/useExpandableStore';

export const COLLAPSIBLE_MESSAGE_MAX_HEIGHT_PX = 240;
export const COLLAPSIBLE_MESSAGE_OVERFLOW_LINE_THRESHOLD = 10;
export const COLLAPSIBLE_MESSAGE_OVERFLOW_CHAR_THRESHOLD = 420;

const DEFAULT_SCROLL_CONTAINER_SELECTOR =
  '.collaboration-thread-log, [data-panel="conversation-logs"]';

const sharedBubbleResizeCallbacks = new WeakMap<Element, () => void>();
let sharedBubbleResizeObserver: ResizeObserver | null = null;
let sharedBubbleResizeObserverCtor: typeof ResizeObserver | undefined;

function observeBubbleResize(
  element: Element,
  onResize: () => void
): (() => void) | undefined {
  if (typeof ResizeObserver === 'undefined') return undefined;
  if (
    !sharedBubbleResizeObserver ||
    sharedBubbleResizeObserverCtor !== ResizeObserver
  ) {
    sharedBubbleResizeObserverCtor = ResizeObserver;
    sharedBubbleResizeObserver = new ResizeObserver((entries) => {
      for (const entry of entries) {
        sharedBubbleResizeCallbacks.get(entry.target)?.();
      }
    });
  }
  sharedBubbleResizeCallbacks.set(element, onResize);
  if (typeof sharedBubbleResizeObserver.observe === 'function') {
    sharedBubbleResizeObserver.observe(element);
  }
  return () => {
    sharedBubbleResizeCallbacks.delete(element);
    if (typeof sharedBubbleResizeObserver?.unobserve === 'function') {
      sharedBubbleResizeObserver.unobserve(element);
    }
  };
}

export function countCollapsibleMessageLines(text: string): number {
  const normalized = text.replace(/\r\n/g, '\n').trim();
  if (!normalized) return 0;
  return normalized.split('\n').length;
}

export function estimateCollapsibleMessageOverflows(text: string): boolean {
  const normalized = text.replace(/\r\n/g, '\n').trim();
  if (!normalized) return false;
  if (normalized.length > COLLAPSIBLE_MESSAGE_OVERFLOW_CHAR_THRESHOLD) {
    return true;
  }
  return (
    normalized.split('\n').length > COLLAPSIBLE_MESSAGE_OVERFLOW_LINE_THRESHOLD
  );
}

export function CollapsibleMessageBubbleContent({
  measureText,
  streaming = false,
  expansionKey,
  classPrefix = 'conv-bubble',
  testIdPrefix,
  scrollContainerSelector = DEFAULT_SCROLL_CONTAINER_SELECTOR,
  children,
}: {
  measureText: string;
  streaming?: boolean;
  expansionKey?: string;
  classPrefix?: 'conv-bubble' | 'collaboration-bubble';
  testIdPrefix?: string;
  scrollContainerSelector?: string;
  children: ReactNode;
}) {
  const { t } = useTranslation('panels');
  const wrapperRef = useRef<HTMLDivElement>(null);
  const contentRef = useRef<HTMLDivElement>(null);
  const [localExpanded, setLocalExpanded] = useState(false);
  const [storedExpanded, setStoredExpanded] = useExpandable(
    expansionKey ?? '__collapsible_bubble_unkeyed__',
    false
  );
  const isExpanded = expansionKey ? storedExpanded : localExpanded;
  const setIsExpanded = useCallback(
    (next: boolean) => {
      if (expansionKey) {
        setStoredExpanded(next);
      } else {
        setLocalExpanded(next);
      }
    },
    [expansionKey, setStoredExpanded]
  );

  const wasStreamingRef = useRef(Boolean(streaming));
  const [needsCollapse, setNeedsCollapse] = useState(() =>
    estimateCollapsibleMessageOverflows(measureText)
  );
  const lineCount = useMemo(
    () => countCollapsibleMessageLines(measureText),
    [measureText]
  );

  const measureTextRef = useRef(measureText);
  measureTextRef.current = measureText;
  const measureRafRef = useRef<number | null>(null);

  const streamingRef = useRef(Boolean(streaming));
  streamingRef.current = Boolean(streaming);

  const measureOverflow = useCallback(() => {
    if (streamingRef.current) return;
    if (
      typeof document !== 'undefined' &&
      document.visibilityState === 'hidden'
    ) {
      return;
    }
    const element = contentRef.current;
    if (!element) return;
    if (element.scrollHeight > 0 || element.clientHeight > 0) {
      const scrollHeight = element.scrollHeight;
      setNeedsCollapse((prev) =>
        prev
          ? scrollHeight > COLLAPSIBLE_MESSAGE_MAX_HEIGHT_PX - 4
          : scrollHeight > COLLAPSIBLE_MESSAGE_MAX_HEIGHT_PX + 4
      );
    } else {
      setNeedsCollapse(
        estimateCollapsibleMessageOverflows(measureTextRef.current)
      );
    }
  }, []);

  const scheduleMeasureOverflow = useCallback(() => {
    if (streamingRef.current) return;
    if (
      typeof window === 'undefined' ||
      typeof window.requestAnimationFrame !== 'function'
    ) {
      measureOverflow();
      return;
    }
    if (measureRafRef.current !== null) return;
    measureRafRef.current = window.requestAnimationFrame(() => {
      measureRafRef.current = null;
      measureOverflow();
    });
  }, [measureOverflow]);

  useLayoutEffect(() => {
    if (wasStreamingRef.current && !streaming) {
      setIsExpanded(false);
      measureOverflow();
    }
    wasStreamingRef.current = Boolean(streaming);
  }, [measureOverflow, setIsExpanded, streaming]);

  useLayoutEffect(() => {
    if (streaming) return;
    const element = contentRef.current;
    if (!element) return;

    measureOverflow();
    const stopObserving = observeBubbleResize(element, scheduleMeasureOverflow);

    return () => {
      stopObserving?.();
      if (measureRafRef.current !== null && typeof window !== 'undefined') {
        window.cancelAnimationFrame(measureRafRef.current);
        measureRafRef.current = null;
      }
    };
  }, [measureOverflow, scheduleMeasureOverflow, streaming]);

  useLayoutEffect(() => {
    if (streaming) return;
    scheduleMeasureOverflow();
  }, [measureText, scheduleMeasureOverflow, streaming]);

  const isCollapsed = !streaming && needsCollapse && !isExpanded;
  const resolvedTestIdPrefix = testIdPrefix ?? classPrefix;
  const expandLabel = t('ui.spaceMessage.expandAll', '展开全部');
  const expandLineHint =
    lineCount > COLLAPSIBLE_MESSAGE_OVERFLOW_LINE_THRESHOLD
      ? ` · ${t('ui.spaceMessage.lineCount', {
          count: lineCount,
          defaultValue: `${lineCount} 行`,
        })}`
      : '';
  const collapseLabel = t('ui.spaceMessage.collapseAll', '收起全部');

  return (
    <div
      ref={wrapperRef}
      className={`${classPrefix}-collapsible`}
      data-collapsed={isCollapsed ? 'true' : 'false'}
      data-testid={`${resolvedTestIdPrefix}-collapsible`}
    >
      <div
        ref={contentRef}
        className={`${classPrefix}-collapsible-body`}
        data-testid={`${resolvedTestIdPrefix}-collapsible-body`}
      >
        {children}
      </div>
      {isCollapsed ? (
        <div
          className={`${classPrefix}-collapsible-fade`}
          data-testid={`${resolvedTestIdPrefix}-collapsible-fade`}
        >
          <button
            type="button"
            className={`${classPrefix}-expand-pill`}
            data-testid={`${resolvedTestIdPrefix}-expand-pill`}
            aria-expanded={false}
            aria-label={expandLabel}
            onClick={(event) => {
              event.stopPropagation();
              setIsExpanded(true);
            }}
          >
            <span>
              {expandLabel}
              {expandLineHint}
            </span>
            <ChevronDown
              className={`${classPrefix}-expand-pill-icon`}
              aria-hidden="true"
            />
          </button>
        </div>
      ) : !streaming && needsCollapse && isExpanded ? (
        <div
          className={`${classPrefix}-collapsible-footer`}
          data-testid={`${resolvedTestIdPrefix}-collapsible-footer`}
        >
          <button
            type="button"
            className={`${classPrefix}-expand-pill ${classPrefix}-collapse-pill`}
            data-testid={`${resolvedTestIdPrefix}-collapse-pill`}
            aria-expanded={true}
            aria-label={collapseLabel}
            onClick={(event) => {
              event.stopPropagation();
              const wrapperEl = wrapperRef.current;
              const logEl = wrapperEl?.closest(
                scrollContainerSelector
              ) as HTMLElement | null;
              const topDeltaBeforeCollapse =
                wrapperEl && logEl
                  ? wrapperEl.getBoundingClientRect().top -
                    logEl.getBoundingClientRect().top
                  : 0;
              setIsExpanded(false);
              if (logEl && topDeltaBeforeCollapse < 0) {
                requestAnimationFrame(() => {
                  const nextWrapper = wrapperRef.current;
                  if (!nextWrapper) return;
                  const delta =
                    nextWrapper.getBoundingClientRect().top -
                    logEl.getBoundingClientRect().top;
                  if (delta < 12) {
                    logEl.scrollTop = Math.max(0, logEl.scrollTop + delta - 16);
                  }
                });
              }
            }}
          >
            <span>{collapseLabel}</span>
            <ChevronUp
              className={`${classPrefix}-expand-pill-icon`}
              aria-hidden="true"
            />
          </button>
        </div>
      ) : null}
    </div>
  );
}
