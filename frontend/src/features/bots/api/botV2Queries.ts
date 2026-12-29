import { useMemo, useRef } from 'react';
import {
  useMutation,
  useQueries,
  useQuery,
  useQueryClient,
  type QueryClient,
} from '@tanstack/react-query';
import type {
  BotChatSessionSummary,
  BotItemRecord,
  BotItemStatus,
  BotRecord,
  BotStatus,
  BotWorkerRunRecord,
  CreateBotItemRequest,
  CreateBotRequest,
  DispatchWorkerRequest,
  GroupMembershipV2Record,
  GroupSpaceV2Record,
  ResolveNeedsYouRequest,
  UpdateBotItemRequest,
  UpdateBotRequest,
} from 'shared/types';

import { hydrateBotMetaFromBackend } from './botAvatarStore';
import { useBotV2Api } from './botV2Api';
import {
  computeBotBadgeCounts,
  type AcceptConnectorOfferInput,
  type BotBadgeCounts,
  type BotItemWithWorkers,
  type WorkerInspectionSnapshot,
} from './botV2Types';

export const botV2Keys = {
  all: ['bot_v2'] as const,
  bots: (status?: BotStatus | null) =>
    status
      ? (['bot_v2', 'bots', status] as const)
      : (['bot_v2', 'bots'] as const),
  bot: (botId: string) => ['bot_v2', 'bot', botId] as const,
  itemsRoot: (botId: string) => ['bot_v2', 'items', botId] as const,
  items: (botId: string, status?: BotItemStatus | null) =>
    status
      ? (['bot_v2', 'items', botId, status] as const)
      : (['bot_v2', 'items', botId, 'all'] as const),
  itemsForGroup: (botId: string, groupId: string) =>
    ['bot_v2', 'items', botId, 'group', groupId] as const,
  workerInspect: (workerRunId: string) =>
    ['bot_v2', 'worker_inspect', workerRunId] as const,
  topology: () => ['bot_v2', 'topology'] as const,
  connectorBindings: (ownerKind: string, ownerId: string) =>
    ['bot_v2', 'connector_bindings', ownerKind, ownerId] as const,
  chatEnsure: (botId: string) => ['bot_v2', 'chat_ensure', botId] as const,
  chatSessions: (botId: string) => ['bot_v2', 'chat_sessions', botId] as const,
  migrationStatus: () => ['bot_v2', 'migration_status'] as const,
};

export function patchItemInBotCaches(
  queryClient: QueryClient,
  botId: string,
  updatedItem: BotItemRecord
): void {
  queryClient.setQueriesData<BotItemWithWorkers[]>(
    { queryKey: botV2Keys.itemsRoot(botId) },
    (existing) => {
      if (!existing) return existing;
      let found = false;
      const next = existing.map((entry) => {
        if (entry.item.id !== updatedItem.id) return entry;
        found = true;
        return { ...entry, item: updatedItem };
      });
      return found ? next : [{ item: updatedItem, workers: [] }, ...existing];
    }
  );
  if (updatedItem.groupId) {
    queryClient.setQueriesData<BotItemRecord[]>(
      { queryKey: ['group_v2', 'items', updatedItem.groupId] },
      (existing) => {
        if (!existing) return existing;
        let found = false;
        const next = existing.map((item) => {
          if (item.id !== updatedItem.id) return item;
          found = true;
          return updatedItem;
        });
        return found ? next : [updatedItem, ...existing];
      }
    );
  }
}

export function patchWorkerInBotCaches(
  queryClient: QueryClient,
  worker: BotWorkerRunRecord
): void {
  queryClient.setQueriesData<BotItemWithWorkers[]>(
    { queryKey: botV2Keys.itemsRoot(worker.botId) },
    (existing) => {
      if (!existing) return existing;
      return existing.map((entry) => {
        if (entry.item.id !== worker.itemId) return entry;
        const exists = entry.workers.some((item) => item.id === worker.id);
        const workers = exists
          ? entry.workers.map((item) => (item.id === worker.id ? worker : item))
          : [...entry.workers, worker];
        return { ...entry, workers };
      });
    }
  );
  queryClient.setQueryData<WorkerInspectionSnapshot>(
    botV2Keys.workerInspect(worker.id),
    (existing) => (existing ? { ...existing, worker } : existing)
  );
}

export function useBotsQuery(
  status?: BotStatus | null,
  options?: { enabled?: boolean }
) {
  const api = useBotV2Api();
  return useQuery({
    queryKey: botV2Keys.bots(status),
    queryFn: async () => {
      const list = await api.listBots(status ? { status } : {});
      hydrateBotMetaFromBackend(list);
      return list;
    },
    enabled: options?.enabled ?? true,
    staleTime: 30_000,
  });
}

export function useBotQuery(botId: string | null | undefined) {
  const api = useBotV2Api();
  return useQuery({
    queryKey: botV2Keys.bot(botId ?? ''),
    queryFn: async () => {
      const bot = await api.getBot(botId!);
      hydrateBotMetaFromBackend([bot]);
      return bot;
    },
    enabled: Boolean(botId),
    staleTime: 30_000,
  });
}

export function useBotItemsQuery(
  botId: string | null | undefined,
  status?: BotItemStatus | null
) {
  const api = useBotV2Api();
  return useQuery({
    queryKey: botV2Keys.items(botId ?? '', status),
    queryFn: () => api.listBotItems({ botId: botId!, status: status ?? null }),
    enabled: Boolean(botId),
    staleTime: 30_000,
  });
}

export function useBotTopologyQuery(enabled = true) {
  const api = useBotV2Api();
  return useQuery({
    queryKey: botV2Keys.topology(),
    queryFn: () => api.getWorkspaceTopology(),
    enabled,
    staleTime: 60_000,
  });
}

export function useWorkerInspectQuery(workerRunId: string | null | undefined) {
  const api = useBotV2Api();
  return useQuery({
    queryKey: botV2Keys.workerInspect(workerRunId ?? ''),
    queryFn: () => api.inspectWorker(workerRunId!),
    enabled: Boolean(workerRunId),
    staleTime: 15_000,
  });
}

export function useCreateBotMutation() {
  const api = useBotV2Api();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (request: CreateBotRequest) => api.createBot(request),
    onSuccess: (created) => {
      queryClient.setQueryData<BotRecord>(botV2Keys.bot(created.id), created);
      queryClient.setQueriesData<BotRecord[]>(
        { queryKey: ['bot_v2', 'bots'] },
        (existing) =>
          existing
            ? [created, ...existing.filter((b) => b.id !== created.id)]
            : [created]
      );
    },
  });
}

export function useUpdateBotMutation() {
  const api = useBotV2Api();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({
      botId,
      request,
    }: {
      botId: string;
      request: UpdateBotRequest;
    }) => api.updateBot(botId, request),
    onSuccess: (updated) => {
      queryClient.setQueryData<BotRecord>(botV2Keys.bot(updated.id), updated);
      queryClient.setQueriesData<BotRecord[]>(
        { queryKey: ['bot_v2', 'bots'] },
        (existing) => existing?.map((b) => (b.id === updated.id ? updated : b))
      );
    },
  });
}

interface CachedGroupDetailShape {
  group: GroupSpaceV2Record;
  memberships: GroupMembershipV2Record[];
}

/**
 * Authoritative client-side cache cleanup for a deleted Bot:
 * - Filters the Bot out of all bot list caches (`['bot_v2', 'bots']`, `['bot_v2', 'list']`)
 * - Optimistically prunes its memberships from every cached `['group_v2', 'detail']` entry
 * - Removes all per-bot queries (detail, items, chat, automations, files, memory, connectors)
 * - Invalidates bot & group queries so authoritative server state (e.g. promoted group lead) syncs
 */
export function pruneDeletedBotFromCaches(
  queryClient: QueryClient,
  botId: string
): void {
  queryClient.setQueriesData<BotRecord[]>(
    { queryKey: ['bot_v2', 'bots'] },
    (existing) =>
      Array.isArray(existing)
        ? existing.filter((b) => b.id !== botId)
        : existing
  );
  queryClient.setQueriesData<BotRecord[]>(
    { queryKey: ['bot_v2', 'list'] },
    (existing) =>
      Array.isArray(existing)
        ? existing.filter((b) => b.id !== botId)
        : existing
  );
  queryClient.setQueriesData<CachedGroupDetailShape>(
    { queryKey: ['group_v2', 'detail'] },
    (existing) => {
      if (!existing || !Array.isArray(existing.memberships)) return existing;
      if (!existing.memberships.some((m) => m.botId === botId)) return existing;
      return {
        ...existing,
        memberships: existing.memberships.filter((m) => m.botId !== botId),
      };
    }
  );
  queryClient.removeQueries({ queryKey: botV2Keys.bot(botId) });
  queryClient.removeQueries({ queryKey: botV2Keys.itemsRoot(botId) });
  queryClient.removeQueries({ queryKey: botV2Keys.chatEnsure(botId) });
  queryClient.removeQueries({ queryKey: botV2Keys.chatSessions(botId) });
  queryClient.removeQueries({ queryKey: ['bot_v2', 'automations', botId] });
  queryClient.removeQueries({ queryKey: ['bot_v2', 'home_files', botId] });
  queryClient.removeQueries({ queryKey: ['bot_v2', 'memory', botId] });
  queryClient.removeQueries({
    queryKey: botV2Keys.connectorBindings('bot', botId),
  });
  void queryClient.invalidateQueries({ queryKey: ['bot_v2', 'bots'] });
  void queryClient.invalidateQueries({
    queryKey: ['bot_v2', 'list', 'for-groups'],
  });
  void queryClient.invalidateQueries({ queryKey: ['group_v2'] });
}

export function useDeleteBotMutation() {
  const api = useBotV2Api();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({
      botId,
      deleteHomeDir,
    }: {
      botId: string;
      deleteHomeDir?: boolean;
    }) => api.deleteBot(botId, deleteHomeDir),
    onSuccess: (_deleted, { botId }) => {
      pruneDeletedBotFromCaches(queryClient, botId);
    },
  });
}

export function useCreateBotItemMutation() {
  const api = useBotV2Api();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (request: CreateBotItemRequest) => api.createBotItem(request),
    onSuccess: (created) =>
      patchItemInBotCaches(queryClient, created.botId, created),
  });
}

export function useUpdateBotItemMutation() {
  const api = useBotV2Api();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (request: UpdateBotItemRequest) => api.updateBotItem(request),
    onSuccess: (updated) =>
      patchItemInBotCaches(queryClient, updated.botId, updated),
  });
}

export function useResolveNeedsYouMutation(botId: string) {
  const api = useBotV2Api();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (request: ResolveNeedsYouRequest) =>
      api.resolveNeedsYouItem(request),
    onMutate: async (request) => {
      await queryClient.cancelQueries({ queryKey: botV2Keys.itemsRoot(botId) });
      const previous = queryClient.getQueriesData<BotItemWithWorkers[]>({
        queryKey: botV2Keys.itemsRoot(botId),
      });
      const normalizedDecision = request.decision.trim().toLowerCase();
      const optimisticStatus: BotItemStatus =
        normalizedDecision === 'dismiss' ||
        normalizedDecision === 'dismissed' ||
        normalizedDecision === 'reject' ||
        normalizedDecision === 'rejected' ||
        normalizedDecision === 'cancel' ||
        normalizedDecision === 'cancelled'
          ? 'dismissed'
          : 'working';

      queryClient.setQueriesData<BotItemWithWorkers[]>(
        { queryKey: botV2Keys.itemsRoot(botId) },
        (existing) =>
          existing?.map((entry) =>
            entry.item.id === request.itemId
              ? {
                  ...entry,
                  item: {
                    ...entry.item,
                    status: optimisticStatus,
                    needsYouReason: null,
                    version: entry.item.version + 1,
                  },
                }
              : entry
          )
      );
      return { previous };
    },
    onError: (_error, _request, context) => {
      if (!context?.previous) return;
      for (const [key, data] of context.previous) {
        queryClient.setQueryData(key, data);
      }
    },
    onSuccess: (updated) => {
      patchItemInBotCaches(queryClient, updated.botId, updated);
    },
  });
}

export function useDispatchWorkerMutation() {
  const api = useBotV2Api();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (request: DispatchWorkerRequest) => api.dispatchWorker(request),
    onSuccess: (worker) => patchWorkerInBotCaches(queryClient, worker),
  });
}

export function useSteerWorkerMutation() {
  const api = useBotV2Api();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (p: { workerRunId: string; instruction: string }) =>
      api.steerWorker(p.workerRunId, p.instruction),
    onSuccess: (worker) => patchWorkerInBotCaches(queryClient, worker),
  });
}

export function useCancelWorkerMutation() {
  const api = useBotV2Api();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (p: { workerRunId: string; reason?: string | null }) =>
      api.cancelWorker(p.workerRunId, p.reason),
    onSuccess: (worker) => patchWorkerInBotCaches(queryClient, worker),
  });
}

export function useHandOverWorkerMutation() {
  const api = useBotV2Api();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (workerRunId: string) => api.handOverWorker(workerRunId),
    onSuccess: (result) => patchWorkerInBotCaches(queryClient, result.worker),
  });
}

export function useTransferWorkerMutation() {
  const api = useBotV2Api();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (p: {
      workerRunId: string;
      targetBotId: string;
      note?: string | null;
    }) => api.transferWorker(p.workerRunId, p.targetBotId, p.note),
    onSuccess: (result) => {
      void queryClient.invalidateQueries({
        queryKey: ['bot_v2', 'items', result.fromBotId],
      });
      void queryClient.invalidateQueries({
        queryKey: ['bot_v2', 'items', result.toBotId],
      });
      void queryClient.invalidateQueries({
        queryKey: ['group_v2', 'items'],
      });
      patchWorkerInBotCaches(queryClient, result.worker);
    },
  });
}

export function useHandSessionToBotMutation() {
  const api = useBotV2Api();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (p: {
      conversationId: string;
      targetBotId: string;
      title?: string | null;
      note?: string | null;
    }) => api.handSessionToBot(p),
    onSuccess: (result) => {
      if (result.transferredFromBotId) {
        void queryClient.invalidateQueries({
          queryKey: ['bot_v2', 'items', result.transferredFromBotId],
        });
      }
      void queryClient.invalidateQueries({
        queryKey: ['bot_v2', 'items', result.targetBotId],
      });
      void queryClient.invalidateQueries({
        queryKey: ['group_v2', 'items'],
      });
      patchWorkerInBotCaches(queryClient, result.worker);
    },
  });
}

export function useAcceptConnectorOfferMutation() {
  const api = useBotV2Api();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (input: AcceptConnectorOfferInput) =>
      api.acceptConnectorOffer(input),
    onSuccess: (binding) => {
      void queryClient.invalidateQueries({
        queryKey: botV2Keys.connectorBindings(
          binding.ownerKind,
          binding.ownerId
        ),
      });
    },
  });
}

export function useBotMigrationStatusQuery(enabled = true) {
  const api = useBotV2Api();
  return useQuery({
    queryKey: botV2Keys.migrationStatus(),
    queryFn: () => api.getBotMigrationStatus(),
    enabled,
    staleTime: 60_000,
    retry: false,
  });
}

export function useResolveBotMigrationMutation() {
  const api = useBotV2Api();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: () => api.resolveBotMigration(),
    onSuccess: () => {
      queryClient.setQueryData(botV2Keys.migrationStatus(), {
        needsConnectorInheritanceSelection: false,
        migratedBotCount: 0,
        migratedAccountCount: 0,
      });
      void queryClient.invalidateQueries({
        queryKey: botV2Keys.migrationStatus(),
      });
    },
  });
}

export function useBotChatEnsureQuery(botId: string | null | undefined) {
  const api = useBotV2Api();
  return useQuery({
    queryKey: botV2Keys.chatEnsure(botId ?? ''),
    queryFn: () => api.ensureBotChat(botId!),
    enabled: Boolean(botId),
    staleTime: 60_000,
    retry: false,
  });
}

export function useBotChatSessionsQuery(botId: string | null | undefined) {
  const api = useBotV2Api();
  return useQuery({
    queryKey: botV2Keys.chatSessions(botId ?? ''),
    queryFn: () => api.listBotChatSessions(botId!),
    enabled: Boolean(botId),
    staleTime: 15_000,
    retry: false,
  });
}

function formatBotPreviewSnippet(raw: string): string | null {
  const collapsed = raw.replace(/\s+/g, ' ').trim();
  if (!collapsed) return null;
  return collapsed.length > 140 ? `${collapsed.slice(0, 140)}…` : collapsed;
}

function patchBotListPreview(
  queryClient: QueryClient,
  botId: string,
  preview: string | null,
  timestamp: string | null
) {
  queryClient.setQueriesData<BotRecord[]>(
    { queryKey: ['bot_v2', 'bots'] },
    (existing) =>
      existing?.map((bot) =>
        bot.id === botId
          ? {
              ...bot,
              lastMessagePreview: preview,
              lastMessageAt: timestamp,
            }
          : bot
      )
  );
  queryClient.setQueryData<BotRecord | undefined>(
    botV2Keys.bot(botId),
    (existing) =>
      existing
        ? {
            ...existing,
            lastMessagePreview: preview,
            lastMessageAt: timestamp,
          }
        : existing
  );
}

export function useNewBotChatSessionMutation() {
  const api = useBotV2Api();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (botId: string) => api.newBotChatSession(botId),
    onSuccess: async (result) => {
      await queryClient.cancelQueries({
        queryKey: botV2Keys.chatEnsure(result.botId),
      });
      queryClient.setQueryData(botV2Keys.chatEnsure(result.botId), result);
      const now = new Date().toISOString();
      const cachedBot = queryClient.getQueryData<BotRecord>(
        botV2Keys.bot(result.botId)
      );
      queryClient.setQueryData<BotChatSessionSummary[]>(
        botV2Keys.chatSessions(result.botId),
        (existing) => {
          const prev = existing ?? [];
          const hasPrimary = prev.some((s) => s.isPrimary);
          const demoted = prev
            .filter((s) => s.conversationId !== result.conversationId)
            .map((s) => (s.isActive ? { ...s, isActive: false } : s));
          const createdEntry: BotChatSessionSummary = {
            conversationId: result.conversationId,
            name: null,
            agentId: cachedBot?.defaultAgentId ?? null,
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
        queryKey: botV2Keys.chatSessions(result.botId),
      });
    },
  });
}

export function useSwitchBotChatSessionMutation() {
  const api = useBotV2Api();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({
      botId,
      conversationId,
    }: {
      botId: string;
      conversationId: string;
    }) => api.switchBotChatSession(botId, conversationId),
    onSuccess: async (result) => {
      await queryClient.cancelQueries({
        queryKey: botV2Keys.chatEnsure(result.botId),
      });
      queryClient.setQueryData(botV2Keys.chatEnsure(result.botId), result);
      queryClient.setQueryData<BotChatSessionSummary[]>(
        botV2Keys.chatSessions(result.botId),
        (existing) =>
          existing?.map((s) => ({
            ...s,
            isActive: s.conversationId === result.conversationId,
          }))
      );
      void queryClient.invalidateQueries({
        queryKey: botV2Keys.chatSessions(result.botId),
      });
    },
  });
}

export function useDeleteBotChatSessionMutation() {
  const api = useBotV2Api();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({
      botId,
      conversationId,
    }: {
      botId: string;
      conversationId: string;
    }) => api.deleteBotChatSession(botId, conversationId),
    onSuccess: async (result, variables) => {
      await queryClient.cancelQueries({
        queryKey: botV2Keys.chatEnsure(result.botId),
      });
      queryClient.setQueryData(botV2Keys.chatEnsure(result.botId), result);
      queryClient.setQueryData<BotChatSessionSummary[]>(
        botV2Keys.chatSessions(result.botId),
        (existing) =>
          existing
            ?.filter((s) => s.conversationId !== variables.conversationId)
            .map((s) => ({
              ...s,
              isActive: s.conversationId === result.conversationId,
            }))
      );
      void queryClient.invalidateQueries({
        queryKey: botV2Keys.chatSessions(result.botId),
      });
    },
  });
}

export function useSendBotChatMutation() {
  const api = useBotV2Api();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({ botId, content }: { botId: string; content: string }) =>
      api.sendBotChat(botId, content),
    onSuccess: (result, variables) => {
      const preview = formatBotPreviewSnippet(variables.content);
      if (preview) {
        patchBotListPreview(
          queryClient,
          result.botId,
          preview,
          new Date().toISOString()
        );
      }
      void queryClient.invalidateQueries({
        queryKey: botV2Keys.itemsRoot(result.botId),
      });
      void queryClient.invalidateQueries({
        queryKey: botV2Keys.chatSessions(result.botId),
      });
      void queryClient.invalidateQueries({
        queryKey: ['bot_v2', 'bots'],
      });
    },
  });
}

export function useBotsBadgeCounts(
  botIds: readonly string[],
  options?: { enabled?: boolean }
): Record<string, BotBadgeCounts> {
  const api = useBotV2Api();
  const enabled = options?.enabled ?? true;
  return useQueries({
    queries: enabled
      ? botIds.map((botId) => ({
          queryKey: botV2Keys.items(botId, null),
          queryFn: () => api.listBotItems({ botId, status: null }),
          staleTime: 30_000,
          enabled: Boolean(botId),
        }))
      : [],
    combine: (results) => {
      const counts: Record<string, BotBadgeCounts> = {};
      if (!enabled) return counts;
      botIds.forEach((botId, index) => {
        const entries = results[index]?.data;
        if (entries && entries.length > 0) {
          counts[botId] = computeBotBadgeCounts(entries);
        }
      });
      return counts;
    },
  });
}

function useStableUniqueIds(ids: readonly string[]): string[] {
  const deduped: string[] = [];
  const seen = new Set<string>();
  for (const id of ids) {
    if (id && !seen.has(id)) {
      seen.add(id);
      deduped.push(id);
    }
  }
  const key = deduped.join('\u0000');
  return useMemo(() => (key ? key.split('\u0000') : []), [key]);
}

export function useBotsChatSessionsMap(
  botIds: readonly string[],
  options?: { enabled?: boolean }
): Record<string, BotChatSessionSummary[]> {
  const api = useBotV2Api();
  const enabled = options?.enabled ?? true;
  const stableIds = useStableUniqueIds(botIds);

  const queries = useMemo(
    () =>
      enabled
        ? stableIds.map((botId) => ({
            queryKey: botV2Keys.chatSessions(botId),
            staleTime: 15_000,
            retry: false,
            queryFn: async (): Promise<BotChatSessionSummary[]> => {
              try {
                const res = await api.listBotChatSessions(botId);
                return Array.isArray(res) ? res : [];
              } catch {
                return [];
              }
            },
          }))
        : [],
    [api, enabled, stableIds]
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
      for (let i = 0; i < stableIds.length; i += 1) {
        const data = results[i]?.data;
        if (data !== undefined) {
          count += 1;
          if (prev[stableIds[i]] !== data) {
            same = false;
          }
        }
      }
      if (same && Object.keys(prev).length === count) {
        return prev;
      }
      const next: Record<string, BotChatSessionSummary[]> = {};
      for (let i = 0; i < stableIds.length; i += 1) {
        const data = results[i]?.data;
        if (data !== undefined) {
          next[stableIds[i]] = data;
        }
      }
      prevMapRef.current = next;
      return next;
    },
  });
}

function setsEqual(
  left: ReadonlySet<string> | undefined,
  right: ReadonlySet<string>
): boolean {
  if (!left || left.size !== right.size) return false;
  for (const item of right) {
    if (!left.has(item)) return false;
  }
  return true;
}

/**
 * Collects worker `conversationId`s per bot from the shared `botV2Keys.items` cache
 * so sidebar session lists can defensively filter out any dispatched worker sessions
 * without issuing extra backend requests.
 */
export function useBotsWorkerConversationIdsMap(
  botIds: readonly string[],
  options?: { enabled?: boolean }
): Record<string, ReadonlySet<string>> {
  const api = useBotV2Api();
  const enabled = options?.enabled ?? true;
  const stableIds = useStableUniqueIds(botIds);

  const queries = useMemo(
    () =>
      enabled
        ? stableIds.map((botId) => ({
            queryKey: botV2Keys.items(botId, null),
            queryFn: () => api.listBotItems({ botId, status: null }),
            staleTime: 30_000,
            enabled: Boolean(botId),
          }))
        : [],
    [api, enabled, stableIds]
  );

  const prevMapRef = useRef<Record<string, ReadonlySet<string>>>({});

  return useQueries({
    queries,
    combine: (results) => {
      const prev = prevMapRef.current;
      if (!enabled) {
        if (Object.keys(prev).length === 0) return prev;
        prevMapRef.current = {};
        return prevMapRef.current;
      }
      const next: Record<string, ReadonlySet<string>> = {};
      let count = 0;
      let same = true;
      for (let i = 0; i < stableIds.length; i += 1) {
        const entries = results[i]?.data;
        if (!entries || entries.length === 0) continue;
        const workerIds = new Set<string>();
        for (const entry of entries) {
          for (const worker of entry.workers) {
            if (worker.conversationId) {
              workerIds.add(worker.conversationId);
            }
          }
        }
        if (workerIds.size === 0) continue;
        const botId = stableIds[i];
        count += 1;
        if (setsEqual(prev[botId], workerIds)) {
          next[botId] = prev[botId];
        } else {
          next[botId] = workerIds;
          same = false;
        }
      }
      if (same && Object.keys(prev).length === count) {
        return prev;
      }
      prevMapRef.current = next;
      return next;
    },
  });
}
