import {
  useEffect,
  useLayoutEffect,
  type MutableRefObject,
  type RefObject,
} from 'react';
import { isGoalToolUse } from '@/components/NormalizedConversation/tools/GoalToolCall';
import type { ConversationTimelineItem } from '@/features/conversation/conversationStore';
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
  ESTIMATED_CONVERSATION_ROW_HEIGHT,
  remeasureMountedVirtualRows,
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
  useEffect(() => {
    const onJump = (event: Event) => {
      const detail = (event as CustomEvent<ConversationScrollToTurnDetail>)
        .detail;
      if (!detail || detail.conversationId !== sessionId) return;
      const index = timelineItems.findIndex((item) => {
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
      scrollToIndex(index);
    };
    window.addEventListener(CONVERSATION_SCROLL_TO_TURN_EVENT, onJump);
    return () => {
      window.removeEventListener(CONVERSATION_SCROLL_TO_TURN_EVENT, onJump);
    };
  }, [scrollToIndex, sessionId, timelineItems]);

  useEffect(() => {
    const onJumpToGoal = (event: Event) => {
      const detail = (event as CustomEvent<ConversationScrollToGoalDetail>)
        .detail;
      if (!detail || detail.conversationId !== sessionId) return;
      for (let i = timelineItems.length - 1; i >= 0; i -= 1) {
        const item = timelineItems[i];
        if (item?.kind !== 'message') continue;
        const hasGoalTool = item.item.turn.blocks.some(
          (block) => block.type === 'tool_use' && isGoalToolUse(block)
        );
        if (hasGoalTool) {
          scrollToIndex(i);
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
  }, [scrollToIndex, sessionId, timelineItems]);

  useEffect(() => {
    const pulseTimers: number[] = [];
    const applyJumpDetail = (detail: ConversationScrollToQuoteDetail) => {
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
            item.kind === 'message' &&
            turnCopyText(item.item.turn).includes(needle)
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
    };

    if (timelineItems.length > 0) {
      const pending = consumePendingConversationJump(sessionId);
      if (pending) {
        applyJumpDetail(pending);
      }
    }

    const onJumpToQuote = (event: Event) => {
      const detail = (event as CustomEvent<ConversationScrollToQuoteDetail>)
        .detail;
      if (!detail) return;
      applyJumpDetail(detail);
    };
    window.addEventListener(CONVERSATION_SCROLL_TO_QUOTE_EVENT, onJumpToQuote);
    return () => {
      pulseTimers.forEach((timerId) => window.clearTimeout(timerId));
      window.removeEventListener(
        CONVERSATION_SCROLL_TO_QUOTE_EVENT,
        onJumpToQuote
      );
    };
  }, [containerRef, scrollToTimelineIndexWithAlign, sessionId, timelineItems]);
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
