import {
  useEffect,
  useRef,
  type Dispatch,
  type MutableRefObject,
  type SetStateAction,
} from 'react';
import type { DockviewApi } from 'dockview-react';

import type { useOptionalUserSystem } from '@/components/ConfigProvider';
import type { SessionComposerImageAttachment } from '@/components/tasks/follow-up/sessionComposerImages';
import {
  SESSION_AGENT_SWITCHED_EVENT,
  type SessionAgentSwitchedDetail,
} from '@/lib/sessionQueryCache';
import { collaborationCall } from '../collaborationApi';
import type { PreviewTabItem } from '../CollaborationPreviewDockview';
import { COLLABORATION_MEMBERS_CHANGED_EVENT } from '../GroupDetailsMembersTab';
import {
  DEFAULT_MASTER_BOT_AVATAR,
  type MemberBotAvatarConfig,
} from '../MemberBotAvatar';
import {
  spaceComposerDraftKey,
  type SpaceComposerDraftStore,
} from '../spaceComposerDrafts';
import {
  COPY,
  DEFAULT_MASTER_BOT_NAME,
  DEFAULT_MASTER_BOT_PERSONA_PROMPT,
  INITIAL_SPACE_SESSION_STATE,
  agentRoster,
  buildCollabDmBootstrapPrompt,
  directThreadIdFor,
  isPrivateChatKind,
  resolvePrivateChatTarget,
  sidebarMemberToSpaceMember,
  surfaceErrorCopy,
  unassignedSpaceId,
  type ChatListEntry,
  type SidebarItem,
  type SpaceMember,
  type SpaceSessionAction,
  type SpaceSessionState,
} from '../spaceModel';
import { attachSidebarIdentityIds, postDirectMessage } from '../threadApi';
import { buildScopedSpaceSessionState } from './spaceRuntimeHelpers';
import {
  COLLABORATION_FALLBACK_POLL_INTERVAL_MS,
  type AgentOption,
  type ConversationOption,
  type DraftSpaceMemberMeta,
  type RoleOption,
  type Space,
  type SpaceInitialTarget,
  type SpaceMessage,
} from './types';

export interface UseSpaceWorkspaceSyncParams {
  workspace: string;
  initialTarget: SpaceInitialTarget | null;
  hasScopedTarget: boolean;
  userSystemRef: MutableRefObject<ReturnType<typeof useOptionalUserSystem>>;
  sessionDispatch: Dispatch<SpaceSessionAction>;
  sessionRef: MutableRefObject<SpaceSessionState>;
  sessionWorkspaceRef: MutableRefObject<string>;
  selectedId: string;
  selectedIdRef: MutableRefObject<string>;
  directThreadRef: MutableRefObject<string | null>;
  setSelectedId: (value: string | ((current: string) => string)) => void;
  setError: (value: string | ((current: string) => string)) => void;
  setSpaces: Dispatch<SetStateAction<Space[]>>;
  setMembersBySpace: Dispatch<SetStateAction<Record<string, SpaceMember[]>>>;
  setMessagesBySpace: Dispatch<SetStateAction<Record<string, SpaceMessage[]>>>;
  setConversations: Dispatch<SetStateAction<ConversationOption[]>>;
  setPreviewTabs: Dispatch<SetStateAction<PreviewTabItem[]>>;
  setActivePreviewTabId: Dispatch<SetStateAction<string>>;
  previewDockviewApiRef: MutableRefObject<DockviewApi | null>;
  disposePreviewDockviewListeners: () => void;
  paneResizeCleanupRef: MutableRefObject<(() => void) | null>;
  sidebarPointerCleanupRef: MutableRefObject<(() => void) | null>;
  setIsDeleteMode: Dispatch<SetStateAction<boolean>>;
  setSelectedDeleteSpaceIds: Dispatch<SetStateAction<Set<string>>>;
  setSelectedDeleteMemberKeys: Dispatch<SetStateAction<Set<string>>>;
  setVirtualDefaultSpaceName: Dispatch<SetStateAction<string>>;
  setRenameSpaceOpen: Dispatch<SetStateAction<boolean>>;
  setRenameSpaceTargetId: Dispatch<SetStateAction<string>>;
  setRenameSpaceName: Dispatch<SetStateAction<string>>;
  setRenameSpaceError: Dispatch<SetStateAction<string>>;
  setCreateOpen: Dispatch<SetStateAction<boolean>>;
  setDraftMemberMetaByConvId: Dispatch<
    SetStateAction<Record<string, DraftSpaceMemberMeta>>
  >;
  setDraft: Dispatch<SetStateAction<string>>;
  draftRef: MutableRefObject<string>;
  setAttachedImages: Dispatch<
    SetStateAction<SessionComposerImageAttachment[]>
  >;
  attachedImagesRef: MutableRefObject<SessionComposerImageAttachment[]>;
  composerDraftsRef: MutableRefObject<SpaceComposerDraftStore>;
  activeDraftKeyRef: MutableRefObject<string>;
  replaceDraftRef: MutableRefObject<((next: string) => void) | null>;
  setReplyingTo: Dispatch<SetStateAction<{ id: string; text: string } | null>>;
  setActiveNavIndex: Dispatch<SetStateAction<number | null>>;
  setIsAtThreadBottom: Dispatch<SetStateAction<boolean>>;
  followThreadBottomRef: MutableRefObject<boolean>;
  viewedThreadIdsRef: MutableRefObject<Set<string>>;
  overlayOpenedByUserRef: MutableRefObject<boolean>;
  inFlightConversationsRef: MutableRefObject<Promise<void> | null>;
  inFlightRolesAndAgentsRef: MutableRefObject<Promise<{
    roles: RoleOption[];
    agents: AgentOption[];
  }> | null>;
  inFlightSidebarRef: MutableRefObject<Promise<void> | null>;
  sidebarItemsRef: MutableRefObject<SidebarItem[] | null>;
  chatListRef: MutableRefObject<ChatListEntry[]>;
  sessionFocusRef: MutableRefObject<unknown>;
  resetCollaborationLayout: () => void;
  loadConversations: () => Promise<void>;
  loadRolesAndAgents: () => Promise<{
    roles: RoleOption[];
    agents: AgentOption[];
  }>;
  refreshSidebar: () => Promise<void>;
  reloadSpaceMembers: (spaceId: string) => Promise<SpaceMember[]>;
  updateMemberAvatar: (
    keys: ReadonlyArray<string | undefined>,
    config: MemberBotAvatarConfig
  ) => void;
  markBotBootstrapping: (keys: Array<string | null | undefined>) => void;
  clearBotBootstrapping: (keys: Array<string | null | undefined>) => void;
  applyPrivateChatRef: MutableRefObject<
    (spaceId: string, member: SpaceMember, threadId?: string) => void
  >;
}

export function useSpaceWorkspaceSync({
  workspace,
  initialTarget,
  hasScopedTarget,
  userSystemRef,
  sessionDispatch,
  sessionRef,
  sessionWorkspaceRef,
  selectedId,
  selectedIdRef,
  directThreadRef,
  setSelectedId,
  setError,
  setSpaces,
  setMembersBySpace,
  setMessagesBySpace,
  setConversations,
  setPreviewTabs,
  setActivePreviewTabId,
  previewDockviewApiRef,
  disposePreviewDockviewListeners,
  paneResizeCleanupRef,
  sidebarPointerCleanupRef,
  setIsDeleteMode,
  setSelectedDeleteSpaceIds,
  setSelectedDeleteMemberKeys,
  setVirtualDefaultSpaceName,
  setRenameSpaceOpen,
  setRenameSpaceTargetId,
  setRenameSpaceName,
  setRenameSpaceError,
  setCreateOpen,
  setDraftMemberMetaByConvId,
  setDraft,
  draftRef,
  setAttachedImages,
  attachedImagesRef,
  composerDraftsRef,
  activeDraftKeyRef,
  replaceDraftRef,
  setReplyingTo,
  setActiveNavIndex,
  setIsAtThreadBottom,
  followThreadBottomRef,
  viewedThreadIdsRef,
  overlayOpenedByUserRef,
  inFlightConversationsRef,
  inFlightRolesAndAgentsRef,
  inFlightSidebarRef,
  sidebarItemsRef,
  chatListRef,
  sessionFocusRef,
  resetCollaborationLayout,
  loadConversations,
  loadRolesAndAgents,
  refreshSidebar,
  reloadSpaceMembers,
  updateMemberAvatar,
  markBotBootstrapping,
  clearBotBootstrapping,
  applyPrivateChatRef,
}: UseSpaceWorkspaceSyncParams) {
  useEffect(() => {
    setReplyingTo(null);
    setActiveNavIndex(null);
    followThreadBottomRef.current = true;
    setIsAtThreadBottom(true);
  }, [
    followThreadBottomRef,
    selectedId,
    setActiveNavIndex,
    setIsAtThreadBottom,
    setReplyingTo,
  ]);

  useEffect(
    () => () => {
      paneResizeCleanupRef.current?.();
      sidebarPointerCleanupRef.current?.();
      disposePreviewDockviewListeners();
    },
    [
      disposePreviewDockviewListeners,
      paneResizeCleanupRef,
      sidebarPointerCleanupRef,
    ]
  );

  useEffect(() => {
    if (!workspace) return;
    const intervalId = window.setInterval(() => {
      if (
        typeof document !== 'undefined' &&
        document.visibilityState === 'hidden'
      ) {
        return;
      }
      void refreshSidebar();
      void loadConversations();
    }, COLLABORATION_FALLBACK_POLL_INTERVAL_MS);
    return () => {
      window.clearInterval(intervalId);
    };
  }, [loadConversations, refreshSidebar, workspace]);

  useEffect(() => {
    if (typeof window === 'undefined') return;
    const onSessionAgentSwitched = (event: Event) => {
      const detail = (event as CustomEvent<SessionAgentSwitchedDetail>).detail;
      const switchedSessionId = String(detail?.sessionId ?? '').trim();
      const switchedAgentId = String(detail?.agentId ?? '').trim();
      if (!switchedSessionId || !switchedAgentId) return;
      const hasInstanceUpdate = 'providerInstanceId' in (detail ?? {});
      const switchedInstanceId = hasInstanceUpdate
        ? (detail.providerInstanceId ?? null)
        : undefined;
      setConversations((current) => {
        let changed = false;
        const next = current.map((conv) => {
          if (conv.conversation_id !== switchedSessionId) return conv;
          const instanceChanged =
            hasInstanceUpdate &&
            (conv.provider_instance_id ?? null) !== switchedInstanceId;
          if (conv.agent_id === switchedAgentId && !instanceChanged)
            return conv;
          changed = true;
          return {
            ...conv,
            agent_id: switchedAgentId,
            ...(hasInstanceUpdate
              ? { provider_instance_id: switchedInstanceId }
              : {}),
          };
        });
        return changed ? next : current;
      });
      setDraftMemberMetaByConvId((current) => {
        const existing = current[switchedSessionId];
        if (!existing || existing.agentId === switchedAgentId) return current;
        return {
          ...current,
          [switchedSessionId]: {
            ...existing,
            agentId: switchedAgentId,
          },
        };
      });
    };
    window.addEventListener(
      SESSION_AGENT_SWITCHED_EVENT,
      onSessionAgentSwitched
    );
    return () => {
      window.removeEventListener(
        SESSION_AGENT_SWITCHED_EVENT,
        onSessionAgentSwitched
      );
    };
  }, [setConversations, setDraftMemberMetaByConvId]);

  useEffect(() => {
    const onMembersChanged = (event: Event) => {
      const detail = (
        event as CustomEvent<{
          spaceId?: string;
          leadMemberId?: string | null;
        }>
      ).detail;
      const targetSpaceId = detail?.spaceId || selectedId;
      if (targetSpaceId && !targetSpaceId.startsWith('direct:')) {
        void reloadSpaceMembers(targetSpaceId);
        if (
          detail &&
          Object.prototype.hasOwnProperty.call(detail, 'leadMemberId')
        ) {
          const lead = String(detail.leadMemberId ?? '').trim() || undefined;
          setSpaces((current) =>
            current.map((space) =>
              space.space_id === targetSpaceId
                ? { ...space, lead_member_id: lead }
                : space
            )
          );
        }
      }
      void refreshSidebar();
    };
    window.addEventListener(
      COLLABORATION_MEMBERS_CHANGED_EVENT,
      onMembersChanged
    );
    return () => {
      window.removeEventListener(
        COLLABORATION_MEMBERS_CHANGED_EVENT,
        onMembersChanged
      );
    };
  }, [refreshSidebar, reloadSpaceMembers, selectedId, setSpaces]);

  const loadedMemberSpaceKeyRef = useRef('');
  const bootstrappedDefaultBotWorkspaceRef = useRef('');

  useEffect(() => {
    if (sessionWorkspaceRef.current !== workspace) {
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
      const restoredSession =
        (hasScopedTarget
          ? buildScopedSpaceSessionState(initialTarget)
          : composerDraftsRef.current.getWorkspaceSession(workspace)) ??
        INITIAL_SPACE_SESSION_STATE;
      sessionWorkspaceRef.current = workspace;
      selectedIdRef.current = restoredSession.selectedId;
      directThreadRef.current = restoredSession.activeDirect?.threadId ?? null;
      sessionDispatch({
        type: 'apply',
        apply: () => restoredSession,
      });
      const nextDraftKey = spaceComposerDraftKey(
        restoredSession.selectedId,
        restoredSession.activeDirect?.threadId ?? null,
        workspace
      );
      const restoredDraft = composerDraftsRef.current.switchThread(
        nextDraftKey,
        {
          text: draftRef.current,
          images: attachedImagesRef.current,
        },
        activeDraftKeyRef.current
      );
      activeDraftKeyRef.current = nextDraftKey;
      draftRef.current = restoredDraft.text;
      attachedImagesRef.current = restoredDraft.images;
      setDraft(restoredDraft.text);
      replaceDraftRef.current?.(restoredDraft.text);
      setAttachedImages(restoredDraft.images);
    }
    viewedThreadIdsRef.current.clear();
    overlayOpenedByUserRef.current = false;
    loadedMemberSpaceKeyRef.current = '';
    bootstrappedDefaultBotWorkspaceRef.current = '';
    inFlightConversationsRef.current = null;
    inFlightRolesAndAgentsRef.current = null;
    disposePreviewDockviewListeners();
    setMembersBySpace({});
    setMessagesBySpace({});
    setPreviewTabs([]);
    setActivePreviewTabId('');
    previewDockviewApiRef.current = null;
    setIsDeleteMode(false);
    setSelectedDeleteSpaceIds(new Set());
    setSelectedDeleteMemberKeys(new Set());
    setVirtualDefaultSpaceName(COPY.defaultSpaceName);
    setRenameSpaceOpen(false);
    setRenameSpaceTargetId('');
    setRenameSpaceName('');
    setRenameSpaceError('');
    if (!hasScopedTarget) {
      resetCollaborationLayout();
    }
  }, [
    activeDraftKeyRef,
    attachedImagesRef,
    composerDraftsRef,
    directThreadRef,
    disposePreviewDockviewListeners,
    draftRef,
    hasScopedTarget,
    inFlightConversationsRef,
    inFlightRolesAndAgentsRef,
    initialTarget,
    overlayOpenedByUserRef,
    previewDockviewApiRef,
    replaceDraftRef,
    resetCollaborationLayout,
    selectedIdRef,
    sessionDispatch,
    sessionRef,
    sessionWorkspaceRef,
    setActivePreviewTabId,
    setAttachedImages,
    setDraft,
    setIsDeleteMode,
    setMembersBySpace,
    setMessagesBySpace,
    setPreviewTabs,
    setRenameSpaceError,
    setRenameSpaceName,
    setRenameSpaceOpen,
    setRenameSpaceTargetId,
    setSelectedDeleteMemberKeys,
    setSelectedDeleteSpaceIds,
    setVirtualDefaultSpaceName,
    viewedThreadIdsRef,
    workspace,
  ]);

  useEffect(() => {
    if (!workspace) {
      setSpaces([]);
      if (!hasScopedTarget) {
        setSelectedId('');
      }
      setCreateOpen(false);
      return;
    }
    let cancelled = false;
    void collaborationCall<{ spaces?: Space[] }>(
      'collaboration',
      'space.list',
      {
        workspaceId: workspace,
      }
    )
      .then(async (page) => {
        if (cancelled) return;
        const next = page.spaces ?? [];
        setSpaces(next);
        if (next.length > 0) {
          setSelectedId((current) => {
            if (
              current &&
              (hasScopedTarget ||
                current.startsWith('direct:') ||
                current.startsWith('unassigned:') ||
                next.some((item) => item.space_id === current))
            ) {
              return current;
            }
            return next[0]?.space_id || '';
          });
          return;
        }
        if (hasScopedTarget && selectedIdRef.current) {
          return;
        }
        const targetUnassignedId = unassignedSpaceId(workspace);
        const [, unassignedPage, { agents: loadedAgents }] = await Promise.all([
          inFlightSidebarRef.current ?? refreshSidebar(),
          collaborationCall<{ members?: SpaceMember[] }>(
            'collaboration',
            'space.listMembers',
            { spaceId: targetUnassignedId }
          ).catch(() => ({ members: [] as SpaceMember[] })),
          loadRolesAndAgents(),
        ]);
        if (cancelled) return;
        const currentSidebar = sidebarItemsRef.current;
        const unassignedMembers = attachSidebarIdentityIds(
          unassignedPage?.members ?? [],
          currentSidebar
        );
        setMembersBySpace((current) => ({
          ...current,
          [targetUnassignedId]: unassignedMembers,
        }));
        const sidebarGroups = (currentSidebar ?? []).filter(
          (item) => !isPrivateChatKind(item.kind)
        );
        const sidebarDirects = (currentSidebar ?? []).filter(
          (item) => isPrivateChatKind(item.kind) && Boolean(item.member)
        );
        const directRoster = agentRoster(unassignedMembers);
        if (sidebarGroups.length > 0) {
          setSelectedId(
            (current) => current || sidebarGroups[0]?.thread_id || ''
          );
          return;
        }
        if (sidebarDirects.length > 0) {
          const firstDirect = sidebarDirects[0];
          if (
            firstDirect?.member &&
            !sessionFocusRef.current &&
            !selectedIdRef.current
          ) {
            const dmSpaceId =
              firstDirect.space_id ||
              targetUnassignedId ||
              firstDirect.thread_id;
            applyPrivateChatRef.current(
              dmSpaceId,
              sidebarMemberToSpaceMember(firstDirect.member),
              firstDirect.thread_id
            );
          }
          return;
        }
        if (directRoster.length > 0) {
          const firstMember = directRoster[0];
          if (
            firstMember &&
            !sessionFocusRef.current &&
            !selectedIdRef.current
          ) {
            const dmThreadId = directThreadIdFor(firstMember) ?? undefined;
            applyPrivateChatRef.current(
              dmThreadId || targetUnassignedId,
              firstMember,
              dmThreadId
            );
          }
          return;
        }
        if (bootstrappedDefaultBotWorkspaceRef.current === workspace) {
          return;
        }
        bootstrappedDefaultBotWorkspaceRef.current = workspace;
        const configuredExecutor =
          userSystemRef.current?.config?.executor_profile?.executor?.trim() ||
          '';
        const matchedConfiguredAgent = configuredExecutor
          ? loadedAgents.find(
              (item) =>
                item.agent_id.toLowerCase() === configuredExecutor.toLowerCase()
            )?.agent_id
          : undefined;
        const defaultAgentId =
          matchedConfiguredAgent ||
          loadedAgents[0]?.agent_id ||
          configuredExecutor ||
          '';
        const avatarJson = JSON.stringify(DEFAULT_MASTER_BOT_AVATAR);
        const created = await collaborationCall<{
          space_id?: string;
          member_id?: string;
          conversation_id?: string;
          nickname?: string;
          private_thread_id?: string;
          private_conversation_id?: string;
          identity_member_id?: string;
          direct_thread_id?: string;
        }>('collaboration', 'space.createMember', {
          workspaceId: workspace,
          spaceId: '',
          nickname: DEFAULT_MASTER_BOT_NAME,
          source: 'custom',
          avatar: avatarJson,
          color: DEFAULT_MASTER_BOT_AVATAR.color,
          agentId: defaultAgentId,
          modeId: '',
          configValues: {},
          personaPrompt: DEFAULT_MASTER_BOT_PERSONA_PROMPT,
          operationId: crypto.randomUUID(),
        });
        if (cancelled) return;
        const finalNickname = created?.nickname || DEFAULT_MASTER_BOT_NAME;
        const createdConvId =
          created?.private_conversation_id ||
          created?.conversation_id ||
          created?.member_id ||
          '';
        updateMemberAvatar(
          [
            created?.conversation_id,
            created?.private_conversation_id,
            created?.member_id,
            created?.identity_member_id,
            finalNickname,
          ],
          DEFAULT_MASTER_BOT_AVATAR
        );
        if (createdConvId) {
          setDraftMemberMetaByConvId((current) => ({
            ...current,
            [createdConvId]: {
              nickname: finalNickname,
              agentId: defaultAgentId || undefined,
              avatar: DEFAULT_MASTER_BOT_AVATAR,
            },
          }));
        }
        const effectiveSpaceId = created?.space_id || targetUnassignedId;
        await loadConversations();
        if (effectiveSpaceId && !effectiveSpaceId.startsWith('direct:')) {
          await reloadSpaceMembers(effectiveSpaceId);
        }
        if (targetUnassignedId && targetUnassignedId !== effectiveSpaceId) {
          await reloadSpaceMembers(targetUnassignedId);
        }
        await refreshSidebar();
        if (cancelled) return;
        if (
          created?.conversation_id ||
          created?.private_conversation_id ||
          created?.identity_member_id ||
          created?.member_id
        ) {
          const target = resolvePrivateChatTarget({
            created,
            fallbackNickname: finalNickname,
            directSpaceId: targetUnassignedId || effectiveSpaceId,
            chatList: chatListRef.current,
          });
          applyPrivateChatRef.current(
            target.spaceId,
            target.member,
            target.threadId
          );
          if (target.threadId) {
            const bootstrapKeys = [
              target.threadId,
              target.member.conversation_id,
              created?.conversation_id,
              created?.private_conversation_id,
            ];
            markBotBootstrapping(bootstrapKeys);
            void postDirectMessage(
              collaborationCall,
              target.threadId,
              buildCollabDmBootstrapPrompt({
                userName: COPY.you,
                botName: finalNickname,
                personaPrompt: DEFAULT_MASTER_BOT_PERSONA_PROMPT,
                spaceId: target.threadId,
                isMaster: true,
              }),
              crypto.randomUUID()
            )
              .then(() => {
                void refreshSidebar();
              })
              .catch(() => {
                // Greeting is best-effort; the private chat is already open.
              })
              .finally(() => {
                clearBotBootstrapping(bootstrapKeys);
              });
          }
        }
      })
      .catch((cause: unknown) => {
        if (!cancelled) setError(surfaceErrorCopy(cause));
      });
    void loadConversations();
    void loadRolesAndAgents();
    return () => {
      cancelled = true;
    };
  }, [
    applyPrivateChatRef,
    chatListRef,
    clearBotBootstrapping,
    hasScopedTarget,
    inFlightSidebarRef,
    loadConversations,
    loadRolesAndAgents,
    markBotBootstrapping,
    refreshSidebar,
    reloadSpaceMembers,
    selectedIdRef,
    sessionFocusRef,
    setCreateOpen,
    setDraftMemberMetaByConvId,
    setError,
    setMembersBySpace,
    setSelectedId,
    setSpaces,
    sidebarItemsRef,
    updateMemberAvatar,
    userSystemRef,
    workspace,
  ]);

  return {
    loadedMemberSpaceKeyRef,
    bootstrappedDefaultBotWorkspaceRef,
  };
}
