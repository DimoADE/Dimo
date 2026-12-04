import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type Dispatch,
  type MutableRefObject,
  type SetStateAction,
} from 'react';
import type { DockviewApi } from 'dockview-react';
import type { TFunction } from 'i18next';

import { getWorkspaceStageCreationHost } from '@/components/layout/workspaceStageCreationHost';
import { useOptionalPanelActionsContext } from '@/contexts/PanelActionsContext';
import {
  DISMISS_COLLABORATION_CREATE_OVERLAY_EVENT,
  dismissCollaborationCreateOverlays,
  dismissCreateSessionOverlays,
  type DismissCollaborationCreateOverlayDetail,
} from '@/lib/requestCreateSession';
import { PANEL_IDS } from '@/stores/useLayoutStore';
import { toast } from '@/components/ui/toast';
import { collaborationCall } from '../collaborationApi';
import {
  memberPreviewPanelId,
  type PreviewTabItem,
} from '../CollaborationPreviewDockview';
import { COLLABORATION_ADD_MEMBER_EVENT } from '../GroupDetailsMembersTab';
import {
  deriveMemberBotAvatar,
  randomMemberBotAvatar,
  type MemberBotAvatarConfig,
} from '../MemberBotAvatar';
import {
  COPY,
  VIRTUAL_DEFAULT_SPACE_ID,
  buildCollabDmBootstrapPrompt,
  defaultGroupChatNameFromMembers,
  displayName,
  matchesSpaceMemberIdentity,
  normalizeMemberNickname,
  parseMemberSelectionKey,
  randomEnglishNickname,
  resolvePrivateChatTarget,
  surfaceErrorCopy,
  toggleMemberDeleteSelection,
  toggleSpaceDeleteSelection,
  writeSpaceTags,
  type ChatListEntry,
  type SidebarItem,
  type SpaceMember,
  type SpaceSessionAction,
  type SpaceTagConfig,
} from '../spaceModel';
import {
  attachSidebarIdentityIds,
  postDirectMessage,
  updateThreadTagColor,
} from '../threadApi';
import type {
  AgentOption,
  ConversationOption,
  DraftSpaceMemberMeta,
  MemberSourceOption,
  RoleOption,
  Space,
} from './types';

export interface UseSpaceCrudActionsParams {
  workspace: string;
  unassignedId: string;
  phone: boolean;
  t: TFunction;
  defaultMemberAvatarColor: string;
  hostPanelActions: ReturnType<typeof useOptionalPanelActionsContext>;
  setSpacesVisible: (value: boolean) => void;
  setThreadVisible: (value: boolean) => void;
  selectedId: string;
  selectedIdRef: MutableRefObject<string>;
  setSelectedId: (value: string | ((current: string) => string)) => void;
  setExpanded: (
    value:
      | Record<string, boolean>
      | ((current: Record<string, boolean>) => Record<string, boolean>)
  ) => void;
  setError: (value: string | ((current: string) => string)) => void;
  sessionDispatch: Dispatch<SpaceSessionAction>;
  spaces: Space[];
  setSpaces: Dispatch<SetStateAction<Space[]>>;
  membersBySpace: Record<string, SpaceMember[]>;
  setMembersBySpace: Dispatch<SetStateAction<Record<string, SpaceMember[]>>>;
  roles: RoleOption[];
  agents: AgentOption[];
  spaceTags: Record<string, SpaceTagConfig>;
  setSpaceTags: Dispatch<SetStateAction<Record<string, SpaceTagConfig>>>;
  sidebarItems: SidebarItem[] | null;
  setSidebarItems: Dispatch<SetStateAction<SidebarItem[] | null>>;
  sidebarItemsRef: MutableRefObject<SidebarItem[] | null>;
  refreshSidebar: () => Promise<void>;
  conversationById: Map<string, ConversationOption>;
  memberNicknameByConversationId: Map<string, string>;
  allExistingNicknames: Set<string>;
  allWorkspaceMembers: SpaceMember[];
  draftMemberMetaByConvId: Record<string, DraftSpaceMemberMeta>;
  setDraftMemberMetaByConvId: Dispatch<
    SetStateAction<Record<string, DraftSpaceMemberMeta>>
  >;
  updateMemberAvatar: (
    keys: ReadonlyArray<string | undefined>,
    config: MemberBotAvatarConfig
  ) => void;
  markBotBootstrapping: (keys: Array<string | null | undefined>) => void;
  clearBotBootstrapping: (keys: Array<string | null | undefined>) => void;
  loadConversations: () => Promise<void>;
  reloadSpaceMembers: (spaceId: string) => Promise<SpaceMember[]>;
  selectSpace: (spaceId: string, nextExpanded?: boolean) => void;
  openPrivateChat: (
    spaceId: string,
    member: SpaceMember,
    threadId?: string
  ) => void;
  memberTabTitleFor: (spaceId: string | undefined, name: string) => string;
  previewTabs: PreviewTabItem[];
  setPreviewTabs: Dispatch<SetStateAction<PreviewTabItem[]>>;
  previewDockviewApiRef: MutableRefObject<DockviewApi | null>;
  chatListRef: MutableRefObject<ChatListEntry[]>;
  overlayOpenedByUserRef: MutableRefObject<boolean>;
  closeAllOverlaysRef: MutableRefObject<() => void>;
  onRolesAgentsLoadedRef: MutableRefObject<
    (nextRoles: RoleOption[], nextAgents: AgentOption[]) => void
  >;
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

export function useSpaceCrudActions({
  workspace,
  unassignedId,
  phone,
  t,
  defaultMemberAvatarColor,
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
  sidebarItems,
  setSidebarItems,
  sidebarItemsRef,
  refreshSidebar,
  conversationById,
  memberNicknameByConversationId,
  allExistingNicknames,
  allWorkspaceMembers,
  draftMemberMetaByConvId,
  setDraftMemberMetaByConvId,
  updateMemberAvatar,
  markBotBootstrapping,
  clearBotBootstrapping,
  loadConversations,
  reloadSpaceMembers,
  selectSpace,
  openPrivateChat,
  memberTabTitleFor,
  previewTabs,
  setPreviewTabs,
  previewDockviewApiRef,
  chatListRef,
  overlayOpenedByUserRef,
  closeAllOverlaysRef,
  onRolesAgentsLoadedRef,
  supervisorEntryRef,
  isSpaceMemberRef,
}: UseSpaceCrudActionsParams) {
  // Batch Delete state
  const [isDeleteMode, setIsDeleteMode] = useState(false);
  const [isDeletingBatch, setIsDeletingBatch] = useState(false);
  const [selectedDeleteSpaceIds, setSelectedDeleteSpaceIds] = useState<
    Set<string>
  >(() => new Set());
  const [selectedDeleteMemberKeys, setSelectedDeleteMemberKeys] = useState<
    Set<string>
  >(() => new Set());

  // Create Space & Add Member overlay state
  const [createOpen, setCreateOpen] = useState(false);
  const [spaceName, setSpaceName] = useState('');
  const [spaceTagColorId, setSpaceTagColorId] = useState('');
  const [selectedSpaceMemberConvIds, setSelectedSpaceMemberConvIds] = useState<
    Set<string>
  >(() => new Set());
  const [createError, setCreateError] = useState('');

  // Unified Create Member overlay state (role / session / custom)
  const [createMemberOpen, setCreateMemberOpen] = useState(false);
  const [createMemberSpaceId, setCreateMemberSpaceId] = useState('');
  const [newMemberName, setNewMemberName] = useState('');
  const [newMemberAvatar, setNewMemberAvatar] = useState<MemberBotAvatarConfig>(
    () => randomMemberBotAvatar()
  );
  const [newMemberSource, setNewMemberSource] =
    useState<MemberSourceOption>('role');
  const [newMemberRoleId, setNewMemberRoleId] = useState('');
  const [newMemberSessionId, setNewMemberSessionId] = useState('');
  const [newMemberAgentId, setNewMemberAgentId] = useState('');
  const [newMemberModeId, setNewMemberModeId] = useState('');
  const [newMemberConfigValues, setNewMemberConfigValues] = useState<
    Record<string, string>
  >({});
  const [newMemberPersonaPrompt, setNewMemberPersonaPrompt] = useState('');
  const [createMemberError, setCreateMemberError] = useState('');

  // Rename Member overlay state
  const [renameOpen, setRenameOpen] = useState(false);
  const [renameSpaceId, setRenameSpaceId] = useState('');
  const [renameConversationId, setRenameConversationId] = useState('');
  const [renameNickname, setRenameNickname] = useState('');
  const [renameAvatar, setRenameAvatar] = useState<MemberBotAvatarConfig>(() =>
    deriveMemberBotAvatar('bot')
  );
  const [renameOperationId, setRenameOperationId] = useState<string>(() =>
    crypto.randomUUID()
  );
  const [renameError, setRenameError] = useState('');

  // Inline Rename Space state
  const [virtualDefaultSpaceName, setVirtualDefaultSpaceName] =
    useState<string>(COPY.defaultSpaceName);
  const [renameSpaceOpen, setRenameSpaceOpen] = useState(false);
  const [renameSpaceTargetId, setRenameSpaceTargetId] = useState('');
  const [renameSpaceName, setRenameSpaceName] = useState('');
  const [renameSpaceError, setRenameSpaceError] = useState('');

  const hasActiveOverlay = createOpen || createMemberOpen;

  onRolesAgentsLoadedRef.current = (nextRoles, nextAgents) => {
    setNewMemberRoleId((current) => current || nextRoles[0]?.id || '');
    setNewMemberAgentId((current) => current || nextAgents[0]?.agent_id || '');
  };

  const closeAllOverlays = useCallback(() => {
    overlayOpenedByUserRef.current = true;
    setCreateOpen(false);
    setCreateError('');
    setCreateMemberOpen(false);
    setCreateMemberError('');
    setRenameOpen(false);
    setRenameError('');
    setRenameSpaceOpen(false);
    setRenameSpaceError('');
    if (selectedIdRef.current) {
      setThreadVisible(true);
    }
  }, [overlayOpenedByUserRef, selectedIdRef, setThreadVisible]);

  closeAllOverlaysRef.current = closeAllOverlays;

  const runtimeInstanceIdRef = useRef(Symbol('collaboration-space-runtime'));

  useEffect(() => {
    const handleDismiss = (event: Event) => {
      const detail = (
        event as CustomEvent<DismissCollaborationCreateOverlayDetail>
      ).detail;
      if (detail?.exceptSource === runtimeInstanceIdRef.current) return;
      closeAllOverlays();
    };
    window.addEventListener(
      DISMISS_COLLABORATION_CREATE_OVERLAY_EVENT,
      handleDismiss
    );
    return () => {
      window.removeEventListener(
        DISMISS_COLLABORATION_CREATE_OVERLAY_EVENT,
        handleDismiss
      );
    };
  }, [closeAllOverlays]);

  useEffect(() => {
    if (!hasActiveOverlay) return;
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.stopPropagation();
        closeAllOverlays();
      }
    };
    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, [closeAllOverlays, hasActiveOverlay]);

  const ensureMessageAreaOpenForOverlay = () => {
    setThreadVisible(true);
    if (phone) {
      setSpacesVisible(false);
    }
  };

  const updateSpaceTag = (spaceId: string, config: SpaceTagConfig | null) => {
    setSpaceTags((current) => {
      const next = { ...current };
      if (!config || !config.colorId) {
        delete next[spaceId];
      } else {
        next[spaceId] = config;
      }
      if (!sidebarItems) writeSpaceTags(next);
      return next;
    });
    if (sidebarItems) {
      setSidebarItems((items) =>
        items
          ? items.map((item) =>
              item.thread_id === spaceId || item.space_id === spaceId
                ? { ...item, tag_color: config?.colorId || null }
                : item
            )
          : items
      );
      void updateThreadTagColor(
        collaborationCall,
        spaceId,
        config?.colorId ?? ''
      ).then((ok) => {
        if (!ok) {
          setSpaceTags((current) => {
            writeSpaceTags(current);
            return current;
          });
        }
      });
    }
  };

  const openCreateSpaceDialog = () => {
    dismissCreateSessionOverlays();
    dismissCollaborationCreateOverlays(runtimeInstanceIdRef.current);
    closeAllOverlays();
    ensureMessageAreaOpenForOverlay();
    setSpaceName('');
    setSpaceTagColorId('');
    setSelectedSpaceMemberConvIds(new Set());
    setDraftMemberMetaByConvId({});
    setCreateError('');
    setCreateOpen(true);
  };

  const openCreateMemberDialog = (
    spaceId?: string,
    defaultSource?: MemberSourceOption
  ) => {
    dismissCreateSessionOverlays();
    dismissCollaborationCreateOverlays(runtimeInstanceIdRef.current);
    closeAllOverlays();
    ensureMessageAreaOpenForOverlay();
    const resolvedSpaceId =
      spaceId ??
      ((selectedId && selectedId !== VIRTUAL_DEFAULT_SPACE_ID
        ? selectedId
        : undefined) ||
        (spaces[0]?.space_id ?? unassignedId));
    const resolvedSource: MemberSourceOption = defaultSource
      ? defaultSource
      : roles.length === 0 && agents.length > 0
        ? 'custom'
        : 'role';
    const resolvedRoleId = newMemberRoleId || roles[0]?.id || '';
    if (resolvedRoleId && resolvedRoleId !== newMemberRoleId) {
      setNewMemberRoleId(resolvedRoleId);
    }
    setCreateMemberSpaceId(resolvedSpaceId);
    setNewMemberName('');
    setNewMemberAvatar(randomMemberBotAvatar());
    setNewMemberSessionId('');
    setNewMemberPersonaPrompt(
      resolvedSource === 'role'
        ? (roles.find((item) => item.id === resolvedRoleId)?.persona_prompt ??
            '')
        : ''
    );
    setCreateMemberError('');
    setNewMemberSource(resolvedSource);
    setCreateMemberOpen(true);
  };

  const openCreateMemberDialogRef = useRef(openCreateMemberDialog);
  openCreateMemberDialogRef.current = openCreateMemberDialog;

  useEffect(() => {
    const onAdd = (event: Event) => {
      const spaceId = (event as CustomEvent<{ spaceId?: string }>).detail
        ?.spaceId;
      if (spaceId) openCreateMemberDialogRef.current(spaceId);
    };
    window.addEventListener(COLLABORATION_ADD_MEMBER_EVENT, onAdd);
    return () => {
      window.removeEventListener(COLLABORATION_ADD_MEMBER_EVENT, onAdd);
    };
  }, []);

  const addDraftSpaceMember = (member: SpaceMember) => {
    const conversationId = String(member.conversation_id ?? '').trim();
    if (!conversationId) return;
    const usedNames = new Set(allExistingNicknames);
    for (const meta of Object.values(draftMemberMetaByConvId)) {
      if (meta.nickname) usedNames.add(meta.nickname);
    }
    const existingNick =
      draftMemberMetaByConvId[conversationId]?.nickname ||
      memberNicknameByConversationId.get(conversationId) ||
      displayName(member);
    const nick = existingNick || randomEnglishNickname(usedNames);
    const conv = conversationById.get(conversationId);
    setDraftMemberMetaByConvId((current) => ({
      ...current,
      [conversationId]: {
        ...current[conversationId],
        nickname: nick,
        agentId:
          current[conversationId]?.agentId ||
          (conv?.agent_id ? String(conv.agent_id) : undefined),
      },
    }));
    setSelectedSpaceMemberConvIds((current) => {
      const next = new Set(current);
      next.add(conversationId);
      return next;
    });
  };

  const removeDraftSpaceMember = (conversationId: string) => {
    setSelectedSpaceMemberConvIds((current) => {
      const next = new Set(current);
      next.delete(conversationId);
      return next;
    });
  };

  const requestCreateMemberSession = async (params: {
    spaceId: string;
    nickname: string;
    source: Exclude<MemberSourceOption, 'session'>;
    roleId: string;
    agentId: string;
    modeId: string;
    configValues: Record<string, string>;
    personaPrompt: string;
    avatar?: MemberBotAvatarConfig;
    color?: string;
  }) => {
    const avatarPayload = params.avatar
      ? typeof params.avatar === 'string'
        ? params.avatar
        : JSON.stringify(params.avatar)
      : undefined;
    const defaultColor =
      params.color ||
      (params.avatar &&
      typeof params.avatar === 'object' &&
      'color' in params.avatar &&
      typeof params.avatar.color === 'string'
        ? params.avatar.color
        : params.avatar &&
            typeof params.avatar === 'object' &&
            'bg' in params.avatar &&
            typeof params.avatar.bg === 'string'
          ? params.avatar.bg
          : defaultMemberAvatarColor);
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
      spaceId: params.spaceId,
      nickname: params.nickname,
      source: params.source,
      ...(avatarPayload ? { avatar: avatarPayload } : {}),
      color: defaultColor,
      ...(params.source === 'role'
        ? {
            roleId: params.roleId,
            personaPrompt: params.personaPrompt,
          }
        : {
            agentId: params.agentId,
            modeId: params.modeId,
            configValues: params.configValues,
            personaPrompt: params.personaPrompt,
          }),
      operationId: crypto.randomUUID(),
    });
    const resolvedAgentId =
      params.source === 'role'
        ? roles.find((item) => item.id === params.roleId)?.agent_id
        : params.agentId;
    return { created, resolvedAgentId };
  };

  const isCreatingSpaceRef = useRef(false);

  const createSpace = async () => {
    if (isCreatingSpaceRef.current) return;
    if (selectedSpaceMemberConvIds.size === 0) return;
    const memberNames = [...selectedSpaceMemberConvIds].map((convId) => {
      const draftMeta = draftMemberMetaByConvId[convId];
      return (
        draftMeta?.nickname ||
        memberNicknameByConversationId.get(convId) ||
        conversationById.get(convId)?.title ||
        convId
      );
    });
    const trimmedName =
      spaceName.trim() ||
      defaultGroupChatNameFromMembers(
        memberNames,
        spaces.map((space) => space.name)
      );
    if (!trimmedName) return;
    if (!workspace) {
      setCreateError(
        t('collaborationSpace.openWorkspaceFirst', COPY.openWorkspaceFirst)
      );
      return;
    }
    isCreatingSpaceRef.current = true;
    setCreateError('');
    try {
      const created = await collaborationCall<Space>(
        'collaboration',
        'space.create',
        {
          workspaceId: workspace,
          name: trimmedName,
          operationId: crypto.randomUUID(),
        }
      );
      const createdSpaceId = created?.space_id ?? '';
      const supervisorEntry = supervisorEntryRef.current;

      const selectedConvIds = [...selectedSpaceMemberConvIds];
      const isSupervisorConv = (convId: string): boolean => {
        if (!convId) return false;
        if (
          supervisorEntry &&
          (supervisorEntry.member.conversation_id === convId ||
            supervisorEntry.member.private_conversation_id === convId)
        ) {
          return true;
        }
        return allWorkspaceMembers.some(
          (member) =>
            Boolean(member.is_supervisor) &&
            (member.conversation_id === convId ||
              member.private_conversation_id === convId)
        );
      };
      const supervisorSelected = selectedConvIds.some((convId) =>
        isSupervisorConv(convId)
      );
      const firstSelectedName = memberNames[0] ?? '';
      let resolvedLeadMemberId = '';

      if (createdSpaceId && selectedConvIds.length > 0) {
        const usedNames = new Set(allExistingNicknames);
        let firstAddedSeatId = '';
        let supervisorAddedSeatId = '';
        try {
          for (const convId of selectedConvIds) {
            const draftMeta = draftMemberMetaByConvId[convId];
            const existingNick =
              draftMeta?.nickname || memberNicknameByConversationId.get(convId);
            const nick = existingNick || randomEnglishNickname(usedNames);
            usedNames.add(nick);
            // Joining a group keeps the member's private chat: the backend
            // creates a separate group session for the new seat.
            const added = await collaborationCall<{
              member_id?: string;
              is_supervisor?: boolean;
            }>('collaboration', 'space.addMember', {
              spaceId: createdSpaceId,
              conversationId: convId,
              nickname: nick,
              duringCreate: true,
              operationId: crypto.randomUUID(),
            });
            const seatId = String(added?.member_id ?? '').trim();
            if (!firstAddedSeatId && seatId) {
              firstAddedSeatId = seatId;
            }
            if (
              !supervisorAddedSeatId &&
              seatId &&
              (Boolean(added?.is_supervisor) || isSupervisorConv(convId))
            ) {
              supervisorAddedSeatId = seatId;
            }
          }
        } catch (cause) {
          // Roll back the empty space so failed member attachment never leaves
          // orphan groups in the database or sidebar.
          await collaborationCall('collaboration', 'space.batchDelete', {
            workspaceId: workspace,
            spaceIds: [createdSpaceId],
            memberTargets: [],
            operationId: crypto.randomUUID(),
          }).catch(() => {});
          setMembersBySpace((current) => {
            if (!(createdSpaceId in current)) return current;
            const next = { ...current };
            delete next[createdSpaceId];
            return next;
          });
          setSpaces((current) =>
            current.filter((item) => item.space_id !== createdSpaceId)
          );
          void refreshSidebar();
          throw cause;
        }
        resolvedLeadMemberId = supervisorAddedSeatId || firstAddedSeatId;
      }

      if (createdSpaceId && spaceTagColorId) {
        updateSpaceTag(createdSpaceId, {
          colorId: spaceTagColorId,
        });
      }

      setSpaceName('');
      setSpaceTagColorId('');
      setSelectedSpaceMemberConvIds(new Set());
      setDraftMemberMetaByConvId({});
      setCreateError('');
      setCreateOpen(false);

      if (createdSpaceId) {
        const loadedMembers = await reloadSpaceMembers(createdSpaceId);
        if (!resolvedLeadMemberId && loadedMembers.length > 0) {
          const supName = supervisorEntry
            ? displayName(supervisorEntry.member)
            : '';
          const supIdentityId =
            supervisorEntry?.member.identity_member_id ||
            supervisorEntry?.member.member_id ||
            '';
          const supSeat = supervisorSelected
            ? loadedMembers.find(
                (m) =>
                  Boolean(m.is_supervisor) ||
                  (Boolean(supIdentityId) &&
                    (m.identity_member_id === supIdentityId ||
                      m.member_id === supIdentityId)) ||
                  (Boolean(supName) &&
                    normalizeMemberNickname(displayName(m)) ===
                      normalizeMemberNickname(supName))
              )
            : undefined;
          const firstSeat =
            loadedMembers.find(
              (m) =>
                Boolean(firstSelectedName) &&
                normalizeMemberNickname(displayName(m)) ===
                  normalizeMemberNickname(firstSelectedName)
            ) ?? loadedMembers[0];
          resolvedLeadMemberId = String(
            (supSeat ?? firstSeat)?.member_id ?? ''
          ).trim();
        }
        if (resolvedLeadMemberId) {
          await collaborationCall('collaboration', 'space.update', {
            spaceId: createdSpaceId,
            leadMemberId: resolvedLeadMemberId,
          });
        }
        const nextCreated: Space = {
          space_id: createdSpaceId,
          name: created?.name || trimmedName,
          ...(resolvedLeadMemberId
            ? { lead_member_id: resolvedLeadMemberId }
            : {}),
        };
        setSpaces((current) =>
          current.some((item) => item.space_id === nextCreated.space_id)
            ? current.map((item) =>
                item.space_id === nextCreated.space_id && resolvedLeadMemberId
                  ? { ...item, lead_member_id: resolvedLeadMemberId }
                  : item
              )
            : [...current, nextCreated]
        );
        selectSpace(createdSpaceId);
        if (getWorkspaceStageCreationHost()) {
          hostPanelActions?.openOrFocusPanel(
            PANEL_IDS.COLLABORATION_SPACE,
            nextCreated.name || trimmedName
          );
        }
      }
      const page = await collaborationCall<{ spaces?: Space[] }>(
        'collaboration',
        'space.list',
        { workspaceId: workspace }
      );
      if (Array.isArray(page.spaces)) {
        setSpaces(
          page.spaces.map((space) =>
            space.space_id === createdSpaceId &&
            !space.lead_member_id &&
            resolvedLeadMemberId
              ? { ...space, lead_member_id: resolvedLeadMemberId }
              : space
          )
        );
        if (!createdSpaceId && page.spaces[0]?.space_id) {
          selectSpace(page.spaces[0].space_id);
          if (getWorkspaceStageCreationHost()) {
            hostPanelActions?.openOrFocusPanel(
              PANEL_IDS.COLLABORATION_SPACE,
              page.spaces[0].name || trimmedName
            );
          }
        }
      }
      void refreshSidebar();
    } finally {
      isCreatingSpaceRef.current = false;
    }
  };

  const createNewMember = async () => {
    const trimmedNickname = newMemberName.trim();
    if (!trimmedNickname || !workspace) return;

    if (newMemberSource === 'session') {
      const targetSpaceId =
        createMemberSpaceId &&
        spaces.some((space) => space.space_id === createMemberSpaceId)
          ? createMemberSpaceId
          : (selectedId && selectedId !== VIRTUAL_DEFAULT_SPACE_ID
              ? selectedId
              : '') || unassignedId;
      if (!targetSpaceId || !newMemberSessionId) return;
      const trimmedPersonaPrompt = newMemberPersonaPrompt.trim();
      await collaborationCall('collaboration', 'space.addMember', {
        spaceId: targetSpaceId,
        conversationId: newMemberSessionId,
        nickname: trimmedNickname,
        ...(trimmedPersonaPrompt
          ? { personaPrompt: trimmedPersonaPrompt }
          : {}),
        operationId: crypto.randomUUID(),
      });
      updateMemberAvatar(
        [newMemberSessionId, trimmedNickname],
        newMemberAvatar
      );
      setNewMemberName('');
      setNewMemberAvatar(randomMemberBotAvatar());
      setNewMemberSessionId('');
      setNewMemberPersonaPrompt('');
      setCreateMemberError('');
      setCreateMemberOpen(false);
      await loadConversations();
      await reloadSpaceMembers(targetSpaceId);
      if (unassignedId && unassignedId !== targetSpaceId) {
        await reloadSpaceMembers(unassignedId);
      }
      await refreshSidebar();
      const target = resolvePrivateChatTarget({
        created: { conversation_id: newMemberSessionId },
        fallbackNickname: trimmedNickname,
        directSpaceId: unassignedId || targetSpaceId,
        chatList: chatListRef.current,
      });
      openPrivateChat(target.spaceId, target.member, target.threadId);
      if (getWorkspaceStageCreationHost()) {
        hostPanelActions?.openOrFocusPanel(
          PANEL_IDS.COLLABORATION_SPACE,
          displayName(target.member) || trimmedNickname
        );
      }
      return;
    }

    if (newMemberSource === 'role' && !newMemberRoleId) return;
    if (newMemberSource === 'custom' && !newMemberAgentId) return;

    const targetSpaceId =
      createMemberSpaceId &&
      spaces.some((space) => space.space_id === createMemberSpaceId)
        ? createMemberSpaceId
        : '';

    const personaForBootstrap =
      newMemberPersonaPrompt.trim() ||
      (newMemberSource === 'role'
        ? roles.find((role) => role.id === newMemberRoleId)?.persona_prompt
        : undefined) ||
      '';
    const { created } = await requestCreateMemberSession({
      spaceId: targetSpaceId,
      nickname: trimmedNickname,
      source: newMemberSource,
      roleId: newMemberRoleId,
      agentId: newMemberAgentId,
      modeId: newMemberModeId,
      configValues: newMemberConfigValues,
      personaPrompt: newMemberPersonaPrompt,
      avatar: newMemberAvatar,
    });

    const effectiveSpaceId = created?.space_id || targetSpaceId || unassignedId;
    updateMemberAvatar(
      [
        created?.conversation_id,
        created?.private_conversation_id,
        created?.member_id,
        created?.identity_member_id,
        created?.nickname || trimmedNickname,
      ],
      newMemberAvatar
    );
    setNewMemberName('');
    setNewMemberAvatar(randomMemberBotAvatar());
    setNewMemberPersonaPrompt('');
    setCreateMemberError('');
    setCreateMemberOpen(false);

    await loadConversations();
    if (effectiveSpaceId && !effectiveSpaceId.startsWith('direct:')) {
      await reloadSpaceMembers(effectiveSpaceId);
    }
    if (unassignedId && unassignedId !== effectiveSpaceId) {
      await reloadSpaceMembers(unassignedId);
    }
    await refreshSidebar();
    if (created?.conversation_id || created?.identity_member_id) {
      // A member is a session family: land on its private chat, not a session.
      const target = resolvePrivateChatTarget({
        created,
        fallbackNickname: trimmedNickname,
        directSpaceId: unassignedId || effectiveSpaceId,
        chatList: chatListRef.current,
      });
      openPrivateChat(target.spaceId, target.member, target.threadId);
      if (getWorkspaceStageCreationHost()) {
        hostPanelActions?.openOrFocusPanel(
          PANEL_IDS.COLLABORATION_SPACE,
          displayName(target.member) || trimmedNickname
        );
      }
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
            botName: created?.nickname || trimmedNickname,
            personaPrompt: personaForBootstrap,
            spaceId: target.threadId,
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
  };

  const addMemberToSpace = async (
    fromSpaceId: string,
    toSpaceId: string,
    conversationId: string,
    fallbackNickname?: string,
    memberId?: string
  ) => {
    if (!fromSpaceId || !toSpaceId || !conversationId) return;
    if (fromSpaceId === toSpaceId) return;
    const alreadyInGroup = async () => {
      if (
        isSpaceMemberRef.current(
          toSpaceId,
          conversationId,
          memberId,
          fallbackNickname
        )
      )
        return true;
      if (membersBySpace[toSpaceId] || toSpaceId === VIRTUAL_DEFAULT_SPACE_ID)
        return false;
      try {
        const page = await collaborationCall<{ members?: SpaceMember[] }>(
          'collaboration',
          'space.listMembers',
          { spaceId: toSpaceId }
        );
        const enriched = attachSidebarIdentityIds(
          page?.members ?? [],
          sidebarItemsRef.current
        );
        setMembersBySpace((current) =>
          current[toSpaceId] ? current : { ...current, [toSpaceId]: enriched }
        );
        const probe = {
          conversation_id: conversationId,
          private_conversation_id: conversationId,
          member_id: memberId ?? null,
          identity_member_id: memberId ?? null,
          nickname: fallbackNickname ?? null,
          kind: 'agent',
        };
        return enriched.some((m) => matchesSpaceMemberIdentity(m, probe));
      } catch {
        return false;
      }
    };
    if (await alreadyInGroup()) {
      toast.info(
        t('collaborationSpace.memberAlreadyInGroup', {
          name: fallbackNickname || conversationId,
          defaultValue: '{{name}} 已在该群中',
        })
      );
      return;
    }

    // Adding to a group keeps the source seat (the private chat stays).
    setMembersBySpace((current) => {
      const sourceList = current[fromSpaceId] ?? [];
      const targetList = current[toSpaceId] ?? [];
      const moving = sourceList.find(
        (item) => item.conversation_id === conversationId
      );
      if (!moving) return current;
      return {
        ...current,
        [toSpaceId]: targetList.some(
          (item) => item.conversation_id === conversationId
        )
          ? targetList
          : [...targetList, moving],
      };
    });
    setExpanded((current) => ({ ...current, [toSpaceId]: true }));

    try {
      let effectiveToSpaceId = toSpaceId;
      const effectiveFromSpaceId =
        fromSpaceId === VIRTUAL_DEFAULT_SPACE_ID
          ? unassignedId || fromSpaceId
          : fromSpaceId;

      if (toSpaceId === VIRTUAL_DEFAULT_SPACE_ID && workspace) {
        const created = await collaborationCall<Space>(
          'collaboration',
          'space.create',
          {
            workspaceId: workspace,
            name: virtualDefaultSpaceName,
            operationId: crypto.randomUUID(),
          }
        );
        if (created?.space_id) {
          effectiveToSpaceId = created.space_id;
          if (spaceTags[VIRTUAL_DEFAULT_SPACE_ID]) {
            updateSpaceTag(
              created.space_id,
              spaceTags[VIRTUAL_DEFAULT_SPACE_ID]
            );
          }
          setSpaces((current) =>
            current.some((item) => item.space_id === created.space_id)
              ? current
              : [
                  ...current,
                  {
                    space_id: created.space_id,
                    name: created.name || virtualDefaultSpaceName,
                  },
                ]
          );
          setExpanded((current) => ({
            ...current,
            [created.space_id]: true,
          }));
          if (selectedId === VIRTUAL_DEFAULT_SPACE_ID || !selectedId) {
            setSelectedId(created.space_id);
          }
        }
      }

      await collaborationCall('collaboration', 'space.addMember', {
        spaceId: effectiveToSpaceId,
        conversationId,
        ...(fallbackNickname ? { nickname: fallbackNickname } : {}),
        operationId: crypto.randomUUID(),
      });
      const [fromPage, toPage] = await Promise.all([
        collaborationCall<{ members?: SpaceMember[] }>(
          'collaboration',
          'space.listMembers',
          { spaceId: effectiveFromSpaceId }
        ),
        collaborationCall<{ members?: SpaceMember[] }>(
          'collaboration',
          'space.listMembers',
          { spaceId: effectiveToSpaceId }
        ),
      ]);
      setMembersBySpace((current) => ({
        ...current,
        ...(Array.isArray(fromPage.members)
          ? {
              [effectiveFromSpaceId]: attachSidebarIdentityIds(
                fromPage.members,
                sidebarItemsRef.current
              ),
            }
          : {}),
        ...(Array.isArray(toPage.members)
          ? {
              [effectiveToSpaceId]: attachSidebarIdentityIds(
                toPage.members,
                sidebarItemsRef.current
              ),
            }
          : {}),
      }));
      void refreshSidebar();
    } catch (cause) {
      setError(surfaceErrorCopy(cause));
    }
  };

  const renameSpace = async () => {
    const nextName = renameSpaceName.trim();
    if (!renameSpaceTargetId || !nextName) return;
    const targetId = renameSpaceTargetId;
    setRenameSpaceName('');
    setRenameSpaceError('');
    setRenameSpaceOpen(false);
    setRenameSpaceTargetId('');

    if (targetId === VIRTUAL_DEFAULT_SPACE_ID) {
      setVirtualDefaultSpaceName(nextName);
      if (workspace) {
        try {
          const created = await collaborationCall<Space>(
            'collaboration',
            'space.create',
            {
              workspaceId: workspace,
              name: nextName,
              operationId: crypto.randomUUID(),
            }
          );
          if (created?.space_id) {
            if (spaceTags[VIRTUAL_DEFAULT_SPACE_ID]) {
              updateSpaceTag(
                created.space_id,
                spaceTags[VIRTUAL_DEFAULT_SPACE_ID]
              );
            }
            setSpaces((current) =>
              current.some((item) => item.space_id === created.space_id)
                ? current
                : [
                    ...current,
                    {
                      space_id: created.space_id,
                      name: created.name || nextName,
                    },
                  ]
            );
            if (selectedId === VIRTUAL_DEFAULT_SPACE_ID || !selectedId) {
              setSelectedId(created.space_id);
            }
          }
        } catch {
          // Keep updated local default space name if backend creation fails
        }
      }
      return;
    }

    setSpaces((current) =>
      current.map((item) =>
        item.space_id === targetId ? { ...item, name: nextName } : item
      )
    );
    await collaborationCall('collaboration', 'space.rename', {
      spaceId: targetId,
      name: nextName,
    });
  };

  const renameMember = async () => {
    const nextNickname = renameNickname.trim();
    if (!renameSpaceId || !renameConversationId || !nextNickname) return;
    await collaborationCall('collaboration', 'space.setIdentity', {
      spaceId: renameSpaceId,
      conversationId: renameConversationId,
      nickname: nextNickname,
      operationId: renameOperationId,
    });
    updateMemberAvatar([renameConversationId, nextNickname], renameAvatar);
    setRenameNickname('');
    setRenameError('');
    setRenameOpen(false);
    setRenameOperationId(crypto.randomUUID());
    const tabId = memberPreviewPanelId(renameConversationId);
    const nextTitle = memberTabTitleFor(
      (() => {
        const tab = previewTabs.find((item) => item.id === tabId);
        return tab && 'spaceId' in tab ? tab.spaceId : renameSpaceId;
      })(),
      nextNickname
    );
    setPreviewTabs((current) =>
      current.map((item) =>
        item.id === tabId ? { ...item, title: nextTitle } : item
      )
    );
    previewDockviewApiRef.current?.getPanel(tabId)?.api.setTitle(nextTitle);
    const memberPage = await collaborationCall<{ members?: SpaceMember[] }>(
      'collaboration',
      'space.listMembers',
      { spaceId: renameSpaceId }
    );
    setMembersBySpace((current) => ({
      ...current,
      [renameSpaceId]: attachSidebarIdentityIds(
        memberPage.members ?? [],
        sidebarItemsRef.current
      ),
    }));
    void refreshSidebar();
  };

  const handleToggleDeleteMode = () => {
    setIsDeleteMode((current) => {
      const next = !current;
      if (!next) {
        setSelectedDeleteSpaceIds(new Set());
        setSelectedDeleteMemberKeys(new Set());
      }
      return next;
    });
  };

  const handleToggleSpaceDelete = (
    spaceId: string,
    spaceMembers: SpaceMember[]
  ) => {
    const updated = toggleSpaceDeleteSelection(
      spaceId,
      spaceMembers,
      selectedDeleteSpaceIds,
      selectedDeleteMemberKeys
    );
    setSelectedDeleteSpaceIds(updated.selectedSpaceIds);
    setSelectedDeleteMemberKeys(updated.selectedMemberKeys);
  };

  const handleToggleMemberDelete = (
    spaceId: string,
    conversationId: string
  ) => {
    setSelectedDeleteMemberKeys((current) =>
      toggleMemberDeleteSelection(spaceId, conversationId, current)
    );
  };

  const selectedDeleteCount =
    selectedDeleteSpaceIds.size + selectedDeleteMemberKeys.size;

  const confirmBatchDelete = async () => {
    if (!workspace || selectedDeleteCount === 0 || isDeletingBatch) return;
    setIsDeletingBatch(true);
    try {
      const spaceIds = [...selectedDeleteSpaceIds];
      const memberTargets = [...selectedDeleteMemberKeys]
        .map(parseMemberSelectionKey)
        .filter((item): item is NonNullable<typeof item> => Boolean(item));

      await collaborationCall('collaboration', 'space.batchDelete', {
        workspaceId: workspace,
        spaceIds,
        memberTargets,
        operationId: crypto.randomUUID(),
      });

      setSelectedDeleteSpaceIds(new Set());
      setSelectedDeleteMemberKeys(new Set());
      setIsDeleteMode(false);

      const spacePage = await collaborationCall<{ spaces?: Space[] }>(
        'collaboration',
        'space.list',
        { workspaceId: workspace }
      );
      const nextSpaces = spacePage.spaces ?? [];
      setSpaces(nextSpaces);
      const deletedSpaceSet = new Set(spaceIds);
      const deletedConvSet = new Set(
        memberTargets.map((item) => item.conversationId)
      );
      sessionDispatch({
        type: 'apply',
        apply: (state) => {
          const current = state.selectedId;
          const activeDirectDeleted =
            Boolean(state.activeDirect) &&
            (deletedSpaceSet.has(state.activeDirect?.spaceId ?? '') ||
              deletedSpaceSet.has(state.activeDirect?.threadId ?? '') ||
              Array.from(deletedConvSet).some((convId) =>
                state.selectedMemberKey.endsWith(`:${convId}`)
              ));
          const directSelectedDeleted =
            current.startsWith('direct:') &&
            (deletedSpaceSet.has(current) ||
              Array.from(deletedConvSet).some((convId) =>
                state.selectedMemberKey.endsWith(`:${convId}`)
              ));
          if (
            !activeDirectDeleted &&
            !directSelectedDeleted &&
            (current.startsWith('direct:') ||
              current.startsWith('unassigned:') ||
              current === VIRTUAL_DEFAULT_SPACE_ID ||
              Boolean(state.activeDirect) ||
              nextSpaces.some((item) => item.space_id === current))
          ) {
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
      // Do not force-open create space dialog when spaces become empty.
      await loadConversations();
      void refreshSidebar();

      const refreshIds = [
        ...nextSpaces.map((item) => item.space_id),
        ...(unassignedId ? [unassignedId] : []),
      ];
      const memberPages = await Promise.all(
        refreshIds.map((spaceId) =>
          collaborationCall<{ members?: SpaceMember[] }>(
            'collaboration',
            'space.listMembers',
            { spaceId }
          )
            .then((page) => [spaceId, page?.members ?? []] as const)
            .catch(() => [spaceId, [] as SpaceMember[]] as const)
        )
      );
      setMembersBySpace(() => {
        const next: Record<string, SpaceMember[]> = {};
        for (const [spaceId, list] of memberPages) {
          next[spaceId] = attachSidebarIdentityIds(
            list,
            sidebarItemsRef.current
          );
        }
        return next;
      });
    } catch (cause) {
      setError(surfaceErrorCopy(cause));
    } finally {
      setIsDeletingBatch(false);
    }
  };

  return {
    isDeleteMode,
    setIsDeleteMode,
    isDeletingBatch,
    setIsDeletingBatch,
    selectedDeleteSpaceIds,
    setSelectedDeleteSpaceIds,
    selectedDeleteMemberKeys,
    setSelectedDeleteMemberKeys,
    createOpen,
    setCreateOpen,
    spaceName,
    setSpaceName,
    spaceTagColorId,
    setSpaceTagColorId,
    selectedSpaceMemberConvIds,
    setSelectedSpaceMemberConvIds,
    createError,
    setCreateError,
    createMemberOpen,
    setCreateMemberOpen,
    createMemberSpaceId,
    setCreateMemberSpaceId,
    newMemberName,
    setNewMemberName,
    newMemberAvatar,
    setNewMemberAvatar,
    newMemberSource,
    setNewMemberSource,
    newMemberRoleId,
    setNewMemberRoleId,
    newMemberSessionId,
    setNewMemberSessionId,
    newMemberAgentId,
    setNewMemberAgentId,
    newMemberModeId,
    setNewMemberModeId,
    newMemberConfigValues,
    setNewMemberConfigValues,
    newMemberPersonaPrompt,
    setNewMemberPersonaPrompt,
    createMemberError,
    setCreateMemberError,
    renameOpen,
    setRenameOpen,
    renameSpaceId,
    setRenameSpaceId,
    renameConversationId,
    setRenameConversationId,
    renameNickname,
    setRenameNickname,
    renameAvatar,
    setRenameAvatar,
    renameOperationId,
    setRenameOperationId,
    renameError,
    setRenameError,
    virtualDefaultSpaceName,
    setVirtualDefaultSpaceName,
    renameSpaceOpen,
    setRenameSpaceOpen,
    renameSpaceTargetId,
    setRenameSpaceTargetId,
    renameSpaceName,
    setRenameSpaceName,
    renameSpaceError,
    setRenameSpaceError,
    hasActiveOverlay,
    closeAllOverlays,
    ensureMessageAreaOpenForOverlay,
    updateSpaceTag,
    openCreateSpaceDialog,
    openCreateMemberDialog,
    openCreateMemberDialogRef,
    addDraftSpaceMember,
    removeDraftSpaceMember,
    requestCreateMemberSession,
    createSpace,
    createNewMember,
    addMemberToSpace,
    renameSpace,
    renameMember,
    handleToggleDeleteMode,
    handleToggleSpaceDelete,
    handleToggleMemberDelete,
    selectedDeleteCount,
    confirmBatchDelete,
  };
}
