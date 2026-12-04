import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type Dispatch,
  type MutableRefObject,
  type SetStateAction,
} from 'react';
import type { TFunction } from 'i18next';
import type { AgentPermissionResponse } from 'shared/types';

import type { ConversationMessageNavEntry } from '@/components/NormalizedConversation/thread/messageNavEntries';
import { collaborationCall } from '../collaborationApi';
import {
  buildCollaborationUserMessageNavEntries,
  spaceMessageRefKey,
} from '../collaborationMessageNav';
import { scrollCollabThreadLogToBottom } from '../collaborationThreadLog';
import { botSilhouetteOutline, groupAvatarMemberSlotPx } from '../GroupAvatar';
import { memberMessageClusters } from '../messageCluster';
import {
  bubbleText,
  mapPermissionResponseToApprovalDecision,
  messagePreviewText,
  parseCard,
  type ParsedCard,
} from '../SpaceMessageBody';
import {
  COPY,
  VIRTUAL_DEFAULT_SPACE_ID,
  isCollabDmBootstrapPrompt,
  isSpaceSystemNotice,
  latestMessageSeq,
  messageAuthor,
  resolveMessageConversationId,
  surfaceErrorCopy,
  type PendingDirectMessage,
  type SidebarItem,
  type SpaceMember,
} from '../spaceModel';
import { markThreadRead } from '../threadApi';
import {
  CONTACT_AVATAR_PX,
  type Space,
  type SpaceCardRecord,
  type SpaceMessage,
} from './types';

export interface UseSpaceThreadViewParams {
  t: TFunction;
  selected: Space | null;
  selectedId: string;
  selectedIdRef: MutableRefObject<string>;
  activeDirectThreadId: string | null;
  directThreadRef: MutableRefObject<string | null>;
  messages: SpaceMessage[];
  messagesRef: MutableRefObject<SpaceMessage[]>;
  threadCards: SpaceCardRecord[] | undefined;
  pendingDirectMessages: PendingDirectMessage[];
  members: SpaceMember[];
  visibleRoster: SpaceMember[];
  workingMembersCount: number;
  workingConversationIdsCount: number;
  sidebarItemsRef: MutableRefObject<SidebarItem[] | null>;
  viewedThreadIdsRef: MutableRefObject<Set<string>>;
  threadLogRef: MutableRefObject<HTMLDivElement | null>;
  messageItemRefs: MutableRefObject<Map<string, HTMLElement>>;
  followThreadBottomRef: MutableRefObject<boolean>;
  ignoreThreadScrollRef: MutableRefObject<boolean>;
  setIsAtThreadBottom: Dispatch<SetStateAction<boolean>>;
  setActiveNavIndex: Dispatch<SetStateAction<number | null>>;
  setError: (value: string | ((current: string) => string)) => void;
  patchSidebarUnread: (threadId: string, unreadCount: number) => void;
  setThreadCardsFor: (
    targetThreadId: string,
    updater:
      | SpaceCardRecord[]
      | ((current: SpaceCardRecord[]) => SpaceCardRecord[])
      | undefined
  ) => void;
}

export function useSpaceThreadView({
  t,
  selected,
  selectedId,
  selectedIdRef,
  activeDirectThreadId,
  directThreadRef,
  messages,
  messagesRef,
  threadCards,
  pendingDirectMessages,
  members,
  visibleRoster,
  workingMembersCount,
  workingConversationIdsCount,
  sidebarItemsRef,
  viewedThreadIdsRef,
  threadLogRef,
  messageItemRefs,
  followThreadBottomRef,
  ignoreThreadScrollRef,
  setIsAtThreadBottom,
  setActiveNavIndex,
  setError,
  patchSidebarUnread,
  setThreadCardsFor,
}: UseSpaceThreadViewParams) {
  const receiptLabels = useMemo(
    () => ({
      queued: COPY.receiptQueued,
      claimed: COPY.receiptClaimed,
      failed: t('collaborationSpace.receiptFailed', COPY.receiptFailed),
      passed: t('collaborationSpace.receiptPassed', COPY.receiptPassed),
      timedOut: t('collaborationSpace.receiptTimedOut', COPY.receiptTimedOut),
      cancelled: t(
        'collaborationSpace.receiptCancelled',
        COPY.receiptCancelled
      ),
      replied: t('collaborationSpace.receiptReplied', COPY.receiptReplied),
    }),
    [t]
  );

  const [resolvedApprovalCardIds, setResolvedApprovalCardIds] = useState<
    string[]
  >([]);
  const [respondingApprovalCardId, setRespondingApprovalCardId] = useState<
    string | null
  >(null);

  const resolvedApprovalCardSet = useMemo(() => {
    const set = new Set<string>(resolvedApprovalCardIds);
    for (const card of threadCards ?? []) {
      if (card.status && card.status !== 'pending') {
        set.add(card.id);
      }
    }
    for (const message of messages) {
      const text = bubbleText(message.envelope ?? {});
      const match = text.match(/\[审批\s+([^\]]+)\]/);
      if (match?.[1]) {
        set.add(match[1].trim());
      }
    }
    return set;
  }, [messages, resolvedApprovalCardIds, threadCards]);

  const pendingApprovalCards = useMemo<ParsedCard[]>(() => {
    const result: ParsedCard[] = [];
    const seen = new Set<string>();
    for (const message of messages) {
      const text = bubbleText(message.envelope ?? {});
      const parsed = parseCard(text);
      if (
        parsed &&
        parsed.kind === 'approval' &&
        !parsed.before.trim() &&
        !resolvedApprovalCardSet.has(parsed.id) &&
        !seen.has(parsed.id)
      ) {
        seen.add(parsed.id);
        result.push(parsed);
      }
    }
    for (const record of threadCards ?? []) {
      if (
        record.kind === 'approval' &&
        record.status === 'pending' &&
        !resolvedApprovalCardSet.has(record.id) &&
        !seen.has(record.id)
      ) {
        seen.add(record.id);
        const action = String(record.payload?.action ?? '').trim();
        const command = String(record.payload?.command ?? '').trim();
        const reason = String(record.payload?.reason ?? '').trim();
        result.push({
          kind: 'approval',
          id: record.id,
          before: '',
          body: action,
          options: [],
          action,
          command,
          reason,
        });
      }
    }
    return result;
  }, [messages, resolvedApprovalCardSet, threadCards]);

  const pendingApprovalCardIds = useMemo(
    () => new Set(pendingApprovalCards.map((card) => card.id)),
    [pendingApprovalCards]
  );

  const handleResolveApprovalCard = useCallback(
    async (cardId: string, response: AgentPermissionResponse) => {
      const decision = mapPermissionResponseToApprovalDecision(response);
      setRespondingApprovalCardId(cardId);
      try {
        await collaborationCall('collaboration', 'card.resolve', {
          cardId,
          decision,
        });
        const resolvedThreadId =
          directThreadRef.current || selectedIdRef.current || '';
        if (resolvedThreadId) {
          setThreadCardsFor(resolvedThreadId, (current) =>
            current.map((card) =>
              card.id === cardId
                ? { ...card, status: 'resolved', resolution: { decision } }
                : card
            )
          );
        }
        setResolvedApprovalCardIds((current) =>
          current.includes(cardId) ? current : [...current, cardId]
        );
      } catch (err) {
        const message =
          err && typeof err === 'object' && 'message' in err
            ? String((err as { message: unknown }).message)
            : String(err);
        if (/already|resolved/i.test(message)) {
          setResolvedApprovalCardIds((current) =>
            current.includes(cardId) ? current : [...current, cardId]
          );
        } else {
          setError(surfaceErrorCopy(err));
        }
      } finally {
        setRespondingApprovalCardId((current) =>
          current === cardId ? null : current
        );
      }
    },
    [directThreadRef, selectedIdRef, setError, setThreadCardsFor]
  );

  const filteredMessages = useMemo(
    () =>
      messages.filter((message) => {
        const text = bubbleText(message.envelope ?? {});
        if (isCollabDmBootstrapPrompt(text)) return false;
        const card = parseCard(text);
        if (
          card?.kind === 'approval' &&
          !card.before.trim() &&
          pendingApprovalCardIds.has(card.id)
        ) {
          return false;
        }
        return true;
      }),
    [messages, pendingApprovalCardIds]
  );

  const listAvatarPx = groupAvatarMemberSlotPx(
    CONTACT_AVATAR_PX,
    Math.max(visibleRoster.length, 1)
  );
  const listAvatarStyle = useMemo<CSSProperties>(
    () => ({
      width: `${listAvatarPx}px`,
      height: `${listAvatarPx}px`,
    }),
    [listAvatarPx]
  );
  const listAvatarOutline = botSilhouetteOutline(listAvatarPx);

  const messageClusters = useMemo(
    () =>
      memberMessageClusters(
        filteredMessages.map((message, index) => {
          if (isSpaceSystemNotice(message)) {
            return { fromYou: false, authorKey: `system:${index}` };
          }
          const author = messageAuthor(message.envelope);
          const fromYou = author === COPY.you;
          if (fromYou) return { fromYou: true, authorKey: '' };
          const conversationId = resolveMessageConversationId(
            message.envelope,
            members
          );
          return {
            fromYou: false,
            authorKey: conversationId || author || `anon:${index}`,
          };
        })
      ),
    [filteredMessages, members]
  );

  const navEntries = useMemo<ConversationMessageNavEntry[]>(
    () => buildCollaborationUserMessageNavEntries(filteredMessages),
    [filteredMessages]
  );

  const selectedSpaceLastPreviewKey = useMemo(() => {
    for (let index = messages.length - 1; index >= 0; index -= 1) {
      const msg = messages[index];
      const text = bubbleText(msg?.envelope ?? {});
      if (text.trim() && !isCollabDmBootstrapPrompt(text)) {
        return `${msg?.seq ?? index}:${messagePreviewText(text)}`;
      }
    }
    return '';
  }, [messages]);

  const pinScrollTimerRef = useRef<number | null>(null);
  const lastPinnedThreadKeyRef = useRef<string>('');
  const hasPinnedNonEmptyThreadRef = useRef<string>('');

  useEffect(() => {
    return () => {
      if (pinScrollTimerRef.current !== null) {
        window.clearTimeout(pinScrollTimerRef.current);
        pinScrollTimerRef.current = null;
      }
    };
  }, []);

  const scrollToMessage = useCallback(
    (index: number) => {
      setActiveNavIndex(index);
      followThreadBottomRef.current = false;
      setIsAtThreadBottom(false);
      const target = filteredMessages[index];
      if (!target) return;
      const el =
        messageItemRefs.current.get(spaceMessageRefKey(target)) ??
        messageItemRefs.current.get(String(target.seq));
      if (el && typeof el.scrollIntoView === 'function') {
        if (pinScrollTimerRef.current !== null) {
          window.clearTimeout(pinScrollTimerRef.current);
          pinScrollTimerRef.current = null;
        }
        ignoreThreadScrollRef.current = true;
        el.scrollIntoView({ behavior: 'smooth', block: 'center' });
        pinScrollTimerRef.current = window.setTimeout(() => {
          pinScrollTimerRef.current = null;
          ignoreThreadScrollRef.current = false;
        }, 360);
      }
    },
    [
      filteredMessages,
      followThreadBottomRef,
      ignoreThreadScrollRef,
      messageItemRefs,
      setActiveNavIndex,
      setIsAtThreadBottom,
    ]
  );

  const pinThreadLogToBottom = useCallback(
    (behavior: ScrollBehavior = 'auto') => {
      const el = threadLogRef.current;
      if (!el) return;
      followThreadBottomRef.current = true;
      setIsAtThreadBottom(true);
      setActiveNavIndex(null);
      const activeThreadId = directThreadRef.current || selectedIdRef.current;
      if (
        activeThreadId &&
        activeThreadId !== VIRTUAL_DEFAULT_SPACE_ID &&
        viewedThreadIdsRef.current.has(activeThreadId)
      ) {
        patchSidebarUnread(activeThreadId, 0);
        const sidebarEntry = sidebarItemsRef.current?.find(
          (item) =>
            item.thread_id === activeThreadId ||
            item.space_id === activeThreadId
        );
        if ((sidebarEntry?.unread_count ?? 0) > 0) {
          const seq =
            latestMessageSeq(messagesRef.current) ||
            sidebarEntry?.last_message?.seq;
          void markThreadRead(
            collaborationCall,
            sidebarEntry?.thread_id || activeThreadId,
            typeof seq === 'number' && seq > 0 ? seq : undefined
          );
        }
      }
      if (pinScrollTimerRef.current !== null) {
        window.clearTimeout(pinScrollTimerRef.current);
        pinScrollTimerRef.current = null;
      }
      if (behavior === 'smooth') {
        ignoreThreadScrollRef.current = true;
        scrollCollabThreadLogToBottom(el, 'smooth');
        requestAnimationFrame(() => {
          const currentEl = threadLogRef.current;
          if (
            currentEl &&
            ignoreThreadScrollRef.current &&
            followThreadBottomRef.current
          ) {
            scrollCollabThreadLogToBottom(currentEl, 'smooth');
          }
        });
        pinScrollTimerRef.current = window.setTimeout(() => {
          pinScrollTimerRef.current = null;
          const currentEl = threadLogRef.current;
          if (
            currentEl &&
            ignoreThreadScrollRef.current &&
            followThreadBottomRef.current
          ) {
            scrollCollabThreadLogToBottom(currentEl, 'auto');
          }
          ignoreThreadScrollRef.current = false;
        }, 320);
        return;
      }
      ignoreThreadScrollRef.current = true;
      scrollCollabThreadLogToBottom(el, 'auto');
      ignoreThreadScrollRef.current = false;
      requestAnimationFrame(() => {
        const currentEl = threadLogRef.current;
        if (
          currentEl &&
          followThreadBottomRef.current &&
          pinScrollTimerRef.current === null
        ) {
          ignoreThreadScrollRef.current = true;
          scrollCollabThreadLogToBottom(currentEl, 'auto');
          ignoreThreadScrollRef.current = false;
        }
      });
    },
    [
      directThreadRef,
      followThreadBottomRef,
      ignoreThreadScrollRef,
      messagesRef,
      patchSidebarUnread,
      selectedIdRef,
      setActiveNavIndex,
      setIsAtThreadBottom,
      sidebarItemsRef,
      threadLogRef,
      viewedThreadIdsRef,
    ]
  );

  const pendingThreadCount = pendingDirectMessages.filter(
    (item) => item.threadId === (activeDirectThreadId || selected?.space_id)
  ).length;
  const activeThreadPinKey = activeDirectThreadId || selectedId || '';

  useLayoutEffect(() => {
    const threadChanged = lastPinnedThreadKeyRef.current !== activeThreadPinKey;
    if (threadChanged) {
      lastPinnedThreadKeyRef.current = activeThreadPinKey;
      hasPinnedNonEmptyThreadRef.current = '';
      followThreadBottomRef.current = true;
      setIsAtThreadBottom(true);
      setActiveNavIndex(null);
    }
    const threadViewportHeight = threadLogRef.current?.clientHeight ?? 0;
    if (
      filteredMessages.length > 0 &&
      threadViewportHeight > 0 &&
      hasPinnedNonEmptyThreadRef.current !== activeThreadPinKey
    ) {
      hasPinnedNonEmptyThreadRef.current = activeThreadPinKey;
      followThreadBottomRef.current = true;
      setIsAtThreadBottom(true);
    }
    if (!followThreadBottomRef.current) return;
    pinThreadLogToBottom('auto');
  }, [
    activeThreadPinKey,
    followThreadBottomRef,
    pinThreadLogToBottom,
    selectedId,
    setActiveNavIndex,
    setIsAtThreadBottom,
    threadLogRef,
    filteredMessages,
    pendingThreadCount,
    workingMembersCount,
    workingConversationIdsCount,
    pendingApprovalCards.length,
  ]);

  useLayoutEffect(() => {
    const el = threadLogRef.current;
    if (!el || typeof ResizeObserver === 'undefined') return;
    let lastHeight = el.clientHeight;
    const observer = new ResizeObserver(() => {
      const nextHeight = el.clientHeight;
      const revealed = lastHeight === 0 && nextHeight > 0;
      lastHeight = nextHeight;
      if (revealed && followThreadBottomRef.current) {
        pinThreadLogToBottom('auto');
      }
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, [followThreadBottomRef, pinThreadLogToBottom, threadLogRef]);

  return {
    receiptLabels,
    pendingApprovalCards,
    pendingApprovalCardIds,
    respondingApprovalCardId,
    handleResolveApprovalCard,
    filteredMessages,
    listAvatarPx,
    listAvatarStyle,
    listAvatarOutline,
    messageClusters,
    navEntries,
    selectedSpaceLastPreviewKey,
    pendingThreadCount,
    scrollToMessage,
    pinThreadLogToBottom,
  };
}
