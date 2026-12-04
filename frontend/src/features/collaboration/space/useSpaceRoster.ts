import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type Dispatch,
  type MutableRefObject,
  type SetStateAction,
} from 'react';

import { useConversationTimeline } from '@/features/conversation/useConversationTimeline';
import { sessionsApi } from '@/lib/api';
import { collaborationCall } from '../collaborationApi';
import { previewMemberKey } from '../CollaborationPreviewDockview';
import {
  readMemberBotAvatars,
  resolveMemberBotAvatar,
  writeMemberBotAvatars,
  type MemberBotAvatarConfig,
} from '../MemberBotAvatar';
import { buildMemberMentionContextValue } from '../MemberMentionChip';
import { bubbleText, messagePreviewText } from '../SpaceMessageBody';
import {
  COPY,
  SPACE_TAG_PRESETS,
  VIRTUAL_DEFAULT_SPACE_ID,
  agentRoster,
  displayName,
  indexIdentityMemberIdsByConversation,
  isMemberWorking,
  messageAuthor,
  parseMemberSelectionKey,
  resolveMessageConversationId,
  sidebarMemberToSpaceMember,
  sortMembersLeadFirst,
  type SidebarItem,
  type SpaceMember,
  type SpaceSessionState,
  type SpaceTagConfig,
} from '../spaceModel';
import { findSidebarIdentityItem } from '../spaceSessions';
import { attachSidebarIdentityIds } from '../threadApi';
import {
  EMPTY_MEMBERS,
  EMPTY_MESSAGES,
  type AgentOption,
  type ConversationOption,
  type DraftSpaceMemberMeta,
  type RoleOption,
  type Space,
  type SpaceInitialTarget,
  type SpaceMessage,
} from './types';

export interface UseSpaceRosterParams {
  workspace: string;
  workspaceRef: MutableRefObject<string>;
  unassignedId: string;
  initialTarget: SpaceInitialTarget | null;
  selectedId: string;
  selectedMemberKey: string;
  activeDirect: SpaceSessionState['activeDirect'];
  activeDirectThreadId: string | null;
  expanded: Record<string, boolean>;
  spaces: Space[];
  membersBySpace: Record<string, SpaceMember[]>;
  setMembersBySpace: Dispatch<SetStateAction<Record<string, SpaceMember[]>>>;
  messages: SpaceMessage[];
  messagesBySpace: Record<string, SpaceMessage[]>;
  conversations: ConversationOption[];
  setConversations: Dispatch<SetStateAction<ConversationOption[]>>;
  setRoles: Dispatch<SetStateAction<RoleOption[]>>;
  setAgents: Dispatch<SetStateAction<AgentOption[]>>;
  spaceTags: Record<string, SpaceTagConfig>;
  sidebarItems: SidebarItem[] | null;
  sidebarItemsRef: MutableRefObject<SidebarItem[] | null>;
  draftMemberMetaByConvId: Record<string, DraftSpaceMemberMeta>;
  inFlightConversationsRef: MutableRefObject<Promise<void> | null>;
  inFlightRolesAndAgentsRef: MutableRefObject<Promise<{
    roles: RoleOption[];
    agents: AgentOption[];
  }> | null>;
  onRolesAgentsLoadedRef: MutableRefObject<
    (nextRoles: RoleOption[], nextAgents: AgentOption[]) => void
  >;
}

export function useSpaceRoster({
  workspace,
  workspaceRef,
  unassignedId,
  initialTarget,
  selectedId,
  selectedMemberKey,
  activeDirect,
  activeDirectThreadId,
  expanded,
  spaces,
  membersBySpace,
  setMembersBySpace,
  messages,
  messagesBySpace,
  conversations,
  setConversations,
  setRoles,
  setAgents,
  spaceTags,
  sidebarItems,
  sidebarItemsRef,
  draftMemberMetaByConvId,
  inFlightConversationsRef,
  inFlightRolesAndAgentsRef,
  onRolesAgentsLoadedRef,
}: UseSpaceRosterParams) {
  const [memberAvatars, setMemberAvatars] = useState<
    Record<string, MemberBotAvatarConfig>
  >(() => readMemberBotAvatars());

  const listedSelected = useMemo<Space | null>(
    () =>
      selectedId.startsWith('direct:')
        ? null
        : (spaces.find((space) => space.space_id === selectedId) ??
          (initialTarget?.targetType === 'group' && selectedId
            ? {
                space_id: selectedId,
                name: initialTarget.spaceName || '',
              }
            : null)),
    [initialTarget?.spaceName, initialTarget?.targetType, selectedId, spaces]
  );

  // A private chat addresses `direct:<member_id>`; it is not a group space.
  const selected = useMemo<Space | null>(
    () =>
      activeDirectThreadId && selectedId
        ? {
            space_id: selectedId,
            name: activeDirect?.name || '',
            kind: 'direct',
          }
        : listedSelected,
    [activeDirect?.name, activeDirectThreadId, listedSelected, selectedId]
  );

  const members = membersBySpace[selectedId] ?? EMPTY_MEMBERS;

  const conversationById = useMemo(() => {
    const map = new Map<string, ConversationOption>();
    for (const item of conversations) {
      if (item?.conversation_id) {
        map.set(item.conversation_id, item);
      }
    }
    return map;
  }, [conversations]);

  const memberNicknameByConversationId = useMemo(() => {
    const map = new Map<string, string>();
    for (const group of Object.values(membersBySpace)) {
      for (const member of agentRoster(group)) {
        const convId = String(member.conversation_id ?? '').trim();
        const nick = String(member.nickname ?? '').trim();
        if (convId && nick && !map.has(convId)) {
          map.set(convId, nick);
        }
      }
    }
    return map;
  }, [membersBySpace]);

  const allExistingNicknames = useMemo(() => {
    const names = new Set<string>();
    for (const group of Object.values(membersBySpace)) {
      for (const member of agentRoster(group)) {
        const nick = String(member.nickname ?? '').trim();
        if (nick) names.add(nick);
      }
    }
    return names;
  }, [membersBySpace]);

  const allWorkspaceMembers = useMemo<SpaceMember[]>(() => {
    const byNick = new Map<string, SpaceMember>();
    const addMember = (member: SpaceMember | null | undefined) => {
      if (!member || member.kind !== 'agent') return;
      if (Number(member.visible_to_agents) === 0) return;
      const nick = String(member.nickname ?? '').trim();
      if (!nick) return;
      const existing = byNick.get(nick);
      if (!existing) {
        byNick.set(nick, member);
      } else {
        byNick.set(nick, {
          ...existing,
          ...member,
          conversation_id: existing.conversation_id || member.conversation_id,
          member_id: existing.member_id || member.member_id,
          direct_thread_id:
            existing.direct_thread_id || member.direct_thread_id,
          private_thread_id:
            existing.private_thread_id || member.private_thread_id,
        });
      }
    };
    for (const member of agentRoster(members)) {
      addMember(member);
    }
    for (const group of Object.values(membersBySpace)) {
      for (const member of agentRoster(group)) {
        addMember(member);
      }
    }
    for (const item of sidebarItems ?? []) {
      if (item.member) {
        addMember(sidebarMemberToSpaceMember(item.member));
      }
      for (const preview of item.members_preview ?? []) {
        addMember(sidebarMemberToSpaceMember(preview));
      }
    }
    return [...byNick.values()];
  }, [members, membersBySpace, sidebarItems]);

  const activeChatRoster = useMemo<SpaceMember[]>(() => {
    if (activeDirectThreadId) {
      const identityItem = findSidebarIdentityItem(
        sidebarItems,
        activeDirectThreadId
      );
      if (identityItem?.member) {
        return [sidebarMemberToSpaceMember(identityItem.member)];
      }
    }
    if (
      selectedMemberKey &&
      (selectedId === unassignedId || Boolean(activeDirectThreadId))
    ) {
      const matched = agentRoster(members).find(
        (member) => previewMemberKey(selectedId, member) === selectedMemberKey
      );
      if (matched) return [matched];
    }
    const roster = agentRoster(members);
    if (
      roster.length === 0 &&
      selectedId &&
      selectedId !== unassignedId &&
      !activeDirectThreadId
    ) {
      const sidebarGroup = sidebarItems?.find(
        (item) =>
          item.kind === 'group' &&
          (item.space_id === selectedId || item.thread_id === selectedId)
      );
      if (sidebarGroup?.members_preview?.length) {
        return sidebarGroup.members_preview.map(sidebarMemberToSpaceMember);
      }
    }
    return roster;
  }, [
    activeDirectThreadId,
    members,
    selectedId,
    selectedMemberKey,
    sidebarItems,
    unassignedId,
  ]);

  const updateMemberAvatar = useCallback(
    (
      keys: ReadonlyArray<string | undefined>,
      config: MemberBotAvatarConfig
    ) => {
      setMemberAvatars((current) => {
        const next = { ...current };
        for (const rawKey of keys) {
          const key = rawKey?.trim();
          if (key) {
            next[key] = config;
          }
        }
        writeMemberBotAvatars(next);
        return next;
      });
    },
    []
  );

  /**
   * Avatar styles belong to the bot identity, not the hidden per-thread
   * conversation a group seat points at. Resolve the identity for whatever
   * roster row a caller already has so create/join paths show the same avatar.
   */
  const identityMemberIdByConversation = useMemo(
    () =>
      indexIdentityMemberIdsByConversation(
        [...Object.values(membersBySpace).flat(), ...agentRoster(members)],
        sidebarItems
      ),
    [members, membersBySpace, sidebarItems]
  );

  const getMemberAvatar = useCallback(
    (
      conversationId?: string,
      nickname?: string,
      identityMemberId?: string | null
    ): MemberBotAvatarConfig => {
      const convKey = conversationId?.trim() ?? '';
      if (convKey && draftMemberMetaByConvId[convKey]?.avatar) {
        return draftMemberMetaByConvId[convKey].avatar;
      }
      return resolveMemberBotAvatar({
        conversationId,
        nickname,
        identityMemberId:
          String(identityMemberId ?? '').trim() ||
          (convKey ? identityMemberIdByConversation.get(convKey) : undefined),
        stored: memberAvatars,
      });
    },
    [draftMemberMetaByConvId, identityMemberIdByConversation, memberAvatars]
  );

  const isPrivateChatActive =
    Boolean(activeDirectThreadId) ||
    selectedId.startsWith('direct:') ||
    (selectedId === unassignedId && Boolean(selectedMemberKey));

  const [bootstrappingBotKeys, setBootstrappingBotKeys] = useState<Set<string>>(
    () => new Set()
  );
  const [connectingBotConvIds, setConnectingBotConvIds] = useState<Set<string>>(
    () => new Set()
  );
  const markBotBootstrapping = useCallback(
    (keys: Array<string | null | undefined>) => {
      const valid = keys.map((key) => String(key ?? '').trim()).filter(Boolean);
      if (valid.length === 0) return;
      setBootstrappingBotKeys((current) => {
        const next = new Set(current);
        for (const key of valid) next.add(key);
        return next;
      });
    },
    []
  );
  const clearBotBootstrapping = useCallback(
    (keys: Array<string | null | undefined>) => {
      const valid = keys.map((key) => String(key ?? '').trim()).filter(Boolean);
      if (valid.length === 0) return;
      setBootstrappingBotKeys((current) => {
        let changed = false;
        for (const key of valid) {
          if (current.has(key)) {
            changed = true;
            break;
          }
        }
        if (!changed) return current;
        const next = new Set(current);
        for (const key of valid) next.delete(key);
        return next;
      });
    },
    []
  );

  const activeBotThreadId =
    activeDirectThreadId ||
    (selectedId.startsWith('direct:') ? selectedId : null);
  const activeBotConversationId = useMemo(() => {
    if (!isPrivateChatActive) return '';
    const fromRoster = String(
      activeChatRoster[0]?.conversation_id ?? ''
    ).trim();
    if (fromRoster) return fromRoster;
    if (activeBotThreadId) {
      const fromSidebar = String(
        sidebarItems?.find((item) => item.thread_id === activeBotThreadId)
          ?.member?.conversation_id ?? ''
      ).trim();
      if (fromSidebar) return fromSidebar;
    }
    if (selectedMemberKey) {
      const parsed = parseMemberSelectionKey(selectedMemberKey);
      if (parsed?.conversationId) return parsed.conversationId;
    }
    return '';
  }, [
    activeBotThreadId,
    activeChatRoster,
    isPrivateChatActive,
    selectedMemberKey,
    sidebarItems,
  ]);
  const activeBotTimeline = useConversationTimeline(
    isPrivateChatActive && activeBotConversationId
      ? activeBotConversationId
      : null,
    {
      active: isPrivateChatActive && Boolean(activeBotConversationId),
    }
  );
  useEffect(() => {
    if (!activeBotConversationId) return;
    if (!activeBotTimeline.sessionBindReady && !activeBotTimeline.error) return;
    setConnectingBotConvIds((current) => {
      if (!current.has(activeBotConversationId)) return current;
      const next = new Set(current);
      next.delete(activeBotConversationId);
      return next;
    });
  }, [
    activeBotConversationId,
    activeBotTimeline.error,
    activeBotTimeline.sessionBindReady,
  ]);
  const isBotTimelineConnecting =
    (Boolean(activeBotTimeline.connecting) &&
      Boolean(
        activeBotConversationId &&
          connectingBotConvIds.has(activeBotConversationId)
      )) ||
    (activeBotTimeline.sideRows ?? []).some(
      (entry) =>
        entry.row.kind === 'session_notice' &&
        entry.row_id === 'notice:agent-connection-recovering'
    );
  const isBotSessionLoading =
    isPrivateChatActive &&
    (isBotTimelineConnecting ||
      Boolean(
        activeBotThreadId && bootstrappingBotKeys.has(activeBotThreadId)
      ) ||
      Boolean(
        activeBotConversationId &&
          (bootstrappingBotKeys.has(activeBotConversationId) ||
            connectingBotConvIds.has(activeBotConversationId))
      ));

  const selectedLeadMemberId = String(selected?.lead_member_id ?? '').trim();

  const spaceMemberRefs = useMemo(() => {
    const ordered: SpaceMember[] = [];
    const seen = new Set<string>();
    const source = isPrivateChatActive ? allWorkspaceMembers : activeChatRoster;
    for (const member of source) {
      const nick = String(member.nickname ?? '').trim();
      if (!nick || seen.has(nick)) continue;
      seen.add(nick);
      ordered.push(member);
    }
    const refs: Array<{
      id: string;
      nickname: string;
      detail?: string;
      avatar?: MemberBotAvatarConfig;
      mentionAll?: boolean;
      isLead?: boolean;
    }> = sortMembersLeadFirst(ordered, selectedLeadMemberId).map((member) => {
      const nick = String(member.nickname ?? '').trim();
      const conv = member.conversation_id
        ? conversationById.get(member.conversation_id)
        : undefined;
      const memberId = String(member.member_id ?? '').trim();
      return {
        id: member.member_id ?? member.conversation_id ?? nick,
        nickname: nick,
        detail: conv?.title || member.conversation_id || undefined,
        avatar: getMemberAvatar(member.conversation_id ?? undefined, nick),
        ...(memberId && memberId === selectedLeadMemberId
          ? { isLead: true }
          : {}),
      };
    });
    if (
      !isPrivateChatActive &&
      refs.length > 0 &&
      !seen.has('全体') &&
      !seen.has('全体成员')
    ) {
      refs.unshift({
        id: '__all__',
        nickname: '全体成员',
        detail: '通知本群所有成员',
        mentionAll: true,
      });
    }
    return refs;
  }, [
    activeChatRoster,
    allWorkspaceMembers,
    conversationById,
    getMemberAvatar,
    isPrivateChatActive,
    selectedLeadMemberId,
  ]);

  const memberMentionContextValue = useMemo(() => {
    const entries: Array<{ nickname: string; avatar: MemberBotAvatarConfig }> =
      [];
    const seen = new Set<string>();
    for (const member of [...activeChatRoster, ...allWorkspaceMembers]) {
      const nick = String(member.nickname ?? '').trim();
      if (!nick || seen.has(nick)) continue;
      seen.add(nick);
      entries.push({
        nickname: nick,
        avatar: getMemberAvatar(member.conversation_id ?? undefined, nick),
      });
    }
    return buildMemberMentionContextValue(entries);
  }, [activeChatRoster, allWorkspaceMembers, getMemberAvatar]);

  const openSpaceKey = useMemo(() => {
    const ids = spaces
      .filter((space) =>
        space.space_id in expanded
          ? expanded[space.space_id]
          : space.space_id === selectedId
      )
      .map((space) => space.space_id);
    if (unassignedId && (expanded[unassignedId] ?? true)) {
      ids.push(unassignedId);
    }
    return ids.join('\n');
  }, [expanded, selectedId, spaces, unassignedId]);

  const visibleRoster = useMemo(() => {
    if (activeDirectThreadId) {
      if (activeChatRoster.length > 0) return activeChatRoster;
      const item = sidebarItems?.find(
        (candidate) => candidate.thread_id === activeDirectThreadId
      );
      if (item?.member) return [sidebarMemberToSpaceMember(item.member)];
      if (
        initialTarget?.targetType === 'direct' &&
        (initialTarget.memberNickname ||
          initialTarget.memberId ||
          initialTarget.conversationId)
      ) {
        return [
          {
            member_id: initialTarget.memberId ?? '',
            conversation_id: initialTarget.conversationId ?? null,
            nickname: initialTarget.memberNickname ?? '',
            kind: 'agent',
          } as SpaceMember,
        ];
      }
    }
    const fromSpace = agentRoster(members);
    if (fromSpace.length > 0) return fromSpace;
    if (!selectedId) return fromSpace;
    const sidebarGroup = sidebarItems?.find(
      (candidate) =>
        candidate.kind === 'group' &&
        (candidate.thread_id === selectedId ||
          candidate.space_id === selectedId)
    );
    if (sidebarGroup?.members_preview?.length) {
      return agentRoster(
        sidebarGroup.members_preview.map(sidebarMemberToSpaceMember)
      );
    }
    return fromSpace;
  }, [
    activeDirectThreadId,
    activeChatRoster,
    initialTarget,
    members,
    selectedId,
    sidebarItems,
  ]);

  const leadConversationIds = useMemo(() => {
    const ids = new Set<string>();
    if (!selectedLeadMemberId) return ids;
    for (const member of [...members, ...visibleRoster]) {
      if (String(member.member_id ?? '').trim() !== selectedLeadMemberId) {
        continue;
      }
      const conversationId = String(member.conversation_id ?? '').trim();
      if (conversationId) ids.add(conversationId);
    }
    return ids;
  }, [members, selectedLeadMemberId, visibleRoster]);

  const workingMembers = useMemo(
    () =>
      visibleRoster
        .filter((member) => {
          const convId = member.conversation_id ?? '';
          return isMemberWorking(
            convId ? conversationById.get(convId) : undefined
          );
        })
        .map((member) => {
          const nick = displayName(member);
          const convId = member.conversation_id ?? '';
          return { name: nick, avatar: getMemberAvatar(convId, nick) };
        }),
    [conversationById, getMemberAvatar, visibleRoster]
  );

  const workingConversationIds = useMemo(() => {
    const ids: string[] = [];
    const seen = new Set<string>();
    for (const member of visibleRoster) {
      const convId = String(member.conversation_id ?? '').trim();
      if (!convId || seen.has(convId)) continue;
      if (!isMemberWorking(conversationById.get(convId))) {
        continue;
      }
      seen.add(convId);
      ids.push(convId);
    }
    return ids;
  }, [conversationById, visibleRoster]);

  const selectedTagConfig = useMemo(() => {
    if (!selected) return undefined;
    if (spaceTags[selected.space_id]) return spaceTags[selected.space_id];
    const sidebarGroup = sidebarItems?.find(
      (candidate) =>
        candidate.kind === 'group' &&
        (candidate.thread_id === selected.space_id ||
          candidate.space_id === selected.space_id)
    );
    if (sidebarGroup?.tag_color) {
      return { colorId: sidebarGroup.tag_color };
    }
    return undefined;
  }, [selected, sidebarItems, spaceTags]);

  const selectedTagPreset = selectedTagConfig
    ? SPACE_TAG_PRESETS.find(
        (preset) => preset.id === selectedTagConfig.colorId
      )
    : undefined;

  const unassignedMembers = useMemo(() => {
    if (!unassignedId) return EMPTY_MEMBERS;
    const assignedKeys = new Set<string>();
    for (const space of spaces) {
      for (const member of membersBySpace[space.space_id] ?? EMPTY_MEMBERS) {
        const key =
          member.conversation_id || member.member_id || member.nickname;
        if (key) assignedKeys.add(String(key));
      }
    }
    for (const member of membersBySpace[VIRTUAL_DEFAULT_SPACE_ID] ??
      EMPTY_MEMBERS) {
      const key = member.conversation_id || member.member_id || member.nickname;
      if (key) assignedKeys.add(String(key));
    }
    return agentRoster(membersBySpace[unassignedId] ?? EMPTY_MEMBERS).filter(
      (member) => {
        const key =
          member.conversation_id || member.member_id || member.nickname;
        return !key || !assignedKeys.has(String(key));
      }
    );
  }, [membersBySpace, spaces, unassignedId]);

  const inFlightConversationsWorkspaceRef = useRef('');
  const loadConversations = useCallback(async () => {
    if (!workspace) return;
    if (
      inFlightConversationsRef.current &&
      inFlightConversationsWorkspaceRef.current === workspace
    ) {
      return inFlightConversationsRef.current;
    }
    const requestedWorkspace = workspace;
    const task = (async () => {
      try {
        const page = await collaborationCall<{
          conversations?: ConversationOption[];
        }>('collaboration', 'space.listConversations', {
          workspaceId: requestedWorkspace,
        });
        if (workspaceRef.current !== requestedWorkspace) return;
        setConversations(page.conversations ?? []);
      } catch {
        // Ignore background metadata fetch errors if collaboration is disabled
      } finally {
        if (inFlightConversationsWorkspaceRef.current === requestedWorkspace) {
          inFlightConversationsRef.current = null;
        }
      }
    })();
    inFlightConversationsWorkspaceRef.current = requestedWorkspace;
    inFlightConversationsRef.current = task;
    return task;
  }, [inFlightConversationsRef, setConversations, workspace, workspaceRef]);

  const reloadSpaceMembers = useCallback(
    async (spaceId: string) => {
      if (!spaceId || spaceId.startsWith('direct:')) return [] as SpaceMember[];
      const memberPage = await collaborationCall<{ members?: SpaceMember[] }>(
        'collaboration',
        'space.listMembers',
        { spaceId }
      );
      const enriched = attachSidebarIdentityIds(
        memberPage.members ?? [],
        sidebarItemsRef.current
      );
      setMembersBySpace((current) => ({
        ...current,
        [spaceId]: enriched,
      }));
      return enriched;
    },
    [setMembersBySpace, sidebarItemsRef]
  );

  const pruneMembersBySpace = useCallback(
    (liveSpaces: readonly Space[], removedSpaceIds?: readonly string[]) => {
      const liveIds = new Set(liveSpaces.map((space) => space.space_id));
      const removedIds = new Set(
        (removedSpaceIds ?? []).map((id) => id.trim()).filter(Boolean)
      );
      setMembersBySpace((current) => {
        let changed = false;
        const next: Record<string, SpaceMember[]> = {};
        for (const [spaceId, list] of Object.entries(current)) {
          if (removedIds.has(spaceId)) {
            changed = true;
            continue;
          }
          const keep =
            spaceId.startsWith('unassigned:') ||
            spaceId.startsWith('direct:') ||
            spaceId === VIRTUAL_DEFAULT_SPACE_ID ||
            liveIds.has(spaceId);
          if (keep) {
            next[spaceId] = list;
          } else {
            changed = true;
          }
        }
        return changed ? next : current;
      });
    },
    [setMembersBySpace]
  );

  const loadRolesAndAgents = useCallback(async () => {
    if (inFlightRolesAndAgentsRef.current) {
      return inFlightRolesAndAgentsRef.current;
    }
    const task = (async () => {
      try {
        const [rolePage, agentPage] = await Promise.all([
          collaborationCall<{ roles?: RoleOption[] }>(
            'collaboration',
            'role.list'
          ),
          collaborationCall<{ agents?: AgentOption[] }>(
            'collaboration',
            'role.agents'
          ),
        ]);
        const nextRoles = rolePage?.roles ?? [];
        const nextAgents = agentPage?.agents ?? [];
        setRoles(nextRoles);
        setAgents(nextAgents);
        onRolesAgentsLoadedRef.current(nextRoles, nextAgents);
        return { roles: nextRoles, agents: nextAgents };
      } catch {
        // Handled by form submit if capability is disabled
        return { roles: [] as RoleOption[], agents: [] as AgentOption[] };
      } finally {
        inFlightRolesAndAgentsRef.current = null;
      }
    })();
    inFlightRolesAndAgentsRef.current = task;
    return task;
  }, [inFlightRolesAndAgentsRef, onRolesAgentsLoadedRef, setAgents, setRoles]);

  const markMemberConversationViewed = useCallback(
    (conversationId: string) => {
      const trimmed = conversationId.trim();
      if (!trimmed) return;
      const conv = conversationById.get(trimmed);
      if (!conv || conv.turn_in_flight || conv.status !== 'inreview') {
        return;
      }
      setConversations((current) =>
        current.map((item) =>
          item.conversation_id === trimmed && !item.turn_in_flight
            ? { ...item, status: 'done' }
            : item
        )
      );
      void sessionsApi
        .markViewed(trimmed)
        .then(() => {
          void loadConversations();
        })
        .catch(() => {
          void loadConversations();
        });
    },
    [conversationById, loadConversations, setConversations]
  );

  const getMemberLastMessageInSpace = useCallback(
    (spaceId: string, member: SpaceMember): string => {
      const spaceMessages =
        spaceId === selectedId
          ? messages
          : (messagesBySpace[spaceId] ?? EMPTY_MESSAGES);
      if (spaceMessages.length === 0) return '';
      const spaceMembers = membersBySpace[spaceId] ?? EMPTY_MEMBERS;
      const targetConvId = String(member.conversation_id ?? '').trim();
      const targetName = displayName(member).trim();
      for (let index = spaceMessages.length - 1; index >= 0; index -= 1) {
        const msg = spaceMessages[index];
        if (!msg?.envelope) continue;
        const author = messageAuthor(msg.envelope).trim();
        if (!author || author === COPY.you) continue;
        const msgConvId = resolveMessageConversationId(
          msg.envelope,
          spaceMembers
        );
        if (
          (targetConvId && msgConvId && msgConvId === targetConvId) ||
          (targetName && author === targetName)
        ) {
          return messagePreviewText(bubbleText(msg.envelope));
        }
      }
      return '';
    },
    [membersBySpace, messages, messagesBySpace, selectedId]
  );

  return {
    listedSelected,
    selected,
    members,
    conversationById,
    memberNicknameByConversationId,
    allExistingNicknames,
    allWorkspaceMembers,
    activeChatRoster,
    visibleRoster,
    unassignedMembers,
    leadConversationIds,
    workingMembers,
    workingConversationIds,
    memberAvatars,
    setMemberAvatars,
    updateMemberAvatar,
    identityMemberIdByConversation,
    getMemberAvatar,
    isPrivateChatActive,
    setConnectingBotConvIds,
    markBotBootstrapping,
    clearBotBootstrapping,
    activeBotConversationId,
    activeBotTimeline,
    isBotSessionLoading,
    selectedLeadMemberId,
    spaceMemberRefs,
    memberMentionContextValue,
    openSpaceKey,
    selectedTagConfig,
    selectedTagPreset,
    loadConversations,
    reloadSpaceMembers,
    pruneMembersBySpace,
    loadRolesAndAgents,
    markMemberConversationViewed,
    getMemberLastMessageInSpace,
  };
}
