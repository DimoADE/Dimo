import {
  estimateVirtualEntrySize,
  remeasureVirtualRowsForUpdate,
  restoreTimelineScrollPositionAfterReveal,
  scheduleTimelinePinSettle,
  shouldUpdatePaintedWindowHeight,
  syncVirtualListGeometryNow,
  syncVirtualWindowGeometryBeforePaint,
  useTimelineExternalScrollEvents,
  useTimelinePortalReattach,
  type TimelineRemeasureSnapshot,
  type UseTimelineScrollControllerProps,
} from './timelineScrollHelpers';
import {
  useCallback,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type UIEvent,
} from 'react';
import { elementScroll, useVirtualizer } from '@tanstack/react-virtual';
import { computeAnchoredTimelineStartIndex } from '@/features/conversation/timelinePaging';
import { findInConversationTimeline } from '@/lib/conversationFind';
import { bindConversationSummaryMarquee } from '@/components/logs/conversationSummaryMarquee';
import { buildTimelineVirtualEntries } from '@/components/logs/assistantVirtualSlices';

import {
  CONVERSATION_OPEN_SETTLE_PASSES,
  CONVERSATION_TAIL_RESCUE_PASSES,
  USER_MESSAGE_SCROLL_INSET_PX,
  cancelVirtualizerFollowScroll,
  captureTimelineReadingAnchor,
  conversationFollowIntent,
  conversationTailFollowAction,
  conversationTailNeedsRescue,
  findPreviousUserMessageVirtualIndex,
  findViewportAnchorVirtualIndex,
  isConversationNearBottom,
  isVirtualizerJumpActive,
  measureScrollMargin,
  measureUnscaledBlockHeight,
  remeasureMountedVirtualRows,
  resolveAnchoredPrependScrollTop,
  observeUnscaledElementRect,
  scheduleMeasuredScrollToIndex,
  scrollTopAfterPrepend,
  scrollTopToRevealVirtualWindow,
  virtualListHeightPx,
  type TimelineReadingAnchor,
} from '@/components/logs/VirtualizedList';
import {
  getExpandableRevision,
  isExpandableOpen,
  useScopedProcessExpandableSignature,
} from '@/stores/useExpandableStore';
import { findActiveConversationMessageNavEntry } from './thread/messageNavEntries';
import {
  shouldLoadOlderTimelinePage,
  timelineItemAsMessage,
} from './timelineMemoHelpers';

const OVERSCAN = 10;
const ANCHOR_RESTORE_MAX_FRAMES = 45;
const ANCHOR_RESTORE_STABLE_FRAMES = 3;

export function useTimelineScrollController({
  ref,
  panelRef,
  sessionId,
  timeline,
  timelineItems,
  navEntries,
  sideRowsLength,
  hasEarlier,
  loadOlder,
  olderTurnsPrependEpoch,
  collapseProcess,
  hideThinking,
  contextCompactByRowKey,
  scrollBehavior,
  onAtBottomChange,
  surfaceActive = true,
  isLoadingSkeleton = false,
}: UseTimelineScrollControllerProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const virtualListRef = useRef<HTMLDivElement | null>(null);
  const virtualWindowRef = useRef<HTMLDivElement | null>(null);
  const [scrollMargin, setScrollMargin] = useState(0);
  const scrollMarginRef = useRef(0);
  const [activeIndex, setActiveIndex] = useState<number | null>(null);
  const isAtBottomRef = useRef(true);
  const openSettlePassesRef = useRef(CONVERSATION_OPEN_SETTLE_PASSES);
  const [, setIsFollowingTail] = useState(true);
  const followTailRef = useRef(true);
  const lastScrollTopRef = useRef(0);
  const lastScrollHeightRef = useRef(0);
  const surfaceActiveRef = useRef(surfaceActive);
  const previousSurfaceActiveRef = useRef(surfaceActive);
  const observedViewportHeightRef = useRef(0);
  const hiddenScrollSnapshotRef = useRef<{
    sessionId: string | null;
    followTail: boolean;
    scrollTop: number;
  } | null>(null);
  const tailRescuePassesRef = useRef(0);
  const tailRescueBudgetRef = useRef(0);
  const tailRescueItemCountRef = useRef(0);
  const tailRescueWindowHeightRef = useRef(0);
  const rowsRemeasuredThisFrameRef = useRef(false);
  const rowsRemeasureResetRafRef = useRef<number | null>(null);
  const lastMeasuredWindowHeightRef = useRef(0);
  const lastMeasuredWindowStartRef = useRef<number | undefined>(undefined);
  const prevRemeasureSnapshotRef = useRef<TimelineRemeasureSnapshot | null>(
    null
  );
  const revealScrollRef = useRef<number | null>(null);
  const revealRestoreRafRef = useRef<number | null>(null);
  const pinToBottomRafRef = useRef<number | null>(null);
  const programmaticScrollDepthRef = useRef(0);
  const smoothFollowRef = useRef(false);
  const seenExpansionRef = useRef<number | null>(null);
  const expansionInViewExpiresAtRef = useRef(0);
  const activeExpansionRowRef = useRef<{
    index: number;
    expiresAt: number;
  } | null>(null);

  const sessionPinRef = useRef<string | null>(null);
  const pinnedSessionReadyRef = useRef<string | null>(null);
  const anchoredTimelineStartRef = useRef<{
    sessionId: string | null;
    index: number | null;
  }>({ sessionId: null, index: null });
  const previousPrependEpochRef = useRef(0);
  const readingAnchorRef = useRef<TimelineReadingAnchor | null>(null);
  const previousTotalSizeRef = useRef(0);
  const cancelAnchorRestoreRef = useRef<(() => void) | null>(null);
  const pendingJumpTimelineIndexRef = useRef<{
    index: number;
    align: 'start' | 'center' | 'end' | 'auto';
  } | null>(null);
  const cancelJumpRef = useRef<(() => void) | null>(null);
  const skipNextPrependAdjustRef = useRef(false);
  const [visibleTailSession, setVisibleTailSession] = useState<{
    sessionId: string | null;
    count: number;
    revealEpoch: number;
  }>(() => ({
    sessionId,
    count: 24,
    revealEpoch: 0,
  }));

  const effectiveVisibleTailCount =
    visibleTailSession.sessionId === sessionId ? visibleTailSession.count : 24;
  const effectiveRevealEpoch =
    visibleTailSession.sessionId === sessionId
      ? visibleTailSession.revealEpoch
      : 0;
  const effectiveFollowTail =
    anchoredTimelineStartRef.current.sessionId !== sessionId
      ? true
      : followTailRef.current;
  const priorAnchoredStartIndex =
    anchoredTimelineStartRef.current.sessionId === sessionId
      ? anchoredTimelineStartRef.current.index
      : null;
  const inFlightTimelineIndex = useMemo(() => {
    for (let index = timelineItems.length - 1; index >= 0; index -= 1) {
      const item = timelineItems[index];
      if (item?.kind !== 'message') continue;
      if (item.item.phase === 'streaming' || item.item.phase === 'optimistic') {
        return index;
      }
    }
    return null;
  }, [timelineItems]);
  const visibleTimelineStartIndex = computeAnchoredTimelineStartIndex({
    totalItems: timelineItems.length,
    visibleTailCount: effectiveVisibleTailCount,
    followTail: effectiveFollowTail,
    anchoredStartIndex: priorAnchoredStartIndex,
    requiredIndex: effectiveFollowTail ? inFlightTimelineIndex : null,
  });
  anchoredTimelineStartRef.current = {
    sessionId,
    index: visibleTimelineStartIndex,
  };
  const hasHiddenEarlierItems = visibleTimelineStartIndex > 0;
  const visibleTimelineItems = useMemo(
    () =>
      visibleTimelineStartIndex > 0
        ? timelineItems.slice(visibleTimelineStartIndex)
        : timelineItems,
    [timelineItems, visibleTimelineStartIndex]
  );

  // Only `process:*` fold keys belonging to this conversation's turns alter
  // virtual row slicing; scoping prevents sibling canvas nodes from re-slicing
  // or firing scroll effects when another conversation toggles a fold.
  const visibleAssistantTurnIds = useMemo(() => {
    const ids = new Set<string>();
    for (const item of visibleTimelineItems) {
      if (item.kind === 'message' && item.item.turn.role === 'assistant') {
        ids.add(item.item.turn.id);
      }
    }
    return ids;
  }, [visibleTimelineItems]);
  const scopedProcessExpandableSignature = useScopedProcessExpandableSignature(
    visibleAssistantTurnIds
  );
  const virtualEntries = useMemo(() => {
    void scopedProcessExpandableSignature;
    return buildTimelineVirtualEntries({
      items: visibleTimelineItems,
      collapseProcess,
      hideThinking,
      processExpanded: (turnId, foldStartIndex) =>
        isExpandableOpen(`process:${turnId}:${foldStartIndex}`),
      isContextCompact: (rowKey) => contextCompactByRowKey.has(rowKey),
    });
  }, [
    collapseProcess,
    contextCompactByRowKey,
    hideThinking,
    scopedProcessExpandableSignature,
    visibleTimelineItems,
  ]);

  const userMessageIndexes = useMemo(
    () =>
      virtualEntries.flatMap((entry, index) => {
        const item = visibleTimelineItems[entry.timelineIndex];
        return timelineItemAsMessage(item)?.turn.role === 'user' ? [index] : [];
      }),
    [visibleTimelineItems, virtualEntries]
  );
  const activeNavEntry = useMemo(
    () => findActiveConversationMessageNavEntry(navEntries, activeIndex),
    [activeIndex, navEntries]
  );

  const runProgrammaticScroll = useCallback((action: () => void) => {
    programmaticScrollDepthRef.current += 1;
    try {
      action();
    } finally {
      const release = () => {
        programmaticScrollDepthRef.current = Math.max(
          0,
          programmaticScrollDepthRef.current - 1
        );
      };
      if (typeof requestAnimationFrame === 'function') {
        requestAnimationFrame(() => {
          queueMicrotask(release);
        });
      } else {
        queueMicrotask(release);
      }
    }
  }, []);

  const [paintedWindowHeight, setPaintedWindowHeight] = useState(0);
  const rowVirtualizer = useVirtualizer<HTMLDivElement, HTMLDivElement>({
    count: virtualEntries.length,
    getScrollElement: () => containerRef.current,
    estimateSize: (index) =>
      estimateVirtualEntrySize(virtualEntries[index], visibleTimelineItems),
    getItemKey: (index) => virtualEntries[index]?.key ?? index,
    overscan: OVERSCAN,
    scrollMargin,
    scrollPaddingStart: USER_MESSAGE_SCROLL_INSET_PX,
    observeElementRect: observeUnscaledElementRect,
    measureElement: measureUnscaledBlockHeight,
    scrollToFn: (offset, options, instance) => {
      runProgrammaticScroll(() => {
        elementScroll(offset, options, instance);
      });
      const container = containerRef.current;
      if (container) {
        lastScrollTopRef.current = container.scrollTop;
        lastScrollHeightRef.current = container.scrollHeight;
      }
    },
  });
  const virtualRows = rowVirtualizer.getVirtualItems();
  const totalSize = rowVirtualizer.getTotalSize();
  const currentVirtualStart = virtualRows[0]?.start;
  const effectivePaintedWindowHeight =
    lastMeasuredWindowStartRef.current === currentVirtualStart
      ? paintedWindowHeight
      : 0;
  const listHeight = virtualListHeightPx({
    totalSize,
    windowStart: currentVirtualStart,
    scrollMargin,
    windowHeight: effectivePaintedWindowHeight,
  });

  const cancelAnchorRestore = useCallback(() => {
    cancelAnchorRestoreRef.current?.();
    cancelAnchorRestoreRef.current = null;
  }, []);

  const cancelPinToBottomRaf = useCallback(() => {
    if (
      pinToBottomRafRef.current !== null &&
      typeof cancelAnimationFrame === 'function'
    ) {
      cancelAnimationFrame(pinToBottomRafRef.current);
      pinToBottomRafRef.current = null;
    }
  }, []);

  const cancelRevealRestoreRaf = useCallback(() => {
    if (
      revealRestoreRafRef.current !== null &&
      typeof cancelAnimationFrame === 'function'
    ) {
      cancelAnimationFrame(revealRestoreRafRef.current);
      revealRestoreRafRef.current = null;
    }
  }, []);

  useLayoutEffect(() => {
    rowVirtualizer.shouldAdjustScrollPositionOnItemSizeChange = (
      item,
      delta,
      instance
    ) => {
      if (followTailRef.current) return false;
      const container = containerRef.current;
      if (delta > 0 && container && isConversationNearBottom(container)) {
        return false;
      }
      const activeExpansion = activeExpansionRowRef.current;
      if (activeExpansion) {
        if (Date.now() <= activeExpansion.expiresAt) {
          if (item.index === activeExpansion.index) {
            return false;
          }
        } else {
          activeExpansionRowRef.current = null;
        }
      }
      return item.start < (instance.scrollOffset ?? 0);
    };
  }, [rowVirtualizer]);

  useLayoutEffect(
    () => () => {
      cancelAnchorRestore();
      cancelPinToBottomRaf();
      cancelRevealRestoreRaf();
      if (
        rowsRemeasureResetRafRef.current !== null &&
        typeof cancelAnimationFrame === 'function'
      ) {
        cancelAnimationFrame(rowsRemeasureResetRafRef.current);
        rowsRemeasureResetRafRef.current = null;
      }
      rowsRemeasuredThisFrameRef.current = false;
    },
    [
      cancelAnchorRestore,
      cancelPinToBottomRaf,
      cancelRevealRestoreRaf,
      sessionId,
    ]
  );

  const cancelPendingJump = useCallback(() => {
    cancelAnchorRestore();
    cancelRevealRestoreRaf();
    cancelJumpRef.current?.();
    cancelJumpRef.current = null;
    pendingJumpTimelineIndexRef.current = null;
    cancelVirtualizerFollowScroll(rowVirtualizer);
  }, [cancelAnchorRestore, cancelRevealRestoreRaf, rowVirtualizer]);

  useEffect(() => () => cancelPendingJump(), [cancelPendingJump]);

  const virtualEntriesLengthRef = useRef(virtualEntries.length);
  virtualEntriesLengthRef.current = virtualEntries.length;

  const jumpToVirtualIndex = useCallback(
    (index: number, align: 'start' | 'center' | 'end' | 'auto' = 'start') => {
      if (index < 0 || index >= virtualEntriesLengthRef.current) return;
      cancelAnchorRestore();
      readingAnchorRef.current = null;
      cancelJumpRef.current?.();
      cancelJumpRef.current = null;
      let pass = 0;
      const jump = (targetIndex: number) => {
        const currentPass = pass;
        pass += 1;
        if (currentPass > 0) {
          const list = virtualListRef.current;
          if (list) {
            remeasureMountedVirtualRows(list, rowVirtualizer.resizeItem);
          }
        }
        // Flush pendingMeasuredCacheIndexes into measurementsCache before
        // scrollToIndex reads the target offset; staying on scrollToIndex keeps
        // scrollState.index set so TanStack reconcileScroll converges as newly
        // mounted rows settle.
        rowVirtualizer.getTotalSize();
        rowVirtualizer.scrollToIndex(targetIndex, {
          align,
          behavior: 'auto',
        });
      };
      cancelJumpRef.current = scheduleMeasuredScrollToIndex(jump, index);
    },
    [cancelAnchorRestore, rowVirtualizer]
  );

  const hasEarlierTimeline = hasHiddenEarlierItems || hasEarlier;
  const captureReadingAnchor = useCallback(() => {
    const container = containerRef.current;
    const list = virtualListRef.current;
    if (!container || !list) return;
    readingAnchorRef.current = captureTimelineReadingAnchor({
      items: rowVirtualizer.getVirtualItems(),
      scrollTop: container.scrollTop,
      scrollMarginDelta:
        measureScrollMargin(list, container) -
        rowVirtualizer.options.scrollMargin,
    });
  }, [rowVirtualizer]);

  const loadEarlierTimeline = useCallback(() => {
    cancelAnchorRestore();
    captureReadingAnchor();
    if (hasHiddenEarlierItems) {
      setVisibleTailSession((current) => {
        const baseCount = current.sessionId === sessionId ? current.count : 24;
        const currentlyVisibleCount = Math.max(
          baseCount,
          timelineItems.length - visibleTimelineStartIndex
        );
        const baseEpoch =
          current.sessionId === sessionId ? current.revealEpoch : 0;
        return {
          sessionId,
          count: Math.min(timelineItems.length, currentlyVisibleCount + 24),
          revealEpoch: baseEpoch + 1,
        };
      });
      return;
    }
    setVisibleTailSession((current) => {
      const baseEpoch =
        current.sessionId === sessionId ? current.revealEpoch : 0;
      return {
        sessionId,
        count: timelineItems.length + 24,
        revealEpoch: baseEpoch,
      };
    });
    void loadOlder();
  }, [
    cancelAnchorRestore,
    captureReadingAnchor,
    hasHiddenEarlierItems,
    loadOlder,
    sessionId,
    timelineItems.length,
    visibleTimelineStartIndex,
  ]);

  const [findOpen, setFindOpen] = useState(false);
  const [findQuery, setFindQuery] = useState('');
  const [findMatchIndex, setFindMatchIndex] = useState(0);
  const findMatches = useMemo(
    () => (findOpen ? findInConversationTimeline(timeline, findQuery) : []),
    [findOpen, findQuery, timeline]
  );
  const safeFindMatchIndex =
    findMatches.length > 0
      ? Math.min(findMatchIndex, findMatches.length - 1)
      : 0;
  const currentFindMatch = findMatches[safeFindMatchIndex] ?? null;

  const detachFromBottom = useCallback(() => {
    cancelPendingJump();
    cancelPinToBottomRaf();
    const container = containerRef.current;
    if (container && smoothFollowRef.current) {
      smoothFollowRef.current = false;
      runProgrammaticScroll(() => {
        container.scrollTo({ top: container.scrollTop, behavior: 'auto' });
      });
    }
    followTailRef.current = false;
    setIsFollowingTail(false);
    openSettlePassesRef.current = 0;
    if (!isAtBottomRef.current) return;
    isAtBottomRef.current = false;
    onAtBottomChange?.(false);
  }, [
    cancelPendingJump,
    cancelPinToBottomRaf,
    onAtBottomChange,
    runProgrammaticScroll,
  ]);

  const handleJumpToVirtualIndex = useCallback(
    (targetIndex: number) => {
      detachFromBottom();
      jumpToVirtualIndex(targetIndex, 'center');
    },
    [detachFromBottom, jumpToVirtualIndex]
  );

  const scrollToTimelineIndexWithAlign = useCallback(
    (
      index: number,
      align: 'start' | 'center' | 'end' | 'auto' = 'start',
      shouldDetach = true
    ) => {
      if (index < 0 || index >= timelineItems.length) return;
      if (shouldDetach) {
        detachFromBottom();
      }
      if (index < visibleTimelineStartIndex) {
        cancelAnchorRestore();
        readingAnchorRef.current = null;
        pendingJumpTimelineIndexRef.current = { index, align };
        skipNextPrependAdjustRef.current = true;
        setVisibleTailSession((current) => {
          const baseEpoch =
            current.sessionId === sessionId ? current.revealEpoch : 0;
          return {
            sessionId,
            count: Math.min(
              timelineItems.length,
              timelineItems.length - index + 24
            ),
            revealEpoch: baseEpoch + 1,
          };
        });
        return;
      }
      const localIndex = index - visibleTimelineStartIndex;
      const virtualIndex = virtualEntries.findIndex(
        (entry) => entry.timelineIndex === localIndex
      );
      if (virtualIndex < 0) return;
      jumpToVirtualIndex(virtualIndex, align);
    },
    [
      cancelAnchorRestore,
      detachFromBottom,
      jumpToVirtualIndex,
      sessionId,
      timelineItems.length,
      virtualEntries,
      visibleTimelineStartIndex,
    ]
  );

  const scrollToFindMatch = useCallback(
    (matchIndex: number) => {
      const match = findMatches[matchIndex];
      if (!match) return;
      const key = timeline[match.rowIndex]?.key;
      if (!key) return;
      const targetTimelineIndex = timelineItems.findIndex(
        (item) => item.kind === 'message' && item.item.key === key
      );
      if (targetTimelineIndex < 0) return;
      scrollToTimelineIndexWithAlign(targetTimelineIndex, 'center', true);
    },
    [findMatches, scrollToTimelineIndexWithAlign, timeline, timelineItems]
  );

  const goToFindMatch = useCallback(
    (direction: 1 | -1) => {
      if (findMatches.length === 0) return;
      setFindMatchIndex((current) => {
        const clamped = Math.min(current, findMatches.length - 1);
        const next =
          (clamped + direction + findMatches.length) % findMatches.length;
        queueMicrotask(() => scrollToFindMatch(next));
        return next;
      });
    },
    [findMatches.length, scrollToFindMatch]
  );

  useEffect(() => {
    setFindMatchIndex(0);
  }, [findQuery]);

  useEffect(() => {
    cancelPendingJump();
    hiddenScrollSnapshotRef.current = null;
    setFindOpen(false);
    setFindQuery('');
    setFindMatchIndex(0);
    followTailRef.current = true;
    setIsFollowingTail(true);
    skipNextPrependAdjustRef.current = false;
  }, [cancelPendingJump, sessionId]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const isFind =
        (event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'f';
      if (!isFind) return;
      const panel = panelRef.current;
      if (!panel?.contains(document.activeElement)) return;
      event.preventDefault();
      setFindOpen(true);
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [panelRef]);

  const updateAtBottomState = useCallback(
    (trustedUserScroll: boolean) => {
      if (!followTailRef.current || !trustedUserScroll) return;
      if (openSettlePassesRef.current > 0) return;
      const container = containerRef.current;
      if (!container) return;
      const next = isConversationNearBottom(container);
      if (isAtBottomRef.current === next) return;
      isAtBottomRef.current = next;
      onAtBottomChange?.(next);
    },
    [onAtBottomChange]
  );

  const updateActiveIndex = useCallback(() => {
    const container = containerRef.current;
    if (!container) return;
    const anchor = findViewportAnchorVirtualIndex(
      rowVirtualizer.getVirtualItems(),
      container.scrollTop,
      container.clientHeight
    );
    const localTimelineIndex =
      anchor == null ? null : (virtualEntries[anchor]?.timelineIndex ?? null);
    const next =
      localTimelineIndex == null
        ? null
        : localTimelineIndex + visibleTimelineStartIndex;
    setActiveIndex((current) => (current === next ? current : next));
  }, [rowVirtualizer, virtualEntries, visibleTimelineStartIndex]);

  const pinToBottom = useCallback(
    (behavior: ScrollBehavior) => {
      const container = containerRef.current;
      if (!container) return;
      smoothFollowRef.current = behavior === 'smooth';
      cancelVirtualizerFollowScroll(rowVirtualizer);
      cancelPinToBottomRaf();
      runProgrammaticScroll(() => {
        if (behavior === 'smooth') {
          container.scrollTo({ top: container.scrollHeight, behavior });
        } else {
          container.scrollTop = container.scrollHeight;
        }
      });
      lastScrollTopRef.current = container.scrollTop;
      lastScrollHeightRef.current = container.scrollHeight;
      if (
        behavior !== 'smooth' &&
        typeof requestAnimationFrame === 'function'
      ) {
        scheduleTimelinePinSettle({
          remainingPasses: 2,
          containerRef, virtualListRef, virtualWindowRef, followTailRef,
          lastScrollTopRef, lastScrollHeightRef, pinToBottomRafRef,
          rowVirtualizer, runProgrammaticScroll,
        });
      }
    },
    [cancelPinToBottomRaf, rowVirtualizer, runProgrammaticScroll]
  );

  const scrollToBottom = useCallback(
    (behavior: ScrollBehavior) => {
      cancelPendingJump();
      followTailRef.current = true;
      setIsFollowingTail(true);
      openSettlePassesRef.current = 0;
      isAtBottomRef.current = true;
      onAtBottomChange?.(true);
      pinToBottom(behavior);
    },
    [cancelPendingJump, onAtBottomChange, pinToBottom]
  );

  const handleScroll = useCallback(
    (event: UIEvent<HTMLDivElement>) => {
      const container = containerRef.current;
      if (!container) return;
      if (!surfaceActiveRef.current || !container.isConnected) return;
      const previous = lastScrollTopRef.current;
      const scrollTop = container.scrollTop;
      const previousHeight = lastScrollHeightRef.current;
      const scrollHeight = container.scrollHeight;
      lastScrollTopRef.current = scrollTop;
      lastScrollHeightRef.current = scrollHeight;
      const trustedUserScroll =
        event.nativeEvent.isTrusted && programmaticScrollDepthRef.current === 0;
      if (trustedUserScroll) {
        cancelRevealRestoreRaf();
      }
      if (readingAnchorRef.current && trustedUserScroll) {
        captureReadingAnchor();
      }
      const intent = conversationFollowIntent({
        trustedUserScroll,
        previousScrollTop: previous,
        scrollTop,
        nearBottom: isConversationNearBottom(container),
        attached: followTailRef.current,
        viewportHeight: container.clientHeight,
        previousScrollHeight: previousHeight,
        scrollHeight,
      });
      if (intent === 'detach') {
        detachFromBottom();
      } else if (intent === 'attach') {
        cancelAnchorRestore();
        readingAnchorRef.current = null;
        followTailRef.current = true;
        setIsFollowingTail(true);
        isAtBottomRef.current = true;
        onAtBottomChange?.(true);
      }
      if (
        trustedUserScroll &&
        shouldLoadOlderTimelinePage({
          hasEarlier: hasEarlierTimeline,
          isAtBottom: isAtBottomRef.current,
          scrollTop,
          previousScrollTop: previous,
        })
      ) {
        loadEarlierTimeline();
      }
      const isPassiveHeightGrowth =
        scrollHeight > previousHeight + 1 &&
        Math.abs(scrollTop - previous) <= 1;
      updateAtBottomState(trustedUserScroll && !isPassiveHeightGrowth);
      updateActiveIndex();
    },
    [
      cancelAnchorRestore,
      cancelRevealRestoreRaf,
      captureReadingAnchor,
      detachFromBottom,
      hasEarlierTimeline,
      loadEarlierTimeline,
      onAtBottomChange,
      updateActiveIndex,
      updateAtBottomState,
    ]
  );

  const scrollToIndex = useCallback(
    (index: number) => {
      scrollToTimelineIndexWithAlign(index, 'start', true);
      setActiveIndex(index);
    },
    [scrollToTimelineIndexWithAlign]
  );

  useTimelineExternalScrollEvents({
    sessionId,
    timelineItems,
    containerRef,
    scrollToIndex,
    scrollToTimelineIndexWithAlign,
  });

  const updateScrollMargin = useCallback(() => {
    const container = containerRef.current;
    const list = virtualListRef.current;
    if (!container || !list) return;
    const next = measureScrollMargin(list, container);
    const prev = scrollMarginRef.current;
    if (Math.abs(prev - next) <= 1) return;
    const delta = next - prev;
    scrollMarginRef.current = next;
    if (container.clientHeight > 0 && prev > 0) {
      const maxScroll = Math.max(
        0,
        container.scrollHeight - container.clientHeight
      );
      if (followTailRef.current) {
        if (Math.abs(container.scrollTop - maxScroll) > 1) {
          runProgrammaticScroll(() => {
            container.scrollTop = maxScroll;
          });
        }
      } else if (container.scrollTop > 1) {
        const compensatedTop = Math.max(
          0,
          Math.min(container.scrollTop + delta, maxScroll)
        );
        if (Math.abs(container.scrollTop - compensatedTop) > 1) {
          runProgrammaticScroll(() => {
            container.scrollTop = compensatedTop;
          });
        }
      }
      lastScrollTopRef.current = container.scrollTop;
      lastScrollHeightRef.current = container.scrollHeight;
    }
    setScrollMargin(next);
  }, [runProgrammaticScroll]);

  const captureHiddenScrollSnapshot = useCallback(() => {
    if (hiddenScrollSnapshotRef.current?.sessionId === sessionId) return;
    const container = containerRef.current;
    const liveScrollTop =
      container && container.isConnected && container.clientHeight > 0
        ? container.scrollTop
        : 0;
    const scrollTop =
      liveScrollTop > 1 ? liveScrollTop : lastScrollTopRef.current;
    hiddenScrollSnapshotRef.current = {
      sessionId,
      followTail: followTailRef.current,
      scrollTop,
    };
  }, [sessionId]);

  const restoreScrollPositionAfterReveal = useCallback((): boolean => {
    return restoreTimelineScrollPositionAfterReveal({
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
      resizeItem: rowVirtualizer.resizeItem,
    });
  }, [
    cancelRevealRestoreRaf,
    onAtBottomChange,
    pinToBottom,
    rowVirtualizer,
    runProgrammaticScroll,
    sessionId,
    updateScrollMargin,
  ]);

  useTimelinePortalReattach({
    sessionId,
    containerRef,
    hiddenScrollSnapshotRef,
    followTailRef,
    restoreScrollPositionAfterReveal,
  });

  useLayoutEffect(() => {
    surfaceActiveRef.current = surfaceActive;
    const wasActive = previousSurfaceActiveRef.current;
    previousSurfaceActiveRef.current = surfaceActive;
    if (wasActive && !surfaceActive) {
      captureHiddenScrollSnapshot();
      cancelPinToBottomRaf();
      cancelRevealRestoreRaf();
      observedViewportHeightRef.current = 0;
      return;
    }
    if (!wasActive && surfaceActive) {
      const restored = restoreScrollPositionAfterReveal();
      if (restored && containerRef.current) {
        observedViewportHeightRef.current = containerRef.current.clientHeight;
      }
    }
  }, [
    cancelPinToBottomRaf,
    cancelRevealRestoreRaf,
    captureHiddenScrollSnapshot,
    restoreScrollPositionAfterReveal,
    surfaceActive,
  ]);

  useLayoutEffect(() => {
    const container = containerRef.current;
    const list = virtualListRef.current;
    const win = virtualWindowRef.current;
    if (!container || !list) return;
    updateScrollMargin();
    observedViewportHeightRef.current = container.clientHeight;
    let viewportWidth = container.clientWidth;

    const syncGeometry = (widthChanged: boolean): void => {
      syncVirtualWindowGeometryBeforePaint({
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
      });
    };

    const observer = new ResizeObserver((entries) => {
      if (
        typeof document !== 'undefined' &&
        document.visibilityState === 'hidden'
      ) {
        return;
      }
      updateScrollMargin();
      const nextHeight = container.clientHeight;
      const prevHeight = observedViewportHeightRef.current;
      if (nextHeight === 0) {
        if (prevHeight > 0) {
          captureHiddenScrollSnapshot();
        }
        observedViewportHeightRef.current = 0;
        viewportWidth = container.clientWidth;
        return;
      }
      const revealed = prevHeight === 0 && nextHeight > 0;
      observedViewportHeightRef.current = nextHeight;
      if (revealed) {
        viewportWidth = container.clientWidth;
        // Streaming growth changes the list, not the viewport. Restoring only
        // on 0 -> >0 reveal avoids jitter while recovering from hidden/detached
        // panels whose scrollTop Chromium reset to 0.
        restoreScrollPositionAfterReveal();
        return;
      }
      const nextWidth = container.clientWidth;
      const widthChanged = Math.abs(nextWidth - viewportWidth) > 0.5;
      const heightChanged = prevHeight > 0 && Math.abs(nextHeight - prevHeight) > 1;
      viewportWidth = nextWidth;
      const windowResized =
        win != null && entries.some((e) => e.target === win);
      if (widthChanged) {
        syncGeometry(true);
      } else if (
        windowResized &&
        (!rowsRemeasuredThisFrameRef.current ||
          Math.abs(win.offsetHeight - lastMeasuredWindowHeightRef.current) > 1)
      ) {
        syncGeometry(false);
      } else if (heightChanged && followTailRef.current) {
        const maxScroll = Math.max(
          0,
          container.scrollHeight - container.clientHeight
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
    });
    observer.observe(container);
    if (win) observer.observe(win);
    return () => observer.disconnect();
  }, [
    captureHiddenScrollSnapshot,
    isLoadingSkeleton,
    restoreScrollPositionAfterReveal,
    rowVirtualizer,
    runProgrammaticScroll,
    sessionId,
    sideRowsLength,
    updateScrollMargin,
  ]);

  useLayoutEffect(() => {
    updateActiveIndex();
  }, [updateActiveIndex, virtualRows]);

  useLayoutEffect(() => {
    const pendingJump = pendingJumpTimelineIndexRef.current;
    if (!pendingJump || pendingJump.index < visibleTimelineStartIndex) return;
    const localIndex = pendingJump.index - visibleTimelineStartIndex;
    const virtualIndex = virtualEntries.findIndex(
      (entry) => entry.timelineIndex === localIndex
    );
    if (virtualIndex < 0) return;
    pendingJumpTimelineIndexRef.current = null;
    jumpToVirtualIndex(virtualIndex, pendingJump.align);
  }, [jumpToVirtualIndex, virtualEntries, visibleTimelineStartIndex]);

  const virtualStartIndex = virtualRows[0]?.index ?? -1;
  const virtualEndIndex = virtualRows[virtualRows.length - 1]?.index ?? -1;
  const virtualStartOffset = virtualRows[0]?.start;

  useLayoutEffect(() => {
    const list = virtualListRef.current;
    const win = virtualWindowRef.current;
    const height = win?.offsetHeight ?? 0;
    if (list && virtualEntries.length > 0) {
      const nextSnapshot: TimelineRemeasureSnapshot = {
        sessionId,
        entryCount: virtualEntries.length,
        virtualStartIndex,
        virtualEndIndex,
        virtualStartOffset,
        scrollMargin,
        firstEntryKey: virtualEntries[0]?.key ?? null,
        lastEntryKey: virtualEntries[virtualEntries.length - 1]?.key ?? null,
        expandableRevision: getExpandableRevision(),
        scopedProcessExpandableSignature,
        olderTurnsPrependEpoch,
        revealEpoch: effectiveRevealEpoch,
        collapseProcess,
        hideThinking,
        winHeight: height,
        tailHeight: 0,
      };
      nextSnapshot.tailHeight = remeasureVirtualRowsForUpdate(
        list,
        rowVirtualizer.resizeItem,
        prevRemeasureSnapshotRef.current,
        nextSnapshot
      );
      prevRemeasureSnapshotRef.current = nextSnapshot;
      rowsRemeasuredThisFrameRef.current = true;
      if (
        typeof requestAnimationFrame === 'function' &&
        rowsRemeasureResetRafRef.current === null
      ) {
        rowsRemeasureResetRafRef.current = requestAnimationFrame(() => {
          rowsRemeasureResetRafRef.current = null;
          rowsRemeasuredThisFrameRef.current = false;
        });
      }
    } else {
      prevRemeasureSnapshotRef.current = null;
    }
    const synced = list
      ? syncVirtualListGeometryNow({
          list,
          win,
          rowVirtualizer,
          scrollMargin,
          fallbackStart: virtualStartOffset,
        })
      : {
          liveTotalSize: rowVirtualizer.getTotalSize(),
          liveWindowHeight: height,
          liveStart: virtualStartOffset,
        };
    lastMeasuredWindowHeightRef.current = synced.liveWindowHeight;
    lastMeasuredWindowStartRef.current = synced.liveStart;
    setPaintedWindowHeight((current) =>
      shouldUpdatePaintedWindowHeight({
        current,
        next: synced.liveWindowHeight,
        totalSize: synced.liveTotalSize,
        windowStart: synced.liveStart,
        scrollMargin,
      })
        ? synced.liveWindowHeight
        : current
    );
  }, [
    collapseProcess,
    effectiveRevealEpoch,
    hideThinking,
    olderTurnsPrependEpoch,
    rowVirtualizer,
    scopedProcessExpandableSignature,
    scrollMargin,
    sessionId,
    virtualEntries,
    virtualRows.length,
    virtualStartIndex,
    virtualEndIndex,
    virtualStartOffset,
  ]);

  useLayoutEffect(() => {
    const container = containerRef.current;
    const viewportHeight = container?.clientHeight ?? 0;
    const rawSessionChanged = sessionPinRef.current !== sessionId;
    if (rawSessionChanged) {
      pinnedSessionReadyRef.current = null;
    }
    const firstNonEmptyForSession =
      virtualEntries.length > 0 && pinnedSessionReadyRef.current !== sessionId;
    if (firstNonEmptyForSession && viewportHeight > 0) {
      pinnedSessionReadyRef.current = sessionId;
    }
    const sessionChanged = rawSessionChanged || firstNonEmptyForSession;
    const combinedPrependEpoch = olderTurnsPrependEpoch + effectiveRevealEpoch;
    const skipPrependAdjust = skipNextPrependAdjustRef.current;
    if (skipPrependAdjust) {
      skipNextPrependAdjustRef.current = false;
    }
    const prepended =
      !skipPrependAdjust &&
      combinedPrependEpoch > previousPrependEpochRef.current;
    if (container) {
      const anchor =
        prepended && !sessionChanged && !followTailRef.current
          ? readingAnchorRef.current
          : null;
      const list = virtualListRef.current;
      const anchoredTop =
        anchor && list
          ? resolveAnchoredPrependScrollTop({
              anchor,
              measurements: rowVirtualizer.measurementsCache,
              scrollMarginDelta:
                measureScrollMargin(list, container) -
                rowVirtualizer.options.scrollMargin,
              scrollHeight: container.scrollHeight,
              viewportHeight: container.clientHeight,
            })
          : null;
      const nextTop =
        anchoredTop ??
        scrollTopAfterPrepend({
          followTail: followTailRef.current,
          sessionChanged,
          prepended,
          previousTotalSize: previousTotalSizeRef.current,
          nextTotalSize: totalSize,
          scrollTop: container.scrollTop,
        });
      if (nextTop !== container.scrollTop) {
        runProgrammaticScroll(() => {
          container.scrollTop = nextTop;
        });
        lastScrollTopRef.current = container.scrollTop;
        lastScrollHeightRef.current = container.scrollHeight;
      }
      if (
        anchoredTop != null &&
        anchor &&
        list &&
        typeof requestAnimationFrame === 'function'
      ) {
        cancelAnchorRestore();
        let frame = 0;
        let framesElapsed = 0;
        let stableFrames = 0;
        const cancel = () => {
          cancelAnimationFrame(frame);
          container.removeEventListener('wheel', cancel, true);
          container.removeEventListener('pointerdown', cancel, true);
          container.removeEventListener('touchstart', cancel, true);
          window.removeEventListener('keydown', cancel, true);
          cancelAnchorRestoreRef.current = null;
        };
        const settle = () => {
          if (
            followTailRef.current ||
            ++framesElapsed > ANCHOR_RESTORE_MAX_FRAMES
          ) {
            cancel();
            return;
          }
          const target = resolveAnchoredPrependScrollTop({
            anchor,
            measurements: rowVirtualizer.measurementsCache,
            scrollMarginDelta:
              measureScrollMargin(list, container) -
              rowVirtualizer.options.scrollMargin,
            scrollHeight: container.scrollHeight,
            viewportHeight: container.clientHeight,
          });
          if (target == null) {
            cancel();
            return;
          }
          if (Math.abs(container.scrollTop - target) > 1) {
            stableFrames = 0;
            runProgrammaticScroll(() => {
              container.scrollTop = target;
            });
            lastScrollTopRef.current = container.scrollTop;
            lastScrollHeightRef.current = container.scrollHeight;
          } else if (++stableFrames >= ANCHOR_RESTORE_STABLE_FRAMES) {
            cancel();
            return;
          }
          frame = requestAnimationFrame(settle);
        };
        container.addEventListener('wheel', cancel, {
          capture: true,
          passive: true,
        });
        container.addEventListener('pointerdown', cancel, true);
        container.addEventListener('touchstart', cancel, {
          capture: true,
          passive: true,
        });
        window.addEventListener('keydown', cancel, true);
        cancelAnchorRestoreRef.current = cancel;
        frame = requestAnimationFrame(settle);
      }
    }
    previousPrependEpochRef.current = combinedPrependEpoch;
    if (
      prepended ||
      sessionChanged ||
      followTailRef.current ||
      skipPrependAdjust
    ) {
      readingAnchorRef.current = null;
    }
    previousTotalSizeRef.current = totalSize;
    sessionPinRef.current = sessionId;
    const currentExpandableRevision = getExpandableRevision();
    const expansionInView =
      expansionInViewExpiresAtRef.current > 0 &&
      Date.now() <= expansionInViewExpiresAtRef.current;
    const expansionChanged =
      expansionInView &&
      seenExpansionRef.current !== null &&
      seenExpansionRef.current !== currentExpandableRevision;
    expansionInViewExpiresAtRef.current = 0;
    seenExpansionRef.current = currentExpandableRevision;
    const decision = conversationTailFollowAction({
      attached: followTailRef.current,
      sessionChanged,
      expansionChanged,
      settlePassesRemaining: openSettlePassesRef.current,
      itemCount: virtualEntries.length,
      nearBottom: isAtBottomRef.current,
      viewportHeight,
    });
    followTailRef.current = decision.attached;
    setIsFollowingTail((current) =>
      current === decision.attached ? current : decision.attached
    );
    openSettlePassesRef.current = decision.settlePassesRemaining;
    if (decision.action === 'release') {
      if (expansionChanged) {
        detachFromBottom();
      } else {
        cancelVirtualizerFollowScroll(rowVirtualizer);
        if (isAtBottomRef.current && !decision.attached) {
          isAtBottomRef.current = false;
          onAtBottomChange?.(false);
        }
      }
      return;
    }
    if (viewportHeight === 0) return;
    if (virtualEntries.length === 0) {
      if (!isAtBottomRef.current) {
        isAtBottomRef.current = true;
        onAtBottomChange?.(true);
      }
      return;
    }
    isAtBottomRef.current = true;
    onAtBottomChange?.(true);
    pinToBottom('auto');
  }, [
    cancelAnchorRestore,
    detachFromBottom,
    effectiveRevealEpoch,
    olderTurnsPrependEpoch,
    onAtBottomChange,
    pinToBottom,
    scopedProcessExpandableSignature,
    rowVirtualizer,
    runProgrammaticScroll,
    sessionId,
    totalSize,
    virtualEntries.length,
  ]);

  useLayoutEffect(() => {
    const container = containerRef.current;
    if (
      !container ||
      !surfaceActiveRef.current ||
      !container.isConnected ||
      virtualRows.length === 0
    ) {
      return;
    }
    const virtualizerScrollOffset = rowVirtualizer.scrollOffset ?? 0;
    const isSilentScrollZeroReset =
      container.scrollTop <= 1 &&
      lastScrollTopRef.current > 1 &&
      virtualizerScrollOffset > 1 &&
      pendingJumpTimelineIndexRef.current == null &&
      !isVirtualizerJumpActive(rowVirtualizer);
    if (isSilentScrollZeroReset) {
      const maxScroll = Math.max(
        0,
        container.scrollHeight - container.clientHeight
      );
      const targetScrollTop = followTailRef.current
        ? maxScroll
        : Math.min(lastScrollTopRef.current, maxScroll);
      if (targetScrollTop > 1) {
        revealScrollRef.current = targetScrollTop;
        runProgrammaticScroll(() => {
          container.scrollTop = targetScrollTop;
        });
        lastScrollTopRef.current = container.scrollTop;
        lastScrollHeightRef.current = container.scrollHeight;
        return;
      }
    }
    if (
      !followTailRef.current &&
      (pendingJumpTimelineIndexRef.current != null ||
        isVirtualizerJumpActive(rowVirtualizer) ||
        Math.abs(container.scrollTop - virtualizerScrollOffset) > 1)
    ) {
      revealScrollRef.current = null;
      return;
    }
    const liveWindowHeight =
      virtualWindowRef.current?.offsetHeight || paintedWindowHeight;
    const liveWindowStart =
      rowVirtualizer.getVirtualItems()[0]?.start ?? virtualRows[0]?.start;
    const bottomPadding =
      Number.parseFloat(getComputedStyle(container).paddingBottom) || 0;
    const next = scrollTopToRevealVirtualWindow({
      scrollTop: container.scrollTop,
      viewportHeight: container.clientHeight,
      scrollHeight: container.scrollHeight,
      windowStart: liveWindowStart,
      scrollMargin,
      windowHeight: liveWindowHeight,
      bottomPadding,
      followTail: followTailRef.current,
    });
    if (next == null) {
      revealScrollRef.current = null;
      return;
    }
    if (
      revealScrollRef.current != null &&
      Math.abs(revealScrollRef.current - next) <= 1
    ) {
      return;
    }
    revealScrollRef.current = next;
    runProgrammaticScroll(() => {
      container.scrollTop = next;
    });
    lastScrollTopRef.current = container.scrollTop;
    lastScrollHeightRef.current = container.scrollHeight;
  }, [
    paintedWindowHeight,
    rowVirtualizer,
    runProgrammaticScroll,
    scrollMargin,
    totalSize,
    virtualRows,
  ]);

  useLayoutEffect(() => {
    if (tailRescueItemCountRef.current !== virtualEntries.length) {
      tailRescueItemCountRef.current = virtualEntries.length;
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
      itemCount: virtualEntries.length,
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
    paintedWindowHeight,
    pinToBottom,
    rowVirtualizer,
    virtualEntries.length,
    virtualRows,
  ]);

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
      detachFromBottom,
      jumpToVirtualIndex,
      rowVirtualizer,
      scrollBehavior,
      scrollToBottom,
      scrollToTimelineIndexWithAlign,
      userMessageIndexes,
    ]
  );

  useEffect(() => {
    const root = containerRef.current;
    if (!root) return;
    return bindConversationSummaryMarquee(root);
  }, []);

  const scrollTailOverlayIntoView = useCallback(() => {
    const container = containerRef.current;
    if (!container || !isAtBottomRef.current) return;
    runProgrammaticScroll(() => {
      container.scrollTo({
        top: container.scrollHeight,
        behavior: 'auto',
      });
    });
  }, [runProgrammaticScroll]);

  const markExpansionInView = useCallback((target?: EventTarget | null) => {
    expansionInViewExpiresAtRef.current = Date.now() + 500;
    const rowEl =
      target instanceof Element ? target.closest('[data-index]') : null;
    const index = rowEl ? Number(rowEl.getAttribute('data-index')) : Number.NaN;
    if (Number.isFinite(index)) {
      activeExpansionRowRef.current = {
        index,
        expiresAt: Date.now() + 500,
      };
    }
  }, []);

  return {
    containerRef,
    virtualListRef,
    virtualWindowRef,
    scrollMargin,
    rowVirtualizer,
    virtualEntries,
    virtualRows,
    totalSize,
    listHeight,
    visibleTimelineStartIndex,
    visibleTimelineItems,
    hasEarlierTimeline,
    loadEarlierTimeline,
    activeIndex,
    activeNavEntry,
    userMessageIndexes,
    findOpen,
    setFindOpen,
    findQuery,
    setFindQuery,
    findMatchIndex: safeFindMatchIndex,
    setFindMatchIndex,
    findMatches,
    currentFindMatch,
    goToFindMatch,
    cancelPendingJump,
    detachFromBottom,
    handleJumpToVirtualIndex,
    handleScroll,
    scrollToIndex,
    scrollTailOverlayIntoView,
    markExpansionInView,
  };
}
