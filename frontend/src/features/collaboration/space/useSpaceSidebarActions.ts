import {
  createElement,
  useCallback,
  useMemo,
  useState,
  type Dispatch,
  type MutableRefObject,
  type SetStateAction,
} from 'react';
import type { TFunction } from 'i18next';
import { Bot, FolderPlus, MessageSquare, Pencil, Trash2, UserPlus } from 'lucide-react';
import type { ExecutorProfileId } from 'shared/types';

import { AgentIcon, getAgentName } from '@/components/agents/AgentIcon';
import type { ProductContextMenuItem } from '@/components/context-menu/contextMenuTypes';
import { getCanvasWorkspaceController } from '@/components/kanban/canvas/canvasWorkspaceBridge';
import {
  hitElementFromPoint,
  isPointOverCanvasDrop,
} from '@/components/kanban/session-hub/sessionListDrag';
import { toast } from '@/components/ui/toast';
import { useOptionalProject } from '@/contexts/ProjectContext';
import { PANEL_IDS } from '@/stores/useLayoutStore';
import { writeTextToClipboard } from '@/utils/clipboard';
import { collaborationCall } from '../collaborationApi';
import {
  applyContactListView,
  chatEntryThreadId,
  conversationIdForCopy,
  toggleHiddenThread,
  togglePinnedThread,
  type ContactChromeState,
  type ContactListSort,
  type ContactTypeFilter,
} from '../contactChrome';
import {
  buildContactSections,
  UNGROUPED_SECTION_ID,
  type ContactGroup,
  type ContactSection,
} from '../contactGroups';
import {
  buildContactRowMenuItems,
  moveTargetsForEntry,
} from '../contactRowMenu';
import type { MemberBotAvatarConfig } from '../MemberBotAvatar';
import {
  COPY,
  VIRTUAL_DEFAULT_SPACE_ID,
  agentRoster,
  buildChatList,
  displayName,
  isDirectEntrySupervisor,
  isPrivateChatKind,
  matchesSpaceMemberIdentity,
  normalizeMemberNickname,
  parseMemberSelectionKey,
  surfaceErrorCopy,
  uniqueBotsForGroupMemberPicker,
  type ChatListEntry,
  type SidebarItem,
  type SpaceMember,
  type SpaceSessionAction,
} from '../spaceModel';
import type { SpaceSession } from '../spaceSessions';
import {
  attachSidebarIdentityIds,
  markThreadRead,
  markThreadUnread,
  setWorkspaceSupervisor,
} from '../threadApi';
import type { CollaborationSelectOption } from './CollaborationSpaceChrome';
import {
  isSameSidebarDropTarget,
  type ContextMenuState,
  type DraggingMemberState,
  type SupervisorOverrideState,
} from './spaceRuntimeHelpers';
import {
  EMPTY_MEMBERS,
  type AgentOption,
  type ConversationOption,
  type MemberSourceOption,
  type RoleOption,
  type SidebarDragPayload,
  type SidebarDropTarget,
  type Space,
} from './types';

export interface UseSpaceSidebarActionsParams {
  workspace: string;
  unassignedId: string;
  workspacePath: string | undefined;
  projectContext: ReturnType<typeof useOptionalProject>;
  t: TFunction;
  activeDirectThreadId: string | null;
  spaces: Space[];
  setSpaces: Dispatch<SetStateAction<Space[]>>;
  membersBySpace: Record<string, SpaceMember[]>;
  setMembersBySpace: Dispatch<SetStateAction<Record<string, SpaceMember[]>>>;
  conversations: ConversationOption[];
  conversationById: Map<string, ConversationOption>;
  roles: RoleOption[];
  agents: AgentOption[];
  sidebarItems: SidebarItem[] | null;
  setSidebarItems: Dispatch<SetStateAction<SidebarItem[] | null>>;
  sidebarItemsRef: MutableRefObject<SidebarItem[] | null>;
  sidebarAvailable: boolean;
  sidebarSupervisorId: string | null;
  setSidebarSupervisorId: Dispatch<SetStateAction<string | null>>;
  supervisorOverride: SupervisorOverrideState;
  setSupervisorOverride: Dispatch<SetStateAction<SupervisorOverrideState>>;
  contactGroups: ContactGroup[] | null;
  contactChrome: ContactChromeState;
  persistContactChrome: (next: ContactChromeState) => void;
  setContactMenu: Dispatch<
    SetStateAction<ContextMenuState<ProductContextMenuItem>>
  >;
  setRenamingGroupId: Dispatch<SetStateAction<string | null>>;
  moveContactToSection: (threadId: string, sectionId: string) => Promise<void>;
  createGroup: () => Promise<void>;
  deleteGroup: (groupId: string) => Promise<void>;
  inFlightSidebarRef: MutableRefObject<Promise<void> | null>;
  refreshSidebar: () => Promise<void>;
  patchSidebarUnread: (threadId: string, unreadCount: number) => void;
  viewedThreadIdsRef: MutableRefObject<Set<string>>;
  memberNicknameByConversationId: Map<string, string>;
  allWorkspaceMembers: SpaceMember[];
  selectedSpaceMemberConvIds: Set<string>;
  setSelectedDeleteMemberKeys: Dispatch<SetStateAction<Set<string>>>;
  setError: (value: string | ((current: string) => string)) => void;
  sessionDispatch: Dispatch<SpaceSessionAction>;
  pruneMembersBySpace: (
    liveSpaces: readonly Space[],
    removedSpaceIds?: readonly string[]
  ) => void;
  reloadSpaceMembers: (spaceId: string) => Promise<SpaceMember[]>;
  loadConversations: () => Promise<void>;
  selectSpace: (spaceId: string, nextExpanded?: boolean) => void;
  openPrivateChat: (
    spaceId: string,
    member: SpaceMember,
    threadId?: string
  ) => void;
  addMemberToSpace: (
    fromSpaceId: string,
    toSpaceId: string,
    conversationId: string,
    fallbackNickname?: string,
    memberId?: string
  ) => Promise<void>;
  getMemberAvatar: (
    conversationId?: string,
    nickname?: string,
    identityMemberId?: string | null
  ) => MemberBotAvatarConfig;
  openAssistantDetailsForDirectEntry: (
    entry: Extract<ChatListEntry, { type: 'direct' }>,
    options?: {
      initialTab?: 'details' | 'collection' | 'tasks' | 'customize';
      initialTaskCreateKind?: 'event' | 'schedule';
    }
  ) => void;
  setRenameSpaceId: Dispatch<SetStateAction<string>>;
  setRenameConversationId: Dispatch<SetStateAction<string>>;
  setRenameNickname: Dispatch<SetStateAction<string>>;
  setRenameAvatar: Dispatch<SetStateAction<MemberBotAvatarConfig>>;
  setRenameOperationId: Dispatch<SetStateAction<string>>;
  setRenameError: Dispatch<SetStateAction<string>>;
  setRenameOpen: Dispatch<SetStateAction<boolean>>;
  setRenameSpaceTargetId: Dispatch<SetStateAction<string>>;
  setRenameSpaceName: Dispatch<SetStateAction<string>>;
  setRenameSpaceError: Dispatch<SetStateAction<string>>;
  setRenameSpaceOpen: Dispatch<SetStateAction<boolean>>;
  chatListRef: MutableRefObject<ChatListEntry[]>;
  suppressNextMemberClickRef: MutableRefObject<boolean>;
  sidebarPointerCleanupRef: MutableRefObject<(() => void) | null>;
  supervisorEntryRef: MutableRefObject<
    Extract<ChatListEntry, { type: 'direct' }> | null
  >;
  isSpaceMemberRef: MutableRefObject<
    (
      spaceId: string,
      conversationId: string,
      memberId?: string,
      nickname?: string
    ) => boolean
  >;
}

export function useSpaceSidebarActions({
  workspace,
  unassignedId,
  workspacePath,
  projectContext,
  t,
  activeDirectThreadId,
  spaces,
  setSpaces,
  membersBySpace,
  setMembersBySpace,
  conversations,
  conversationById,
  roles,
  agents,
  sidebarItems,
  setSidebarItems,
  sidebarItemsRef,
  sidebarAvailable,
  sidebarSupervisorId,
  setSidebarSupervisorId,
  supervisorOverride,
  setSupervisorOverride,
  contactGroups,
  contactChrome,
  persistContactChrome,
  setContactMenu,
  setRenamingGroupId,
  moveContactToSection,
  createGroup,
  deleteGroup,
  inFlightSidebarRef,
  refreshSidebar,
  patchSidebarUnread,
  viewedThreadIdsRef,
  memberNicknameByConversationId,
  allWorkspaceMembers,
  selectedSpaceMemberConvIds,
  setSelectedDeleteMemberKeys,
  setError,
  sessionDispatch,
  pruneMembersBySpace,
  reloadSpaceMembers,
  loadConversations,
  selectSpace,
  openPrivateChat,
  addMemberToSpace,
  getMemberAvatar,
  openAssistantDetailsForDirectEntry,
  setRenameSpaceId,
  setRenameConversationId,
  setRenameNickname,
  setRenameAvatar,
  setRenameOperationId,
  setRenameError,
  setRenameOpen,
  setRenameSpaceTargetId,
  setRenameSpaceName,
  setRenameSpaceError,
  setRenameSpaceOpen,
  chatListRef,
  suppressNextMemberClickRef,
  sidebarPointerCleanupRef,
  supervisorEntryRef,
  isSpaceMemberRef,
}: UseSpaceSidebarActionsParams) {
  // Search & Filter state
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState('');
  const [listSort, setListSort] = useState<ContactListSort>('activity');
  const [typeFilter, setTypeFilter] = useState<ContactTypeFilter>('group');

  // Member hover cursor position & Drag-and-drop state
  const [memberHoverCursorPos, setMemberHoverCursorPos] = useState<{
    x: number;
    y: number;
  } | null>(null);
  const [draggingMember, setDraggingMember] =
    useState<DraggingMemberState>(null);
  const [pointerDragCursor, setPointerDragCursor] = useState<{
    x: number;
    y: number;
  } | null>(null);
  const [dropTargetSpaceId, setDropTargetSpaceId] = useState('');
  const [isSupervisorDropTarget, setIsSupervisorDropTarget] = useState(false);
  // Pointer drag of sidebar rows (members and group chats).
  const [sidebarDropTarget, setSidebarDropTarget] =
    useState<SidebarDropTarget>(null);
  const [draggingThreadName, setDraggingThreadName] = useState<string | null>(
    null
  );

  const hasActiveFilter = listSort !== 'activity';

  const doesMemberMatchQuery = useCallback(
    (member: SpaceMember, queryLower: string): boolean => {
      if (!queryLower) return true;
      const nick = displayName(member).toLowerCase();
      if (nick.includes(queryLower)) return true;
      const conv = member.conversation_id
        ? conversationById.get(member.conversation_id)
        : undefined;
      if (conv?.title && conv.title.toLowerCase().includes(queryLower)) {
        return true;
      }
      if (conv?.agent_id && conv.agent_id.toLowerCase().includes(queryLower)) {
        return true;
      }
      return false;
    },
    [conversationById]
  );

  const memberSourceOptions = useMemo<
    readonly CollaborationSelectOption<MemberSourceOption>[]
  >(
    () => [
      {
        value: 'role',
        label: COPY.memberSourceRole,
        icon: createElement(Bot, {
          className: 'h-3 w-3 shrink-0',
          'aria-hidden': 'true',
        }),
      },
      {
        value: 'session',
        label: COPY.memberSourceSession,
        icon: createElement(MessageSquare, {
          className: 'h-3 w-3 shrink-0',
          'aria-hidden': 'true',
        }),
      },
      {
        value: 'custom',
        label: COPY.memberSourceCustom,
        icon: createElement(UserPlus, {
          className: 'h-3 w-3 shrink-0',
          'aria-hidden': 'true',
        }),
      },
    ],
    []
  );

  const roleSelectOptions = useMemo<readonly CollaborationSelectOption[]>(
    () => [
      { value: '', label: COPY.chooseRole },
      ...roles.map((role) => ({
        value: role.id,
        label: `${role.name} (${getAgentName(role.agent_id) || role.agent_id})`,
        icon: role.agent_id
          ? createElement(AgentIcon, {
              agent: role.agent_id as ExecutorProfileId['executor'],
              className: 'h-3.5 w-3.5 shrink-0',
            })
          : undefined,
      })),
    ],
    [roles]
  );

  const chooseConversationLabel = t(
    'collaborationSpace.chooseConversation',
    COPY.chooseConversation
  );

  const conversationSelectOptions = useMemo<
    readonly CollaborationSelectOption[]
  >(
    () => [
      { value: '', label: chooseConversationLabel },
      ...conversations.map((conversation) => ({
        value: conversation.conversation_id,
        label:
          conversation.title ||
          conversation.agent_id ||
          conversation.conversation_id,
        icon: conversation.agent_id
          ? createElement(AgentIcon, {
              agent: conversation.agent_id as ExecutorProfileId['executor'],
              className: 'h-3.5 w-3.5 shrink-0',
            })
          : undefined,
      })),
    ],
    [chooseConversationLabel, conversations]
  );

  const agentSelectOptions = useMemo<readonly CollaborationSelectOption[]>(
    () => [
      { value: '', label: COPY.chooseAgent },
      ...agents.map((agent) => ({
        value: agent.agent_id,
        label: getAgentName(agent.agent_id) || agent.name || agent.agent_id,
        icon: createElement(AgentIcon, {
          agent: agent.agent_id as ExecutorProfileId['executor'],
          className: 'h-3.5 w-3.5 shrink-0',
        }),
      })),
    ],
    [agents]
  );

  const defaultWorkspaceName = useMemo(() => {
    const pathName = workspacePath
      ?.replace(/\\/g, '/')
      .split('/')
      .filter(Boolean)
      .pop();
    return pathName || projectContext?.project?.name || workspace;
  }, [projectContext?.project?.name, workspace, workspacePath]);

  // Is this member already in the group chat? Uses the full space member list
  // when loaded, plus the sidebar's members_preview.
  const isSpaceMember = (
    spaceId: string,
    conversationId: string,
    memberId?: string,
    nickname?: string
  ): boolean => {
    const item = sidebarItems?.find(
      (candidate) =>
        candidate.kind === 'group' &&
        (candidate.space_id === spaceId || candidate.thread_id === spaceId)
    );
    const resolvedNickname =
      nickname ||
      memberNicknameByConversationId.get(conversationId) ||
      sidebarItems?.find(
        (candidate) =>
          isPrivateChatKind(candidate.kind) &&
          (candidate.member?.conversation_id === conversationId ||
            (Boolean(memberId) && candidate.member?.member_id === memberId))
      )?.member?.name ||
      allWorkspaceMembers.find(
        (m) =>
          m.conversation_id === conversationId ||
          (Boolean(memberId) &&
            (m.member_id === memberId || m.identity_member_id === memberId))
      )?.nickname ||
      null;
    const probe = {
      conversation_id: conversationId,
      private_conversation_id: conversationId,
      member_id: memberId ?? null,
      identity_member_id: memberId ?? null,
      nickname: resolvedNickname,
      kind: 'agent',
    };
    return (
      (membersBySpace[spaceId] ?? []).some((m) =>
        matchesSpaceMemberIdentity(m, probe)
      ) ||
      (item?.members_preview ?? []).some((m) =>
        matchesSpaceMemberIdentity(m, probe)
      )
    );
  };
  isSpaceMemberRef.current = isSpaceMember;

  // Load full member lists for group chats whose preview is truncated, so
  // the duplicate check holds for groups with more than 4 members.
  const ensureGroupMembersLoaded = () => {
    for (const item of sidebarItems ?? []) {
      const spaceId = item.space_id;
      if (item.kind !== 'group' || !spaceId || membersBySpace[spaceId])
        continue;
      if ((item.member_count ?? 0) <= (item.members_preview?.length ?? 0))
        continue;
      void collaborationCall<{ members?: SpaceMember[] }>(
        'collaboration',
        'space.listMembers',
        { spaceId }
      )
        .then((page) => {
          const members = page?.members;
          if (Array.isArray(members)) {
            const enriched = attachSidebarIdentityIds(
              members,
              sidebarItemsRef.current
            );
            setMembersBySpace((current) =>
              current[spaceId] ? current : { ...current, [spaceId]: enriched }
            );
          }
        })
        .catch(() => undefined);
    }
  };

  const directThreadIdForMember = (member: SpaceMember) =>
    sidebarItems?.find(
      (item) =>
        isPrivateChatKind(item.kind) &&
        ((member.member_id && item.member?.member_id === member.member_id) ||
          (member.conversation_id &&
            item.member?.conversation_id === member.conversation_id))
    )?.thread_id;

  const currentSectionOf = (threadId: string): string => {
    const groupId = sidebarItems?.find(
      (item) => item.thread_id === threadId
    )?.group_id;
    return groupId && contactGroups?.some((g) => g.group_id === groupId)
      ? groupId
      : UNGROUPED_SECTION_ID;
  };

  const assignSupervisor = useCallback(
    async (memberRef: string | null) => {
      if (!workspace) return;
      const normalizedRef = memberRef?.trim() || null;
      const matchesTarget = (member: {
        identity_member_id?: string | null;
        member_id?: string | null;
        conversation_id?: string | null;
        nickname?: string | null;
        name?: string | null;
      }) => {
        if (!normalizedRef) return false;
        return (
          member.identity_member_id === normalizedRef ||
          member.member_id === normalizedRef ||
          member.conversation_id === normalizedRef ||
          normalizeMemberNickname(member.nickname ?? member.name) ===
            normalizeMemberNickname(normalizedRef)
        );
      };

      let backendMemberRef = normalizedRef;
      if (normalizedRef) {
        for (const entry of chatListRef.current) {
          if (entry.type === 'direct' && matchesTarget(entry.member)) {
            backendMemberRef =
              entry.member.identity_member_id ||
              entry.member.member_id ||
              entry.member.conversation_id ||
              normalizedRef;
            break;
          }
        }
      }

      setSupervisorOverride({
        workspace,
        active: true,
        memberRef: backendMemberRef,
      });
      setSidebarSupervisorId(backendMemberRef);

      setSidebarItems((current) =>
        current
          ? current.map((item) => ({
              ...item,
              member: item.member
                ? {
                    ...item.member,
                    is_supervisor: matchesTarget(item.member),
                  }
                : item.member,
              members_preview: item.members_preview?.map((preview) => ({
                ...preview,
                is_supervisor: matchesTarget(preview),
              })),
            }))
          : current
      );

      setMembersBySpace((current) => {
        const next: Record<string, SpaceMember[]> = {};
        for (const [spaceId, list] of Object.entries(current)) {
          next[spaceId] = list.map((member) =>
            member.kind && member.kind !== 'agent'
              ? member
              : {
                  ...member,
                  is_supervisor: matchesTarget(member),
                }
          );
        }
        return next;
      });

      if (normalizedRef) {
        setSelectedDeleteMemberKeys((current) => {
          if (current.size === 0) return current;
          const next = new Set<string>();
          for (const key of current) {
            const parsed = parseMemberSelectionKey(key);
            if (
              parsed &&
              (parsed.conversationId === normalizedRef ||
                parsed.conversationId === backendMemberRef)
            ) {
              continue;
            }
            next.add(key);
          }
          return next;
        });
      }

      try {
        const persistedSupervisorId = await setWorkspaceSupervisor(
          collaborationCall,
          workspace,
          backendMemberRef
        );
        if (persistedSupervisorId || backendMemberRef === null) {
          setSidebarSupervisorId(persistedSupervisorId);
        }
        inFlightSidebarRef.current = null;
        await refreshSidebar();
      } catch (cause) {
        setSupervisorOverride({
          workspace: '',
          active: false,
          memberRef: null,
        });
        inFlightSidebarRef.current = null;
        void refreshSidebar();
        setError(surfaceErrorCopy(cause));
      }
    },
    [
      chatListRef,
      inFlightSidebarRef,
      refreshSidebar,
      setError,
      setMembersBySpace,
      setSelectedDeleteMemberKeys,
      setSidebarItems,
      setSidebarSupervisorId,
      setSupervisorOverride,
      workspace,
    ]
  );

  const resolveSidebarDrop = (
    payload: SidebarDragPayload,
    clientX: number,
    clientY: number
  ): SidebarDropTarget => {
    let spaceId = '';
    let sectionId = '';
    let isSupervisorSlot = false;
    const els =
      typeof document.elementsFromPoint === 'function'
        ? document.elementsFromPoint(clientX, clientY)
        : [];
    for (const el of els) {
      const node = el as HTMLElement;
      if (
        !isSupervisorSlot &&
        node.closest?.('[data-supervisor-slot="true"]')
      ) {
        isSupervisorSlot = true;
      }
      if (!spaceId)
        spaceId =
          (node.closest?.('[data-space-id]') as HTMLElement | null)?.dataset
            .spaceId ?? '';
      if (!sectionId)
        sectionId =
          (node.closest?.('[data-contact-section-id]') as HTMLElement | null)
            ?.dataset.contactSectionId ?? '';
    }
    if (els.length === 0) {
      const supervisorEl = document.querySelector<HTMLElement>(
        '[data-supervisor-slot="true"]'
      );
      if (supervisorEl) {
        const rect = supervisorEl.getBoundingClientRect();
        if (
          clientX >= rect.left &&
          clientX <= rect.right &&
          clientY >= rect.top &&
          clientY <= rect.bottom
        ) {
          isSupervisorSlot = true;
        }
      }
      for (const spaceEl of document.querySelectorAll<HTMLElement>(
        '[data-space-id]'
      )) {
        const rect = spaceEl.getBoundingClientRect();
        if (
          clientX >= rect.left &&
          clientX <= rect.right &&
          clientY >= rect.top &&
          clientY <= rect.bottom
        ) {
          spaceId = spaceEl.dataset.spaceId ?? '';
          break;
        }
      }
    }
    if (payload.kind === 'member' && isSupervisorSlot) {
      return { kind: 'supervisor' };
    }
    // Member onto a group-chat row: add to that group (unless already in).
    if (payload.kind === 'member' && spaceId) {
      if (spaceId === payload.fromSpaceId) return null;
      return isSpaceMember(
        spaceId,
        payload.conversationId,
        payload.memberId,
        payload.nickname
      )
        ? { kind: 'blocked', spaceId }
        : { kind: 'space', spaceId };
    }
    // Otherwise (incl. a group chat over another group chat): the contact
    // group section under the pointer, header or body.
    const threadId = payload.threadId;
    if (!sectionId || !threadId) return null;
    if (currentSectionOf(threadId) === sectionId) return null;
    return { kind: 'section', sectionId };
  };

  const startSidebarPointerDrag = (
    event: React.PointerEvent,
    payload: SidebarDragPayload
  ) => {
    const startX = event.clientX;
    const startY = event.clientY;
    let activeDrag = false;
    let currentTarget: SidebarDropTarget = null;
    const setBodyBlocked = (blocked: boolean) =>
      document.body.classList.toggle('is-drag-blocked', blocked);

    const handlePointerMove = (moveEvent: PointerEvent) => {
      if (
        !activeDrag &&
        Math.hypot(moveEvent.clientX - startX, moveEvent.clientY - startY) < 5
      ) {
        return;
      }
      if (!activeDrag) {
        activeDrag = true;
        suppressNextMemberClickRef.current = true;
        if (payload.kind === 'member') {
          setDraggingMember({
            fromSpaceId: payload.fromSpaceId,
            conversationId: payload.conversationId,
            nickname: payload.nickname,
            memberId: payload.memberId,
          });
          ensureGroupMembersLoaded();
        } else {
          setDraggingThreadName(payload.name);
        }
        document.body.classList.add('is-dragging-collaboration-member');
      }
      setPointerDragCursor({ x: moveEvent.clientX, y: moveEvent.clientY });
      currentTarget = resolveSidebarDrop(
        payload,
        moveEvent.clientX,
        moveEvent.clientY
      );
      setSidebarDropTarget((prev) =>
        isSameSidebarDropTarget(prev, currentTarget) ? prev : currentTarget
      );
      setIsSupervisorDropTarget(currentTarget?.kind === 'supervisor');
      setBodyBlocked(currentTarget?.kind === 'blocked');
    };

    const cleanup = () => {
      if (sidebarPointerCleanupRef.current === cleanup) {
        sidebarPointerCleanupRef.current = null;
      }
      window.removeEventListener('pointermove', handlePointerMove);
      window.removeEventListener('pointerup', handlePointerUp);
      window.removeEventListener('pointercancel', handlePointerCancel);
      document.body.classList.remove('is-dragging-collaboration-member');
      setBodyBlocked(false);
      setPointerDragCursor(null);
      setDraggingMember(null);
      setDraggingThreadName(null);
      setSidebarDropTarget(null);
      setDropTargetSpaceId('');
      setIsSupervisorDropTarget(false);
    };

    const handlePointerUp = (upEvent: PointerEvent) => {
      const target =
        resolveSidebarDrop(payload, upEvent.clientX, upEvent.clientY) ??
        currentTarget;
      const wasDragging = activeDrag;
      cleanup();
      if (!wasDragging) return;
      window.setTimeout(() => {
        suppressNextMemberClickRef.current = false;
      }, 0);
      if (!target) {
        const canvasController = getCanvasWorkspaceController();
        const hitEl = hitElementFromPoint(upEvent.clientX, upEvent.clientY);
        if (canvasController && isPointOverCanvasDrop(hitEl)) {
          if (payload.kind === 'member') {
            const directThreadId =
              payload.threadId ||
              (payload.memberId
                ? `direct:${payload.memberId}`
                : payload.conversationId
                  ? `direct:${payload.conversationId}`
                  : '');
            const targetKey =
              directThreadId ||
              payload.conversationId ||
              payload.memberId ||
              payload.nickname;
            canvasController.dropPanelAt(
              {
                id: `${PANEL_IDS.COLLABORATION_SPACE}:${targetKey}`,
                component: PANEL_IDS.COLLABORATION_SPACE,
                title: payload.nickname,
                params: {
                  targetType: 'direct',
                  spaceId: payload.fromSpaceId,
                  threadId: directThreadId,
                  conversationId: payload.conversationId,
                  memberId: payload.memberId,
                  memberNickname: payload.nickname,
                  workspaceId: workspace || undefined,
                },
                expanded: true,
              },
              { x: upEvent.clientX, y: upEvent.clientY }
            );
          } else {
            const groupSpaceId = payload.spaceId || payload.threadId;
            canvasController.dropPanelAt(
              {
                id: `${PANEL_IDS.COLLABORATION_SPACE}:${groupSpaceId}`,
                component: PANEL_IDS.COLLABORATION_SPACE,
                title: payload.name,
                params: {
                  targetType: 'group',
                  spaceId: groupSpaceId,
                  spaceName: payload.name,
                  threadId: payload.threadId || groupSpaceId,
                  workspaceId: workspace || undefined,
                },
                expanded: true,
              },
              { x: upEvent.clientX, y: upEvent.clientY }
            );
          }
        }
        return;
      }
      if (target.kind === 'supervisor') {
        if (payload.kind === 'member') {
          void assignSupervisor(
            payload.memberId || payload.conversationId || payload.nickname
          );
        }
      } else if (target.kind === 'section') {
        if (payload.threadId)
          void moveContactToSection(payload.threadId, target.sectionId);
      } else if (payload.kind === 'member') {
        void addMemberToSpace(
          payload.fromSpaceId,
          target.spaceId,
          payload.conversationId,
          payload.nickname,
          payload.memberId
        );
      }
    };

    const handlePointerCancel = () => {
      cleanup();
      suppressNextMemberClickRef.current = false;
    };

    sidebarPointerCleanupRef.current?.();
    sidebarPointerCleanupRef.current = cleanup;
    window.addEventListener('pointermove', handlePointerMove);
    window.addEventListener('pointerup', handlePointerUp);
    window.addEventListener('pointercancel', handlePointerCancel);
  };

  const directFallbackMembers = useMemo(() => {
    const base = unassignedId
      ? (membersBySpace[unassignedId] ?? EMPTY_MEMBERS)
      : EMPTY_MEMBERS;
    if (sidebarItems || !activeDirectThreadId) {
      return base;
    }
    const activeMembers = agentRoster(
      membersBySpace[activeDirectThreadId] ?? EMPTY_MEMBERS
    );
    if (activeMembers.length === 0) {
      return base;
    }
    const merged = [...base];
    for (const member of activeMembers) {
      if (
        !merged.some((existing) => matchesSpaceMemberIdentity(existing, member))
      ) {
        merged.push(member);
      }
    }
    return merged;
  }, [activeDirectThreadId, membersBySpace, sidebarItems, unassignedId]);

  const chatList = useMemo(
    () =>
      buildChatList({
        sidebarItems,
        spaces,
        membersBySpace,
        unassignedSpaceId: unassignedId || undefined,
        // Every agent's direct (1:1) chat lives in the unassigned space, even when
        // it also holds a seat in a group, so list the full direct roster.
        unassignedMembers: directFallbackMembers,
      }),
    [directFallbackMembers, membersBySpace, sidebarItems, spaces, unassignedId]
  );
  chatListRef.current = chatList;

  const createGroupBots = useMemo(() => {
    const activeSpaceIds = new Set<string>(
      spaces.map((space) => space.space_id).filter(Boolean)
    );
    if (unassignedId) activeSpaceIds.add(unassignedId);
    activeSpaceIds.add(VIRTUAL_DEFAULT_SPACE_ID);
    return uniqueBotsForGroupMemberPicker({
      directMembers: chatList.flatMap((entry) =>
        entry.type === 'direct' ? [entry.member] : []
      ),
      unassignedMembers: unassignedId
        ? (membersBySpace[unassignedId] ?? EMPTY_MEMBERS)
        : EMPTY_MEMBERS,
      membersBySpace,
      activeSpaceIds,
      excludeConversationIds: selectedSpaceMemberConvIds,
    });
  }, [
    chatList,
    membersBySpace,
    selectedSpaceMemberConvIds,
    spaces,
    unassignedId,
  ]);

  const queryLower = searchQuery.trim().toLowerCase();
  const globalSearchResults = useMemo(() => {
    const memberResults: Array<{
      kind: 'member';
      key: string;
      name: string;
      spaceId: string;
      member: SpaceMember;
      threadId?: string;
    }> = [];
    const seen = new Set<string>();
    for (const entry of chatList) {
      if (entry.type !== 'direct') continue;
      const name = entry.name;
      const dedupe = (
        entry.member.conversation_id ||
        entry.member.member_id ||
        name
      ).toLowerCase();
      if (!dedupe || seen.has(dedupe)) continue;
      if (queryLower && !doesMemberMatchQuery(entry.member, queryLower)) {
        continue;
      }
      seen.add(dedupe);
      memberResults.push({
        kind: 'member',
        key: `member:${dedupe}`,
        name,
        spaceId: entry.spaceId,
        member: entry.member,
        threadId: entry.threadId,
      });
    }
    const groupResults: Array<{
      kind: 'group';
      key: string;
      spaceId: string;
      name: string;
      memberNames: string;
      members: SpaceMember[];
    }> = [];
    for (const entry of chatList) {
      if (entry.type !== 'group') continue;
      const roster = entry.members;
      const memberNames = roster
        .map((member) => displayName(member))
        .join(', ');
      if (queryLower) {
        const nameMatches = entry.name.toLowerCase().includes(queryLower);
        const memberMatches = roster.some((member) =>
          doesMemberMatchQuery(member, queryLower)
        );
        if (!nameMatches && !memberMatches) continue;
      }
      groupResults.push({
        kind: 'group',
        key: entry.key,
        spaceId: entry.spaceId,
        name: entry.name,
        memberNames,
        members: roster,
      });
    }
    return [...memberResults, ...groupResults];
  }, [chatList, doesMemberMatchQuery, queryLower]);

  const directEntries = useMemo(
    () =>
      chatList.filter(
        (entry): entry is Extract<ChatListEntry, { type: 'direct' }> =>
          entry.type === 'direct'
      ),
    [chatList]
  );

  const supervisorEntry = useMemo<Extract<
    ChatListEntry,
    { type: 'direct' }
  > | null>(() => {
    if (
      supervisorOverride.active &&
      supervisorOverride.workspace === workspace
    ) {
      const ref = supervisorOverride.memberRef?.trim() || null;
      if (!ref) return null;
      return (
        directEntries.find(
          (entry) =>
            entry.member.identity_member_id === ref ||
            entry.member.member_id === ref ||
            entry.member.conversation_id === ref ||
            normalizeMemberNickname(entry.member.nickname || entry.name) ===
              normalizeMemberNickname(ref)
        ) ?? null
      );
    }
    return (
      directEntries.find((entry) =>
        isDirectEntrySupervisor(entry, directEntries, sidebarSupervisorId)
      ) ?? null
    );
  }, [directEntries, sidebarSupervisorId, supervisorOverride, workspace]);
  supervisorEntryRef.current = supervisorEntry;

  const listChatEntries = useMemo(
    () =>
      supervisorEntry
        ? chatList.filter((entry) => entry.key !== supervisorEntry.key)
        : chatList,
    [chatList, supervisorEntry]
  );

  const { visible: visibleChatList, hidden: hiddenChatList } = useMemo(
    () =>
      applyContactListView(
        listChatEntries,
        contactChrome,
        listSort,
        typeFilter
      ),
    [contactChrome, listChatEntries, listSort, typeFilter]
  );

  const contactSections = useMemo(
    () =>
      sidebarAvailable
        ? buildContactSections(
            visibleChatList,
            contactGroups,
            t('collaborationSpace.contactGroupUngrouped', '未分组')
          )
        : null,
    [contactGroups, sidebarAvailable, t, visibleChatList]
  );

  const newGroupMenuItem = useMemo<ProductContextMenuItem>(
    () => ({
      id: 'new-group',
      label: t(
        'collaborationSpace.contactGroupNew',
        COPY.createContactGroupButton
      ),
      icon: FolderPlus,
      onSelect: () => {
        void createGroup();
      },
    }),
    [createGroup, t]
  );

  const openContactMenu = (
    event: React.MouseEvent,
    items: ProductContextMenuItem[]
  ) => {
    event.preventDefault();
    event.stopPropagation();
    setContactMenu({ x: event.clientX, y: event.clientY, items });
  };

  const deleteChatEntry = async (entry: ChatListEntry) => {
    if (!workspace) return;
    try {
      const deletedSpaceId = entry.type === 'group' ? entry.spaceId : '';
      const deletedConvId =
        entry.type === 'direct'
          ? String(entry.member.conversation_id ?? '').trim()
          : '';
      if (entry.type === 'group') {
        await collaborationCall('collaboration', 'space.batchDelete', {
          workspaceId: workspace,
          spaceIds: [entry.spaceId],
          memberTargets: [],
          operationId: crypto.randomUUID(),
        });
      } else {
        if (!deletedConvId) return;
        await collaborationCall('collaboration', 'space.batchDelete', {
          workspaceId: workspace,
          spaceIds: [],
          memberTargets: [
            { spaceId: entry.spaceId, conversationId: deletedConvId },
          ],
          operationId: crypto.randomUUID(),
        });
      }
      await refreshSidebar();
      const spacePage = await collaborationCall<{ spaces?: Space[] }>(
        'collaboration',
        'space.list',
        { workspaceId: workspace }
      );
      const nextSpaces = spacePage.spaces ?? [];
      setSpaces(nextSpaces);
      pruneMembersBySpace(
        nextSpaces,
        deletedSpaceId ? [deletedSpaceId] : undefined
      );
      sessionDispatch({
        type: 'apply',
        apply: (state) => {
          const current = state.selectedId;
          const activeDirectDeleted =
            entry.type === 'direct' &&
            ((Boolean(entry.threadId) &&
              (current === entry.threadId ||
                state.activeDirect?.threadId === entry.threadId)) ||
              (Boolean(deletedConvId) &&
                state.selectedMemberKey.endsWith(`:${deletedConvId}`)));
          const groupDeleted =
            entry.type === 'group' && current === deletedSpaceId;
          if (!activeDirectDeleted && !groupDeleted) {
            return state;
          }
          return {
            ...state,
            selectedId: nextSpaces[0]?.space_id ?? '',
            selectedMemberKey: '',
            activeDirect: null,
          };
        },
      });
      if (entry.type === 'direct' && entry.spaceId) {
        await reloadSpaceMembers(entry.spaceId);
      }
      await loadConversations();
    } catch (cause) {
      setError(surfaceErrorCopy(cause));
    }
  };

  const openSpaceSession = (entry: ChatListEntry, session: SpaceSession) => {
    if (session.kind === 'group' || entry.type === 'group') {
      selectSpace(session.spaceId || session.threadId);
      return;
    }
    const member =
      entry.type === 'direct'
        ? {
            ...entry.member,
            conversation_id:
              session.conversationId || entry.member.conversation_id,
          }
        : {
            kind: 'agent' as const,
            member_id: session.conversationId || session.threadId,
            nickname: session.name,
            conversation_id: session.conversationId,
          };
    openPrivateChat(session.threadId, member, session.threadId);
  };

  const createConversationFromEntry = async (entry: ChatListEntry) => {
    const parentThreadId = chatEntryThreadId(entry);
    if (!parentThreadId || !workspace) return;
    try {
      const created = await collaborationCall<{
        threadId?: string;
        spaceId?: string;
        conversationId?: string;
        kind?: string;
      }>('collaboration', 'thread.createSession', {
        workspaceId: workspace,
        parentThreadId,
      });
      await refreshSidebar();
      const threadId = created.threadId || created.spaceId || '';
      if (!threadId) return;
      openSpaceSession(entry, {
        threadId,
        spaceId: created.spaceId || threadId,
        conversationId: created.conversationId || '',
        name: entry.name,
        kind:
          created.kind === 'group' || entry.type === 'group' ? 'group' : 'dm',
      });
    } catch (cause) {
      setError(surfaceErrorCopy(cause));
    }
  };

  const openRowContactMenu = (
    event: React.MouseEvent,
    entry: ChatListEntry,
    options?: { isSupervisor?: boolean }
  ) => {
    const threadId = chatEntryThreadId(entry);
    if (!threadId) return;
    const pinned = contactChrome.pinned.includes(threadId);
    const hidden = contactChrome.hidden.includes(threadId);
    const unread = (entry.unreadCount ?? 0) > 0;
    const isSupervisor = Boolean(options?.isSupervisor);
    openContactMenu(
      event,
      buildContactRowMenuItems({
        entry,
        pinned,
        hidden,
        unread,
        isSupervisor,
        moveTargets: moveTargetsForEntry(entry, contactSections),
        onPin: () =>
          persistContactChrome(togglePinnedThread(contactChrome, threadId)),
        onMove: (sectionId) => void moveContactToSection(threadId, sectionId),
        onToggleUnread: () => {
          if (unread) {
            viewedThreadIdsRef.current.add(threadId);
            patchSidebarUnread(threadId, 0);
            void markThreadRead(collaborationCall, threadId);
          } else {
            viewedThreadIdsRef.current.delete(threadId);
            patchSidebarUnread(threadId, Math.max(1, entry.unreadCount ?? 1));
            void markThreadUnread(collaborationCall, threadId);
          }
        },
        onRename: () => {
          if (entry.type === 'direct') {
            const conversationId = String(
              entry.member.conversation_id ?? ''
            ).trim();
            if (!conversationId) return;
            setRenameSpaceId(entry.spaceId);
            setRenameConversationId(conversationId);
            setRenameNickname(entry.name);
            setRenameAvatar(getMemberAvatar(conversationId, entry.name));
            setRenameOperationId(crypto.randomUUID());
            setRenameError('');
            setRenameOpen(true);
            return;
          }
          setRenameSpaceTargetId(entry.spaceId);
          setRenameSpaceName(entry.name);
          setRenameSpaceError('');
          setRenameSpaceOpen(true);
        },
        onCreateConversation: () => void createConversationFromEntry(entry),
        onCopyId: () => {
          const id = conversationIdForCopy(entry);
          void writeTextToClipboard(id).then((copied) => {
            if (!copied) {
              toast.error(
                t('common:contextMenu.copyFailed', {
                  error: 'Clipboard unavailable',
                })
              );
            }
          });
        },
        onHide: () =>
          persistContactChrome(toggleHiddenThread(contactChrome, threadId)),
        onDelete: () => void deleteChatEntry(entry),
        onCreatePulseTrigger:
          entry.type === 'direct'
            ? () =>
                openAssistantDetailsForDirectEntry(entry, {
                  initialTab: 'tasks',
                  initialTaskCreateKind: 'event',
                })
            : undefined,
        onSchedulePulse:
          entry.type === 'direct'
            ? () =>
                openAssistantDetailsForDirectEntry(entry, {
                  initialTab: 'tasks',
                  initialTaskCreateKind: 'schedule',
                })
            : undefined,
        onStepDownSupervisor: isSupervisor
          ? () => void assignSupervisor(null)
          : undefined,
      })
    );
  };

  const openSectionContactMenu = (
    event: React.MouseEvent,
    section: ContactSection<ChatListEntry>
  ) => {
    openContactMenu(
      event,
      section.ungrouped
        ? [newGroupMenuItem]
        : [
            {
              id: 'rename-group',
              label: t('collaborationSpace.contactGroupRename', '重命名分组'),
              icon: Pencil,
              onSelect: () => setRenamingGroupId(section.id),
            },
            {
              id: 'delete-group',
              label: t('collaborationSpace.contactGroupDelete', '删除分组'),
              icon: Trash2,
              danger: true,
              onSelect: () => void deleteGroup(section.id),
            },
            { type: 'separator', id: 'sep-section-new' },
            newGroupMenuItem,
          ]
    );
  };

  return {
    searchOpen,
    setSearchOpen,
    searchQuery,
    setSearchQuery,
    listSort,
    setListSort,
    typeFilter,
    setTypeFilter,
    memberHoverCursorPos,
    setMemberHoverCursorPos,
    draggingMember,
    setDraggingMember,
    pointerDragCursor,
    setPointerDragCursor,
    dropTargetSpaceId,
    setDropTargetSpaceId,
    isSupervisorDropTarget,
    setIsSupervisorDropTarget,
    sidebarDropTarget,
    setSidebarDropTarget,
    draggingThreadName,
    setDraggingThreadName,
    hasActiveFilter,
    doesMemberMatchQuery,
    memberSourceOptions,
    roleSelectOptions,
    chooseConversationLabel,
    conversationSelectOptions,
    agentSelectOptions,
    defaultWorkspaceName,
    isSpaceMember,
    ensureGroupMembersLoaded,
    directThreadIdForMember,
    currentSectionOf,
    assignSupervisor,
    resolveSidebarDrop,
    startSidebarPointerDrag,
    directFallbackMembers,
    chatList,
    createGroupBots,
    queryLower,
    globalSearchResults,
    supervisorEntry,
    visibleChatList,
    hiddenChatList,
    contactSections,
    newGroupMenuItem,
    openContactMenu,
    deleteChatEntry,
    openSpaceSession,
    openRowContactMenu,
    openSectionContactMenu,
  };
}
