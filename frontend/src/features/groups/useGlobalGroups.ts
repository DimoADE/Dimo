import {
  useMutation,
  useQueries,
  useQuery,
  useQueryClient,
} from '@tanstack/react-query';
import { useMemo } from 'react';
import type {
  BotItemRecord,
  BotItemStatus,
  BotRecord,
  BotStatus,
  GroupGovernanceMode,
  GroupMemberRole,
  GroupMembershipV2Record,
  GroupSpaceV2Record,
} from 'shared/types';

import { useBackendTransport } from '@/lib/transport';
import { hydrateGroupTagHuesFromBackend } from '@/features/bots/api/botAvatarStore';

export interface GroupMemberAssignment {
  botId: string;
  role: GroupMemberRole;
}

export interface CreateGroupSpaceV2Input {
  name: string;
  slug?: string | null;
  governanceMode: GroupGovernanceMode;
  charterMarkdown?: string | null;
  tagHue?: string | null;
  members: GroupMemberAssignment[];
}

export interface UpdateGroupSpaceV2Input {
  groupId: string;
  name?: string | null;
  governanceMode?: GroupGovernanceMode | null;
  tagHue?: string | null;
  status?: BotStatus | null;
  members?: GroupMemberAssignment[] | null;
}

export interface DeleteGroupSpaceV2Input {
  groupId: string;
  deleteHomeDir?: boolean;
}

export interface GroupSpaceV2Detail {
  group: GroupSpaceV2Record;
  memberships: GroupMembershipV2Record[];
}

export interface GroupCharterSnapshot {
  content: string;
  path: string;
}

export interface GroupDispatchedTurn {
  botId: string;
  conversationId: string;
  turnId: string;
}

export interface GroupChatSendResult {
  groupId: string;
  messageId?: string | null;
  createdAt?: string | null;
  routedBotIds: string[];
  dispatchedTurns: GroupDispatchedTurn[];
}

export interface GroupChatMessageRecord {
  id: string;
  groupId: string;
  senderName?: string | null;
  content: string;
  routedBotIds: string[];
  dispatchedTurns: GroupDispatchedTurn[];
  createdAt: string;
}

export const GOVERNANCE_MODE_OPTIONS: Array<{
  value: GroupGovernanceMode;
  labelKey: string;
  shortLabelKey: string;
  descriptionKey: string;
}> = [
  {
    value: 'lead_coordinated',
    labelKey: 'groups.governance.lead_coordinated.label',
    shortLabelKey: 'groups.governance.lead_coordinated.short',
    descriptionKey: 'groups.governance.lead_coordinated.desc',
  },
  {
    value: 'peer_round_robin',
    labelKey: 'groups.governance.peer_round_robin.label',
    shortLabelKey: 'groups.governance.peer_round_robin.short',
    descriptionKey: 'groups.governance.peer_round_robin.desc',
  },
  {
    value: 'supervisor_led',
    labelKey: 'groups.governance.supervisor_led.label',
    shortLabelKey: 'groups.governance.supervisor_led.short',
    descriptionKey: 'groups.governance.supervisor_led.desc',
  },
];

export const MEMBER_ROLE_OPTIONS: Array<{
  value: GroupMemberRole;
  labelKey: string;
}> = [
  { value: 'lead', labelKey: 'groups.members.role.lead' },
  { value: 'member', labelKey: 'groups.members.role.member' },
  { value: 'supervisor', labelKey: 'groups.members.role.supervisor' },
];

export const globalGroupsQueryKeys = {
  all: () => ['group_v2'] as const,
  list: (status?: BotStatus) => ['group_v2', 'list', status ?? 'all'] as const,
  detail: (groupId: string) => ['group_v2', 'detail', groupId] as const,
  items: (groupId: string, status?: BotItemStatus | null) =>
    ['group_v2', 'items', groupId, status ?? 'all'] as const,
  chat: (groupId: string) => ['group_v2', 'chat', groupId] as const,
  charter: (groupId: string) => ['group_v2', 'charter', groupId] as const,
  availableBots: () => ['bot_v2', 'list', 'for-groups'] as const,
};

export function useGlobalGroups(status?: BotStatus) {
  const transport = useBackendTransport();
  return useQuery({
    queryKey: globalGroupsQueryKeys.list(status),
    queryFn: async () => {
      const args = status ? { status } : {};
      const result = await transport.call('group_v2.list', args);
      const groups = (result ?? []) as GroupSpaceV2Record[];
      hydrateGroupTagHuesFromBackend(groups);
      return groups;
    },
  });
}

export function useGlobalGroupDetail(groupId: string | null) {
  const transport = useBackendTransport();
  return useQuery({
    queryKey: globalGroupsQueryKeys.detail(groupId ?? ''),
    enabled: Boolean(groupId),
    queryFn: async () => {
      const result = (await transport.call('group_v2.get', {
        groupId,
      })) as GroupSpaceV2Detail;
      if (result?.group) {
        hydrateGroupTagHuesFromBackend([result.group]);
      }
      return result;
    },
  });
}

export function useGlobalGroupDetailsMap(
  groupIds: readonly string[]
): Record<string, GroupSpaceV2Detail> {
  const transport = useBackendTransport();
  const uniqueIds = useMemo(
    () => Array.from(new Set(groupIds.filter(Boolean))),
    [groupIds]
  );
  const results = useQueries({
    queries: uniqueIds.map((groupId) => ({
      queryKey: globalGroupsQueryKeys.detail(groupId),
      staleTime: 30_000,
      queryFn: async () => {
        const result = await transport.call('group_v2.get', { groupId });
        return result as GroupSpaceV2Detail;
      },
    })),
  });

  return useMemo(() => {
    const map: Record<string, GroupSpaceV2Detail> = {};
    uniqueIds.forEach((groupId, index) => {
      const data = results[index]?.data;
      if (data) {
        map[groupId] = data;
      }
    });
    return map;
  }, [results, uniqueIds]);
}

export function useCreateGlobalGroup() {
  const transport = useBackendTransport();
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: async (input: CreateGroupSpaceV2Input) => {
      const payload: Record<string, unknown> = {
        name: input.name,
        slug: input.slug ?? null,
        governanceMode: input.governanceMode,
        charterMarkdown: input.charterMarkdown ?? null,
        tagHue: input.tagHue ?? null,
        members: input.members,
      };
      const result = await transport.call('group_v2.create', payload);
      return result as GroupSpaceV2Detail;
    },
    onSuccess: (detail) => {
      void queryClient.invalidateQueries({
        queryKey: globalGroupsQueryKeys.all(),
      });
      if (detail?.group?.id) {
        queryClient.setQueryData(
          globalGroupsQueryKeys.detail(detail.group.id),
          detail
        );
      }
    },
  });
}

export function useUpdateGlobalGroup() {
  const transport = useBackendTransport();
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: async (input: UpdateGroupSpaceV2Input) => {
      const payload: Record<string, unknown> = {
        groupId: input.groupId,
      };
      if (input.name !== undefined) payload.name = input.name;
      if (input.governanceMode !== undefined) {
        payload.governanceMode = input.governanceMode;
      }
      if (input.status !== undefined) payload.status = input.status;
      if (input.tagHue !== undefined) payload.tagHue = input.tagHue;
      if (input.members !== undefined) payload.members = input.members;

      const result = await transport.call('group_v2.update', payload);
      return result as GroupSpaceV2Detail;
    },
    onSuccess: (detail, variables) => {
      void queryClient.invalidateQueries({
        queryKey: globalGroupsQueryKeys.all(),
      });
      if (detail?.group?.id) {
        queryClient.setQueryData(
          globalGroupsQueryKeys.detail(variables.groupId),
          detail
        );
      }
    },
  });
}

export function useDeleteGlobalGroup() {
  const transport = useBackendTransport();
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: async (input: DeleteGroupSpaceV2Input) => {
      const result = await transport.call('group_v2.delete', {
        groupId: input.groupId,
        deleteHomeDir: input.deleteHomeDir ?? false,
      });
      return Boolean(result);
    },
    onSuccess: () => {
      void queryClient.invalidateQueries({
        queryKey: globalGroupsQueryKeys.all(),
      });
    },
  });
}

export function useGroupSharedItems(
  groupId: string | null,
  status?: BotItemStatus | null
) {
  const transport = useBackendTransport();
  return useQuery({
    queryKey: globalGroupsQueryKeys.items(groupId ?? '', status),
    enabled: Boolean(groupId),
    queryFn: async () => {
      const args: Record<string, unknown> = { groupId };
      if (status) {
        args.status = status;
      }
      const result = await transport.call('group_v2.items_list', args);
      return (result ?? []) as BotItemRecord[];
    },
  });
}

export function useGroupCharter(groupId: string | null) {
  const transport = useBackendTransport();
  return useQuery({
    queryKey: globalGroupsQueryKeys.charter(groupId ?? ''),
    enabled: Boolean(groupId),
    queryFn: async () => {
      const result = await transport.call('group_v2.charter_read', { groupId });
      return result as GroupCharterSnapshot;
    },
  });
}

export function useSaveGroupCharter() {
  const transport = useBackendTransport();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (input: { groupId: string; content: string }) => {
      const result = await transport.call('group_v2.charter_write', {
        groupId: input.groupId,
        content: input.content,
      });
      return result as GroupCharterSnapshot;
    },
    onSuccess: (snapshot, variables) => {
      queryClient.setQueryData(
        globalGroupsQueryKeys.charter(variables.groupId),
        snapshot
      );
    },
  });
}

export function useGroupChatMessages(groupId: string | null, limit = 100) {
  const transport = useBackendTransport();
  return useQuery({
    queryKey: globalGroupsQueryKeys.chat(groupId ?? ''),
    enabled: Boolean(groupId),
    staleTime: 10_000,
    queryFn: async () => {
      const result = await transport.call('group_v2.chat_list', {
        groupId,
        limit,
      });
      return (result ?? []) as GroupChatMessageRecord[];
    },
  });
}

export function useSendGroupChat() {
  const transport = useBackendTransport();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (input: {
      groupId: string;
      content: string;
      senderName?: string | null;
    }) => {
      const result = await transport.call('group_v2.chat_send', {
        groupId: input.groupId,
        content: input.content,
        senderName: input.senderName ?? null,
      });
      return result as GroupChatSendResult;
    },
    onSuccess: (_result, variables) => {
      void queryClient.invalidateQueries({
        queryKey: globalGroupsQueryKeys.chat(variables.groupId),
      });
      void queryClient.invalidateQueries({
        queryKey: globalGroupsQueryKeys.all(),
      });
    },
  });
}

export function useAvailableBotsForGroups(enabled = true) {
  const transport = useBackendTransport();
  return useQuery({
    queryKey: globalGroupsQueryKeys.availableBots(),
    enabled,
    queryFn: async () => {
      const result = await transport.call('bot_v2.list', {});
      return (result ?? []) as BotRecord[];
    },
  });
}
