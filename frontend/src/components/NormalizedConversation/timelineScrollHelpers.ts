import {
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useRef,
  type ForwardedRef,
  type MutableRefObject,
  type RefObject,
} from 'react';
import type { Virtualizer } from '@tanstack/react-virtual';
import type { ContextCompactPresentation } from '@/components/NormalizedConversation/MessageTurnView';
import { isGoalToolUse } from '@/components/NormalizedConversation/tools/GoalToolCall';
import type {
  ConversationTimelineItem,
  ConversationTimelineTurn,
} from '@/features/conversation/conversationStore';
import type { ConversationMessageNavEntry } from './thread/messageNavEntries';
import {
  CONVERSATION_PORTAL_REATTACHED_EVENT,
  CONVERSATION_SCROLL_TO_GOAL_EVENT,
  CONVERSATION_SCROLL_TO_QUOTE_EVENT,
  CONVERSATION_SCROLL_TO_TURN_EVENT,
  consumePendingConversationJump,
  pulseQuoteTargetElement,
  type ConversationPortalReattachedDetail,
  type ConversationScrollToGoalDetail,
  type ConversationScrollToQuoteDetail,
  type ConversationScrollToTurnDetail,
} from '@/lib/conversationScroll';
import type { TimelineVirtualEntry } from '@/components/logs/assistantVirtualSlices';
import {
  CONVERSATION_TAIL_RESCUE_PASSES,
  ESTIMATED_CONVERSATION_ROW_HEIGHT,
  conversationTailNeedsRescue,
  findPreviousUserMessageVirtualIndex,
  findViewportAnchorVirtualIndex,
  getVirtualWindowTranslateY,
  isConversationNearBottom,
  measureScrollMargin,
  remeasureMountedVirtualRows,
  virtualListHeightPx,
  type VirtualizedListRef,
} from '@/components/logs/VirtualizedList';
import {
  dimoTurnIdFromTimelineRowId,
  turnCopyText,
} from './timelineMemoHelpers';

export function estimateVirtualEntrySize(
  entry: TimelineVirtualEntry | undefined,
  visibleTimelineItems: readonly ConversationTimelineItem[]
): number {
  if (!entry) return ESTIMATED_CONVERSATION_ROW_HEIGHT;
  if (entry.slice) {
    if (entry.slice.kind === 'process-fold' || entry.slice.kind === 'status') {
      return 36;
    }
    if (entry.slice.kind === 'block') {
      if (entry.key.includes(':md:')) {
        return entry.slice.inExpandedFold ? 84 : 128;
      }
      return entry.slice.inExpandedFold ? 36 : 48;
    }
    if (entry.slice.kind === 'activity-group') {
      return entry.slice.inExpandedFold ? 56 : 72;
    }
  }
  const item = visibleTimelineItems[entry.timelineIndex];
  if (!item) return ESTIMATED_CONVERSATION_ROW_HEIGHT;
  if (item.kind === 'side') return 64;
  return item.item.turn.role === 'user'
    ? 72
    : ESTIMATED_CONVERSATION_ROW_HEIGHT;
}

export function syncVirtualWindowGeometryBeforePaint(params: {
  container: HTMLDivElement;
  list: HTMLDivElement;
  win: HTMLDivElement | null;
  widthChanged: boolean;
  rowVirtualizer: {
    resizeItem: (index: number, size: number) => void;
    getTotalSize: () => number;
    measurementsCache: ReadonlyArray<{ start: number } | undefined>;
    getVirtualItems: () => ReadonlyArray<{ start: number }>;
    scrollOffset: number | null;
  };
  followTailRef: MutableRefObject<boolean>;
  lastScrollTopRef: MutableRefObject<number>;
  lastScrollHeightRef: MutableRefObject<number>;
  lastMeasuredWindowHeightRef: MutableRefObject<number>;
  setPaintedWindowHeight: (updater: (current: number) => number) => void;
  runProgrammaticScroll: (fn: () => void) => void;
}): void {
  const {
    container,
    list,
    win,
    widthChanged,
    rowVirtualizer,
    followTailRef,
    lastScrollTopRef,
    lastScrollHeightRef,
    lastMeasuredWindowHeightRef,
    setPaintedWindowHeight,
    runProgrammaticScroll,
  } = params;
  remeasureMountedVirtualRows(list, rowVirtualizer.resizeItem);
  const liveTotalSize = rowVirtualizer.getTotalSize();
  const liveScrollMargin = measureScrollMargin(list, container);
  const liveWindowHeight = win ? win.offsetHeight : 0;
  lastMeasuredWindowHeightRef.current = liveWindowHeight;

  const rawFirstIndex = win?.firstElementChild?.getAttribute('data-index');
  const firstMountedIndex =
    rawFirstIndex != null && rawFirstIndex !== '' ? Number(rawFirstIndex) : NaN;
  const mountedWindowStart = Number.isFinite(firstMountedIndex)
    ? (rowVirtualizer.measurementsCache[firstMountedIndex]?.start ??
      rowVirtualizer.getVirtualItems()[0]?.start)
    : rowVirtualizer.getVirtualItems()[0]?.start;
  if (win) {
    setPaintedWindowHeight((current) =>
      shouldUpdatePaintedWindowHeight({
        current,
        next: liveWindowHeight,
        totalSize: liveTotalSize,
        windowStart: mountedWindowStart,
        scrollMargin: liveScrollMargin,
      })
        ? liveWindowHeight
        : current
    );
  }

  const nextListHeight = virtualListHeightPx({
    totalSize: liveTotalSize,
    windowStart: mountedWindowStart,
    scrollMargin: liveScrollMargin,
    windowHeight: liveWindowHeight,
  });

  const applyGeometry = () => {
    const nextHeightCss = `${nextListHeight}px`;
    if (list.style.height !== nextHeightCss) {
      list.style.height = nextHeightCss;
    }
    if (win && mountedWindowStart !== undefined) {
      const nextTransform = getVirtualWindowTranslateY(
        mountedWindowStart,
        liveScrollMargin
      );
      if (win.style.transform !== nextTransform) {
        win.style.transform = nextTransform;
      }
    }

    if (!widthChanged) {
      if (followTailRef.current) {
        const currentViewportHeight = container.clientHeight;
        if (currentViewportHeight > 0) {
          const maxScroll = Math.max(
            0,
            container.scrollHeight - currentViewportHeight
          );
          if (Math.abs(container.scrollTop - maxScroll) > 1) {
            runProgrammaticScroll(() => {
              container.scrollTop = maxScroll;
            });
          }
          rowVirtualizer.scrollOffset = container.scrollTop;
          lastScrollTopRef.current = container.scrollTop;
          lastScrollHeightRef.current = container.scrollHeight;
        }
      }
      return;
    }

    const currentViewportHeight = container.clientHeight;
    if (currentViewportHeight <= 0) return;

    const maxScroll = Math.max(
      0,
      container.scrollHeight - currentViewportHeight
    );
    const visualTop = Math.max(0, mountedWindowStart ?? liveScrollMargin);
    const visualBottom = visualTop + liveWindowHeight;

    if (followTailRef.current) {
      const bottomPadding =
        Number.parseFloat(getComputedStyle(container).paddingBottom) || 0;
      const targetTop =
        win && liveWindowHeight > 1
          ? Math.min(
              Math.max(0, visualBottom + bottomPadding - currentViewportHeight),
              maxScroll
            )
          : maxScroll;
      if (Math.abs(container.scrollTop - targetTop) > 1) {
        container.scrollTop = targetTop;
      }
      rowVirtualizer.scrollOffset = container.scrollTop;
      lastScrollTopRef.current = container.scrollTop;
      lastScrollHeightRef.current = container.scrollHeight;
      return;
    }

    let nextScrollTop = Math.min(container.scrollTop, maxScroll);
    if (win && liveWindowHeight > 1) {
      const viewBottom = nextScrollTop + currentViewportHeight;
      if (visualBottom <= nextScrollTop + 1) {
        nextScrollTop = Math.min(
          Math.max(0, visualBottom - currentViewportHeight),
          maxScroll
        );
      } else if (visualTop >= viewBottom - 1) {
        nextScrollTop = Math.min(visualTop, maxScroll);
      }
    }
    if (Math.abs(nextScrollTop - container.scrollTop) > 1) {
      container.scrollTop = nextScrollTop;
    }
    rowVirtualizer.scrollOffset = container.scrollTop;
    lastScrollTopRef.current = container.scrollTop;
    lastScrollHeightRef.current = container.scrollHeight;
  };

  if (widthChanged) {
    runProgrammaticScroll(applyGeometry);
  } else {
    applyGeometry();
  }
}

export function syncVirtualListGeometryNow(params: {
  list: HTMLDivElement;
  win: HTMLDivElement | null;
  rowVirtualizer: Virtualizer<HTMLDivElement, HTMLDivElement>;
  scrollMargin: number;
  fallbackStart: number | undefined;
}): {
  liveTotalSize: number;
  liveWindowHeight: number;
  liveStart: number | undefined;
} {
  const { list, win, rowVirtualizer, scrollMargin, fallbackStart } = params;
  const liveTotalSize = rowVirtualizer.getTotalSize();
  const liveWindowHeight = win?.offsetHeight ?? 0;
  const liveStart = rowVirtualizer.getVirtualItems()[0]?.start ?? fallbackStart;
  const nextHeightCss = `${virtualListHeightPx({
    totalSize: liveTotalSize,
    windowStart: liveStart,
    scrollMargin,
    windowHeight: liveWindowHeight,
  })}px`;
  if (list.style.height !== nextHeightCss) {
    list.style.height = nextHeightCss;
  }
  if (win && liveStart !== undefined) {
    const nextTransform = getVirtualWindowTranslateY(liveStart, scrollMargin);
    if (win.style.transform !== nextTransform) {
      win.style.transform = nextTransform;
    }
  }
  return { liveTotalSize, liveWindowHeight, liveStart };
}

export function scheduleTimelinePinSettle(params: {
  remainingPasses: number;
  containerRef: RefObject<HTMLDivElement | null>;
  virtualListRef: RefObject<HTMLDivElement | null>;
  virtualWindowRef: RefObject<HTMLDivElement | null>;
  followTailRef: MutableRefObject<boolean>;
  lastScrollTopRef: MutableRefObject<number>;
  lastScrollHeightRef: MutableRefObject<number>;
  pinToBottomRafRef: MutableRefObject<number | null>;
  rowVirtualizer: Virtualizer<HTMLDivElement, HTMLDivElement>;
  runProgrammaticScroll: (fn: () => void) => void;
}): void {
  const {
    remainingPasses,
    containerRef,
    virtualListRef,
    virtualWindowRef,
    followTailRef,
    lastScrollTopRef,
    lastScrollHeightRef,
    pinToBottomRafRef,
    rowVirtualizer,
    runProgrammaticScroll,
  } = params;
  pinToBottomRafRef.current = requestAnimationFrame(() => {
    pinToBottomRafRef.current = null;
    const currentContainer = containerRef.current;
    if (!currentContainer || !followTailRef.current) return;
    const previousHeight = currentContainer.scrollHeight;
    const list = virtualListRef.current;
    if (list) {
      remeasureMountedVirtualRows(list, rowVirtualizer.resizeItem);
      syncVirtualListGeometryNow({
        list,
        win: virtualWindowRef.current,
        rowVirtualizer,
        scrollMargin: measureScrollMargin(list, currentContainer),
        fallbackStart: rowVirtualizer.getVirtualItems()[0]?.start,
      });
    }
    const maxScroll = Math.max(
      0,
      currentContainer.scrollHeight - currentContainer.clientHeight
    );
    if (currentContainer.scrollTop < maxScroll - 1) {
      runProgrammaticScroll(() => {
        currentContainer.scrollTop = currentContainer.scrollHeight;
      });
    }
    lastScrollTopRef.current = currentContainer.scrollTop;
    lastScrollHeightRef.current = currentContainer.scrollHeight;
    if (
      remainingPasses > 0 &&
      (currentContainer.scrollHeight !== previousHeight ||
        !isConversationNearBottom(currentContainer))
    ) {
      scheduleTimelinePinSettle({
        ...params,
        remainingPasses: remainingPasses - 1,
      });
    }
  });
}

export function shouldUpdatePaintedWindowHeight(input: {
  current: number;
  next: number;
  totalSize: number;
  windowStart: number | undefined;
  scrollMargin: number;
}): boolean {
  if (Math.abs(input.current - input.next) <= 1) return false;
  const anchor = input.windowStart ?? input.scrollMargin;
  const shift = Math.max(0, anchor - input.scrollMargin);
  const nextOverhangs = shift + Math.max(0, input.next) > input.totalSize + 1;
  const prevOverhung = shift + Math.max(0, input.current) > input.totalSize + 1;
  return nextOverhangs || prevOverhung;
}

function applyTimelineQuoteJump(
  detail: ConversationScrollToQuoteDetail,
  params: {
    sessionId?: string | null;
    timelineItems: readonly ConversationTimelineItem[];
    containerRef: RefObject<HTMLDivElement | null>;
    scrollToTimelineIndexWithAlign: (
      index: number,
      align: 'start' | 'center' | 'end' | 'auto',
      shouldDetach?: boolean
    ) => void;
    pulseTimers: number[];
  }
): void {
  const {
    sessionId,
    timelineItems,
    containerRef,
    scrollToTimelineIndexWithAlign,
    pulseTimers,
  } = params;
  if (
    detail.conversationId &&
    sessionId &&
    detail.conversationId !== sessionId
  ) {
    return;
  }
  const needle = detail.snippet?.trim();
  let index = -1;
  if (detail.messageId) {
    const targetTurnPrefix = dimoTurnIdFromTimelineRowId(detail.messageId);
    index = timelineItems.findIndex(
      (item) =>
        (item.kind === 'message' &&
          (item.item.turn.id === detail.messageId ||
            item.item.key === detail.messageId ||
            (Boolean(targetTurnPrefix) &&
              dimoTurnIdFromTimelineRowId(item.item.turn.id) ===
                targetTurnPrefix))) ||
        (item.kind === 'side' && item.row.row_id === detail.messageId)
    );
  }
  if (index < 0 && detail.turnId) {
    index = timelineItems.findIndex(
      (item) =>
        item.kind === 'message' &&
        (item.item.turn.id === detail.turnId ||
          dimoTurnIdFromTimelineRowId(item.item.turn.id) === detail.turnId)
    );
  }
  if (index < 0 && detail.turnOrdinal != null) {
    let userOrdinal = 0;
    index = timelineItems.findIndex((item) => {
      if (item.kind !== 'message') return false;
      if (item.item.turn.role === 'user') {
        userOrdinal += 1;
      }
      return userOrdinal === detail.turnOrdinal;
    });
  }
  if (index < 0 && needle) {
    index = timelineItems.findIndex(
      (item) =>
        item.kind === 'message' && turnCopyText(item.item.turn).includes(needle)
    );
  }
  if (index >= 0) {
    scrollToTimelineIndexWithAlign(index, 'center', true);
  }
  const runPulse = () => {
    if (containerRef.current) {
      pulseQuoteTargetElement(containerRef.current, detail);
    }
  };
  runPulse();
  pulseTimers.push(window.setTimeout(runPulse, 140));
}

export interface TimelineExternalScrollEventsParams {
  sessionId?: string | null;
  timelineItems: readonly ConversationTimelineItem[];
  containerRef: RefObject<HTMLDivElement | null>;
  scrollToIndex: (index: number) => void;
  scrollToTimelineIndexWithAlign: (
    index: number,
    align: 'start' | 'center' | 'end' | 'auto',
    shouldDetach?: boolean
  ) => void;
}

export function useTimelineExternalScrollEvents({
  sessionId,
  timelineItems,
  containerRef,
  scrollToIndex,
  scrollToTimelineIndexWithAlign,
}: TimelineExternalScrollEventsParams): void {
  const timelineItemsRef = useRef(timelineItems);
  timelineItemsRef.current = timelineItems;
  const scrollToIndexRef = useRef(scrollToIndex);
  scrollToIndexRef.current = scrollToIndex;
  const scrollToAlignRef = useRef(scrollToTimelineIndexWithAlign);
  scrollToAlignRef.current = scrollToTimelineIndexWithAlign;
  const pulseTimersRef = useRef<number[]>([]);

  useEffect(() => {
    const onJump = (event: Event) => {
      const detail = (event as CustomEvent<ConversationScrollToTurnDetail>)
        .detail;
      if (!detail || detail.conversationId !== sessionId) return;
      const index = timelineItemsRef.current.findIndex((item) => {
        if (item.kind !== 'message' || item.item.turn.role !== 'user') {
          return false;
        }
        const turnId = item.item.turn.id;
        return (
          turnId === detail.turnId ||
          dimoTurnIdFromTimelineRowId(turnId) === detail.turnId
        );
      });
      if (index < 0) return;
      scrollToIndexRef.current(index);
    };
    window.addEventListener(CONVERSATION_SCROLL_TO_TURN_EVENT, onJump);
    return () => {
      window.removeEventListener(CONVERSATION_SCROLL_TO_TURN_EVENT, onJump);
    };
  }, [sessionId]);

  useEffect(() => {
    const onJumpToGoal = (event: Event) => {
      const detail = (event as CustomEvent<ConversationScrollToGoalDetail>)
        .detail;
      if (!detail || detail.conversationId !== sessionId) return;
      const items = timelineItemsRef.current;
      for (let i = items.length - 1; i >= 0; i -= 1) {
        const item = items[i];
        if (item?.kind !== 'message') continue;
        const hasGoalTool = item.item.turn.blocks.some(
          (block) => block.type === 'tool_use' && isGoalToolUse(block)
        );
        if (hasGoalTool) {
          scrollToIndexRef.current(i);
          return;
        }
      }
    };
    window.addEventListener(CONVERSATION_SCROLL_TO_GOAL_EVENT, onJumpToGoal);
    return () => {
      window.removeEventListener(
        CONVERSATION_SCROLL_TO_GOAL_EVENT,
        onJumpToGoal
      );
    };
  }, [sessionId]);

  useEffect(() => {
    const pulseTimers = pulseTimersRef.current;
    const onJumpToQuote = (event: Event) => {
      const detail = (event as CustomEvent<ConversationScrollToQuoteDetail>)
        .detail;
      if (!detail) return;
      applyTimelineQuoteJump(detail, {
        sessionId,
        timelineItems: timelineItemsRef.current,
        containerRef,
        scrollToTimelineIndexWithAlign: scrollToAlignRef.current,
        pulseTimers,
      });
    };
    window.addEventListener(CONVERSATION_SCROLL_TO_QUOTE_EVENT, onJumpToQuote);
    return () => {
      pulseTimers.splice(0).forEach((timerId) => window.clearTimeout(timerId));
      window.removeEventListener(
        CONVERSATION_SCROLL_TO_QUOTE_EVENT,
        onJumpToQuote
      );
    };
  }, [containerRef, sessionId]);

  const hasTimelineItems = timelineItems.length > 0;
  useEffect(() => {
    if (!hasTimelineItems) return;
    const pending = consumePendingConversationJump(sessionId);
    if (!pending) return;
    applyTimelineQuoteJump(pending, {
      sessionId,
      timelineItems: timelineItemsRef.current,
      containerRef,
      scrollToTimelineIndexWithAlign: scrollToAlignRef.current,
      pulseTimers: pulseTimersRef.current,
    });
  }, [containerRef, hasTimelineItems, sessionId]);
}

export interface TimelinePortalReattachParams {
  sessionId: string | null;
  containerRef: RefObject<HTMLDivElement | null>;
  hiddenScrollSnapshotRef: MutableRefObject<HiddenScrollSnapshot | null>;
  followTailRef: MutableRefObject<boolean>;
  restoreScrollPositionAfterReveal: () => boolean;
}

export function useTimelinePortalReattach({
  sessionId,
  containerRef,
  hiddenScrollSnapshotRef,
  followTailRef,
  restoreScrollPositionAfterReveal,
}: TimelinePortalReattachParams): void {
  useLayoutEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    const onReattached = (event: Event) => {
      event.preventDefault();
      const detail = (
        event as CustomEvent<ConversationPortalReattachedDetail | undefined>
      ).detail;
      const savedScrollTop = detail?.savedScrollTop;
      if (
        typeof savedScrollTop === 'number' &&
        savedScrollTop > 1 &&
        hiddenScrollSnapshotRef.current?.sessionId !== sessionId
      ) {
        hiddenScrollSnapshotRef.current = {
          sessionId,
          followTail: followTailRef.current,
          scrollTop: savedScrollTop,
        };
      }
      restoreScrollPositionAfterReveal();
    };
    container.addEventListener(
      CONVERSATION_PORTAL_REATTACHED_EVENT,
      onReattached
    );
    return () => {
      container.removeEventListener(
        CONVERSATION_PORTAL_REATTACHED_EVENT,
        onReattached
      );
    };
  }, [
    containerRef,
    followTailRef,
    hiddenScrollSnapshotRef,
    restoreScrollPositionAfterReveal,
    sessionId,
  ]);
}

export interface HiddenScrollSnapshot {
  sessionId: string | null;
  followTail: boolean;
  scrollTop: number;
}

export interface RestoreScrollAfterRevealParams {
  sessionId: string | null;
  containerRef: RefObject<HTMLDivElement | null>;
  virtualListRef: RefObject<HTMLDivElement | null>;
  hiddenScrollSnapshotRef: MutableRefObject<HiddenScrollSnapshot | null>;
  followTailRef: MutableRefObject<boolean>;
  lastScrollTopRef: MutableRefObject<number>;
  lastScrollHeightRef: MutableRefObject<number>;
  revealScrollRef: MutableRefObject<unknown>;
  isAtBottomRef: MutableRefObject<boolean>;
  virtualEntriesLengthRef: MutableRefObject<number>;
  pinnedSessionReadyRef: MutableRefObject<string | null>;
  tailRescuePassesRef: MutableRefObject<number>;
  tailRescueBudgetRef: MutableRefObject<number>;
  revealRestoreRafRef: MutableRefObject<number | null>;
  surfaceActiveRef: MutableRefObject<boolean>;
  setIsFollowingTail: (next: boolean) => void;
  onAtBottomChange?: (atBottom: boolean) => void;
  updateScrollMargin: () => void;
  cancelRevealRestoreRaf: () => void;
  pinToBottom: (behavior: ScrollBehavior) => void;
  runProgrammaticScroll: (fn: () => void) => void;
  resizeItem: (index: number, size: number) => void;
}

export function restoreTimelineScrollPositionAfterReveal(
  params: RestoreScrollAfterRevealParams
): boolean {
  const {
    sessionId,
    containerRef,
    virtualListRef,
    hiddenScrollSnapshotRef,
    followTailRef,
    lastScrollTopRef,
    lastScrollHeightRef,
    revealScrollRef,
    isAtBottomRef,
    virtualEntriesLengthRef,
    pinnedSessionReadyRef,
    tailRescuePassesRef,
    tailRescueBudgetRef,
    revealRestoreRafRef,
    surfaceActiveRef,
    setIsFollowingTail,
    onAtBottomChange,
    updateScrollMargin,
    cancelRevealRestoreRaf,
    pinToBottom,
    runProgrammaticScroll,
    resizeItem,
  } = params;
  const rowVirtualizer = { resizeItem };
  const container = containerRef.current;
  const list = virtualListRef.current;
  if (!container || container.clientHeight <= 0) return false;

  const snapshot =
    hiddenScrollSnapshotRef.current?.sessionId === sessionId
      ? hiddenScrollSnapshotRef.current
      : null;
  const shouldFollowTail = snapshot
    ? snapshot.followTail
    : followTailRef.current;
  const savedScrollTop = snapshot
    ? snapshot.scrollTop
    : lastScrollTopRef.current;
  hiddenScrollSnapshotRef.current = null;
  revealScrollRef.current = null;
  updateScrollMargin();

  if (shouldFollowTail) {
    followTailRef.current = true;
    setIsFollowingTail(true);
    isAtBottomRef.current = true;
    onAtBottomChange?.(true);
    if (virtualEntriesLengthRef.current > 0) {
      pinnedSessionReadyRef.current = sessionId;
    }
    tailRescuePassesRef.current = 0;
    tailRescueBudgetRef.current = 0;
    if (list) {
      remeasureMountedVirtualRows(list, rowVirtualizer.resizeItem);
    }
    pinToBottom('auto');
    if (typeof requestAnimationFrame === 'function') {
      cancelRevealRestoreRaf();
      revealRestoreRafRef.current = requestAnimationFrame(() => {
        revealRestoreRafRef.current = null;
        const current = containerRef.current;
        const currentList = virtualListRef.current;
        if (
          !current ||
          !currentList ||
          !surfaceActiveRef.current ||
          current.clientHeight <= 0 ||
          !followTailRef.current
        ) {
          return;
        }
        remeasureMountedVirtualRows(currentList, rowVirtualizer.resizeItem);
        pinToBottom('auto');
      });
    }
    return true;
  }

  // Chromium resets scrollTop to 0 when a kept-alive panel is detached from
  // the document (`removeChild` in Dockview `onlyWhenVisible`) or hidden via
  // `display: none`. Restore the reader's saved offset when revealed again.
  if (
    savedScrollTop > 1 &&
    Math.abs(container.scrollTop - savedScrollTop) > 1
  ) {
    const applySavedTop = (targetContainer: HTMLDivElement) => {
      const maxScroll = Math.max(
        0,
        targetContainer.scrollHeight - targetContainer.clientHeight
      );
      const targetTop = Math.min(savedScrollTop, maxScroll);
      if (Math.abs(targetContainer.scrollTop - targetTop) > 1) {
        runProgrammaticScroll(() => {
          targetContainer.scrollTop = targetTop;
        });
      }
      lastScrollTopRef.current = targetContainer.scrollTop;
      lastScrollHeightRef.current = targetContainer.scrollHeight;
    };
    if (list) {
      remeasureMountedVirtualRows(list, rowVirtualizer.resizeItem);
    }
    applySavedTop(container);
    if (typeof requestAnimationFrame === 'function') {
      cancelRevealRestoreRaf();
      revealRestoreRafRef.current = requestAnimationFrame(() => {
        revealRestoreRafRef.current = null;
        const current = containerRef.current;
        if (
          !current ||
          !surfaceActiveRef.current ||
          current.clientHeight <= 0 ||
          followTailRef.current
        ) {
          return;
        }
        applySavedTop(current);
      });
    }
  }
  return true;
}

export type UseTimelineScrollControllerProps = {
  ref: ForwardedRef<VirtualizedListRef>;
  panelRef: RefObject<HTMLDivElement | null>;
  sessionId: string | null;
  timeline: ConversationTimelineTurn[];
  timelineItems: ConversationTimelineItem[];
  navEntries: ConversationMessageNavEntry[];
  sideRowsLength: number;
  hasEarlier: boolean;
  loadOlder: () => Promise<void>;
  olderTurnsPrependEpoch: number;
  collapseProcess: boolean;
  hideThinking: boolean;
  contextCompactByRowKey: Map<string, ContextCompactPresentation | null>;
  scrollBehavior: ScrollBehavior;
  onAtBottomChange?: (isAtBottom: boolean) => void;
  surfaceActive?: boolean;
  isLoadingSkeleton?: boolean;
};

export type TimelineRemeasureSnapshot = {
  sessionId: string | null;
  entryCount: number;
  virtualStartIndex: number;
  virtualEndIndex: number;
  virtualStartOffset: number | undefined;
  scrollMargin: number;
  firstEntryKey: string | null;
  lastEntryKey: string | null;
  expandableRevision: number;
  scopedProcessExpandableSignature: string;
  olderTurnsPrependEpoch: number;
  revealEpoch: number;
  collapseProcess: boolean;
  hideThinking: boolean;
  winHeight: number;
  tailHeight: number;
};

export function isTailOnlyStreamingRemeasure(
  prev: TimelineRemeasureSnapshot | null,
  next: TimelineRemeasureSnapshot
): boolean {
  if (prev === null || next.entryCount <= 0) {
    return false;
  }
  const lastIndex = next.entryCount - 1;
  return (
    next.virtualEndIndex === lastIndex &&
    prev.sessionId === next.sessionId &&
    prev.entryCount === next.entryCount &&
    prev.virtualStartIndex === next.virtualStartIndex &&
    prev.virtualEndIndex === next.virtualEndIndex &&
    prev.virtualStartOffset === next.virtualStartOffset &&
    prev.scrollMargin === next.scrollMargin &&
    prev.firstEntryKey === next.firstEntryKey &&
    prev.lastEntryKey === next.lastEntryKey &&
    prev.expandableRevision === next.expandableRevision &&
    prev.scopedProcessExpandableSignature ===
      next.scopedProcessExpandableSignature &&
    prev.olderTurnsPrependEpoch === next.olderTurnsPrependEpoch &&
    prev.revealEpoch === next.revealEpoch &&
    prev.collapseProcess === next.collapseProcess &&
    prev.hideThinking === next.hideThinking
  );
}

export function remeasureVirtualRowsForUpdate(
  list: HTMLElement,
  resizeItem: (index: number, size: number) => void,
  prev: TimelineRemeasureSnapshot | null,
  next: TimelineRemeasureSnapshot
): number {
  const lastIndex = next.entryCount - 1;
  const tailNode =
    next.entryCount > 0
      ? list.querySelector<HTMLElement>(
          `:scope > [data-index="${lastIndex}"], :scope > * > [data-index="${lastIndex}"]`
        )
      : null;
  const tailHeight = tailNode ? tailNode.offsetHeight : 0;
  if (
    tailNode &&
    prev !== null &&
    isTailOnlyStreamingRemeasure(prev, next) &&
    prev.tailHeight > 1 &&
    prev.winHeight > 0 &&
    next.winHeight > 0
  ) {
    const winDelta = next.winHeight - prev.winHeight;
    const tailDelta = tailHeight - prev.tailHeight;
    // Only skip full remeasure when the entire window height delta is explained
    // by the tail row; any non-tail row growth/shrink falls through to full remeasure.
    if (Math.abs(winDelta - tailDelta) <= 1) {
      if (tailHeight > 1) {
        resizeItem(lastIndex, tailHeight);
      }
      return tailHeight;
    }
  }
  remeasureMountedVirtualRows(list, resizeItem);
  return tailHeight;
}

export function useTimelineTailRescue(params: {
  containerRef: RefObject<HTMLDivElement | null>;
  virtualListRef: RefObject<HTMLDivElement | null>;
  surfaceActiveRef: MutableRefObject<boolean>;
  followTailRef: MutableRefObject<boolean>;
  tailRescuePassesRef: MutableRefObject<number>;
  tailRescueBudgetRef: MutableRefObject<number>;
  lastMeasuredWindowHeightRef: MutableRefObject<number>;
  paintedWindowHeight: number;
  virtualEntryCount: number;
  virtualRows: ReadonlyArray<{ index: number }>;
  rowVirtualizer: Virtualizer<HTMLDivElement, HTMLDivElement>;
  pinToBottom: (behavior: ScrollBehavior) => void;
}) {
  const {
    containerRef,
    virtualListRef,
    surfaceActiveRef,
    followTailRef,
    tailRescuePassesRef,
    tailRescueBudgetRef,
    lastMeasuredWindowHeightRef,
    paintedWindowHeight,
    virtualEntryCount,
    virtualRows,
    rowVirtualizer,
    pinToBottom,
  } = params;
  const tailRescueItemCountRef = useRef(0);
  const tailRescueWindowHeightRef = useRef(0);

  useLayoutEffect(() => {
    if (tailRescueItemCountRef.current !== virtualEntryCount) {
      tailRescueItemCountRef.current = virtualEntryCount;
      tailRescuePassesRef.current = 0;
      tailRescueBudgetRef.current = 0;
    }
    const effectiveWindowHeight = Math.max(
      paintedWindowHeight,
      lastMeasuredWindowHeightRef.current
    );
    if (effectiveWindowHeight > tailRescueWindowHeightRef.current + 1) {
      tailRescueWindowHeightRef.current = effectiveWindowHeight;
      tailRescuePassesRef.current = 0;
    }
    const container = containerRef.current;
    if (!container || !surfaceActiveRef.current || !container.isConnected) {
      return;
    }
    const needsRescue = conversationTailNeedsRescue({
      attached: followTailRef.current,
      viewportHeight: container.clientHeight,
      itemCount: virtualEntryCount,
      visibleIndexes: virtualRows.map((row) => row.index),
    });
    if (
      !needsRescue ||
      tailRescuePassesRef.current >= CONVERSATION_TAIL_RESCUE_PASSES ||
      tailRescueBudgetRef.current >= CONVERSATION_TAIL_RESCUE_PASSES * 3
    ) {
      return;
    }
    tailRescuePassesRef.current += 1;
    tailRescueBudgetRef.current += 1;
    const list = virtualListRef.current;
    if (list) {
      remeasureMountedVirtualRows(list, rowVirtualizer.resizeItem);
    }
    pinToBottom('auto');
  }, [
    containerRef,
    followTailRef,
    lastMeasuredWindowHeightRef,
    paintedWindowHeight,
    pinToBottom,
    rowVirtualizer,
    surfaceActiveRef,
    tailRescueBudgetRef,
    tailRescuePassesRef,
    virtualEntryCount,
    virtualListRef,
    virtualRows,
  ]);
}

export function useTimelineImperativeHandle(params: {
  ref: ForwardedRef<VirtualizedListRef>;
  containerRef: RefObject<HTMLDivElement | null>;
  rowVirtualizer: Virtualizer<HTMLDivElement, HTMLDivElement>;
  scrollBehavior: ScrollBehavior;
  userMessageIndexes: number[];
  scrollToBottom: (behavior: ScrollBehavior) => void;
  scrollToTimelineIndexWithAlign: (
    index: number,
    align: 'start' | 'center' | 'end' | 'auto',
    shouldDetach?: boolean
  ) => void;
  detachFromBottom: () => void;
  jumpToVirtualIndex: (
    index: number,
    align: 'start' | 'center' | 'end' | 'auto'
  ) => void;
}) {
  const {
    ref,
    containerRef,
    rowVirtualizer,
    scrollBehavior,
    userMessageIndexes,
    scrollToBottom,
    scrollToTimelineIndexWithAlign,
    detachFromBottom,
    jumpToVirtualIndex,
  } = params;
  useImperativeHandle(
    ref,
    () => ({
      scrollToBottom(behavior?: ScrollBehavior) {
        scrollToBottom(behavior ?? scrollBehavior);
      },
      scrollToIndex(index, options) {
        const shouldDetach = (options?.behavior ?? scrollBehavior) === 'smooth';
        scrollToTimelineIndexWithAlign(
          index,
          options?.align ?? 'center',
          shouldDetach
        );
      },
      scrollToPreviousUserMessage() {
        const container = containerRef.current;
        if (!container) return;
        const anchor = findViewportAnchorVirtualIndex(
          rowVirtualizer.getVirtualItems(),
          container.scrollTop,
          container.clientHeight
        );
        const target = findPreviousUserMessageVirtualIndex(
          userMessageIndexes,
          anchor
        );
        if (target === null) return;
        detachFromBottom();
        jumpToVirtualIndex(target, 'center');
      },
    }),
    [
      containerRef,
      detachFromBottom,
      jumpToVirtualIndex,
      rowVirtualizer,
      scrollBehavior,
      scrollToBottom,
      scrollToTimelineIndexWithAlign,
      userMessageIndexes,
    ]
  );
}
