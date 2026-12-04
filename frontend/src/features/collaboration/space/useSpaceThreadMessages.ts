import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type Dispatch,
  type MutableRefObject,
  type SetStateAction,
} from 'react';
import type { QueryClient } from '@tanstack/react-query';

import { collaborationCall } from '../collaborationApi';
import {
  VIRTUAL_DEFAULT_SPACE_ID,
  latestMessageSeq,
  mergeDirectSpaceMessages,
  mergeSpaceMessages,
  reconcilePendingDirectMessages,
  type ChatListEntry,
  type PendingDirectMessage,
  type SpaceSessionState,
} from '../spaceModel';
import { loadDirectMessages, markThreadRead } from '../threadApi';
import { collabQueryKeys, useCollaborationThreadQuery } from './queries';
import { useStableCallback } from './spaceRuntimeHelpers';
import {
  EMPTY_MESSAGES,
  EMPTY_SCHEDULED,
  type ScheduledSpaceMessage,
  type SpaceCardRecord,
  type SpaceMessage,
  type ThreadMessagesPage,
} from './types';

export interface UseSpaceThreadMessagesParams {
  queryClient: QueryClient;
  activeDirect: SpaceSessionState['activeDirect'];
  selectedId: string;
  sidebarAvailable: boolean;
  directThreadRef: MutableRefObject<string | null>;
  viewedThreadIdsRef: MutableRefObject<Set<string>>;
  chatListRef: MutableRefObject<ChatListEntry[]>;
  setMessagesBySpace: Dispatch<SetStateAction<Record<string, SpaceMessage[]>>>;
  patchSidebarUnread: (threadId: string, unreadCount: number) => void;
}

export function useSpaceThreadMessages({
  queryClient,
  activeDirect,
  selectedId,
  sidebarAvailable,
  directThreadRef,
  viewedThreadIdsRef,
  chatListRef,
  setMessagesBySpace,
  patchSidebarUnread,
}: UseSpaceThreadMessagesParams) {
  // Private chat (DM) whose messages live at `direct:<identity_member_id>`.
  const [pendingDirectMessages, setPendingDirectMessages] = useState<
    PendingDirectMessage[]
  >([]);
  const activeDirectThreadId =
    activeDirect && activeDirect.spaceId === selectedId
      ? activeDirect.threadId
      : null;
  const threadQueryId = activeDirectThreadId || selectedId;
  const threadQuery = useCollaborationThreadQuery(threadQueryId);
  const messages = threadQuery.data?.messages ?? EMPTY_MESSAGES;
  const scheduledMessages = threadQuery.data?.scheduled ?? EMPTY_SCHEDULED;
  const threadCards = threadQuery.data?.cards;
  const hasMoreEarlierServerMessages = Boolean(threadQuery.data?.hasMoreBefore);
  const [loadingEarlierByThread, setLoadingEarlierByThread] = useState<
    Record<string, boolean>
  >({});
  const loadingEarlierInFlightRef = useRef<Set<string>>(new Set());
  const loadingEarlierMessages = Boolean(
    threadQueryId && loadingEarlierByThread[threadQueryId]
  );
  const messagesRef = useRef<SpaceMessage[]>([]);
  messagesRef.current = messages;
  directThreadRef.current = activeDirectThreadId;

  const setThreadPaginationFor = useCallback(
    (
      targetThreadId: string,
      hasMoreBefore: boolean | undefined,
      oldestSeq?: number | null
    ) => {
      if (!targetThreadId || typeof hasMoreBefore !== 'boolean') return;
      queryClient.setQueryData<ThreadMessagesPage>(
        collabQueryKeys.thread(targetThreadId),
        (current) => {
          const prev = current ?? {
            messages: EMPTY_MESSAGES,
            scheduled: EMPTY_SCHEDULED,
          };
          return {
            ...prev,
            hasMoreBefore,
            ...(oldestSeq !== undefined ? { oldestSeq } : {}),
          };
        }
      );
    },
    [queryClient]
  );

  const setThreadCardsFor = useCallback(
    (
      targetThreadId: string,
      updater:
        | SpaceCardRecord[]
        | ((current: SpaceCardRecord[]) => SpaceCardRecord[])
        | undefined
    ) => {
      if (!targetThreadId || !updater) return;
      queryClient.setQueryData<ThreadMessagesPage>(
        collabQueryKeys.thread(targetThreadId),
        (current) => {
          const prev = current ?? {
            messages: EMPTY_MESSAGES,
            scheduled: EMPTY_SCHEDULED,
          };
          const cards =
            typeof updater === 'function' ? updater(prev.cards ?? []) : updater;
          return Array.isArray(cards) ? { ...prev, cards } : prev;
        }
      );
    },
    [queryClient]
  );

  const setThreadMessagesFor = useCallback(
    (
      targetThreadId: string,
      updater: SpaceMessage[] | ((current: SpaceMessage[]) => SpaceMessage[])
    ) => {
      if (!targetThreadId) return;
      queryClient.setQueryData<ThreadMessagesPage>(
        collabQueryKeys.thread(targetThreadId),
        (current) => {
          const prev = current ?? {
            messages: EMPTY_MESSAGES,
            scheduled: EMPTY_SCHEDULED,
          };
          const nextMessages =
            typeof updater === 'function' ? updater(prev.messages) : updater;
          return { ...prev, messages: nextMessages };
        }
      );
    },
    [queryClient]
  );

  const setThreadScheduledFor = useCallback(
    (
      targetThreadId: string,
      updater:
        | ScheduledSpaceMessage[]
        | ((current: ScheduledSpaceMessage[]) => ScheduledSpaceMessage[])
    ) => {
      if (!targetThreadId) return;
      queryClient.setQueryData<ThreadMessagesPage>(
        collabQueryKeys.thread(targetThreadId),
        (current) => {
          const prev = current ?? {
            messages: EMPTY_MESSAGES,
            scheduled: EMPTY_SCHEDULED,
          };
          const nextScheduled =
            typeof updater === 'function' ? updater(prev.scheduled) : updater;
          return { ...prev, scheduled: nextScheduled };
        }
      );
    },
    [queryClient]
  );

  const setMessages = useCallback(
    (
      updater: SpaceMessage[] | ((current: SpaceMessage[]) => SpaceMessage[])
    ) => {
      setThreadMessagesFor(threadQueryId, updater);
    },
    [setThreadMessagesFor, threadQueryId]
  );

  const setScheduledMessages = useCallback(
    (
      updater:
        | ScheduledSpaceMessage[]
        | ((current: ScheduledSpaceMessage[]) => ScheduledSpaceMessage[])
    ) => {
      setThreadScheduledFor(threadQueryId, updater);
    },
    [setThreadScheduledFor, threadQueryId]
  );

  const loadEarlierThreadMessages = useStableCallback(
    async (): Promise<number> => {
      const targetThreadId = activeDirectThreadId || selectedId;
      if (!targetThreadId || targetThreadId === VIRTUAL_DEFAULT_SPACE_ID) {
        return 0;
      }
      if (loadingEarlierInFlightRef.current.has(targetThreadId)) {
        return 0;
      }
      const existingPage = queryClient.getQueryData<ThreadMessagesPage>(
        collabQueryKeys.thread(targetThreadId)
      );
      if (!existingPage?.hasMoreBefore) {
        return 0;
      }
      const currentMessages = existingPage.messages ?? [];
      const firstPersisted = currentMessages.find(
        (msg) =>
          msg.seq > 0 &&
          !String(msg.id ?? msg.envelope?.id ?? '').startsWith('draft:')
      );
      const beforeSeq =
        (typeof existingPage.oldestSeq === 'number' &&
        existingPage.oldestSeq > 0
          ? existingPage.oldestSeq
          : firstPersisted?.seq) ?? 0;
      if (beforeSeq <= 1) {
        setThreadPaginationFor(targetThreadId, false, beforeSeq || null);
        return 0;
      }
      const beforeId = String(
        firstPersisted?.id ?? firstPersisted?.envelope?.id ?? ''
      ).trim();

      loadingEarlierInFlightRef.current.add(targetThreadId);
      setLoadingEarlierByThread((prev) => ({
        ...prev,
        [targetThreadId]: true,
      }));
      try {
        if (targetThreadId.startsWith('direct:')) {
          const page = await loadDirectMessages<SpaceMessage>(
            collaborationCall,
            targetThreadId,
            undefined,
            {
              beforeSeq,
              ...(beforeId ? { beforeId } : {}),
              limit: 120,
            }
          );
          if (!page) return 0;
          const incoming = page.messages ?? [];
          let added = 0;
          setThreadMessagesFor(targetThreadId, (current) => {
            const next = mergeDirectSpaceMessages(incoming, current, true);
            added = Math.max(0, next.length - current.length);
            setMessagesBySpace((bySpace) => ({
              ...bySpace,
              [targetThreadId]: next,
            }));
            return next;
          });
          setThreadPaginationFor(
            targetThreadId,
            Boolean(page.hasMoreBefore) && incoming.length > 0,
            page.oldestSeq ?? incoming[0]?.seq ?? null
          );
          return added;
        }

        const page = await collaborationCall<{
          messages?: SpaceMessage[];
          hasMoreBefore?: boolean;
          oldestSeq?: number | null;
        }>('collaboration', 'space.listMessages', {
          spaceId: targetThreadId,
          beforeSeq,
          limit: 120,
        });
        const incoming = page.messages ?? [];
        let added = 0;
        setThreadMessagesFor(targetThreadId, (current) => {
          const next = mergeSpaceMessages(current, incoming);
          added = Math.max(0, next.length - current.length);
          setMessagesBySpace((bySpace) => ({
            ...bySpace,
            [targetThreadId]: next,
          }));
          return next;
        });
        setThreadPaginationFor(
          targetThreadId,
          Boolean(page.hasMoreBefore) && incoming.length > 0,
          page.oldestSeq ?? incoming[0]?.seq ?? null
        );
        return added;
      } catch {
        return 0;
      } finally {
        loadingEarlierInFlightRef.current.delete(targetThreadId);
        setLoadingEarlierByThread((prev) => ({
          ...prev,
          [targetThreadId]: false,
        }));
      }
    }
  );

  const applyDirectMessages = useCallback(
    (threadId: string, incoming: SpaceMessage[], merge: boolean) => {
      setThreadScheduledFor(threadId, []);
      setThreadMessagesFor(threadId, (current) => {
        const next = mergeDirectSpaceMessages(current, incoming, merge);
        setMessagesBySpace((bySpace) => ({ ...bySpace, [threadId]: next }));
        return next;
      });
      setPendingDirectMessages((current) =>
        reconcilePendingDirectMessages(current, incoming)
      );
      const seq = latestMessageSeq(incoming);
      if (
        viewedThreadIdsRef.current.has(threadId) ||
        threadId === directThreadRef.current
      ) {
        patchSidebarUnread(threadId, 0);
      }
      void markThreadRead(collaborationCall, threadId, seq || undefined);
    },
    [
      directThreadRef,
      patchSidebarUnread,
      setMessagesBySpace,
      setThreadMessagesFor,
      setThreadScheduledFor,
      viewedThreadIdsRef,
    ]
  );

  useEffect(() => {
    // Groups address their thread by space id; DMs are marked in openPrivateChat.
    if (!sidebarAvailable || !selectedId) return;
    const isGroup = chatListRef.current.some(
      (entry) => entry.type === 'group' && entry.spaceId === selectedId
    );
    if (isGroup) void markThreadRead(collaborationCall, selectedId);
  }, [chatListRef, sidebarAvailable, selectedId]);

  return {
    pendingDirectMessages,
    setPendingDirectMessages,
    activeDirectThreadId,
    threadQueryId,
    messages,
    scheduledMessages,
    threadCards,
    hasMoreEarlierServerMessages,
    loadingEarlierMessages,
    messagesRef,
    setThreadPaginationFor,
    setThreadCardsFor,
    setThreadMessagesFor,
    setThreadScheduledFor,
    setMessages,
    setScheduledMessages,
    loadEarlierThreadMessages,
    applyDirectMessages,
  };
}
