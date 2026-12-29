import {
  useMutation,
  useQueries,
  useQuery,
  useQueryClient,
} from '@tanstack/react-query';
import { useMemo, useRef } from 'react';
import type {
  BotChatSessionSummary,
  BotHomeFileContent,
  BotHomeFileEntry,
  BotItemRecord,
  BotItemStatus,
  BotStatus,
  GroupChatSessionEnsureResult,
  GroupGovernanceMode,
  GroupInteractiveCardsSnapshot,
  GroupMemberRole,
  GroupMembershipV2Record,
  GroupSpaceV2Record,
} from 'shared/types';

import { useBackendTransport } from '@/lib/transport';
import { hydrateGroupTagHuesFromBackend } from '@/features/bots/api/botAvatarStore';
import { useBotsQuery } from '@/features/bots/api/botV2Queries';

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

export interface GroupHomeFileContent extends BotHomeFileContent {
  fullPath?: string;
  loadedViaCharterFallback?: boolean;
}

export interface GroupMemberUsageSummary {
  botId: string;
  conversationId: string | null;
  inputTokens: number;
  outputTokens: number;
  totalTokens: number;
  turnCount: number;
}

export interface GroupUsageSummary {
  groupId: string;
  totalInputTokens: number;
  totalOutputTokens: number;
  totalTokens: number;
  members: GroupMemberUsageSummary[];
}

export interface GroupDispatchedTurn {
  botId: string;
  conversationId: string;
  turnId: string;
  fallbackContent?: string | null;
  fallbackSenderName?: string | null;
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
  isInternalEvent?: boolean;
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
  chatSessions: (groupId: string) =>
    ['group_v2', 'chat_sessions', groupId] as const,
  charter: (groupId: string) => ['group_v2', 'charter', groupId] as const,
  homeList: (groupId: string, prefix?: string) =>
    ['group_v2', 'home_list', groupId, prefix ?? ''] as const,
  homeFile: (groupId: string, path: string) =>
    ['group_v2', 'home_file', groupId, path] as const,
  usageSummary: (groupId: string) =>
    ['group_v2', 'usage_summary', groupId] as const,
  interactiveCards: (groupId: string) =>
    ['group_v2', 'interactive_cards', groupId] as const,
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
    staleTime: 30_000,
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
  const dedupedIds: string[] = [];
  const seen = new Set<string>();
  for (const id of groupIds) {
    if (id && !seen.has(id)) {
      seen.add(id);
      dedupedIds.push(id);
    }
  }
  const idsKey = dedupedIds.join('\u0000');
  const stableUniqueIds = useMemo(
    () => (idsKey ? idsKey.split('\u0000') : []),
    [idsKey]
  );

  const queries = useMemo(
    () =>
      stableUniqueIds.map((groupId) => ({
        queryKey: globalGroupsQueryKeys.detail(groupId),
        staleTime: 30_000,
        queryFn: async () => {
          const result = await transport.call('group_v2.get', { groupId });
          return result as GroupSpaceV2Detail;
        },
      })),
    [stableUniqueIds, transport]
  );

  const prevMapRef = useRef<Record<string, GroupSpaceV2Detail>>({});

  return useQueries({
    queries,
    combine: (results) => {
      const prev = prevMapRef.current;
      let count = 0;
      let same = true;
      for (let i = 0; i < stableUniqueIds.length; i += 1) {
        const data = results[i]?.data;
        if (data !== undefined) {
          count += 1;
          if (prev[stableUniqueIds[i]] !== data) {
            same = false;
          }
        }
      }
      if (same && Object.keys(prev).length === count) {
        return prev;
      }
      const next: Record<string, GroupSpaceV2Detail> = {};
      for (let i = 0; i < stableUniqueIds.length; i += 1) {
        const data = results[i]?.data;
        if (data !== undefined) {
          next[stableUniqueIds[i]] = data;
        }
      }
      prevMapRef.current = next;
      return next;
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
      if (detail?.group?.id) {
        queryClient.setQueryData(
          globalGroupsQueryKeys.detail(variables.groupId),
          detail
        );
      }
      void queryClient.invalidateQueries({
        queryKey: globalGroupsQueryKeys.detail(variables.groupId),
      });
      void queryClient.invalidateQueries({
        queryKey: ['group_v2', 'list'],
      });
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

export function useGroupInteractiveCards(groupId: string | null) {
  const transport = useBackendTransport();
  return useQuery({
    queryKey: globalGroupsQueryKeys.interactiveCards(groupId ?? ''),
    enabled: Boolean(groupId),
    queryFn: async () => {
      try {
        const result = (await transport.call(
          'group_v2.interactive_cards_list',
          {
            groupId,
          }
        )) as GroupInteractiveCardsSnapshot | null | undefined;
        return {
          groupId: result?.groupId ?? groupId ?? '',
          offers: Array.isArray(result?.offers) ? result.offers : [],
          googleSetupSnapshots: Array.isArray(result?.googleSetupSnapshots)
            ? result.googleSetupSnapshots
            : [],
          needsYouItems: Array.isArray(result?.needsYouItems)
            ? result.needsYouItems
            : [],
        } satisfies GroupInteractiveCardsSnapshot;
      } catch (error) {
        if (isUnsupportedCommandError(error)) {
          return {
            groupId: groupId ?? '',
            offers: [],
            googleSetupSnapshots: [],
            needsYouItems: [],
          } satisfies GroupInteractiveCardsSnapshot;
        }
        throw error;
      }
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

const DEFAULT_GROUP_CHARTER_ENTRY: BotHomeFileEntry = {
  relativePath: 'GROUP.md',
  isDir: false,
  sizeBytes: 0,
  modifiedAt: null,
  sha256: null,
};

function isUnsupportedCommandError(error: unknown): boolean {
  const message = error instanceof Error ? error.message : String(error ?? '');
  return /unexpected command|unknown command|not implemented|command.*not found/i.test(
    message
  );
}

export function useGroupHomeList(groupId: string | null, prefix?: string) {
  const transport = useBackendTransport();
  return useQuery({
    queryKey: globalGroupsQueryKeys.homeList(groupId ?? '', prefix),
    enabled: Boolean(groupId),
    queryFn: async () => {
      try {
        const args: Record<string, unknown> = { groupId };
        if (prefix) {
          args.prefix = prefix;
        }
        const result = await transport.call('group_v2.home_list', args);
        const entries = Array.isArray(result)
          ? (result as BotHomeFileEntry[])
          : [];
        return entries.length > 0 ? entries : [DEFAULT_GROUP_CHARTER_ENTRY];
      } catch {
        return [DEFAULT_GROUP_CHARTER_ENTRY];
      }
    },
  });
}

export function useGroupHomeFile(groupId: string | null, path: string | null) {
  const transport = useBackendTransport();
  return useQuery({
    queryKey: globalGroupsQueryKeys.homeFile(groupId ?? '', path ?? ''),
    enabled: Boolean(groupId && path),
    queryFn: async (): Promise<GroupHomeFileContent> => {
      try {
        const result = (await transport.call('group_v2.home_read', {
          groupId,
          path,
        })) as BotHomeFileContent;
        return result;
      } catch (error) {
        if (path === 'GROUP.md') {
          const snapshot = (await transport.call('group_v2.charter_read', {
            groupId,
          })) as GroupCharterSnapshot;
          return {
            relativePath: 'GROUP.md',
            content: snapshot.content,
            sha256: '',
            sizeBytes: snapshot.content.length,
            fullPath: snapshot.path,
            loadedViaCharterFallback: true,
          };
        }
        throw error;
      }
    },
  });
}

export function useSaveGroupHomeFile() {
  const transport = useBackendTransport();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (input: {
      groupId: string;
      path: string;
      content: string;
      expectedSha256?: string | null;
      preferCharterFallback?: boolean;
    }): Promise<GroupHomeFileContent> => {
      try {
        const result = (await transport.call('group_v2.home_write', {
          groupId: input.groupId,
          path: input.path,
          content: input.content,
          expectedSha256: input.expectedSha256 ?? null,
        })) as BotHomeFileContent;
        return result;
      } catch (error) {
        if (
          input.path === 'GROUP.md' &&
          (input.preferCharterFallback || isUnsupportedCommandError(error))
        ) {
          const snapshot = (await transport.call('group_v2.charter_write', {
            groupId: input.groupId,
            content: input.content,
          })) as GroupCharterSnapshot;
          return {
            relativePath: 'GROUP.md',
            content: snapshot.content,
            sha256: '',
            sizeBytes: snapshot.content.length,
            fullPath: snapshot.path,
            loadedViaCharterFallback: true,
          };
        }
        throw error;
      }
    },
    onSuccess: (saved, variables) => {
      queryClient.setQueryData(
        globalGroupsQueryKeys.homeFile(variables.groupId, variables.path),
        saved
      );
      if (variables.path === 'GROUP.md') {
        queryClient.setQueryData(
          globalGroupsQueryKeys.charter(variables.groupId),
          {
            content: saved.content,
            path: saved.fullPath ?? saved.relativePath,
          } satisfies GroupCharterSnapshot
        );
      }
      void queryClient.invalidateQueries({
        queryKey: globalGroupsQueryKeys.homeList(variables.groupId),
      });
    },
  });
}

export function useGroupUsageSummary(groupId: string | null) {
  const transport = useBackendTransport();
  return useQuery({
    queryKey: globalGroupsQueryKeys.usageSummary(groupId ?? ''),
    enabled: Boolean(groupId),
    staleTime: 15_000,
    retry: false,
    queryFn: async (): Promise<GroupUsageSummary | null> => {
      try {
        const result = await transport.call('group_v2.usage_summary', {
          groupId,
        });
        if (!result || typeof result !== 'object') {
          return null;
        }
        return result as GroupUsageSummary;
      } catch {
        return null;
      }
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

export interface GroupChatFileRefInput {
  path: string;
  startLine?: number;
  endLine?: number;
}

export interface GroupChatSendAttachments {
  images?: string[];
  fileRefs?: GroupChatFileRefInput[];
}

export interface SendGroupChatInput {
  groupId: string;
  content: string;
  senderName?: string | null;
  images?: string[];
  fileRefs?: GroupChatFileRefInput[];
}

export function useSendGroupChat() {
  const transport = useBackendTransport();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (input: SendGroupChatInput) => {
      const payload: Record<string, unknown> = {
        groupId: input.groupId,
        content: input.content,
        senderName: input.senderName ?? null,
      };
      if (input.images && input.images.length > 0) {
        payload.images = input.images;
      }
      if (input.fileRefs && input.fileRefs.length > 0) {
        payload.fileRefs = input.fileRefs;
      }
      const result = await transport.call('group_v2.chat_send', payload);
      return result as GroupChatSendResult;
    },
    onSuccess: (_result, variables) => {
      void queryClient.invalidateQueries({
        queryKey: globalGroupsQueryKeys.chat(variables.groupId),
      });
      void queryClient.invalidateQueries({
        queryKey: globalGroupsQueryKeys.chatSessions(variables.groupId),
      });
      void queryClient.invalidateQueries({
        queryKey: globalGroupsQueryKeys.usageSummary(variables.groupId),
      });
      void queryClient.invalidateQueries({
        queryKey: ['group_v2', 'list'],
      });
    },
  });
}

export function useGroupChatSessions(groupId: string | null) {
  const transport = useBackendTransport();
  return useQuery({
    queryKey: globalGroupsQueryKeys.chatSessions(groupId ?? ''),
    enabled: Boolean(groupId),
    staleTime: 15_000,
    retry: false,
    queryFn: async (): Promise<BotChatSessionSummary[]> => {
      try {
        const result = await transport.call('group_v2.chat_list_sessions', {
          groupId,
        });
        return Array.isArray(result) ? (result as BotChatSessionSummary[]) : [];
      } catch {
        return [];
      }
    },
  });
}

export function useGroupsChatSessionsMap(
  groupIds: readonly string[],
  options?: { enabled?: boolean }
): Record<string, BotChatSessionSummary[]> {
  const transport = useBackendTransport();
  const enabled = options?.enabled ?? true;
  const dedupedIds: string[] = [];
  const seen = new Set<string>();
  for (const id of groupIds) {
    if (id && !seen.has(id)) {
      seen.add(id);
      dedupedIds.push(id);
    }
  }
  const idsKey = dedupedIds.join('\u0000');
  const stableUniqueIds = useMemo(
    () => (idsKey ? idsKey.split('\u0000') : []),
    [idsKey]
  );

  const queries = useMemo(
    () =>
      enabled
        ? stableUniqueIds.map((groupId) => ({
            queryKey: globalGroupsQueryKeys.chatSessions(groupId),
            staleTime: 15_000,
            retry: false,
            queryFn: async (): Promise<BotChatSessionSummary[]> => {
              try {
                const result = await transport.call(
                  'group_v2.chat_list_sessions',
                  { groupId }
                );
                return Array.isArray(result)
                  ? (result as BotChatSessionSummary[])
                  : [];
              } catch {
                return [];
              }
            },
          }))
        : [],
    [enabled, stableUniqueIds, transport]
  );

  const prevMapRef = useRef<Record<string, BotChatSessionSummary[]>>({});

  return useQueries({
    queries,
    combine: (results) => {
      const prev = prevMapRef.current;
      if (!enabled) {
        if (Object.keys(prev).length === 0) return prev;
        prevMapRef.current = {};
        return prevMapRef.current;
      }
      let count = 0;
      let same = true;
      for (let i = 0; i < stableUniqueIds.length; i += 1) {
        const data = results[i]?.data;
        if (data !== undefined) {
          count += 1;
          if (prev[stableUniqueIds[i]] !== data) {
            same = false;
          }
        }
      }
      if (same && Object.keys(prev).length === count) {
        return prev;
      }
      const next: Record<string, BotChatSessionSummary[]> = {};
      for (let i = 0; i < stableUniqueIds.length; i += 1) {
        const data = results[i]?.data;
        if (data !== undefined) {
          next[stableUniqueIds[i]] = data;
        }
      }
      prevMapRef.current = next;
      return next;
    },
  });
}

export function useNewGroupChatSession() {
  const transport = useBackendTransport();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (groupId: string) => {
      const result = await transport.call('group_v2.chat_new_session', {
        groupId,
      });
      return result as GroupChatSessionEnsureResult;
    },
    onSuccess: (result) => {
      const now = new Date().toISOString();
      queryClient.setQueryData(globalGroupsQueryKeys.chat(result.groupId), []);
      queryClient.setQueryData<BotChatSessionSummary[]>(
        globalGroupsQueryKeys.chatSessions(result.groupId),
        (existing) => {
          const prev = existing ?? [];
          const hasPrimary = prev.some((s) => s.isPrimary);
          const demoted = prev
            .filter((s) => s.conversationId !== result.sessionId)
            .map((s) => (s.isActive ? { ...s, isActive: false } : s));
          const createdEntry: BotChatSessionSummary = {
            conversationId: result.sessionId,
            name: null,
            agentId: null,
            status: 'todo',
            isActive: true,
            isPrimary: !hasPrimary && demoted.length === 0,
            createdAt: now,
            updatedAt: now,
            messageCount: 0,
          };
          return [createdEntry, ...demoted];
        }
      );
      void queryClient.invalidateQueries({
        queryKey: globalGroupsQueryKeys.chat(result.groupId),
      });
      void queryClient.invalidateQueries({
        queryKey: globalGroupsQueryKeys.chatSessions(result.groupId),
      });
      void queryClient.invalidateQueries({
        queryKey: ['group_v2', 'list'],
      });
    },
  });
}

export function useSwitchGroupChatSession() {
  const transport = useBackendTransport();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async ({
      groupId,
      sessionId,
    }: {
      groupId: string;
      sessionId: string;
    }) => {
      const result = await transport.call('group_v2.chat_switch_session', {
        groupId,
        sessionId,
      });
      return result as GroupChatSessionEnsureResult;
    },
    onSuccess: (result) => {
      queryClient.setQueryData<BotChatSessionSummary[]>(
        globalGroupsQueryKeys.chatSessions(result.groupId),
        (existing) =>
          existing?.map((s) => ({
            ...s,
            isActive: s.conversationId === result.sessionId,
          }))
      );
      void queryClient.invalidateQueries({
        queryKey: globalGroupsQueryKeys.chat(result.groupId),
      });
      void queryClient.invalidateQueries({
        queryKey: globalGroupsQueryKeys.chatSessions(result.groupId),
      });
    },
  });
}

export function useDeleteGroupChatSession() {
  const transport = useBackendTransport();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async ({
      groupId,
      sessionId,
    }: {
      groupId: string;
      sessionId: string;
    }) => {
      const result = await transport.call('group_v2.chat_delete_session', {
        groupId,
        sessionId,
      });
      return result as GroupChatSessionEnsureResult;
    },
    onSuccess: (result, variables) => {
      queryClient.setQueryData<BotChatSessionSummary[]>(
        globalGroupsQueryKeys.chatSessions(result.groupId),
        (existing) =>
          existing
            ?.filter((s) => s.conversationId !== variables.sessionId)
            .map((s) => ({
              ...s,
              isActive: s.conversationId === result.sessionId,
            }))
      );
      void queryClient.invalidateQueries({
        queryKey: globalGroupsQueryKeys.chat(result.groupId),
      });
      void queryClient.invalidateQueries({
        queryKey: globalGroupsQueryKeys.chatSessions(result.groupId),
      });
      void queryClient.invalidateQueries({
        queryKey: ['group_v2', 'list'],
      });
    },
  });
}

export function useAvailableBotsForGroups(enabled = true) {
  return useBotsQuery(undefined, { enabled });
}
