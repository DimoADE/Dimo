import {
  useCallback,
  useEffect,
  useMemo,
  useReducer,
  useRef,
  useState,
} from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';

import { useOptionalUserSystem } from '@/components/ConfigProvider';
import type { SessionComposerImageAttachment } from '@/components/tasks/follow-up/sessionComposerImages';
import { useOptionalPanelActionsContext } from '@/contexts/PanelActionsContext';
import { useOptionalProject } from '@/contexts/ProjectContext';
import { useAttemptRepo } from '@/hooks/useAttemptRepo';
import { useMediaQuery } from '@/hooks/useMediaQuery';
import '@/styles/conversation.css';
import '@/styles/dockview-ayu.css';

import { useCollaborationLayoutStore } from '../collaborationLayoutStore';
import { sharedSpaceComposerDraftStore } from '../spaceComposerDrafts';
import {
  INITIAL_SPACE_SESSION_STATE,
  readSpaceTags,
  sidebarMemberToSpaceMember,
  spaceSessionReducer,
  unassignedSpaceId,
  type ChatListEntry,
  type DeliveryReceipt,
  type SpaceMember,
  type SpaceSessionState,
  type SpaceTagConfig,
} from '../spaceModel';
import {
  collabQueryKeys,
  useCollaborationCacheQuery,
  useCollaborationConversationsQuery,
  useCollaborationSpacesQuery,
  useQueryDataSetter,
} from './queries';
import { createSpaceGroupAndSupervisorRenderers } from './SpaceGroupAndSupervisorRenderer';
import { createSpaceMemberRowRenderers } from './SpaceMemberRowRenderer';
import { createSpaceOverlayRenderer } from './SpaceOverlayDialogRenderer';
import {
  buildScopedSpaceSessionState,
  useStableCallback,
} from './spaceRuntimeHelpers';
import {
  EMPTY_CONVERSATIONS,
  EMPTY_MEMBERS_BY_SPACE,
  EMPTY_MESSAGES_BY_SPACE,
  EMPTY_SPACES,
  type AgentOption,
  type ConversationOption,
  type DraftSpaceMemberMeta,
  type RoleOption,
  type Space,
  type SpaceInitialTarget,
} from './types';
import { useSpaceComposerAndMenus } from './useSpaceComposerAndMenus';
import { useSpaceContactGroups } from './useSpaceContactGroups';
import { useSpaceCrudActions } from './useSpaceCrudActions';
import { useSpacePaneLayout } from './useSpacePaneLayout';
import { useSpacePreviewTabs } from './useSpacePreviewTabs';
import { useSpaceRoster } from './useSpaceRoster';
import { useSpaceSidebarActions } from './useSpaceSidebarActions';
import { useSpaceThreadMessages } from './useSpaceThreadMessages';
import { useSpaceThreadSync } from './useSpaceThreadSync';
import { useSpaceThreadView } from './useSpaceThreadView';
import { useSpaceWorkspaceSync } from './useSpaceWorkspaceSync';

const DEFAULT_MEMBER_AVATAR_COLOR = '#38bdf8';

export function useCollaborationSpaceRuntime(
  workspaceId: string | null,
  options?: { initialTarget?: SpaceInitialTarget | null }
) {
  const initialTarget = options?.initialTarget ?? null;
  const hasScopedTarget = Boolean(initialTarget);
  const { t } = useTranslation('panels');
  const workspace = workspaceId ?? '';
  const workspaceRef = useRef(workspace);
  workspaceRef.current = workspace;
  const unassignedId = workspace ? unassignedSpaceId(workspace) : '';
  const projectContext = useOptionalProject();
  const hostPanelActions = useOptionalPanelActionsContext();
  const { repos } = useAttemptRepo(workspace || undefined);
  const workspacePath = repos[0]?.path;
  const repoIds = useMemo(
    () => repos.map((repo) => repo.id).filter(Boolean),
    [repos]
  );
  const queryClient = useQueryClient();
  const userSystem = useOptionalUserSystem();
  const userSystemRef = useRef(userSystem);
  userSystemRef.current = userSystem;
  const promptEnhancementEnabled =
    userSystem?.config?.prompt_enhancement_enabled === true;

  const composerFileInputRef = useRef<HTMLInputElement | null>(null);
  const composerContainerRef = useRef<HTMLDivElement | null>(null);
  const threadLogRef = useRef<HTMLDivElement | null>(null);
  const messageItemRefs = useRef<Map<string, HTMLElement>>(new Map());
  const followThreadBottomRef = useRef(true);
  const ignoreThreadScrollRef = useRef(false);
  const [isAtThreadBottom, setIsAtThreadBottom] = useState(true);
  const [activeNavIndex, setActiveNavIndex] = useState<number | null>(null);
  const [topMemberBarExpanded, setTopMemberBarExpanded] = useState(true);

  const [session, sessionDispatch] = useReducer(
    spaceSessionReducer,
    { workspace, initialTarget },
    (init) =>
      buildScopedSpaceSessionState(init.initialTarget) ??
      sharedSpaceComposerDraftStore.getWorkspaceSession(init.workspace) ??
      INITIAL_SPACE_SESSION_STATE
  );
  const sessionRef = useRef(session);
  sessionRef.current = session;
  const sessionWorkspaceRef = useRef(workspace);
  const selectedId = session.selectedId;
  const selectedMemberKey = session.selectedMemberKey;
  const activeDirect = session.activeDirect;
  const expanded = session.expanded;
  const error = session.error;
  const selectedIdRef = useRef(selectedId);
  selectedIdRef.current = selectedId;

  const setSelectedId = useCallback(
    (value: string | ((current: string) => string)) => {
      sessionDispatch({
        type: 'apply',
        apply: (state) => ({
          ...state,
          selectedId:
            typeof value === 'function' ? value(state.selectedId) : value,
        }),
      });
    },
    []
  );
  const setSelectedMemberKey = useCallback(
    (value: string | ((current: string) => string)) => {
      sessionDispatch({
        type: 'apply',
        apply: (state) => ({
          ...state,
          selectedMemberKey:
            typeof value === 'function'
              ? value(state.selectedMemberKey)
              : value,
        }),
      });
    },
    []
  );
  const setActiveDirect = useCallback(
    (
      value:
        | SpaceSessionState['activeDirect']
        | ((
            current: SpaceSessionState['activeDirect']
          ) => SpaceSessionState['activeDirect'])
    ) => {
      sessionDispatch({
        type: 'apply',
        apply: (state) => ({
          ...state,
          activeDirect:
            typeof value === 'function' ? value(state.activeDirect) : value,
        }),
      });
    },
    []
  );
  const setExpanded = useCallback(
    (
      value:
        | Record<string, boolean>
        | ((current: Record<string, boolean>) => Record<string, boolean>)
    ) => {
      sessionDispatch({
        type: 'apply',
        apply: (state) => ({
          ...state,
          expanded: typeof value === 'function' ? value(state.expanded) : value,
        }),
      });
    },
    []
  );
  const setError = useCallback(
    (value: string | ((current: string) => string)) => {
      sessionDispatch({
        type: 'apply',
        apply: (state) => ({
          ...state,
          error: typeof value === 'function' ? value(state.error) : value,
        }),
      });
    },
    []
  );

  const spacesQuery = useCollaborationSpacesQuery(workspace);
  const spaces = spacesQuery.data ?? EMPTY_SPACES;
  const spacesRef = useRef(spaces);
  spacesRef.current = spaces;
  const setSpaces = useQueryDataSetter<Space[]>(
    collabQueryKeys.spaces(workspace),
    EMPTY_SPACES
  );

  const membersBySpaceQuery = useCollaborationCacheQuery(
    collabQueryKeys.membersBySpace(workspace),
    EMPTY_MEMBERS_BY_SPACE
  );
  const membersBySpace = membersBySpaceQuery.data ?? EMPTY_MEMBERS_BY_SPACE;
  const setMembersBySpace = useQueryDataSetter(
    collabQueryKeys.membersBySpace(workspace),
    EMPTY_MEMBERS_BY_SPACE
  );

  const messagesBySpaceQuery = useCollaborationCacheQuery(
    collabQueryKeys.messagesBySpace(workspace),
    EMPTY_MESSAGES_BY_SPACE
  );
  const messagesBySpace = messagesBySpaceQuery.data ?? EMPTY_MESSAGES_BY_SPACE;
  const setMessagesBySpace = useQueryDataSetter(
    collabQueryKeys.messagesBySpace(workspace),
    EMPTY_MESSAGES_BY_SPACE
  );

  const [receiptsBySeq, setReceiptsBySeq] = useState<
    Record<number, DeliveryReceipt[]>
  >({});

  const conversationsQuery = useCollaborationConversationsQuery(workspace);
  const conversations = conversationsQuery.data ?? EMPTY_CONVERSATIONS;
  const setConversations = useQueryDataSetter<ConversationOption[]>(
    collabQueryKeys.conversations(workspace),
    EMPTY_CONVERSATIONS
  );

  const [roles, setRoles] = useState<RoleOption[]>([]);
  const [agents, setAgents] = useState<AgentOption[]>([]);
  const [spaceTags, setSpaceTags] = useState<Record<string, SpaceTagConfig>>(
    () => readSpaceTags()
  );
  const [draftMemberMetaByConvId, setDraftMemberMetaByConvId] = useState<
    Record<string, DraftSpaceMemberMeta>
  >({});

  // Shared coordination refs bridging hooks without circular dependencies
  const directThreadRef = useRef<string | null>(null);
  const chatListRef = useRef<ChatListEntry[]>([]);
  const viewedThreadIdsRef = useRef<Set<string>>(new Set());
  const inFlightConversationsRef = useRef<Promise<void> | null>(null);
  const inFlightRolesAndAgentsRef = useRef<Promise<{
    roles: RoleOption[];
    agents: AgentOption[];
  }> | null>(null);
  const paneResizeCleanupRef = useRef<(() => void) | null>(null);
  const sidebarPointerCleanupRef = useRef<(() => void) | null>(null);
  const suppressNextMemberClickRef = useRef(false);
  const overlayOpenedByUserRef = useRef(false);
  const sentAttachmentsRef = useRef<SessionComposerImageAttachment[]>([]);
  const replaceDraftRef = useRef<((next: string) => void) | null>(null);
  const closeAllOverlaysRef = useRef<() => void>(() => {});
  const onRolesAgentsLoadedRef = useRef<
    (nextRoles: RoleOption[], nextAgents: AgentOption[]) => void
  >(() => {});
  const supervisorEntryRef = useRef<Extract<
    ChatListEntry,
    { type: 'direct' }
  > | null>(null);
  const isSpaceMemberRef = useRef<
    (
      spaceId: string,
      conversationId: string,
      memberId?: string,
      nickname?: string
    ) => boolean
  >(() => false);

  const phone = useMediaQuery('(max-width: 768px)');
  const {
    isSpacesVisible,
    isThreadVisible,
    isPreviewVisible,
    setSpacesVisible,
    setThreadVisible,
    setPreviewVisible,
    setHasOpenedSpaceThread,
    setHasMountedPreviewTabs,
    sessionFocus,
    consumeSessionFocus,
    spaceCursors,
    setSpaceCursor,
    resetCollaborationLayout,
  } = useCollaborationLayoutStore();
  const sessionFocusRef = useRef(sessionFocus);
  sessionFocusRef.current = sessionFocus;
  const spaceCursorsRef = useRef(spaceCursors);
  spaceCursorsRef.current = spaceCursors;

  // 1. Contact groups & sidebar feed
  const contactGroupsState = useSpaceContactGroups({
    workspace,
    workspaceRef,
    t,
    selectedIdRef,
    directThreadRef,
    followThreadBottomRef,
    viewedThreadIdsRef,
    setMembersBySpace,
  });

  // 2. Thread message query, pagination, & direct message cache
  const threadMessagesState = useSpaceThreadMessages({
    queryClient,
    activeDirect,
    selectedId,
    sidebarAvailable: contactGroupsState.sidebarAvailable,
    directThreadRef,
    viewedThreadIdsRef,
    chatListRef,
    setMessagesBySpace,
    patchSidebarUnread: contactGroupsState.patchSidebarUnread,
  });

  // 3. Roster, avatars, bot timeline, mentions, & metadata fetchers
  const rosterState = useSpaceRoster({
    workspace,
    workspaceRef,
    unassignedId,
    initialTarget,
    selectedId,
    selectedMemberKey,
    activeDirect,
    activeDirectThreadId: threadMessagesState.activeDirectThreadId,
    expanded,
    spaces,
    membersBySpace,
    setMembersBySpace,
    messages: threadMessagesState.messages,
    messagesBySpace,
    conversations,
    setConversations,
    setRoles,
    setAgents,
    spaceTags,
    sidebarItems: contactGroupsState.sidebarItems,
    sidebarItemsRef: contactGroupsState.sidebarItemsRef,
    draftMemberMetaByConvId,
    inFlightConversationsRef,
    inFlightRolesAndAgentsRef,
    onRolesAgentsLoadedRef,
  });

  // 4. Preview Dockview tabs, details panels, & space/member navigation
  const previewTabsState = useSpacePreviewTabs({
    workspace,
    workspacePath,
    initialTarget,
    projectContext,
    hostPanelActions,
    isPreviewVisible,
    setPreviewVisible,
    setThreadVisible,
    selected: rosterState.selected,
    selectedId,
    activeDirectThreadId: threadMessagesState.activeDirectThreadId,
    activeChatRoster: rosterState.activeChatRoster,
    setSelectedId,
    setSelectedMemberKey,
    setActiveDirect,
    setExpanded,
    spaces,
    membersBySpace,
    setMembersBySpace,
    messages: threadMessagesState.messages,
    messagesRef: threadMessagesState.messagesRef,
    messagesBySpace,
    conversationById: rosterState.conversationById,
    spaceTags,
    sidebarItems: contactGroupsState.sidebarItems,
    sidebarItemsRef: contactGroupsState.sidebarItemsRef,
    patchSidebarUnread: contactGroupsState.patchSidebarUnread,
    draftMemberMetaByConvId,
    directThreadRef,
    viewedThreadIdsRef,
    followThreadBottomRef,
    chatListRef,
    closeAllOverlaysRef,
    getMemberAvatar: rosterState.getMemberAvatar,
    markMemberConversationViewed: rosterState.markMemberConversationViewed,
    getMemberLastMessageInSpace: rosterState.getMemberLastMessageInSpace,
  });

  // 5. CRUD dialogs, rename, tag updates, & batch delete
  const crudState = useSpaceCrudActions({
    workspace,
    unassignedId,
    phone,
    t,
    defaultMemberAvatarColor: DEFAULT_MEMBER_AVATAR_COLOR,
    hostPanelActions,
    setSpacesVisible,
    setThreadVisible,
    selectedId,
    selectedIdRef,
    setSelectedId,
    setExpanded,
    setError,
    sessionDispatch,
    spaces,
    setSpaces,
    membersBySpace,
    setMembersBySpace,
    roles,
    agents,
    spaceTags,
    setSpaceTags,
    sidebarItems: contactGroupsState.sidebarItems,
    setSidebarItems: contactGroupsState.setSidebarItems,
    sidebarItemsRef: contactGroupsState.sidebarItemsRef,
    refreshSidebar: contactGroupsState.refreshSidebar,
    conversationById: rosterState.conversationById,
    memberNicknameByConversationId: rosterState.memberNicknameByConversationId,
    allExistingNicknames: rosterState.allExistingNicknames,
    allWorkspaceMembers: rosterState.allWorkspaceMembers,
    draftMemberMetaByConvId,
    setDraftMemberMetaByConvId,
    updateMemberAvatar: rosterState.updateMemberAvatar,
    markBotBootstrapping: rosterState.markBotBootstrapping,
    clearBotBootstrapping: rosterState.clearBotBootstrapping,
    loadConversations: rosterState.loadConversations,
    reloadSpaceMembers: rosterState.reloadSpaceMembers,
    selectSpace: previewTabsState.selectSpace,
    openPrivateChat: previewTabsState.openPrivateChat,
    memberTabTitleFor: previewTabsState.memberTabTitleFor,
    previewTabs: previewTabsState.previewTabs,
    setPreviewTabs: previewTabsState.setPreviewTabs,
    previewDockviewApiRef: previewTabsState.previewDockviewApiRef,
    chatListRef,
    overlayOpenedByUserRef,
    closeAllOverlaysRef,
    onRolesAgentsLoadedRef,
    supervisorEntryRef,
    isSpaceMemberRef,
  });

  // 6. Pane layout & resize handles
  const paneLayoutState = useSpacePaneLayout({
    phone,
    isSpacesVisible,
    isThreadVisible,
    isPreviewVisible,
    setHasOpenedSpaceThread,
    setHasMountedPreviewTabs,
    selected: rosterState.selected,
    selectedId,
    spaces,
    error,
    hasActiveOverlay: crudState.hasActiveOverlay,
    hasMountedPreviewTabs: previewTabsState.hasMountedPreviewTabs,
    paneResizeCleanupRef,
  });

  // 7. Composer, drafts, prompt enhancement, attachments, send, & menus
  const composerState = useSpaceComposerAndMenus({
    workspace,
    queryClient,
    projectContext,
    selected: rosterState.selected,
    selectedId,
    selectedIdRef,
    activeDirectThreadId: threadMessagesState.activeDirectThreadId,
    directThreadRef,
    messages: threadMessagesState.messages,
    messagesRef: threadMessagesState.messagesRef,
    scheduledMessages: threadMessagesState.scheduledMessages,
    activeChatRoster: rosterState.activeChatRoster,
    allWorkspaceMembers: rosterState.allWorkspaceMembers,
    visibleRoster: rosterState.visibleRoster,
    isBotSessionLoading: rosterState.isBotSessionLoading,
    composerContainerRef,
    followThreadBottomRef,
    replaceDraftRef,
    sentAttachmentsRef,
    setIsAtThreadBottom,
    setError,
    setReceiptsBySeq,
    setPendingDirectMessages: threadMessagesState.setPendingDirectMessages,
    setContactMenu: contactGroupsState.setContactMenu,
    setThreadMessagesFor: threadMessagesState.setThreadMessagesFor,
    setThreadScheduledFor: threadMessagesState.setThreadScheduledFor,
    setScheduledMessages: threadMessagesState.setScheduledMessages,
    applyDirectMessages: threadMessagesState.applyDirectMessages,
    loadConversations: rosterState.loadConversations,
    refreshSidebar: contactGroupsState.refreshSidebar,
    openSpaceCollectionTab: previewTabsState.openSpaceCollectionTab,
    openPrivateChat: previewTabsState.openPrivateChat,
    selectMemberForPreview: previewTabsState.selectMemberForPreview,
    getMemberAvatar: rosterState.getMemberAvatar,
  });

  // 8. Thread view clusters, nav entries, approval cards, & scroll pinning
  const threadViewState = useSpaceThreadView({
    t,
    selected: rosterState.selected,
    selectedId,
    selectedIdRef,
    activeDirectThreadId: threadMessagesState.activeDirectThreadId,
    directThreadRef,
    messages: threadMessagesState.messages,
    messagesRef: threadMessagesState.messagesRef,
    threadCards: threadMessagesState.threadCards,
    pendingDirectMessages: threadMessagesState.pendingDirectMessages,
    members: rosterState.members,
    visibleRoster: rosterState.visibleRoster,
    workingMembersCount: rosterState.workingMembers.length,
    workingConversationIdsCount: rosterState.workingConversationIds.length,
    sidebarItemsRef: contactGroupsState.sidebarItemsRef,
    viewedThreadIdsRef,
    threadLogRef,
    messageItemRefs,
    followThreadBottomRef,
    ignoreThreadScrollRef,
    setIsAtThreadBottom,
    setActiveNavIndex,
    setError,
    patchSidebarUnread: contactGroupsState.patchSidebarUnread,
    setThreadCardsFor: threadMessagesState.setThreadCardsFor,
  });

  // 9. Sidebar search, filtering, drag-and-drop, supervisor, & context menus
  const sidebarState = useSpaceSidebarActions({
    workspace,
    unassignedId,
    workspacePath,
    projectContext,
    t,
    activeDirectThreadId: threadMessagesState.activeDirectThreadId,
    spaces,
    setSpaces,
    membersBySpace,
    setMembersBySpace,
    conversations,
    conversationById: rosterState.conversationById,
    roles,
    agents,
    sidebarItems: contactGroupsState.sidebarItems,
    setSidebarItems: contactGroupsState.setSidebarItems,
    sidebarItemsRef: contactGroupsState.sidebarItemsRef,
    sidebarAvailable: contactGroupsState.sidebarAvailable,
    sidebarSupervisorId: contactGroupsState.sidebarSupervisorId,
    setSidebarSupervisorId: contactGroupsState.setSidebarSupervisorId,
    supervisorOverride: contactGroupsState.supervisorOverride,
    setSupervisorOverride: contactGroupsState.setSupervisorOverride,
    contactGroups: contactGroupsState.contactGroups,
    contactChrome: contactGroupsState.contactChrome,
    persistContactChrome: contactGroupsState.persistContactChrome,
    setContactMenu: contactGroupsState.setContactMenu,
    setRenamingGroupId: contactGroupsState.setRenamingGroupId,
    moveContactToSection: contactGroupsState.moveContactToSection,
    createGroup: contactGroupsState.createGroup,
    deleteGroup: contactGroupsState.deleteGroup,
    inFlightSidebarRef: contactGroupsState.inFlightSidebarRef,
    refreshSidebar: contactGroupsState.refreshSidebar,
    patchSidebarUnread: contactGroupsState.patchSidebarUnread,
    viewedThreadIdsRef,
    memberNicknameByConversationId: rosterState.memberNicknameByConversationId,
    allWorkspaceMembers: rosterState.allWorkspaceMembers,
    selectedSpaceMemberConvIds: crudState.selectedSpaceMemberConvIds,
    setSelectedDeleteMemberKeys: crudState.setSelectedDeleteMemberKeys,
    setError,
    sessionDispatch,
    pruneMembersBySpace: rosterState.pruneMembersBySpace,
    reloadSpaceMembers: rosterState.reloadSpaceMembers,
    loadConversations: rosterState.loadConversations,
    selectSpace: previewTabsState.selectSpace,
    openPrivateChat: previewTabsState.openPrivateChat,
    addMemberToSpace: crudState.addMemberToSpace,
    getMemberAvatar: rosterState.getMemberAvatar,
    openAssistantDetailsForDirectEntry:
      previewTabsState.openAssistantDetailsForDirectEntry,
    setRenameSpaceId: crudState.setRenameSpaceId,
    setRenameConversationId: crudState.setRenameConversationId,
    setRenameNickname: crudState.setRenameNickname,
    setRenameAvatar: crudState.setRenameAvatar,
    setRenameOperationId: crudState.setRenameOperationId,
    setRenameError: crudState.setRenameError,
    setRenameOpen: crudState.setRenameOpen,
    setRenameSpaceTargetId: crudState.setRenameSpaceTargetId,
    setRenameSpaceName: crudState.setRenameSpaceName,
    setRenameSpaceError: crudState.setRenameSpaceError,
    setRenameSpaceOpen: crudState.setRenameSpaceOpen,
    chatListRef,
    suppressNextMemberClickRef,
    sidebarPointerCleanupRef,
    supervisorEntryRef,
    isSpaceMemberRef,
  });

  // 10. Workspace lifecycle & bootstrap sync (must run before thread sync)
  const { loadedMemberSpaceKeyRef, bootstrappedDefaultBotWorkspaceRef } =
    useSpaceWorkspaceSync({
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
      setPreviewTabs: previewTabsState.setPreviewTabs,
      setActivePreviewTabId: previewTabsState.setActivePreviewTabId,
      previewDockviewApiRef: previewTabsState.previewDockviewApiRef,
      disposePreviewDockviewListeners:
        previewTabsState.disposePreviewDockviewListeners,
      paneResizeCleanupRef,
      sidebarPointerCleanupRef,
      setIsDeleteMode: crudState.setIsDeleteMode,
      setSelectedDeleteSpaceIds: crudState.setSelectedDeleteSpaceIds,
      setSelectedDeleteMemberKeys: crudState.setSelectedDeleteMemberKeys,
      setVirtualDefaultSpaceName: crudState.setVirtualDefaultSpaceName,
      setRenameSpaceOpen: crudState.setRenameSpaceOpen,
      setRenameSpaceTargetId: crudState.setRenameSpaceTargetId,
      setRenameSpaceName: crudState.setRenameSpaceName,
      setRenameSpaceError: crudState.setRenameSpaceError,
      setCreateOpen: crudState.setCreateOpen,
      setDraftMemberMetaByConvId,
      setDraft: composerState.setDraft,
      draftRef: composerState.draftRef,
      setAttachedImages: composerState.setAttachedImages,
      attachedImagesRef: composerState.attachedImagesRef,
      composerDraftsRef: composerState.composerDraftsRef,
      activeDraftKeyRef: composerState.activeDraftKeyRef,
      replaceDraftRef,
      setReplyingTo: composerState.setReplyingTo,
      setActiveNavIndex,
      setIsAtThreadBottom,
      followThreadBottomRef,
      viewedThreadIdsRef,
      overlayOpenedByUserRef,
      inFlightConversationsRef,
      inFlightRolesAndAgentsRef,
      inFlightSidebarRef: contactGroupsState.inFlightSidebarRef,
      sidebarItemsRef: contactGroupsState.sidebarItemsRef,
      chatListRef,
      sessionFocusRef,
      resetCollaborationLayout,
      loadConversations: rosterState.loadConversations,
      loadRolesAndAgents: rosterState.loadRolesAndAgents,
      refreshSidebar: contactGroupsState.refreshSidebar,
      reloadSpaceMembers: rosterState.reloadSpaceMembers,
      updateMemberAvatar: rosterState.updateMemberAvatar,
      markBotBootstrapping: rosterState.markBotBootstrapping,
      clearBotBootstrapping: rosterState.clearBotBootstrapping,
      applyPrivateChatRef: previewTabsState.applyPrivateChatRef,
    });

  // 11. Active thread message/event sync & draft persistence
  useSpaceThreadSync({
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
    activeDirectThreadId: threadMessagesState.activeDirectThreadId,
    directThreadRef,
    setError,
    spaces,
    setSpaces,
    spacesRef,
    setMembersBySpace,
    setMessagesBySpace,
    setConversations,
    setReceiptsBySeq,
    setPendingDirectMessages: threadMessagesState.setPendingDirectMessages,
    setConnectingBotConvIds: rosterState.setConnectingBotConvIds,
    createOpen: crudState.createOpen,
    setCreateError: crudState.setCreateError,
    createMemberOpen: crudState.createMemberOpen,
    setCreateMemberError: crudState.setCreateMemberError,
    draft: composerState.draft,
    setDraft: composerState.setDraft,
    draftRef: composerState.draftRef,
    attachedImages: composerState.attachedImages,
    setAttachedImages: composerState.setAttachedImages,
    attachedImagesRef: composerState.attachedImagesRef,
    composerDraftsRef: composerState.composerDraftsRef,
    activeDraftKeyRef: composerState.activeDraftKeyRef,
    replaceDraftRef,
    setOperationId: composerState.setOperationId,
    setSpaceQueuedMessages: composerState.setSpaceQueuedMessages,
    setEditingSpaceMessageId: composerState.setEditingSpaceMessageId,
    setHoveredDelayedMemberKey: composerState.setHoveredDelayedMemberKey,
    followThreadBottomRef,
    viewedThreadIdsRef,
    sidebarItemsRef: contactGroupsState.sidebarItemsRef,
    messagesRef: threadMessagesState.messagesRef,
    spaceCursorsRef,
    setSpaceCursor,
    loadedMemberSpaceKeyRef,
    openSpaceKey: rosterState.openSpaceKey,
    loadConversations: rosterState.loadConversations,
    loadRolesAndAgents: rosterState.loadRolesAndAgents,
    refreshSidebar: contactGroupsState.refreshSidebar,
    pruneMembersBySpace: rosterState.pruneMembersBySpace,
    patchSidebarUnread: contactGroupsState.patchSidebarUnread,
    applyDirectMessages: threadMessagesState.applyDirectMessages,
    setThreadPaginationFor: threadMessagesState.setThreadPaginationFor,
    setThreadCardsFor: threadMessagesState.setThreadCardsFor,
    setThreadMessagesFor: threadMessagesState.setThreadMessagesFor,
    setThreadScheduledFor: threadMessagesState.setThreadScheduledFor,
  });

  // Apply pending session focus AFTER workspace sync resets state on mount.
  useEffect(() => {
    if (!sessionFocus || !workspace) return;
    const focus = sessionFocus;
    consumeSessionFocus();
    const member: SpaceMember = {
      kind: 'agent',
      member_id: focus.memberId,
      nickname: focus.memberName,
      conversation_id: focus.conversationId,
    };
    const thread = {
      kind: focus.threadKind,
      name: focus.threadName,
    };
    if (focus.threadKind === 'group') {
      previewTabsState.applySelectSpaceRef.current(focus.threadId);
      previewTabsState.applySessionFocusRef.current(
        focus.threadId,
        member,
        focus.conversationId,
        thread
      );
      return;
    }
    const sidebar = contactGroupsState.sidebarItems?.find(
      (item) => item.thread_id === focus.threadId
    );
    const spaceId =
      sidebar?.space_id || unassignedId || unassignedSpaceId(workspace);
    const resolvedMember = sidebar?.member
      ? sidebarMemberToSpaceMember(sidebar.member)
      : member;
    previewTabsState.applyPrivateChatRef.current(
      spaceId,
      resolvedMember,
      focus.threadId
    );
    previewTabsState.applySessionFocusRef.current(
      spaceId,
      resolvedMember,
      focus.conversationId,
      thread
    );
  }, [
    consumeSessionFocus,
    contactGroupsState.sidebarItems,
    previewTabsState.applyPrivateChatRef,
    previewTabsState.applySelectSpaceRef,
    previewTabsState.applySessionFocusRef,
    sessionFocus,
    unassignedId,
    workspace,
  ]);

  // 12. Sidebar & overlay renderers
  const {
    renderChatMeta,
    nestedSessionList,
    renderMemberRow,
    renderDirectChatRow,
  } = createSpaceMemberRowRenderers({
    t,
    workspace,
    selectedId,
    activeDirectThreadId: threadMessagesState.activeDirectThreadId,
    selectedMemberKey,
    activePreviewTabId: previewTabsState.activePreviewTabId,
    conversationById: rosterState.conversationById,
    draftMemberMetaByConvId,
    defaultWorkspaceName: sidebarState.defaultWorkspaceName,
    projectContext,
    renameOpen: crudState.renameOpen,
    renameSpaceId: crudState.renameSpaceId,
    renameConversationId: crudState.renameConversationId,
    renameNickname: crudState.renameNickname,
    renameAvatar: crudState.renameAvatar,
    renameError: crudState.renameError,
    setRenameOpen: crudState.setRenameOpen,
    setRenameSpaceId: crudState.setRenameSpaceId,
    setRenameConversationId: crudState.setRenameConversationId,
    setRenameNickname: crudState.setRenameNickname,
    setRenameAvatar: crudState.setRenameAvatar,
    setRenameOperationId: crudState.setRenameOperationId,
    setRenameError: crudState.setRenameError,
    renameMember: crudState.renameMember,
    isDeleteMode: crudState.isDeleteMode,
    selectedDeleteMemberKeys: crudState.selectedDeleteMemberKeys,
    handleToggleMemberDelete: crudState.handleToggleMemberDelete,
    getMemberLastMessageInSpace: rosterState.getMemberLastMessageInSpace,
    draggingMember: sidebarState.draggingMember,
    setDraggingMember: sidebarState.setDraggingMember,
    setPointerDragCursor: sidebarState.setPointerDragCursor,
    setDropTargetSpaceId: sidebarState.setDropTargetSpaceId,
    setIsSupervisorDropTarget: sidebarState.setIsSupervisorDropTarget,
    startSidebarPointerDrag: sidebarState.startSidebarPointerDrag,
    directThreadIdForMember: sidebarState.directThreadIdForMember,
    memberHoverCursorPos: sidebarState.memberHoverCursorPos,
    setMemberHoverCursorPos: sidebarState.setMemberHoverCursorPos,
    suppressNextMemberClickRef,
    openPrivateChat: previewTabsState.openPrivateChat,
    openSpaceSession: sidebarState.openSpaceSession,
    getMemberAvatar: rosterState.getMemberAvatar,
  });

  const {
    renderSupervisorSlot,
    renderSpaceGroup,
    renderChatEntry,
    renderSectionEntry,
  } = createSpaceGroupAndSupervisorRenderers({
    t,
    selectedId,
    activeDirectThreadId: threadMessagesState.activeDirectThreadId,
    selectedMemberKey,
    activePreviewTabId: previewTabsState.activePreviewTabId,
    hasActiveOverlay: crudState.hasActiveOverlay,
    contactChrome: contactGroupsState.contactChrome,
    supervisorEntry: sidebarState.supervisorEntry,
    isSupervisorDropTarget: sidebarState.isSupervisorDropTarget,
    setIsSupervisorDropTarget: sidebarState.setIsSupervisorDropTarget,
    sidebarDropTarget: sidebarState.sidebarDropTarget,
    draggingMember: sidebarState.draggingMember,
    setDraggingMember: sidebarState.setDraggingMember,
    setPointerDragCursor: sidebarState.setPointerDragCursor,
    dropTargetSpaceId: sidebarState.dropTargetSpaceId,
    setDropTargetSpaceId: sidebarState.setDropTargetSpaceId,
    assignSupervisor: sidebarState.assignSupervisor,
    conversationById: rosterState.conversationById,
    membersBySpace,
    unassignedMembers: rosterState.unassignedMembers,
    messages: threadMessagesState.messages,
    messagesBySpace,
    spaceTags,
    isDeleteMode: crudState.isDeleteMode,
    selectedDeleteSpaceIds: crudState.selectedDeleteSpaceIds,
    handleToggleSpaceDelete: crudState.handleToggleSpaceDelete,
    renameOpen: crudState.renameOpen,
    renameSpaceId: crudState.renameSpaceId,
    renameConversationId: crudState.renameConversationId,
    renameNickname: crudState.renameNickname,
    renameAvatar: crudState.renameAvatar,
    renameError: crudState.renameError,
    setRenameOpen: crudState.setRenameOpen,
    setRenameNickname: crudState.setRenameNickname,
    setRenameAvatar: crudState.setRenameAvatar,
    setRenameOperationId: crudState.setRenameOperationId,
    setRenameError: crudState.setRenameError,
    renameMember: crudState.renameMember,
    renameSpaceOpen: crudState.renameSpaceOpen,
    renameSpaceTargetId: crudState.renameSpaceTargetId,
    renameSpaceName: crudState.renameSpaceName,
    renameSpaceError: crudState.renameSpaceError,
    setRenameSpaceOpen: crudState.setRenameSpaceOpen,
    setRenameSpaceTargetId: crudState.setRenameSpaceTargetId,
    setRenameSpaceName: crudState.setRenameSpaceName,
    setRenameSpaceError: crudState.setRenameSpaceError,
    renameSpace: crudState.renameSpace,
    startSidebarPointerDrag: sidebarState.startSidebarPointerDrag,
    directThreadIdForMember: sidebarState.directThreadIdForMember,
    suppressNextMemberClickRef,
    openPrivateChat: previewTabsState.openPrivateChat,
    openRowContactMenu: sidebarState.openRowContactMenu,
    isSpaceMember: sidebarState.isSpaceMember,
    addMemberToSpace: crudState.addMemberToSpace,
    selectSpace: previewTabsState.selectSpace,
    closeAllOverlays: crudState.closeAllOverlays,
    setSelectedId,
    setThreadVisible,
    setExpanded,
    updateSpaceTag: crudState.updateSpaceTag,
    getMemberAvatar: rosterState.getMemberAvatar,
    renderChatMeta,
    renderDirectChatRow,
    nestedSessionList,
  });

  const { renderMessageAreaOverlay } = createSpaceOverlayRenderer({
    t,
    hasActiveOverlay: crudState.hasActiveOverlay,
    closeAllOverlays: crudState.closeAllOverlays,
    createOpen: crudState.createOpen,
    spaceName: crudState.spaceName,
    setSpaceName: crudState.setSpaceName,
    spaceTagColorId: crudState.spaceTagColorId,
    setSpaceTagColorId: crudState.setSpaceTagColorId,
    selectedSpaceMemberConvIds: crudState.selectedSpaceMemberConvIds,
    draftMemberMetaByConvId,
    conversationById: rosterState.conversationById,
    memberNicknameByConversationId: rosterState.memberNicknameByConversationId,
    getMemberAvatar: rosterState.getMemberAvatar,
    removeDraftSpaceMember: crudState.removeDraftSpaceMember,
    createGroupBots: sidebarState.createGroupBots,
    addDraftSpaceMember: crudState.addDraftSpaceMember,
    createError: crudState.createError,
    setCreateError: crudState.setCreateError,
    createSpace: crudState.createSpace,
    createMemberOpen: crudState.createMemberOpen,
    newMemberName: crudState.newMemberName,
    setNewMemberName: crudState.setNewMemberName,
    newMemberAvatar: crudState.newMemberAvatar,
    setNewMemberAvatar: crudState.setNewMemberAvatar,
    newMemberSource: crudState.newMemberSource,
    setNewMemberSource: crudState.setNewMemberSource,
    newMemberRoleId: crudState.newMemberRoleId,
    setNewMemberRoleId: crudState.setNewMemberRoleId,
    newMemberSessionId: crudState.newMemberSessionId,
    setNewMemberSessionId: crudState.setNewMemberSessionId,
    newMemberAgentId: crudState.newMemberAgentId,
    setNewMemberAgentId: crudState.setNewMemberAgentId,
    newMemberModeId: crudState.newMemberModeId,
    setNewMemberModeId: crudState.setNewMemberModeId,
    newMemberConfigValues: crudState.newMemberConfigValues,
    setNewMemberConfigValues: crudState.setNewMemberConfigValues,
    newMemberPersonaPrompt: crudState.newMemberPersonaPrompt,
    setNewMemberPersonaPrompt: crudState.setNewMemberPersonaPrompt,
    createMemberError: crudState.createMemberError,
    setCreateMemberError: crudState.setCreateMemberError,
    createNewMember: crudState.createNewMember,
    roles,
    memberSourceOptions: sidebarState.memberSourceOptions,
    roleSelectOptions: sidebarState.roleSelectOptions,
    chooseConversationLabel: sidebarState.chooseConversationLabel,
    conversationSelectOptions: sidebarState.conversationSelectOptions,
    agentSelectOptions: sidebarState.agentSelectOptions,
  });

  // Stable callback wrappers (preserved for SpaceContext shallow comparison)
  const stableConfirmBatchDelete = useStableCallback(
    crudState.confirmBatchDelete
  );
  const stableCreateGroup = useStableCallback(contactGroupsState.createGroup);
  const stableHandleAddSelectionToCollection = useStableCallback(
    composerState.handleAddSelectionToCollection
  );
  const stableHandleComposerFileSelect = useStableCallback(
    composerState.handleComposerFileSelect
  );
  const stableHandleEnhancePrompt = useStableCallback(
    composerState.handleEnhancePrompt
  );
  const stableHandlePreviewResizePointerDown = useStableCallback(
    paneLayoutState.handlePreviewResizePointerDown
  );
  const stableHandleQuoteSelection = useStableCallback(
    composerState.handleQuoteSelection
  );
  const stableHandleSpacesResizePointerDown = useStableCallback(
    paneLayoutState.handleSpacesResizePointerDown
  );
  const stableHandleToggleDeleteMode = useStableCallback(
    crudState.handleToggleDeleteMode
  );
  const stableHandleTriggerAtMember = useStableCallback(
    composerState.handleTriggerAtMember
  );
  const stableMarkActivePreviewMemberViewed = useStableCallback(
    previewTabsState.markActivePreviewMemberViewed
  );
  const stableMarkSpaceInReviewMembersViewed = useStableCallback(
    previewTabsState.markSpaceInReviewMembersViewed
  );
  const stableMoveContactToSection = useStableCallback(
    contactGroupsState.moveContactToSection
  );
  const stableOpenAssistantDetailsTab = useStableCallback(
    previewTabsState.openAssistantDetailsTab
  );
  const stableOpenActiveSpaceDetails = useStableCallback(
    previewTabsState.openActiveSpaceDetails
  );
  const stableOpenContactMenu = useStableCallback(sidebarState.openContactMenu);
  const stableOpenMemberAvatarMenu = useStableCallback(
    composerState.openMemberAvatarMenu
  );
  const stableOpenMessageBubbleMenu = useStableCallback(
    composerState.openMessageBubbleMenu
  );
  const stableOpenPrivateChat = useStableCallback(
    previewTabsState.openPrivateChat
  );
  const stableOpenSectionContactMenu = useStableCallback(
    sidebarState.openSectionContactMenu
  );
  const stableRenameGroup = useStableCallback(contactGroupsState.renameGroup);
  const stableScrollToMessage = useStableCallback(
    threadViewState.scrollToMessage
  );
  const stableSelectMemberForPreview = useStableCallback(
    previewTabsState.selectMemberForPreview
  );
  const stableSelectSpace = useStableCallback(previewTabsState.selectSpace);
  const stableSend = useStableCallback(composerState.send);
  const stableToggleContactSection = useStableCallback(
    contactGroupsState.toggleContactSection
  );

  return {
    activeBotConversationId: rosterState.activeBotConversationId,
    activeBotTimeline: rosterState.activeBotTimeline,
    activeChatRoster: rosterState.activeChatRoster,
    activeDirect,
    activeDirectThreadId: threadMessagesState.activeDirectThreadId,
    activeNavIndex,
    activePreviewTabId: previewTabsState.activePreviewTabId,
    activePreviewTabIdRef: previewTabsState.activePreviewTabIdRef,
    addDraftSpaceMember: crudState.addDraftSpaceMember,
    addMemberToSpace: crudState.addMemberToSpace,
    addOrFocusDockviewTab: previewTabsState.addOrFocusDockviewTab,
    agentSelectOptions: sidebarState.agentSelectOptions,
    agents,
    allExistingNicknames: rosterState.allExistingNicknames,
    allWorkspaceMembers: rosterState.allWorkspaceMembers,
    applyDirectMessages: threadMessagesState.applyDirectMessages,
    applyPrivateChatRef: previewTabsState.applyPrivateChatRef,
    applySelectSpaceRef: previewTabsState.applySelectSpaceRef,
    applySessionFocusRef: previewTabsState.applySessionFocusRef,
    assignSupervisor: sidebarState.assignSupervisor,
    attachedImages: composerState.attachedImages,
    attachedImagesRef: composerState.attachedImagesRef,
    bootstrappedDefaultBotWorkspaceRef,
    chatList: sidebarState.chatList,
    chatListRef,
    chooseConversationLabel: sidebarState.chooseConversationLabel,
    clearDelayedMemberCloseTimeout:
      composerState.clearDelayedMemberCloseTimeout,
    closeAllOverlays: crudState.closeAllOverlays,
    collaborationArrangement: paneLayoutState.collaborationArrangement,
    collapsedSections: contactGroupsState.collapsedSections,
    composerContainerRef,
    composerDraftsRef: composerState.composerDraftsRef,
    composerFileInputRef,
    confirmBatchDelete: stableConfirmBatchDelete,
    consumeSessionFocus,
    contactChrome: contactGroupsState.contactChrome,
    contactGroupFailed: contactGroupsState.contactGroupFailed,
    contactGroups: contactGroupsState.contactGroups,
    contactMenu: contactGroupsState.contactMenu,
    contactSections: sidebarState.contactSections,
    conversationById: rosterState.conversationById,
    conversationSelectOptions: sidebarState.conversationSelectOptions,
    conversations,
    createError: crudState.createError,
    createGroup: stableCreateGroup,
    createGroupBots: sidebarState.createGroupBots,
    createMemberError: crudState.createMemberError,
    createMemberOpen: crudState.createMemberOpen,
    createMemberSpaceId: crudState.createMemberSpaceId,
    createNewMember: crudState.createNewMember,
    createOpen: crudState.createOpen,
    createSpace: crudState.createSpace,
    currentSectionOf: sidebarState.currentSectionOf,
    defaultWorkspaceName: sidebarState.defaultWorkspaceName,
    delayedMemberCloseTimeoutRef: composerState.delayedMemberCloseTimeoutRef,
    deleteChatEntry: sidebarState.deleteChatEntry,
    deleteGroup: contactGroupsState.deleteGroup,
    directFallbackMembers: sidebarState.directFallbackMembers,
    directThreadIdForMember: sidebarState.directThreadIdForMember,
    directThreadRef,
    doesMemberMatchQuery: sidebarState.doesMemberMatchQuery,
    draft: composerState.draft,
    draftMemberMetaByConvId,
    draftRef: composerState.draftRef,
    draggingMember: sidebarState.draggingMember,
    draggingThreadName: sidebarState.draggingThreadName,
    dropTargetSpaceId: sidebarState.dropTargetSpaceId,
    editingSpaceMessageId: composerState.editingSpaceMessageId,
    ensureGroupMembersLoaded: sidebarState.ensureGroupMembersLoaded,
    ensureMessageAreaOpenForOverlay: crudState.ensureMessageAreaOpenForOverlay,
    error,
    expanded,
    filteredMessages: threadViewState.filteredMessages,
    followThreadBottomRef,
    getMemberAvatar: rosterState.getMemberAvatar,
    getMemberLastMessageInSpace: rosterState.getMemberLastMessageInSpace,
    globalSearchResults: sidebarState.globalSearchResults,
    handleAddSelectionToCollection: stableHandleAddSelectionToCollection,
    handleAttachFiles: composerState.handleAttachFiles,
    handleComposerFileSelect: stableHandleComposerFileSelect,
    handleDelaySpaceQueuedMessage: composerState.handleDelaySpaceQueuedMessage,
    handleDeleteSpaceQueuedMessage:
      composerState.handleDeleteSpaceQueuedMessage,
    handleEditSpaceQueuedMessage: composerState.handleEditSpaceQueuedMessage,
    handleEnhancePrompt: stableHandleEnhancePrompt,
    handlePreviewDockviewReady: previewTabsState.handlePreviewDockviewReady,
    handlePreviewResizePointerDown: stableHandlePreviewResizePointerDown,
    handleQuoteSelection: stableHandleQuoteSelection,
    handleRemoveAttachedImage: composerState.handleRemoveAttachedImage,
    handleSpacesResizePointerDown: stableHandleSpacesResizePointerDown,
    handleToggleDeleteMode: stableHandleToggleDeleteMode,
    handleToggleMemberDelete: crudState.handleToggleMemberDelete,
    handleToggleSpaceDelete: crudState.handleToggleSpaceDelete,
    handleTriggerAtMember: stableHandleTriggerAtMember,
    hasActiveFilter: sidebarState.hasActiveFilter,
    hasActiveOverlay: crudState.hasActiveOverlay,
    hasMountedPreviewTabs: previewTabsState.hasMountedPreviewTabs,
    hasOpenedSpaceThread: paneLayoutState.hasOpenedSpaceThread,
    hasThread: paneLayoutState.hasThread,
    hiddenChatList: sidebarState.hiddenChatList,
    hoveredDelayedMemberKey: composerState.hoveredDelayedMemberKey,
    identityMemberIdByConversation: rosterState.identityMemberIdByConversation,
    ignoreThreadScrollRef,
    inFlightConversationsRef,
    inFlightRolesAndAgentsRef,
    inFlightSidebarRef: contactGroupsState.inFlightSidebarRef,
    insertMemberMention: composerState.insertMemberMention,
    isAtThreadBottom,
    isDefaultVirtualSpaceSelected:
      paneLayoutState.isDefaultVirtualSpaceSelected,
    isBotSessionLoading: rosterState.isBotSessionLoading,
    isDeleteMode: crudState.isDeleteMode,
    isDeletingBatch: crudState.isDeletingBatch,
    isEnhancingPrompt: composerState.isEnhancingPrompt,
    isPreviewVisible,
    isPrivateChatActive: rosterState.isPrivateChatActive,
    isResizingPane: paneLayoutState.isResizingPane,
    isSpaceMember: sidebarState.isSpaceMember,
    isSpacesVisible,
    isSupervisorDropTarget: sidebarState.isSupervisorDropTarget,
    isThreadVisible,
    leadConversationIds: rosterState.leadConversationIds,
    listAvatarOutline: threadViewState.listAvatarOutline,
    listAvatarPx: threadViewState.listAvatarPx,
    listAvatarStyle: threadViewState.listAvatarStyle,
    listSort: sidebarState.listSort,
    listedSelected: rosterState.listedSelected,
    loadConversations: rosterState.loadConversations,
    loadRolesAndAgents: rosterState.loadRolesAndAgents,
    loadedMemberSpaceKeyRef,
    markActivePreviewMemberViewed: stableMarkActivePreviewMemberViewed,
    markMemberConversationViewed: rosterState.markMemberConversationViewed,
    markSpaceInReviewMembersViewed: stableMarkSpaceInReviewMembersViewed,
    memberAvatars: rosterState.memberAvatars,
    memberHoverCursorPos: sidebarState.memberHoverCursorPos,
    memberMentionContextValue: rosterState.memberMentionContextValue,
    memberNicknameByConversationId: rosterState.memberNicknameByConversationId,
    memberPreviewChrome: previewTabsState.memberPreviewChrome,
    memberSourceOptions: sidebarState.memberSourceOptions,
    memberTabThread: previewTabsState.memberTabThread,
    memberTabTitleFor: previewTabsState.memberTabTitleFor,
    members: rosterState.members,
    membersBySpace,
    messageClusters: threadViewState.messageClusters,
    messageItemRefs,
    messageMenu: composerState.messageMenu,
    messages: threadMessagesState.messages,
    messagesBySpace,
    messagesRef: threadMessagesState.messagesRef,
    moveContactToSection: stableMoveContactToSection,
    navEntries: threadViewState.navEntries,
    newGroupMenuItem: sidebarState.newGroupMenuItem,
    newMemberAgentId: crudState.newMemberAgentId,
    newMemberAvatar: crudState.newMemberAvatar,
    newMemberConfigValues: crudState.newMemberConfigValues,
    newMemberModeId: crudState.newMemberModeId,
    newMemberName: crudState.newMemberName,
    newMemberPersonaPrompt: crudState.newMemberPersonaPrompt,
    newMemberRoleId: crudState.newMemberRoleId,
    newMemberSessionId: crudState.newMemberSessionId,
    newMemberSource: crudState.newMemberSource,
    openAssistantDetailsTab: stableOpenAssistantDetailsTab,
    openActiveSpaceDetails: stableOpenActiveSpaceDetails,
    openContactMenu: stableOpenContactMenu,
    openCreateMemberDialog: crudState.openCreateMemberDialog,
    openCreateMemberDialogRef: crudState.openCreateMemberDialogRef,
    openCreateSpaceDialog: crudState.openCreateSpaceDialog,
    openDelayedMemberPopover: composerState.openDelayedMemberPopover,
    openFilePreview: previewTabsState.openFilePreview,
    openMemberAvatarMenu: stableOpenMemberAvatarMenu,
    openMemberPreview: previewTabsState.openMemberPreview,
    openMessageBubbleMenu: stableOpenMessageBubbleMenu,
    openPreviewItem: previewTabsState.openPreviewItem,
    openPrivateChat: stableOpenPrivateChat,
    openRowContactMenu: sidebarState.openRowContactMenu,
    openSectionContactMenu: stableOpenSectionContactMenu,
    openSpaceCollectionTab: previewTabsState.openSpaceCollectionTab,
    openSpaceKey: rosterState.openSpaceKey,
    openWorkspacePanel: previewTabsState.openWorkspacePanel,
    operationId: composerState.operationId,
    orderedZones: paneLayoutState.orderedZones,
    overlayOpenedByUserRef,
    patchSidebarUnread: contactGroupsState.patchSidebarUnread,
    pendingDirectMessages: threadMessagesState.pendingDirectMessages,
    pendingThreadCount: threadViewState.pendingThreadCount,
    pendingViewedSpaceIdRef: previewTabsState.pendingViewedSpaceIdRef,
    persistContactChrome: contactGroupsState.persistContactChrome,
    phone,
    pinThreadLogToBottom: threadViewState.pinThreadLogToBottom,
    pointerDragCursor: sidebarState.pointerDragCursor,
    prevActivePreviewKeyRef: previewTabsState.prevActivePreviewKeyRef,
    previewDockviewApiRef: previewTabsState.previewDockviewApiRef,
    previewOrder: paneLayoutState.previewOrder,
    previewResizerSide: paneLayoutState.previewResizerSide,
    previewPaneRef: paneLayoutState.previewPaneRef,
    previewPaneWidth: paneLayoutState.previewPaneWidth,
    previewResizerSideRef: paneLayoutState.previewResizerSideRef,
    previewTabs: previewTabsState.previewTabs,
    previewTabsRef: previewTabsState.previewTabsRef,
    projectContext,
    promptContextMessages: composerState.promptContextMessages,
    promptEnhancementEnabled,
    queryLower: sidebarState.queryLower,
    receiptLabels: threadViewState.receiptLabels,
    receiptsBySeq,
    refreshContactGroups: contactGroupsState.refreshContactGroups,
    refreshSidebar: contactGroupsState.refreshSidebar,
    reloadSpaceMembers: rosterState.reloadSpaceMembers,
    removeDraftSpaceMember: crudState.removeDraftSpaceMember,
    renameAvatar: crudState.renameAvatar,
    renameConversationId: crudState.renameConversationId,
    renameError: crudState.renameError,
    renameGroup: stableRenameGroup,
    renameMember: crudState.renameMember,
    renameNickname: crudState.renameNickname,
    renameOpen: crudState.renameOpen,
    renameOperationId: crudState.renameOperationId,
    renameSpace: crudState.renameSpace,
    renameSpaceError: crudState.renameSpaceError,
    renameSpaceId: crudState.renameSpaceId,
    renameSpaceName: crudState.renameSpaceName,
    renameSpaceOpen: crudState.renameSpaceOpen,
    renameSpaceTargetId: crudState.renameSpaceTargetId,
    renamingGroupId: contactGroupsState.renamingGroupId,
    renderChatEntry,
    renderChatMeta,
    renderDirectChatRow,
    renderMemberRow,
    renderMessageAreaOverlay,
    renderSectionEntry,
    renderSpaceGroup,
    renderSupervisorSlot,
    replaceDraftRef,
    replyingTo: composerState.replyingTo,
    repoIds,
    repos,
    requestCreateMemberSession: crudState.requestCreateMemberSession,
    resetCollaborationLayout,
    resolveSidebarDrop: sidebarState.resolveSidebarDrop,
    restoreDraft: composerState.restoreDraft,
    roleSelectOptions: sidebarState.roleSelectOptions,
    roles,
    runInCollaborationEditorGroup:
      previewTabsState.runInCollaborationEditorGroup,
    scheduleCloseDelayedMemberPopover:
      composerState.scheduleCloseDelayedMemberPopover,
    scheduledMessages: threadMessagesState.scheduledMessages,
    scrollToMessage: stableScrollToMessage,
    searchOpen: sidebarState.searchOpen,
    searchQuery: sidebarState.searchQuery,
    selectMemberForPreview: stableSelectMemberForPreview,
    selectSpace: stableSelectSpace,
    selected: rosterState.selected,
    selectedDeleteCount: crudState.selectedDeleteCount,
    selectedDeleteMemberKeys: crudState.selectedDeleteMemberKeys,
    selectedDeleteSpaceIds: crudState.selectedDeleteSpaceIds,
    selectedId,
    selectedIdRef,
    selectedLeadMemberId: rosterState.selectedLeadMemberId,
    selectedMemberKey,
    selectedSpaceLastPreviewKey: threadViewState.selectedSpaceLastPreviewKey,
    selectedSpaceMemberConvIds: crudState.selectedSpaceMemberConvIds,
    selectedTagConfig: rosterState.selectedTagConfig,
    selectedTagPreset: rosterState.selectedTagPreset,
    send: stableSend,
    sending: composerState.sending,
    sentAttachmentsRef,
    sessionFocus,
    sessionFocusRef,
    setActiveDirect,
    setActiveNavIndex,
    setActivePreviewTabId: previewTabsState.setActivePreviewTabId,
    setAgents,
    setAttachedImages: composerState.setAttachedImages,
    setCollapsedSections: contactGroupsState.setCollapsedSections,
    setContactChrome: contactGroupsState.setContactChrome,
    setContactGroups: contactGroupsState.setContactGroups,
    setContactMenu: contactGroupsState.setContactMenu,
    setConversations,
    setCreateError: crudState.setCreateError,
    setCreateMemberError: crudState.setCreateMemberError,
    setCreateMemberOpen: crudState.setCreateMemberOpen,
    setCreateMemberSpaceId: crudState.setCreateMemberSpaceId,
    setCreateOpen: crudState.setCreateOpen,
    setDraft: composerState.setDraft,
    setDraftMemberMetaByConvId,
    setDraggingMember: sidebarState.setDraggingMember,
    setDraggingThreadName: sidebarState.setDraggingThreadName,
    setDropTargetSpaceId: sidebarState.setDropTargetSpaceId,
    setEditingSpaceMessageId: composerState.setEditingSpaceMessageId,
    setError,
    setExpanded,
    setHasMountedPreviewTabs,
    setHasOpenedSpaceThread,
    setHoveredDelayedMemberKey: composerState.setHoveredDelayedMemberKey,
    setIsAtThreadBottom,
    setIsDeleteMode: crudState.setIsDeleteMode,
    setIsDeletingBatch: crudState.setIsDeletingBatch,
    setIsResizingPane: paneLayoutState.setIsResizingPane,
    setListSort: sidebarState.setListSort,
    setMemberAvatars: rosterState.setMemberAvatars,
    setMemberHoverCursorPos: sidebarState.setMemberHoverCursorPos,
    setMembersBySpace,
    setMessageMenu: composerState.setMessageMenu,
    setMessages: threadMessagesState.setMessages,
    setMessagesBySpace,
    setNewMemberAgentId: crudState.setNewMemberAgentId,
    setNewMemberAvatar: crudState.setNewMemberAvatar,
    setNewMemberConfigValues: crudState.setNewMemberConfigValues,
    setNewMemberModeId: crudState.setNewMemberModeId,
    setNewMemberName: crudState.setNewMemberName,
    setNewMemberPersonaPrompt: crudState.setNewMemberPersonaPrompt,
    setNewMemberRoleId: crudState.setNewMemberRoleId,
    setNewMemberSessionId: crudState.setNewMemberSessionId,
    setNewMemberSource: crudState.setNewMemberSource,
    setOperationId: composerState.setOperationId,
    setPendingDirectMessages: threadMessagesState.setPendingDirectMessages,
    setPointerDragCursor: sidebarState.setPointerDragCursor,
    setPreviewPaneWidth: paneLayoutState.setPreviewPaneWidth,
    setPreviewTabs: previewTabsState.setPreviewTabs,
    setPreviewVisible,
    setReceiptsBySeq,
    setRenameAvatar: crudState.setRenameAvatar,
    setRenameConversationId: crudState.setRenameConversationId,
    setRenameError: crudState.setRenameError,
    setRenameNickname: crudState.setRenameNickname,
    setRenameOpen: crudState.setRenameOpen,
    setRenameOperationId: crudState.setRenameOperationId,
    setRenameSpaceError: crudState.setRenameSpaceError,
    setRenameSpaceId: crudState.setRenameSpaceId,
    setRenameSpaceName: crudState.setRenameSpaceName,
    setRenameSpaceOpen: crudState.setRenameSpaceOpen,
    setRenameSpaceTargetId: crudState.setRenameSpaceTargetId,
    setRenamingGroupId: contactGroupsState.setRenamingGroupId,
    setReplyingTo: composerState.setReplyingTo,
    setRoles,
    setScheduledMessages: threadMessagesState.setScheduledMessages,
    setSearchOpen: sidebarState.setSearchOpen,
    setSearchQuery: sidebarState.setSearchQuery,
    setSelectedDeleteMemberKeys: crudState.setSelectedDeleteMemberKeys,
    setSelectedDeleteSpaceIds: crudState.setSelectedDeleteSpaceIds,
    setSelectedId,
    setSelectedMemberKey,
    setSelectedSpaceMemberConvIds: crudState.setSelectedSpaceMemberConvIds,
    setSending: composerState.setSending,
    setSidebarDropTarget: sidebarState.setSidebarDropTarget,
    setSidebarItems: contactGroupsState.setSidebarItems,
    setSpaceCursor,
    setSpaceName: crudState.setSpaceName,
    setSpaceQueuedMessages: composerState.setSpaceQueuedMessages,
    setSpaceTagColorId: crudState.setSpaceTagColorId,
    setSpaceTags,
    setSpaces,
    setSpacesPaneWidth: paneLayoutState.setSpacesPaneWidth,
    setSpacesVisible,
    setThreadVisible,
    setTopMemberBarExpanded,
    setTypeFilter: sidebarState.setTypeFilter,
    setVirtualDefaultSpaceName: crudState.setVirtualDefaultSpaceName,
    shellGridTemplateColumns: paneLayoutState.shellGridTemplateColumns,
    showPreview: paneLayoutState.showPreview,
    showSpaces: paneLayoutState.showSpaces,
    sidebarAvailable: contactGroupsState.sidebarAvailable,
    sidebarDropTarget: sidebarState.sidebarDropTarget,
    sidebarItems: contactGroupsState.sidebarItems,
    sidebarItemsRef: contactGroupsState.sidebarItemsRef,
    spaceCursors,
    spaceCursorsRef,
    spaceMemberRefs: rosterState.spaceMemberRefs,
    spaceName: crudState.spaceName,
    spaceQueuedMessages: composerState.spaceQueuedMessages,
    spaceTagColorId: crudState.spaceTagColorId,
    spaceTags,
    spaces,
    spacesOrder: paneLayoutState.spacesOrder,
    spacesPaneRef: paneLayoutState.spacesPaneRef,
    spacesPaneWidth: paneLayoutState.spacesPaneWidth,
    spacesResizerSide: paneLayoutState.spacesResizerSide,
    spacesResizerSideRef: paneLayoutState.spacesResizerSideRef,
    startSidebarPointerDrag: sidebarState.startSidebarPointerDrag,
    supervisorEntry: sidebarState.supervisorEntry,
    suppressNextMemberClickRef,
    syncingDockviewRef: previewTabsState.syncingDockviewRef,
    t,
    hasMoreEarlierServerMessages:
      threadMessagesState.hasMoreEarlierServerMessages,
    loadingEarlierMessages: threadMessagesState.loadingEarlierMessages,
    loadEarlierThreadMessages: threadMessagesState.loadEarlierThreadMessages,
    threadCards: threadMessagesState.threadCards,
    threadLogRef,
    threadOrder: paneLayoutState.threadOrder,
    threadQueryId: threadMessagesState.threadQueryId,
    toggleContactSection: stableToggleContactSection,
    topMemberBarExpanded,
    typeFilter: sidebarState.typeFilter,
    unassignedId,
    unassignedMembers: rosterState.unassignedMembers,
    updateMemberAvatar: rosterState.updateMemberAvatar,
    updateSpaceTag: crudState.updateSpaceTag,
    userDelayedSpaceMessages: composerState.userDelayedSpaceMessages,
    userSystem,
    userSystemRef,
    virtualDefaultSpaceName: crudState.virtualDefaultSpaceName,
    visibleChatList: sidebarState.visibleChatList,
    visibleOrderedZones: paneLayoutState.visibleOrderedZones,
    visibleRoster: rosterState.visibleRoster,
    warmupCooldownRef: composerState.warmupCooldownRef,
    workingConversationIds: rosterState.workingConversationIds,
    workingMembers: rosterState.workingMembers,
    pendingApprovalCards: threadViewState.pendingApprovalCards,
    pendingApprovalCardIds: threadViewState.pendingApprovalCardIds,
    respondingApprovalCardId: threadViewState.respondingApprovalCardId,
    handleResolveApprovalCard: threadViewState.handleResolveApprovalCard,
    workspace,
    workspaceId,
    workspacePath,
  };
}

export type CollaborationSpaceRuntime = ReturnType<
  typeof useCollaborationSpaceRuntime
>;
