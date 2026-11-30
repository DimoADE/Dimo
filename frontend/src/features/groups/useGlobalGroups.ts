import {
  useMutation,
  useQuery,
  useQueryClient,
} from '@tanstack/react-query';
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

export interface GroupMemberAssignment {
  botId: string;
  role: GroupMemberRole;
}

export interface CreateGroupSpaceV2Input {
  name: string;
  slug?: string | null;
  governanceMode: GroupGovernanceMode;
  charterMarkdown?: string | null;
  members: GroupMemberAssignment[];
}

export interface UpdateGroupSpaceV2Input {
  groupId: string;
  name?: string | null;
  governanceMode?: GroupGovernanceMode | null;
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

export const GOVERNANCE_MODE_OPTIONS: Array<{
  value: GroupGovernanceMode;
  label: string;
  shortLabel: string;
  description: string;
}> = [
  {
    value: 'lead_coordinated',
    label: 'Lead Bot (Lead Coordinated)',
    shortLabel: 'LeadBot',
    description:
      'A Lead Bot triages incoming requests, delegates to member Bots, and synthesizes outcomes.',
  },
  {
    value: 'peer_round_robin',
    label: 'Direct Mention (Peer Round-Robin)',
    shortLabel: 'DirectMention',
    description:
      'Messages route via explicit @mention and sequential peer rounds with early grace detach.',
  },
  {
    value: 'supervisor_led',
    label: 'Supervisor Led',
    shortLabel: 'Supervisor',
    description:
      'A Supervisor Bot governs plan approvals and escalation across Leads and Members.',
  },
];

export const MEMBER_ROLE_OPTIONS: Array<{
  value: GroupMemberRole;
  label: string;
}> = [
  { value: 'lead', label: 'Lead' },
  { value: 'member', label: 'Member' },
  { value: 'supervisor', label: 'Supervisor' },
];

export const globalGroupsQueryKeys = {
  all: () => ['group_v2'] as const,
  list: (status?: BotStatus) => ['group_v2', 'list', status ?? 'all'] as const,
  detail: (groupId: string) => ['group_v2', 'detail', groupId] as const,
  items: (groupId: string, status?: BotItemStatus | null) =>
    ['group_v2', 'items', groupId, status ?? 'all'] as const,
  availableBots: () => ['bot_v2', 'list', 'for-groups'] as const,
};

export function useGlobalGroups(status?: BotStatus) {
  const transport = useBackendTransport();
  return useQuery({
    queryKey: globalGroupsQueryKeys.list(status),
    queryFn: async () => {
      const args = status ? { status } : {};
      const result = await transport.call('group_v2.list', args);
      return (result ?? []) as GroupSpaceV2Record[];
    },
  });
}

export function useGlobalGroupDetail(groupId: string | null) {
  const transport = useBackendTransport();
  return useQuery({
    queryKey: globalGroupsQueryKeys.detail(groupId ?? ''),
    enabled: Boolean(groupId),
    queryFn: async () => {
      const result = await transport.call('group_v2.get', { groupId });
      return result as GroupSpaceV2Detail;
    },
  });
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
