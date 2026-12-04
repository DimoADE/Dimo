import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type Dispatch,
  type MutableRefObject,
  type SetStateAction,
} from 'react';
import type { DockviewApi, DockviewReadyEvent } from 'dockview-react';

import type { useOptionalPanelActionsContext } from '@/contexts/PanelActionsContext';
import type { useOptionalProject } from '@/contexts/ProjectContext';
import i18n from '@/i18n';
import { PANEL_IDS } from '@/stores/useLayoutStore';
import type { PreviewPanelParams } from '@/types/panels';
import { collaborationCall } from '../collaborationApi';
import {
  filePreviewPanelId,
  filePreviewTitle,
  memberPreviewPanelId,
  previewMemberKey,
  type PreviewTabItem,
} from '../CollaborationPreviewDockview';
import { spaceCollectionPreviewPanelId } from '../CollaborationSpaceCollectionPanel';
import { chatEntryThreadId } from '../contactChrome';
import type { MemberBotAvatarConfig } from '../MemberBotAvatar';
import {
  COPY,
  SPACE_TAG_PRESETS,
  VIRTUAL_DEFAULT_SPACE_ID,
  agentRoster,
  directThreadIdFor,
  displayName,
  latestMessageSeq,
  memberTabTitle,
  sidebarMemberToSpaceMember,
  type ChatListEntry,
  type SidebarItem,
  type SpaceMember,
  type SpaceSessionState,
  type SpaceTagConfig,
} from '../spaceModel';
import {
  findSidebarIdentityItem,
  identityDetailsThreadId,
} from '../spaceSessions';
import { markThreadRead, resolveMemberSession } from '../threadApi';
import {
  EMPTY_MEMBERS,
  EMPTY_MESSAGES,
  type ConversationOption,
  type DraftSpaceMemberMeta,
  type Space,
  type SpaceInitialTarget,
  type SpaceMessage,
} from './types';

export interface UseSpacePreviewTabsParams {
  workspace: string;
  workspacePath: string | undefined;
  initialTarget: SpaceInitialTarget | null;
  projectContext: ReturnType<typeof useOptionalProject>;
  hostPanelActions: ReturnType<typeof useOptionalPanelActionsContext>;
  isPreviewVisible: boolean;
  setPreviewVisible: (value: boolean) => void;
  setThreadVisible: (value: boolean) => void;
  selected: Space | null;
  selectedId: string;
  activeDirectThreadId: string | null;
  activeChatRoster: SpaceMember[];
  setSelectedId: (value: string | ((current: string) => string)) => void;
  setSelectedMemberKey: (value: string | ((current: string) => string)) => void;
  setActiveDirect: (
    value:
      | SpaceSessionState['activeDirect']
      | ((
          current: SpaceSessionState['activeDirect']
        ) => SpaceSessionState['activeDirect'])
  ) => void;
  setExpanded: (
    value:
      | Record<string, boolean>
      | ((current: Record<string, boolean>) => Record<string, boolean>)
  ) => void;
  spaces: Space[];
  membersBySpace: Record<string, SpaceMember[]>;
  setMembersBySpace: Dispatch<SetStateAction<Record<string, SpaceMember[]>>>;
  messages: SpaceMessage[];
  messagesRef: MutableRefObject<SpaceMessage[]>;
  messagesBySpace: Record<string, SpaceMessage[]>;
  conversationById: Map<string, ConversationOption>;
  spaceTags: Record<string, SpaceTagConfig>;
  sidebarItems: SidebarItem[] | null;
  sidebarItemsRef: MutableRefObject<SidebarItem[] | null>;
  patchSidebarUnread: (threadId: string, unreadCount: number) => void;
  draftMemberMetaByConvId: Record<string, DraftSpaceMemberMeta>;
  directThreadRef: MutableRefObject<string | null>;
  viewedThreadIdsRef: MutableRefObject<Set<string>>;
  followThreadBottomRef: MutableRefObject<boolean>;
  chatListRef: MutableRefObject<ChatListEntry[]>;
  closeAllOverlaysRef: MutableRefObject<() => void>;
  getMemberAvatar: (
    conversationId?: string,
    nickname?: string,
    identityMemberId?: string | null
  ) => MemberBotAvatarConfig;
  markMemberConversationViewed: (conversationId: string) => void;
  getMemberLastMessageInSpace: (spaceId: string, member: SpaceMember) => string;
}

export function useSpacePreviewTabs({
  workspace,
  workspacePath,
  initialTarget,
  projectContext,
  hostPanelActions,
  isPreviewVisible,
  setPreviewVisible,
  setThreadVisible,
  selected,
  selectedId,
  activeDirectThreadId,
  activeChatRoster,
  setSelectedId,
  setSelectedMemberKey,
  setActiveDirect,
  setExpanded,
  spaces,
  membersBySpace,
  setMembersBySpace,
  messages,
  messagesRef,
  messagesBySpace,
  conversationById,
  spaceTags,
  sidebarItems,
  sidebarItemsRef,
  patchSidebarUnread,
  draftMemberMetaByConvId,
  directThreadRef,
  viewedThreadIdsRef,
  followThreadBottomRef,
  chatListRef,
  closeAllOverlaysRef,
  getMemberAvatar,
  markMemberConversationViewed,
  getMemberLastMessageInSpace,
}: UseSpacePreviewTabsParams) {
  const [previewTabs, setPreviewTabs] = useState<PreviewTabItem[]>([]);
  const [activePreviewTabId, setActivePreviewTabId] = useState('');
  const previewTabsRef = useRef<PreviewTabItem[]>([]);
  previewTabsRef.current = previewTabs;
  const activePreviewTabIdRef = useRef('');
  activePreviewTabIdRef.current = activePreviewTabId;
  const previewDockviewApiRef = useRef<DockviewApi | null>(null);
  const syncingDockviewRef = useRef(false);
  const previewDockviewDisposablesRef = useRef<{ dispose: () => void }[]>([]);

  const disposePreviewDockviewListeners = useCallback(() => {
    for (const disposable of previewDockviewDisposablesRef.current) {
      disposable.dispose();
    }
    previewDockviewDisposablesRef.current = [];
  }, []);

  const hasMountedPreviewTabs = previewTabs.length > 0;
  const showPreview = hasMountedPreviewTabs && isPreviewVisible;

  const addOrFocusDockviewTab = useCallback(
    (api: DockviewApi, item: PreviewTabItem, activate = true) => {
      const existing = api.getPanel(item.id);
      if (existing) {
        if (existing.api.title !== item.title) {
          existing.api.setTitle(item.title);
        }
        if (item.kind === 'member') {
          existing.api.updateParameters({
            workspaceId: item.workspaceId,
            conversationId: item.conversationId,
            nickname: item.title,
            agentId: item.agentId,
            threadKind: item.threadKind,
            memberName: item.memberName,
            memberAvatar: item.memberAvatar,
            groupAvatars: item.groupAvatars,
            tagHue: item.tagHue,
          });
        } else if (item.kind === 'file') {
          existing.api.updateParameters(item.fileParams);
        } else if (item.params) {
          existing.api.updateParameters(item.params);
        }
        if (activate) {
          existing.api.setActive();
        }
        return;
      }

      const activeGroup = api.activeGroup ?? api.groups[0];
      if (item.kind === 'member') {
        api.addPanel({
          id: item.id,
          component: 'member-session',
          title: item.title,
          params: {
            workspaceId: item.workspaceId,
            conversationId: item.conversationId,
            nickname: item.title,
            agentId: item.agentId,
            threadKind: item.threadKind,
            memberName: item.memberName,
            memberAvatar: item.memberAvatar,
            groupAvatars: item.groupAvatars,
            tagHue: item.tagHue,
          },
          ...(activeGroup
            ? {
                position: {
                  referenceGroup: activeGroup,
                  direction: 'within' as const,
                },
              }
            : {}),
        });
      } else if (item.kind === 'file') {
        api.addPanel({
          id: item.id,
          component: 'file-preview',
          title: item.title,
          params: item.fileParams,
          ...(activeGroup
            ? {
                position: {
                  referenceGroup: activeGroup,
                  direction: 'within' as const,
                },
              }
            : {}),
        });
      } else {
        api.addPanel({
          id: item.id,
          component: item.component,
          title: item.title,
          params: item.params ?? {},
          ...(activeGroup
            ? {
                position: {
                  referenceGroup: activeGroup,
                  direction: 'within' as const,
                },
              }
            : {}),
        });
      }
    },
    []
  );

  const handlePreviewDockviewReady = useCallback(
    (event: DockviewReadyEvent) => {
      const api = event.api;
      disposePreviewDockviewListeners();
      previewDockviewApiRef.current = api;
      syncingDockviewRef.current = true;
      try {
        for (const item of previewTabsRef.current) {
          addOrFocusDockviewTab(
            api,
            item,
            item.id === activePreviewTabIdRef.current
          );
        }
        if (activePreviewTabIdRef.current) {
          api.getPanel(activePreviewTabIdRef.current)?.api.setActive();
        }
      } finally {
        syncingDockviewRef.current = false;
      }

      previewDockviewDisposablesRef.current = [
        api.onDidActivePanelChange((panel) => {
          if (!panel) return;
          setActivePreviewTabId(panel.id);
        }),
        api.onDidRemovePanel((removedPanel) => {
          if (syncingDockviewRef.current) return;
          void import('@/features/host-browser/browserPanelLifetime').then(
            ({ closeRemovedDockviewBrowserPanel }) => {
              void import('@/stores/useLayoutStore').then(
                ({ useLayoutStore }) => {
                  closeRemovedDockviewBrowserPanel(
                    useLayoutStore.getState().currentProjectKey,
                    removedPanel.id
                  );
                }
              );
            }
          );
          setPreviewTabs((current) => {
            const next = current.filter((tab) => tab.id !== removedPanel.id);
            if (next.length === 0) {
              previewDockviewApiRef.current = null;
              setSelectedMemberKey((currentKey) =>
                directThreadRef.current ? currentKey : ''
              );
              setActivePreviewTabId('');
            }
            return next;
          });
        }),
      ];
    },
    [
      addOrFocusDockviewTab,
      directThreadRef,
      disposePreviewDockviewListeners,
      setSelectedMemberKey,
    ]
  );

  const markSpaceInReviewMembersViewed = useCallback(
    (spaceId: string) => {
      const trimmedSpaceId = spaceId.trim();
      if (!trimmedSpaceId || trimmedSpaceId === VIRTUAL_DEFAULT_SPACE_ID) {
        return;
      }
      if (followThreadBottomRef.current) {
        const activeThreadId = directThreadRef.current || trimmedSpaceId;
        viewedThreadIdsRef.current.add(activeThreadId);
        viewedThreadIdsRef.current.add(trimmedSpaceId);
        patchSidebarUnread(activeThreadId, 0);
        const sidebarEntry = sidebarItemsRef.current?.find(
          (item) =>
            item.thread_id === activeThreadId ||
            item.space_id === activeThreadId
        );
        if ((sidebarEntry?.unread_count ?? 0) > 0) {
          const latestSeq =
            latestMessageSeq(
              messagesBySpace[activeThreadId] ?? messagesRef.current
            ) || sidebarEntry?.last_message?.seq;
          void markThreadRead(
            collaborationCall,
            sidebarEntry?.thread_id || activeThreadId,
            typeof latestSeq === 'number' && latestSeq > 0
              ? latestSeq
              : undefined
          );
        }
      }
      const spaceRoster = agentRoster(
        membersBySpace[trimmedSpaceId] ?? EMPTY_MEMBERS
      );
      for (const member of spaceRoster) {
        const convId = String(member.conversation_id ?? '').trim();
        if (!convId) continue;
        const conv = conversationById.get(convId);
        if (!conv || conv.turn_in_flight || conv.status !== 'inreview') {
          continue;
        }
        if (!getMemberLastMessageInSpace(trimmedSpaceId, member)) {
          continue;
        }
        markMemberConversationViewed(convId);
      }
    },
    [
      conversationById,
      directThreadRef,
      followThreadBottomRef,
      getMemberLastMessageInSpace,
      markMemberConversationViewed,
      membersBySpace,
      messagesBySpace,
      messagesRef,
      patchSidebarUnread,
      sidebarItemsRef,
      viewedThreadIdsRef,
    ]
  );

  const markActivePreviewMemberViewed = useCallback(() => {
    if (!showPreview || !activePreviewTabId) return;
    const activeTab = previewTabs.find((tab) => tab.id === activePreviewTabId);
    if (activeTab?.kind === 'member' && activeTab.conversationId) {
      markMemberConversationViewed(activeTab.conversationId);
    }
  }, [
    activePreviewTabId,
    markMemberConversationViewed,
    previewTabs,
    showPreview,
  ]);

  const openPreviewItem = useCallback(
    (item: PreviewTabItem) => {
      if (hostPanelActions) {
        setActivePreviewTabId(item.id);
        if (item.kind === 'member') {
          if (item.conversationId) {
            markMemberConversationViewed(item.conversationId);
          }
          hostPanelActions.openOrFocusPanel(item.id, item.title, {
            workspaceId: item.workspaceId,
            conversationId: item.conversationId,
            nickname: item.title,
            ...(item.agentId ? { agentId: item.agentId } : {}),
            ...(item.threadKind ? { threadKind: item.threadKind } : {}),
            ...(item.memberName ? { memberName: item.memberName } : {}),
            ...(item.memberAvatar ? { memberAvatar: item.memberAvatar } : {}),
            ...(item.groupAvatars ? { groupAvatars: item.groupAvatars } : {}),
            ...(item.tagHue ? { tagHue: item.tagHue } : {}),
            __component: 'member-session',
          });
          return;
        }
        if (item.kind === 'file') {
          hostPanelActions.openOrFocusPanel(item.id, item.title, {
            ...item.fileParams,
            __component: PANEL_IDS.PREVIEW,
          });
          return;
        }
        hostPanelActions.openOrFocusPanel(item.id, item.title, {
          ...(item.params ?? {}),
          __component: item.component,
        });
        return;
      }

      setPreviewTabs((current) => {
        const index = current.findIndex((existing) => existing.id === item.id);
        if (index >= 0) {
          const next = [...current];
          next[index] = item;
          return next;
        }
        return [...current, item];
      });
      setActivePreviewTabId(item.id);
      setPreviewVisible(true);
      if (item.kind === 'member' && item.conversationId) {
        markMemberConversationViewed(item.conversationId);
      }
      const api = previewDockviewApiRef.current;
      if (api) {
        addOrFocusDockviewTab(api, item, true);
      }
    },
    [
      addOrFocusDockviewTab,
      hostPanelActions,
      markMemberConversationViewed,
      setPreviewVisible,
    ]
  );

  const openFilePreview = useCallback(
    (params: PreviewPanelParams) => {
      openPreviewItem({
        id: filePreviewPanelId(params),
        kind: 'file',
        title: filePreviewTitle(params),
        fileParams: params,
      });
    },
    [openPreviewItem]
  );

  const openWorkspacePanel = useCallback(
    (item: {
      id: string;
      component: string;
      title: string;
      params?: Record<string, unknown>;
    }) => {
      openPreviewItem({
        id: item.id,
        kind: 'workspace-panel',
        component: item.component,
        title: item.title,
        params: item.params,
      });
    },
    [openPreviewItem]
  );

  const runInCollaborationEditorGroup = useCallback(
    (_groupId: string, action: () => void) => {
      action();
    },
    []
  );

  const openSpaceCollectionTab = useCallback(
    (spaceId: string, name?: string) => {
      if (!spaceId || spaceId === VIRTUAL_DEFAULT_SPACE_ID) return;
      const spaceMembers = agentRoster(
        membersBySpace[spaceId] ?? EMPTY_MEMBERS
      );
      const spaceAvatars = spaceMembers.map((member) =>
        getMemberAvatar(
          member.conversation_id ?? undefined,
          displayName(member)
        )
      );
      const tagColorId = spaceTags[spaceId]?.colorId;
      openWorkspacePanel({
        id: spaceCollectionPreviewPanelId(spaceId),
        component: 'space-collection',
        title: COPY.groupDetailsButton,
        params: {
          spaceId,
          spaceName: name ?? i18n.t('panels:ui.collabPage.spaces'),
          spaceAvatars,
          tagColorId,
          projectId: projectContext?.projectId ?? undefined,
          workspaceId: workspace || undefined,
          workspacePath,
        },
      });
    },
    [
      getMemberAvatar,
      membersBySpace,
      openWorkspacePanel,
      projectContext?.projectId,
      spaceTags,
      workspace,
      workspacePath,
    ]
  );

  const openAssistantDetailsTab = useCallback(() => {
    const threadId = activeDirectThreadId;
    if (!threadId) return;
    const identityItem = findSidebarIdentityItem(sidebarItems, threadId);
    const sidebarMember = identityItem?.member;
    const fallbackMember =
      activeChatRoster[0] ??
      (initialTarget?.targetType === 'direct'
        ? ({
            member_id: initialTarget.memberId ?? '',
            conversation_id: initialTarget.conversationId ?? null,
            nickname: initialTarget.memberNickname ?? '',
            kind: 'agent',
          } as SpaceMember)
        : null);
    const member = sidebarMember
      ? sidebarMemberToSpaceMember(sidebarMember)
      : fallbackMember;
    if (!member) return;
    const name = displayName(member);
    const conversationId = member.conversation_id ?? '';
    const avatar = getMemberAvatar(conversationId, name);
    const panelThreadId =
      identityItem?.thread_id ||
      identityDetailsThreadId(sidebarItems, threadId) ||
      threadId;
    openWorkspacePanel({
      id: spaceCollectionPreviewPanelId(panelThreadId),
      component: 'space-collection',
      title: COPY.assistantDetailsButton,
      params: {
        variant: 'assistant',
        spaceId: panelThreadId,
        spaceName: name,
        spaceAvatars: [avatar],
        memberId: member.member_id,
        conversationId,
        memberAvatar: avatar,
        originThreadId: threadId,
        projectId: projectContext?.projectId ?? undefined,
        workspaceId: workspace || undefined,
        workspacePath,
      },
    });
  }, [
    activeChatRoster,
    activeDirectThreadId,
    getMemberAvatar,
    initialTarget,
    openWorkspacePanel,
    projectContext?.projectId,
    sidebarItems,
    workspace,
    workspacePath,
  ]);

  const openActiveSpaceDetails = useCallback(() => {
    if (activeDirectThreadId) {
      openAssistantDetailsTab();
      return;
    }
    if (!selected) return;
    const identityItem = findSidebarIdentityItem(
      sidebarItems,
      selected.space_id
    );
    const spaceId =
      identityItem?.space_id || identityItem?.thread_id || selected.space_id;
    const spaceName = identityItem?.name || selected.name;
    openSpaceCollectionTab(spaceId, spaceName);
  }, [
    activeDirectThreadId,
    openAssistantDetailsTab,
    openSpaceCollectionTab,
    selected,
    sidebarItems,
  ]);

  const assistantDetailsNavNonceRef = useRef(0);
  const openAssistantDetailsForDirectEntry = useCallback(
    (
      entry: Extract<ChatListEntry, { type: 'direct' }>,
      options?: {
        initialTab?: 'details' | 'collection' | 'tasks' | 'customize';
        initialTaskCreateKind?: 'event' | 'schedule';
      }
    ) => {
      const threadId = chatEntryThreadId(entry);
      if (!threadId) return;
      const conversationId = String(entry.member.conversation_id ?? '').trim();
      const memberId =
        entry.member.member_id?.trim() || conversationId || threadId;
      if (!memberId) return;
      const name = entry.name || displayName(entry.member);
      const avatar = getMemberAvatar(conversationId, name);
      const panelThreadId = identityDetailsThreadId(sidebarItems, threadId);
      assistantDetailsNavNonceRef.current += 1;
      openWorkspacePanel({
        id: spaceCollectionPreviewPanelId(panelThreadId),
        component: 'space-collection',
        title: COPY.assistantDetailsButton,
        params: {
          variant: 'assistant',
          spaceId: panelThreadId,
          spaceName: name,
          spaceAvatars: [avatar],
          memberId,
          conversationId,
          memberAvatar: avatar,
          originThreadId: threadId,
          projectId: projectContext?.projectId ?? undefined,
          workspaceId: workspace || undefined,
          workspacePath,
          initialTab: options?.initialTab,
          initialTaskCreateKind: options?.initialTaskCreateKind ?? null,
          navigationNonce: assistantDetailsNavNonceRef.current,
        },
      });
    },
    [
      getMemberAvatar,
      openWorkspacePanel,
      projectContext?.projectId,
      sidebarItems,
      workspace,
      workspacePath,
    ]
  );

  const prevActivePreviewKeyRef = useRef<string>('');
  useEffect(() => {
    const currentKey =
      showPreview && activePreviewTabId ? activePreviewTabId : '';
    const prevKey = prevActivePreviewKeyRef.current;
    prevActivePreviewKeyRef.current = currentKey;
    if (!currentKey || currentKey === prevKey) return;
    const activeTab = previewTabs.find((tab) => tab.id === currentKey);
    if (activeTab?.kind === 'member' && activeTab.conversationId) {
      markMemberConversationViewed(activeTab.conversationId);
    }
  }, [
    activePreviewTabId,
    markMemberConversationViewed,
    previewTabs,
    showPreview,
  ]);

  const pendingViewedSpaceIdRef = useRef<string | null>(null);
  useEffect(() => {
    if (
      !pendingViewedSpaceIdRef.current ||
      pendingViewedSpaceIdRef.current !== selectedId
    ) {
      return;
    }
    if (messages.length === 0) return;
    markSpaceInReviewMembersViewed(selectedId);
    pendingViewedSpaceIdRef.current = null;
  }, [markSpaceInReviewMembersViewed, messages, selectedId]);

  const selectSpace = (spaceId: string, nextExpanded = true) => {
    closeAllOverlaysRef.current();
    setActiveDirect(null);
    setSelectedMemberKey('');
    pendingViewedSpaceIdRef.current = spaceId;
    if (spaceId && spaceId !== VIRTUAL_DEFAULT_SPACE_ID) {
      viewedThreadIdsRef.current.add(spaceId);
      patchSidebarUnread(spaceId, 0);
      const sidebarItem = sidebarItems?.find(
        (item) => item.thread_id === spaceId || item.space_id === spaceId
      );
      const knownSeq =
        latestMessageSeq(messagesBySpace[spaceId] ?? EMPTY_MESSAGES) ||
        sidebarItem?.last_message?.seq;
      void markThreadRead(
        collaborationCall,
        sidebarItem?.thread_id || spaceId,
        typeof knownSeq === 'number' && knownSeq > 0 ? knownSeq : undefined
      );
    }
    setSelectedId(spaceId);
    setThreadVisible(true);
    setExpanded((current) => ({ ...current, [spaceId]: nextExpanded }));
    markSpaceInReviewMembersViewed(spaceId);
  };

  // Select a member's private (1:1) chat in the flat list and show the chat
  // message area. Never opens a member session or session tab.
  const openPrivateChat = (
    spaceId: string,
    member: SpaceMember,
    threadId?: string
  ) => {
    const directThreadId = directThreadIdFor(member, threadId);
    const paneId = directThreadId || threadId || spaceId;
    if (paneId) {
      viewedThreadIdsRef.current.add(paneId);
      patchSidebarUnread(paneId, 0);
    }
    if (sidebarItems) {
      const lastSeq = sidebarItems.find((item) => item.thread_id === paneId)
        ?.last_message?.seq;
      void markThreadRead(
        collaborationCall,
        paneId,
        typeof lastSeq === 'number' ? lastSeq : undefined
      );
    }
    const memberKey = previewMemberKey(paneId, member);
    setActiveDirect(
      directThreadId
        ? {
            spaceId: paneId,
            memberKey,
            threadId: directThreadId,
            name: displayName(member),
          }
        : null
    );
    if (directThreadId) {
      setMembersBySpace((current) => ({
        ...current,
        [directThreadId]: [member],
      }));
    }
    if (member.conversation_id) {
      markMemberConversationViewed(member.conversation_id);
    }
    closeAllOverlaysRef.current();
    pendingViewedSpaceIdRef.current = paneId;
    setSelectedId(paneId);
    setSelectedMemberKey(memberKey);
    setThreadVisible(true);
  };

  // The chat a member tab is opened from: its `kind` decides the tab title.
  const memberTabThread = (
    spaceId: string | undefined
  ): { kind?: string | null; name?: string | null } | undefined => {
    if (!spaceId) return undefined;
    const item = sidebarItems?.find(
      (candidate) =>
        candidate.thread_id === spaceId ||
        (candidate.kind === 'group' && candidate.space_id === spaceId)
    );
    if (item) return item;
    if (activeDirectThreadId) {
      const direct = sidebarItems?.find(
        (candidate) => candidate.thread_id === activeDirectThreadId
      );
      return direct ?? { kind: 'direct' };
    }
    return spaces.find((space) => space.space_id === spaceId);
  };

  const memberTabTitleFor = (spaceId: string | undefined, name: string) =>
    memberTabTitle(name, memberTabThread(spaceId));

  const memberPreviewChrome = (
    spaceId: string | undefined,
    member: SpaceMember,
    conversationId: string,
    threadOverride?: { kind?: string | null; name?: string | null }
  ) => {
    const thread = threadOverride ?? memberTabThread(spaceId);
    const isGroup = thread?.kind === 'group';
    const sidebarGroup =
      isGroup && spaceId
        ? sidebarItems?.find(
            (candidate) =>
              candidate.thread_id === spaceId || candidate.space_id === spaceId
          )
        : undefined;
    const groupMembers =
      isGroup && spaceId
        ? (chatListRef.current.find(
            (entry): entry is Extract<ChatListEntry, { type: 'group' }> =>
              entry.type === 'group' &&
              (entry.spaceId === spaceId || entry.threadId === spaceId)
          )?.members ??
          membersBySpace[spaceId] ??
          sidebarGroup?.members_preview?.map(sidebarMemberToSpaceMember) ??
          [])
        : [];
    const tagColorId =
      (spaceId && spaceTags[spaceId]?.colorId) ||
      sidebarGroup?.tag_color ||
      (thread && 'tag_color' in thread ? thread.tag_color : undefined) ||
      '';
    const tagHue = SPACE_TAG_PRESETS.find(
      (preset) => preset.id === tagColorId
    )?.hue;
    return {
      title: memberTabTitle(displayName(member), thread),
      threadKind: thread?.kind ?? undefined,
      memberName: displayName(member),
      memberAvatar: getMemberAvatar(conversationId, displayName(member)),
      groupAvatars: groupMembers.map((item) =>
        getMemberAvatar(item.conversation_id ?? undefined, displayName(item))
      ),
      tagHue,
    };
  };

  const openMemberPreview = (
    spaceId: string,
    member: SpaceMember,
    conversationId: string,
    threadOverride?: { kind?: string | null; name?: string | null }
  ) => {
    const conv = conversationById.get(conversationId);
    const agentId =
      conv?.agent_id || draftMemberMetaByConvId[conversationId]?.agentId;
    const chrome = memberPreviewChrome(
      spaceId,
      member,
      conversationId,
      threadOverride
    );
    openPreviewItem({
      id: memberPreviewPanelId(conversationId),
      kind: 'member',
      title: chrome.title,
      workspaceId: workspace,
      conversationId,
      ...(agentId ? { agentId: String(agentId) } : {}),
      spaceId,
      threadKind: chrome.threadKind,
      memberName: chrome.memberName,
      memberAvatar: chrome.memberAvatar,
      groupAvatars: chrome.groupAvatars,
      tagHue: chrome.tagHue,
    });
  };

  const selectMemberForPreview = (spaceId: string, member: SpaceMember) => {
    if (spaces.some((item) => item.space_id === spaceId)) {
      setSelectedId(spaceId);
    }
    const memberKey = previewMemberKey(spaceId, member);
    const threadId =
      activeDirectThreadId ||
      chatListRef.current.find(
        (entry) => entry.type === 'group' && entry.spaceId === spaceId
      )?.threadId ||
      spaceId;
    const openWith = (
      conversationId: string,
      resolvedMember: SpaceMember = member
    ) => {
      if (!conversationId) return;
      setSelectedMemberKey(memberKey);
      openMemberPreview(spaceId, resolvedMember, conversationId);
    };
    const memberRef =
      member.member_id ||
      member.identity_member_id ||
      member.conversation_id ||
      '';
    if (memberRef && threadId) {
      void resolveMemberSession(collaborationCall, memberRef, threadId).then(
        (resolved) => {
          const nextConversationId = resolved || member.conversation_id || '';
          const nextMember =
            resolved && resolved !== member.conversation_id
              ? { ...member, conversation_id: resolved }
              : member;
          if (resolved && resolved !== member.conversation_id) {
            setMembersBySpace((current) => {
              const existing = current[spaceId];
              if (!existing) return current;
              const nextList = existing.map((item) =>
                item.member_id === member.member_id ||
                (item.nickname && item.nickname === member.nickname)
                  ? { ...item, conversation_id: resolved }
                  : item
              );
              return { ...current, [spaceId]: nextList };
            });
          }
          openWith(nextConversationId, nextMember);
        }
      );
      return;
    }
    openWith(member.conversation_id || '');
  };

  const applySessionFocusRef = useRef(openMemberPreview);
  applySessionFocusRef.current = openMemberPreview;
  const applyPrivateChatRef = useRef(openPrivateChat);
  applyPrivateChatRef.current = openPrivateChat;
  const applySelectSpaceRef = useRef(selectSpace);
  applySelectSpaceRef.current = selectSpace;

  return {
    previewTabs,
    setPreviewTabs,
    activePreviewTabId,
    setActivePreviewTabId,
    previewTabsRef,
    activePreviewTabIdRef,
    previewDockviewApiRef,
    syncingDockviewRef,
    hasMountedPreviewTabs,
    disposePreviewDockviewListeners,
    addOrFocusDockviewTab,
    handlePreviewDockviewReady,
    markSpaceInReviewMembersViewed,
    markActivePreviewMemberViewed,
    openPreviewItem,
    openFilePreview,
    openWorkspacePanel,
    runInCollaborationEditorGroup,
    openSpaceCollectionTab,
    openAssistantDetailsTab,
    openActiveSpaceDetails,
    openAssistantDetailsForDirectEntry,
    prevActivePreviewKeyRef,
    pendingViewedSpaceIdRef,
    selectSpace,
    openPrivateChat,
    selectMemberForPreview,
    memberTabThread,
    memberTabTitleFor,
    memberPreviewChrome,
    openMemberPreview,
    applySessionFocusRef,
    applyPrivateChatRef,
    applySelectSpaceRef,
  };
}
