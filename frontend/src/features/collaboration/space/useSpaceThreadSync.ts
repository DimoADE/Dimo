import {
  useEffect,
  type Dispatch,
  type MutableRefObject,
  type SetStateAction,
} from 'react';
import type { QueryClient } from '@tanstack/react-query';

import type { SessionComposerImageAttachment } from '@/components/tasks/follow-up/sessionComposerImages';
import type { QueuedMessage } from '@/components/tasks/follow-up/sessionComposerQueue';
import { AGENT_EVENTS_CHANNEL } from '@/features/agents/events';
import type { AgentEventEnvelope } from '@/features/agents/types';
import { backendListen } from '@/lib/backendTransport';
import {
  WORKSPACE_SESSIONS_CHANGED_EVENT,
  type WorkspaceSessionsChangedPayload,
} from '@/lib/sessionQueryCache';
import {
  collaborationCall,
  listenCollaborationSpaceChanged,
} from '../collaborationApi';
import type { CollaborationSpaceCursorState } from '../collaborationLayoutStore';
import {
  spaceComposerDraftKey,
  type SpaceComposerDraftStore,
} from '../spaceComposerDrafts';
import {
  VIRTUAL_DEFAULT_SPACE_ID,
  latestMessageSeq,
  mergeSpaceMessages,
  parseSpaceChangedEvent,
  reconcilePendingDirectMessages,
  surfaceErrorCopy,
  type CollaborationSpaceChangedPayload,
  type DeliveryReceipt,
  type PendingDirectMessage,
  type SidebarItem,
  type SpaceEventsPage,
  type SpaceMember,
  type SpaceSessionAction,
  type SpaceSessionState,
} from '../spaceModel';
import {
  attachSidebarIdentityIds,
  loadDirectMessages,
  markThreadRead,
} from '../threadApi';
import { collabQueryKeys } from './queries';
import {
  stableSpaceMessageId,
  type AgentOption,
  type ConversationOption,
  type RoleOption,
  type ScheduledSpaceMessage,
  type Space,
  type SpaceCardRecord,
  type SpaceMessage,
  type ThreadMessagesPage,
} from './types';

export interface UseSpaceThreadSyncParams {
  workspace: string;
  unassignedId: string;
  hasScopedTarget: boolean;
  queryClient: QueryClient;
  session: SpaceSessionState;
  sessionDispatch: Dispatch<SpaceSessionAction>;
  sessionRef: MutableRefObject<SpaceSessionState>;
  sessionWorkspaceRef: MutableRefObject<string>;
  selectedId: string;
  selectedIdRef: MutableRefObject<string>;
  activeDirectThreadId: string | null;
  directThreadRef: MutableRefObject<string | null>;
  setError: (value: string | ((current: string) => string)) => void;
  spaces: Space[];
  setSpaces: Dispatch<SetStateAction<Space[]>>;
  spacesRef: MutableRefObject<Space[]>;
  setMembersBySpace: Dispatch<SetStateAction<Record<string, SpaceMember[]>>>;
  setMessagesBySpace: Dispatch<SetStateAction<Record<string, SpaceMessage[]>>>;
  setConversations: Dispatch<SetStateAction<ConversationOption[]>>;
  setReceiptsBySeq: Dispatch<
    SetStateAction<Record<number, DeliveryReceipt[]>>
  >;
  setPendingDirectMessages: Dispatch<SetStateAction<PendingDirectMessage[]>>;
  setConnectingBotConvIds: Dispatch<SetStateAction<Set<string>>>;
  createOpen: boolean;
  setCreateError: Dispatch<SetStateAction<string>>;
  createMemberOpen: boolean;
  setCreateMemberError: Dispatch<SetStateAction<string>>;
  draft: string;
  setDraft: Dispatch<SetStateAction<string>>;
  draftRef: MutableRefObject<string>;
  attachedImages: SessionComposerImageAttachment[];
  setAttachedImages: Dispatch<
    SetStateAction<SessionComposerImageAttachment[]>
  >;
  attachedImagesRef: MutableRefObject<SessionComposerImageAttachment[]>;
  composerDraftsRef: MutableRefObject<SpaceComposerDraftStore>;
  activeDraftKeyRef: MutableRefObject<string>;
  replaceDraftRef: MutableRefObject<((next: string) => void) | null>;
  setOperationId: Dispatch<SetStateAction<string>>;
  setSpaceQueuedMessages: Dispatch<SetStateAction<QueuedMessage[]>>;
  setEditingSpaceMessageId: Dispatch<SetStateAction<string | null>>;
  setHoveredDelayedMemberKey: Dispatch<SetStateAction<string | null>>;
  followThreadBottomRef: MutableRefObject<boolean>;
  viewedThreadIdsRef: MutableRefObject<Set<string>>;
  sidebarItemsRef: MutableRefObject<SidebarItem[] | null>;
  messagesRef: MutableRefObject<SpaceMessage[]>;
  spaceCursorsRef: MutableRefObject<
    Record<string, CollaborationSpaceCursorState>
  >;
  setSpaceCursor: (
    spaceId: string,
    cursor: CollaborationSpaceCursorState
  ) => void;
  loadedMemberSpaceKeyRef: MutableRefObject<string>;
  openSpaceKey: string;
  loadConversations: () => Promise<void>;
  loadRolesAndAgents: () => Promise<{
    roles: RoleOption[];
    agents: AgentOption[];
  }>;
  refreshSidebar: () => Promise<void>;
  pruneMembersBySpace: (
    liveSpaces: readonly Space[],
    removedSpaceIds?: readonly string[]
  ) => void;
  patchSidebarUnread: (threadId: string, unreadCount: number) => void;
  applyDirectMessages: (
    threadId: string,
    incoming: SpaceMessage[],
    merge: boolean
  ) => void;
  setThreadPaginationFor: (
    targetThreadId: string,
    hasMoreBefore: boolean | undefined,
    oldestSeq?: number | null
  ) => void;
  setThreadCardsFor: (
    targetThreadId: string,
    updater:
      | SpaceCardRecord[]
      | ((current: SpaceCardRecord[]) => SpaceCardRecord[])
      | undefined
  ) => void;
  setThreadMessagesFor: (
    targetThreadId: string,
    updater: SpaceMessage[] | ((current: SpaceMessage[]) => SpaceMessage[])
  ) => void;
  setThreadScheduledFor: (
    targetThreadId: string,
    updater:
      | ScheduledSpaceMessage[]
      | ((current: ScheduledSpaceMessage[]) => ScheduledSpaceMessage[])
  ) => void;
}

export function useSpaceThreadSync({
  workspace,
  unassignedId,
  hasScopedTarget,
  queryClient,
  session,
  sessionDispatch,
  sessionRef,
  sessionWorkspaceRef,
  selectedId,
  selectedIdRef,
  activeDirectThreadId,
  directThreadRef,
  setError,
  spaces,
  setSpaces,
  spacesRef,
  setMembersBySpace,
  setMessagesBySpace,
  setConversations,
  setReceiptsBySeq,
  setPendingDirectMessages,
  setConnectingBotConvIds,
  createOpen,
  setCreateError,
  createMemberOpen,
  setCreateMemberError,
  draft,
  setDraft,
  draftRef,
  attachedImages,
  setAttachedImages,
  attachedImagesRef,
  composerDraftsRef,
  activeDraftKeyRef,
  replaceDraftRef,
  setOperationId,
  setSpaceQueuedMessages,
  setEditingSpaceMessageId,
  setHoveredDelayedMemberKey,
  followThreadBottomRef,
  viewedThreadIdsRef,
  sidebarItemsRef,
  messagesRef,
  spaceCursorsRef,
  setSpaceCursor,
  loadedMemberSpaceKeyRef,
  openSpaceKey,
  loadConversations,
  loadRolesAndAgents,
  refreshSidebar,
  pruneMembersBySpace,
  patchSidebarUnread,
  applyDirectMessages,
  setThreadPaginationFor,
  setThreadCardsFor,
  setThreadMessagesFor,
  setThreadScheduledFor,
}: UseSpaceThreadSyncParams) {
  useEffect(() => {
    if (!workspace || sessionWorkspaceRef.current !== workspace) return;
    const ids = openSpaceKey ? openSpaceKey.split('\n').filter(Boolean) : [];
    const allSpaceIds = spaces.map((space) => space.space_id);
    const memberIds = Array.from(
      new Set([
        ...allSpaceIds,
        ...ids,
        ...(selectedId &&
        selectedId !== VIRTUAL_DEFAULT_SPACE_ID &&
        !selectedId.startsWith('direct:')
          ? [selectedId]
          : []),
        ...(unassignedId ? [unassignedId] : []),
      ])
    );
    if (memberIds.length === 0) return;
    const nextMemberSpaceKey = `${workspace}:${[...memberIds].sort().join('\n')}`;
    const shouldLoadMembers =
      loadedMemberSpaceKeyRef.current !== nextMemberSpaceKey;
    let cancelled = false;
    const targetSpaceId = selectedId;
    const loadMembers = async () => {
      if (!shouldLoadMembers) return;
      const memberPages = await Promise.all(
        memberIds.map((spaceId) =>
          collaborationCall<{ members?: SpaceMember[] }>(
            'collaboration',
            'space.listMembers',
            { spaceId }
          )
            .then((page) => [spaceId, page?.members ?? []] as const)
            .catch(() => [spaceId, [] as SpaceMember[]] as const)
        )
      );
      if (cancelled) return;
      loadedMemberSpaceKeyRef.current = nextMemberSpaceKey;
      setMembersBySpace((current) => {
        const next = { ...current };
        for (const [spaceId, nextMembers] of memberPages) {
          next[spaceId] = attachSidebarIdentityIds(
            nextMembers,
            sidebarItemsRef.current
          );
        }
        return next;
      });
    };
    const loadThreadMessages = async () => {
      if (!targetSpaceId || targetSpaceId === VIRTUAL_DEFAULT_SPACE_ID) return;
      const directThreadId = directThreadRef.current;
      if (directThreadId) {
        const page = await loadDirectMessages<SpaceMessage>(
          collaborationCall,
          directThreadId
        );
        if (cancelled) return;
        if (page) {
          applyDirectMessages(directThreadId, page.messages, false);
          if (Array.isArray(page.cards)) {
            setThreadCardsFor(directThreadId, page.cards as SpaceCardRecord[]);
          }
          if (typeof page.hasMoreBefore === 'boolean') {
            setThreadPaginationFor(
              directThreadId,
              page.hasMoreBefore,
              page.oldestSeq
            );
          }
          return;
        }
        if (targetSpaceId.startsWith('direct:')) return;
        // Older backend without direct threads: fall back to the space log.
      }
      if (targetSpaceId.startsWith('direct:')) return;
      const messagePage = await collaborationCall<{
        messages?: SpaceMessage[];
        scheduled?: ScheduledSpaceMessage[];
        cards?: SpaceCardRecord[];
        hasMoreBefore?: boolean;
        oldestSeq?: number | null;
      }>('collaboration', 'space.listMessages', {
        spaceId: targetSpaceId,
        latest: true,
        limit: 200,
      });
      if (cancelled) return;
      const nextMessages = mergeSpaceMessages([], messagePage.messages ?? []);
      setThreadMessagesFor(targetSpaceId, nextMessages);
      if (typeof messagePage.hasMoreBefore === 'boolean') {
        setThreadPaginationFor(
          targetSpaceId,
          messagePage.hasMoreBefore,
          messagePage.oldestSeq
        );
      }
      if (Array.isArray(messagePage.scheduled)) {
        setThreadScheduledFor(targetSpaceId, messagePage.scheduled);
      }
      if (Array.isArray(messagePage.cards)) {
        setThreadCardsFor(targetSpaceId, messagePage.cards);
      }
      setMessagesBySpace((current) => ({
        ...current,
        [targetSpaceId]: nextMessages,
      }));
      if (
        viewedThreadIdsRef.current.has(targetSpaceId) &&
        followThreadBottomRef.current
      ) {
        patchSidebarUnread(targetSpaceId, 0);
        const seq = latestMessageSeq(nextMessages);
        void markThreadRead(collaborationCall, targetSpaceId, seq || undefined);
      }
    };
    void Promise.all([loadMembers(), loadThreadMessages()]).catch(
      (cause: unknown) => {
        if (!cancelled) setError(surfaceErrorCopy(cause));
      }
    );
    return () => {
      cancelled = true;
    };
  }, [
    activeDirectThreadId,
    applyDirectMessages,
    directThreadRef,
    followThreadBottomRef,
    loadedMemberSpaceKeyRef,
    openSpaceKey,
    patchSidebarUnread,
    selectedId,
    sessionWorkspaceRef,
    setError,
    setMembersBySpace,
    setMessagesBySpace,
    setThreadCardsFor,
    setThreadMessagesFor,
    setThreadPaginationFor,
    setThreadScheduledFor,
    sidebarItemsRef,
    spaces,
    unassignedId,
    viewedThreadIdsRef,
    workspace,
  ]);

  useEffect(() => {
    if (!workspace) return;
    const getActiveSpaceIds = () => {
      const ids = openSpaceKey ? openSpaceKey.split('\n').filter(Boolean) : [];
      return new Set([
        ...ids,
        ...spacesRef.current.map((space) => space.space_id),
        ...(selectedId && selectedId !== VIRTUAL_DEFAULT_SPACE_ID
          ? [selectedId]
          : []),
        ...(unassignedId ? [unassignedId] : []),
      ]);
    };
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    let unlistenWorkspaceSessions: (() => void) | undefined;
    let unlistenAgentEvents: (() => void) | undefined;

    const refreshSpaceMembers = async (spaceId: string) => {
      if (spaceId.startsWith('direct:')) return;
      const page = await collaborationCall<{ members?: SpaceMember[] }>(
        'collaboration',
        'space.listMembers',
        { spaceId }
      );
      if (cancelled) return;
      setMembersBySpace((current) => ({
        ...current,
        [spaceId]: attachSidebarIdentityIds(
          page.members ?? [],
          sidebarItemsRef.current
        ),
      }));
    };

    const syncIncrementalMessages = async (
      spaceId: string,
      forceFullReload = false
    ) => {
      const existingMessages =
        queryClient.getQueryData<ThreadMessagesPage>(
          collabQueryKeys.thread(spaceId)
        )?.messages ?? messagesRef.current;
      const sinceSeq = forceFullReload ? 0 : latestMessageSeq(existingMessages);
      const directThreadId = directThreadRef.current;
      if (
        directThreadId &&
        (spaceId === directThreadId || spaceId === selectedIdRef.current)
      ) {
        const directExisting =
          queryClient.getQueryData<ThreadMessagesPage>(
            collabQueryKeys.thread(directThreadId)
          )?.messages ?? [];
        const incrementalDirect = !forceFullReload && directExisting.length > 0;
        const direct = await loadDirectMessages<SpaceMessage>(
          collaborationCall,
          directThreadId,
          undefined,
          incrementalDirect ? { limit: 60 } : undefined
        );
        if (cancelled) return;
        if (direct) {
          let collected = direct.messages;
          if (
            incrementalDirect &&
            direct.hasMoreBefore &&
            collected.length > 0
          ) {
            const latestExistingSeq = latestMessageSeq(directExisting);
            let oldestLoadedSeq = Number(collected[0]?.seq ?? 0);
            let oldestLoadedId = collected[0]?.id;
            let hasMore = Boolean(direct.hasMoreBefore);
            for (
              let pageIdx = 0;
              pageIdx < 5 &&
              hasMore &&
              latestExistingSeq > 0 &&
              oldestLoadedSeq > latestExistingSeq + 1;
              pageIdx += 1
            ) {
              const older = await loadDirectMessages<SpaceMessage>(
                collaborationCall,
                directThreadId,
                undefined,
                {
                  beforeSeq: oldestLoadedSeq,
                  beforeId: oldestLoadedId,
                  limit: 200,
                }
              );
              if (cancelled || !older || older.messages.length === 0) break;
              collected = [...older.messages, ...collected];
              oldestLoadedSeq = Number(
                older.messages[0]?.seq ?? oldestLoadedSeq
              );
              oldestLoadedId = older.messages[0]?.id ?? oldestLoadedId;
              hasMore = Boolean(older.hasMoreBefore);
            }
          }
          applyDirectMessages(directThreadId, collected, incrementalDirect);
          if (Array.isArray(direct.cards)) {
            setThreadCardsFor(
              directThreadId,
              direct.cards as SpaceCardRecord[]
            );
          }
          if (!incrementalDirect && typeof direct.hasMoreBefore === 'boolean') {
            setThreadPaginationFor(
              directThreadId,
              direct.hasMoreBefore,
              direct.oldestSeq
            );
          }
          return;
        }
        if (spaceId.startsWith('direct:')) return;
      }
      if (spaceId.startsWith('direct:')) return;
      const page = await collaborationCall<{
        messages?: SpaceMessage[];
        scheduled?: ScheduledSpaceMessage[];
        cards?: SpaceCardRecord[];
        hasMoreBefore?: boolean;
        oldestSeq?: number | null;
      }>(
        'collaboration',
        'space.listMessages',
        sinceSeq > 0
          ? { spaceId, sinceSeq }
          : { spaceId, latest: true, limit: 200 }
      );
      if (cancelled) return;
      if (sinceSeq <= 0 && typeof page.hasMoreBefore === 'boolean') {
        setThreadPaginationFor(spaceId, page.hasMoreBefore, page.oldestSeq);
      }
      if (Array.isArray(page.scheduled)) {
        setThreadScheduledFor(spaceId, page.scheduled);
      }
      if (Array.isArray(page.cards)) {
        setThreadCardsFor(spaceId, page.cards);
      }
      const incoming = page.messages ?? [];
      let mergedMessages: SpaceMessage[] = incoming;
      setThreadMessagesFor(spaceId, (current) => {
        const merged = mergeSpaceMessages(
          sinceSeq > 0 ? current : [],
          incoming
        );
        mergedMessages = merged;
        setMessagesBySpace((bySpace) => ({
          ...bySpace,
          [spaceId]: merged,
        }));
        return merged;
      });
      setPendingDirectMessages((current) =>
        reconcilePendingDirectMessages(current, incoming)
      );
      if (
        spaceId === selectedIdRef.current &&
        viewedThreadIdsRef.current.has(spaceId) &&
        followThreadBottomRef.current
      ) {
        patchSidebarUnread(spaceId, 0);
        const seq = latestMessageSeq(mergedMessages);
        void markThreadRead(collaborationCall, spaceId, seq || undefined);
      }
    };

    const refreshMessageReceipts = async (
      spaceId: string,
      messageId: string
    ) => {
      if (!messageId) return;
      try {
        const receiptPage = await collaborationCall<{
          receipts?: DeliveryReceipt[];
        }>('collaboration', 'space.receipts', {
          spaceId,
          messageId,
        });
        if (cancelled || !Array.isArray(receiptPage?.receipts)) return;
        const nextReceipts = receiptPage.receipts;
        setThreadMessagesFor(spaceId, (current) => {
          let matchedSeq: number | null = null;
          const updated = current.map((msg) => {
            if (stableSpaceMessageId(msg) === messageId) {
              matchedSeq = msg.seq;
              return { ...msg, receipts: nextReceipts };
            }
            return msg;
          });
          if (matchedSeq !== null) {
            const seqKey = matchedSeq;
            setReceiptsBySeq((prev) => ({
              ...prev,
              [seqKey]: nextReceipts,
            }));
          }
          setMessagesBySpace((bySpace) => ({
            ...bySpace,
            [spaceId]: updated,
          }));
          return updated;
        });
      } catch {
        // Fallback if space.receipts is unavailable
      }
    };

    const refreshSpaces = async () => {
      const page = await collaborationCall<{ spaces?: Space[] }>(
        'collaboration',
        'space.list',
        { workspaceId: workspace }
      );
      if (cancelled) return;
      const next = page.spaces ?? [];
      setSpaces(next);
      pruneMembersBySpace(next);
      sessionDispatch({
        type: 'apply',
        apply: (state) => {
          const current = state.selectedId;
          if (
            current.startsWith('direct:') ||
            current.startsWith('unassigned:') ||
            current === VIRTUAL_DEFAULT_SPACE_ID ||
            Boolean(state.activeDirect) ||
            next.some((item) => item.space_id === current)
          ) {
            return state;
          }
          return {
            ...state,
            selectedId: next[0]?.space_id ?? '',
            selectedMemberKey: '',
            activeDirect: null,
          };
        },
      });
    };

    const applyLegacySpaceEventFallback = (
      event: CollaborationSpaceChangedPayload
    ) => {
      const isNonGroupSpaceEvent =
        event.spaceId.startsWith('session:') ||
        event.spaceId.startsWith('unassigned:') ||
        event.spaceId.startsWith('direct:');
      if (
        (!isNonGroupSpaceEvent &&
          event.seq === undefined &&
          event.memberId === undefined) ||
        event.memberId === 'batch_delete' ||
        event.kind === 'space'
      ) {
        void refreshSpaces().catch((cause: unknown) => {
          if (!cancelled) setError(surfaceErrorCopy(cause));
        });
      }
      const currentSelectedId = selectedIdRef.current;
      if (
        (event.memberId || event.kind === 'roster') &&
        getActiveSpaceIds().has(event.spaceId)
      ) {
        void refreshSpaceMembers(event.spaceId).catch((cause: unknown) => {
          if (!cancelled) setError(surfaceErrorCopy(cause));
        });
        void loadConversations();
        if (
          currentSelectedId &&
          currentSelectedId !== VIRTUAL_DEFAULT_SPACE_ID &&
          (event.spaceId === currentSelectedId ||
            event.spaceId === directThreadRef.current)
        ) {
          void syncIncrementalMessages(currentSelectedId).catch(
            (cause: unknown) => {
              if (!cancelled) setError(surfaceErrorCopy(cause));
            }
          );
        }
      }
      if (
        event.seq !== undefined ||
        event.kind === 'message' ||
        event.kind === 'turn'
      ) {
        void loadConversations();
        if (
          currentSelectedId &&
          currentSelectedId !== VIRTUAL_DEFAULT_SPACE_ID &&
          (event.spaceId === currentSelectedId ||
            (Boolean(directThreadRef.current) &&
              event.spaceId === directThreadRef.current))
        ) {
          void syncIncrementalMessages(currentSelectedId).catch(
            (cause: unknown) => {
              if (!cancelled) setError(surfaceErrorCopy(cause));
            }
          );
        }
      }
    };

    const syncSpaceEvents = async (
      spaceId: string,
      hintEvent?: CollaborationSpaceChangedPayload
    ) => {
      if (
        !spaceId ||
        spaceId === VIRTUAL_DEFAULT_SPACE_ID ||
        spaceId.startsWith('unassigned:') ||
        spaceId.startsWith('session:')
      ) {
        if (hintEvent) applyLegacySpaceEventFallback(hintEvent);
        return;
      }
      const local = spaceCursorsRef.current[spaceId];
      const generationChangedFromHint =
        hintEvent?.generation !== undefined &&
        local !== undefined &&
        local.generation > 0 &&
        hintEvent.generation !== local.generation;
      try {
        const page = await collaborationCall<SpaceEventsPage>(
          'collaboration',
          'space.listEvents',
          local && local.cursor > 0 && !generationChangedFromHint
            ? { spaceId, afterSeq: local.cursor, limit: 200 }
            : { spaceId, limit: 200 }
        );
        if (cancelled) return;
        if (
          !page ||
          typeof page !== 'object' ||
          typeof page.generation !== 'number'
        ) {
          if (hintEvent) applyLegacySpaceEventFallback(hintEvent);
          return;
        }
        const generationMismatch =
          generationChangedFromHint ||
          Boolean(page.reset) ||
          (local !== undefined &&
            local.generation > 0 &&
            page.generation !== local.generation);
        const nextCursorState = {
          cursor:
            typeof page.nextSeq === 'number'
              ? page.nextSeq
              : (local?.cursor ?? 0),
          generation: page.generation,
        };
        spaceCursorsRef.current = {
          ...spaceCursorsRef.current,
          [spaceId]: nextCursorState,
        };
        setSpaceCursor(spaceId, nextCursorState);

        const currentSelectedId = selectedIdRef.current;
        const isCurrentSelected =
          currentSelectedId &&
          currentSelectedId !== VIRTUAL_DEFAULT_SPACE_ID &&
          (spaceId === currentSelectedId ||
            (Boolean(directThreadRef.current) &&
              spaceId === directThreadRef.current));

        if (generationMismatch) {
          void refreshSpaces().catch((cause: unknown) => {
            if (!cancelled) setError(surfaceErrorCopy(cause));
          });
          if (getActiveSpaceIds().has(spaceId)) {
            void refreshSpaceMembers(spaceId).catch((cause: unknown) => {
              if (!cancelled) setError(surfaceErrorCopy(cause));
            });
          }
          void loadConversations();
          if (isCurrentSelected) {
            setReceiptsBySeq({});
            void syncIncrementalMessages(currentSelectedId, true).catch(
              (cause: unknown) => {
                if (!cancelled) setError(surfaceErrorCopy(cause));
              }
            );
          }
          return;
        }

        const events = Array.isArray(page.events) ? page.events : [];
        if (events.length === 0) {
          if (hintEvent) applyLegacySpaceEventFallback(hintEvent);
          return;
        }

        let needMessages =
          hintEvent?.kind === 'turn' || hintEvent?.kind === 'message';
        let needRoster = false;
        let needSpace = false;
        const turnMessageIds = new Set<string>();

        for (const item of events) {
          const kind = String(item?.kind ?? '');
          if (kind === 'message') {
            needMessages = true;
          } else if (kind === 'roster') {
            needRoster = true;
          } else if (kind === 'space') {
            needSpace = true;
          } else if (kind === 'turn') {
            const msgId = String(
              item?.messageId ?? item?.message_id ?? ''
            ).trim();
            if (msgId) turnMessageIds.add(msgId);
            needMessages = true;
          }
        }

        if (needSpace || hintEvent?.memberId === 'batch_delete') {
          void refreshSpaces().catch((cause: unknown) => {
            if (!cancelled) setError(surfaceErrorCopy(cause));
          });
        }
        if (needRoster && getActiveSpaceIds().has(spaceId)) {
          void refreshSpaceMembers(spaceId).catch((cause: unknown) => {
            if (!cancelled) setError(surfaceErrorCopy(cause));
          });
        }
        if (needRoster || needMessages || turnMessageIds.size > 0) {
          void loadConversations();
        }
        if (isCurrentSelected) {
          if (needMessages || (needRoster && hintEvent?.memberId)) {
            void syncIncrementalMessages(currentSelectedId).catch(
              (cause: unknown) => {
                if (!cancelled) setError(surfaceErrorCopy(cause));
              }
            );
          }
          for (const msgId of turnMessageIds) {
            void refreshMessageReceipts(spaceId, msgId);
          }
        }
      } catch {
        if (hintEvent) applyLegacySpaceEventFallback(hintEvent);
      }
    };

    if (selectedId && selectedId !== VIRTUAL_DEFAULT_SPACE_ID) {
      const targetSpaceId = directThreadRef.current || selectedId;
      void syncSpaceEvents(targetSpaceId);
    }

    void listenCollaborationSpaceChanged((payload) => {
      const event = parseSpaceChangedEvent(payload);
      if (!event || event.workspaceId !== workspace) return;
      void refreshSidebar();
      void syncSpaceEvents(event.spaceId, event);
    }).then((stop) => {
      if (cancelled) stop();
      else unlisten = stop;
    });

    void backendListen<WorkspaceSessionsChangedPayload>(
      WORKSPACE_SESSIONS_CHANGED_EVENT,
      (payload) => {
        if (cancelled) return;
        const payloadWorkspaceId = String(payload?.workspace_id ?? '').trim();
        const payloadConversationId = String(
          payload?.conversation_id ?? ''
        ).trim();
        if (
          !payloadWorkspaceId ||
          payloadWorkspaceId === workspace ||
          Boolean(payloadConversationId)
        ) {
          void loadConversations();
        }
      }
    ).then((stop) => {
      if (cancelled) stop();
      else unlistenWorkspaceSessions = stop;
    });

    void backendListen<AgentEventEnvelope>(AGENT_EVENTS_CHANNEL, (payload) => {
      if (cancelled || !payload?.event) return;
      const { event } = payload;
      const sessionId = String(payload?.session_id ?? '').trim();
      if (!sessionId) {
        if (
          event.kind === 'connection_status_changed' &&
          event.snapshot?.status !== 'connecting'
        ) {
          setConnectingBotConvIds((current) =>
            current.size === 0 ? current : new Set()
          );
        }
        return;
      }
      if (
        (event.kind === 'connection_status_changed' &&
          event.snapshot?.status === 'connecting') ||
        (event.kind === 'session_created' &&
          event.snapshot?.status === 'creating')
      ) {
        setConnectingBotConvIds((current) => {
          if (current.has(sessionId)) return current;
          const next = new Set(current);
          next.add(sessionId);
          return next;
        });
        return;
      }
      if (
        event.kind === 'session_bind_ready' ||
        event.kind === 'session_load_failed' ||
        event.kind === 'prompt_started' ||
        event.kind === 'turn_completed' ||
        (event.kind === 'session_created' &&
          event.snapshot?.status !== 'creating') ||
        (event.kind === 'connection_status_changed' &&
          event.snapshot?.status !== 'connecting')
      ) {
        setConnectingBotConvIds((current) => {
          if (!current.has(sessionId)) return current;
          const next = new Set(current);
          next.delete(sessionId);
          return next;
        });
      }
    }).then((stop) => {
      if (cancelled) stop();
      else unlistenAgentEvents = stop;
    });

    const handleReconnect = () => {
      void refreshSpaces().catch((cause: unknown) => {
        if (!cancelled) setError(surfaceErrorCopy(cause));
      });
      void loadConversations();
      for (const spaceId of getActiveSpaceIds()) {
        void refreshSpaceMembers(spaceId).catch((cause: unknown) => {
          if (!cancelled) setError(surfaceErrorCopy(cause));
        });
      }
      if (selectedId && selectedId !== VIRTUAL_DEFAULT_SPACE_ID) {
        const targetSpaceId = directThreadRef.current || selectedId;
        void syncSpaceEvents(targetSpaceId);
        void syncIncrementalMessages(selectedId).catch((cause: unknown) => {
          if (!cancelled) setError(surfaceErrorCopy(cause));
        });
      }
    };
    window.addEventListener('online', handleReconnect);
    window.addEventListener('dimo:host-client-changed', handleReconnect);

    return () => {
      cancelled = true;
      unlisten?.();
      unlistenWorkspaceSessions?.();
      unlistenAgentEvents?.();
      window.removeEventListener('online', handleReconnect);
      window.removeEventListener('dimo:host-client-changed', handleReconnect);
    };
  }, [
    applyDirectMessages,
    directThreadRef,
    followThreadBottomRef,
    loadConversations,
    messagesRef,
    openSpaceKey,
    patchSidebarUnread,
    pruneMembersBySpace,
    queryClient,
    refreshSidebar,
    selectedId,
    selectedIdRef,
    sessionDispatch,
    setConnectingBotConvIds,
    setError,
    setMembersBySpace,
    setMessagesBySpace,
    setPendingDirectMessages,
    setReceiptsBySeq,
    setSpaceCursor,
    setSpaces,
    setThreadCardsFor,
    setThreadMessagesFor,
    setThreadPaginationFor,
    setThreadScheduledFor,
    sidebarItemsRef,
    spaceCursorsRef,
    spacesRef,
    unassignedId,
    viewedThreadIdsRef,
    workspace,
  ]);

  useEffect(() => {
    if (sessionWorkspaceRef.current !== workspace) return;
    setSpaceQueuedMessages([]);
    setEditingSpaceMessageId(null);
    setHoveredDelayedMemberKey(null);
    setReceiptsBySeq({});
    const nextDraftKey = spaceComposerDraftKey(
      selectedId,
      activeDirectThreadId,
      workspace
    );
    const restored = composerDraftsRef.current.switchThread(
      nextDraftKey,
      {
        text: draftRef.current,
        images: attachedImagesRef.current,
      },
      activeDraftKeyRef.current
    );
    activeDraftKeyRef.current = nextDraftKey;
    draftRef.current = restored.text;
    attachedImagesRef.current = restored.images;
    setDraft(restored.text);
    replaceDraftRef.current?.(restored.text);
    setAttachedImages(restored.images);
    setError('');
    setOperationId(crypto.randomUUID());
  }, [
    activeDirectThreadId,
    activeDraftKeyRef,
    attachedImagesRef,
    composerDraftsRef,
    draftRef,
    replaceDraftRef,
    selectedId,
    sessionWorkspaceRef,
    setAttachedImages,
    setDraft,
    setEditingSpaceMessageId,
    setError,
    setHoveredDelayedMemberKey,
    setOperationId,
    setReceiptsBySeq,
    setSpaceQueuedMessages,
    workspace,
  ]);

  useEffect(() => {
    if (sessionWorkspaceRef.current !== workspace) return;
    if (!activeDraftKeyRef.current) return;
    composerDraftsRef.current.remember(
      {
        text: draftRef.current,
        images: attachedImagesRef.current,
      },
      activeDraftKeyRef.current
    );
  }, [
    activeDraftKeyRef,
    attachedImages,
    attachedImagesRef,
    composerDraftsRef,
    draft,
    draftRef,
    sessionWorkspaceRef,
    workspace,
  ]);

  useEffect(() => {
    if (hasScopedTarget) return;
    if (!workspace || sessionWorkspaceRef.current !== workspace) return;
    if (!session.selectedId) return;
    composerDraftsRef.current.rememberWorkspaceSession(workspace, session);
  }, [
    composerDraftsRef,
    hasScopedTarget,
    session,
    sessionWorkspaceRef,
    workspace,
  ]);

  useEffect(
    () => () => {
      if (activeDraftKeyRef.current) {
        composerDraftsRef.current.remember(
          {
            text: draftRef.current,
            images: attachedImagesRef.current,
          },
          activeDraftKeyRef.current
        );
      }
      if (
        !hasScopedTarget &&
        sessionWorkspaceRef.current &&
        sessionRef.current.selectedId
      ) {
        composerDraftsRef.current.rememberWorkspaceSession(
          sessionWorkspaceRef.current,
          sessionRef.current
        );
      }
    },
    [
      activeDraftKeyRef,
      attachedImagesRef,
      composerDraftsRef,
      draftRef,
      hasScopedTarget,
      sessionRef,
      sessionWorkspaceRef,
    ]
  );

  useEffect(() => {
    if ((!createMemberOpen && !createOpen) || !workspace) return;
    let cancelled = false;
    void collaborationCall<{ conversations?: ConversationOption[] }>(
      'collaboration',
      'space.listConversations',
      { workspaceId: workspace }
    )
      .then((page) => {
        if (!cancelled) setConversations(page.conversations ?? []);
      })
      .catch((cause: unknown) => {
        if (!cancelled) {
          if (createMemberOpen) setCreateMemberError(surfaceErrorCopy(cause));
          if (createOpen) setCreateError(surfaceErrorCopy(cause));
        }
      });
    void loadRolesAndAgents();
    return () => {
      cancelled = true;
    };
  }, [
    createMemberOpen,
    createOpen,
    loadRolesAndAgents,
    setConversations,
    setCreateError,
    setCreateMemberError,
    workspace,
  ]);
}
