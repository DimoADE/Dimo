import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type {
  BotMemorySnapshot,
  MemoryReaddGuardEntry,
  MemoryTidyRunRecord,
} from 'shared/types';

import { useBackendTransport } from '@/lib/transport';

export interface RunMemoryTidyInput {
  dryRun?: boolean;
  modelOverride?: string | null;
}

export const botMemoryKeys = {
  all: (botId: string) => ['bot_v2', 'memory', botId] as const,
  snapshot: (botId: string) => ['bot_v2', 'memory', botId, 'snapshot'] as const,
  tidyHistory: (botId: string, limit = 20) =>
    ['bot_v2', 'memory', botId, 'tidy_history', limit] as const,
  readdGuard: (botId: string) =>
    ['bot_v2', 'memory', botId, 'readd_guard'] as const,
};

export function useBotMemorySnapshot(botId: string) {
  const transport = useBackendTransport();

  return useQuery<BotMemorySnapshot>({
    queryKey: botMemoryKeys.snapshot(botId),
    enabled: Boolean(botId),
    queryFn: async () => {
      return (await transport.call('bot_v2.memory_get', {
        botId,
      })) as BotMemorySnapshot;
    },
  });
}

export function useMemoryTidyHistory(botId: string, limit = 20) {
  const transport = useBackendTransport();

  return useQuery<MemoryTidyRunRecord[]>({
    queryKey: botMemoryKeys.tidyHistory(botId, limit),
    enabled: Boolean(botId),
    queryFn: async () => {
      return (await transport.call('bot_v2.memory_tidy_history', {
        botId,
        limit,
      })) as MemoryTidyRunRecord[];
    },
  });
}

export function useMemoryReaddGuard(botId: string) {
  const transport = useBackendTransport();

  return useQuery<MemoryReaddGuardEntry[]>({
    queryKey: botMemoryKeys.readdGuard(botId),
    enabled: Boolean(botId),
    queryFn: async () => {
      return (await transport.call('bot_v2.memory_readd_guard_list', {
        botId,
      })) as MemoryReaddGuardEntry[];
    },
  });
}

export function useRunMemoryTidy(botId: string) {
  const transport = useBackendTransport();
  const queryClient = useQueryClient();

  return useMutation<MemoryTidyRunRecord, Error, RunMemoryTidyInput | void>({
    mutationFn: async (input) => {
      const dryRun = input?.dryRun ?? false;
      const modelOverride = input?.modelOverride?.trim() || null;
      return (await transport.call('bot_v2.memory_tidy_run', {
        botId,
        dryRun,
        ...(modelOverride ? { modelOverride } : {}),
      })) as MemoryTidyRunRecord;
    },
    onSuccess: (_record, input) => {
      if (!input?.dryRun) {
        void queryClient.invalidateQueries({
          queryKey: botMemoryKeys.all(botId),
        });
        void queryClient.invalidateQueries({
          queryKey: ['bot_v2', 'home_files', botId],
        });
      }
    },
  });
}

export function useUndoMemoryTidy(botId: string) {
  const transport = useBackendTransport();
  const queryClient = useQueryClient();

  return useMutation<MemoryTidyRunRecord, Error, { runId: string }>({
    mutationFn: async ({ runId }) => {
      return (await transport.call('bot_v2.memory_tidy_undo', {
        botId,
        runId,
      })) as MemoryTidyRunRecord;
    },
    onSuccess: () => {
      void queryClient.invalidateQueries({
        queryKey: botMemoryKeys.all(botId),
      });
      void queryClient.invalidateQueries({
        queryKey: ['bot_v2', 'home_files', botId],
      });
    },
  });
}
