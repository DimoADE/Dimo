import {
  useMutation,
  useQuery,
  useQueryClient,
} from '@tanstack/react-query';
import type { BotAutomationRecord, JsonValue } from 'shared/types';

import { useBackendTransport } from '@/lib/transport';

export const BUILTIN_MEMORY_TIDY_UP_ID = 'builtin:memory-tidy-up';
export const BUILTIN_LOOK_AROUND_ID = 'builtin:look-around';

export interface UpdateBotAutomationInput {
  botId: string;
  automationId: string;
  enabled?: boolean;
  schedule?: string | null;
  modelId?: string | null;
  configJson?: JsonValue;
}

export const botAutomationsQueryKeys = {
  list: (botId: string) => ['bot_v2', 'automations', botId] as const,
};

export const LIGHTWEIGHT_MODEL_PRESETS = [
  { value: '', labelKey: 'automations.presets.models.default' },
  { value: 'claude-3-5-haiku', labelKey: 'automations.presets.models.haiku' },
  { value: 'gpt-4o-mini', labelKey: 'automations.presets.models.mini' },
  { value: 'gemini-2.5-flash', labelKey: 'automations.presets.models.flash' },
] as const;

export const CRON_SCHEDULE_PRESETS = [
  { value: '0 3 * * *', labelKey: 'automations.presets.schedules.daily03' },
  { value: '0 2 * * *', labelKey: 'automations.presets.schedules.daily02' },
  { value: '0 */6 * * *', labelKey: 'automations.presets.schedules.every6h' },
  { value: '0 */12 * * *', labelKey: 'automations.presets.schedules.every12h' },
  { value: '0 3 * * 0', labelKey: 'automations.presets.schedules.weeklySun' },
] as const;

export function isBuiltinMemoryTidyUp(record: BotAutomationRecord): boolean {
  return (
    record.id === BUILTIN_MEMORY_TIDY_UP_ID ||
    record.kind === BUILTIN_MEMORY_TIDY_UP_ID ||
    record.kind === 'memory_tidy_up'
  );
}

export function isBuiltinLookAround(record: BotAutomationRecord): boolean {
  return (
    record.id === BUILTIN_LOOK_AROUND_ID ||
    record.kind === BUILTIN_LOOK_AROUND_ID ||
    record.kind === 'look_around'
  );
}

export function createDefaultBuiltinAutomation(
  botId: string,
  builtinId: typeof BUILTIN_MEMORY_TIDY_UP_ID | typeof BUILTIN_LOOK_AROUND_ID
): BotAutomationRecord {
  if (builtinId === BUILTIN_MEMORY_TIDY_UP_ID) {
    return {
      id: BUILTIN_MEMORY_TIDY_UP_ID,
      botId,
      kind: BUILTIN_MEMORY_TIDY_UP_ID,
      name: 'Memory Tidy-up',
      enabled: true,
      schedule: '0 3 * * *',
      modelId: 'claude-3-5-haiku',
      consecutiveFailures: 0,
      configJson: { toolFree: true, maxLossRatio: 0.25 },
      lastRunAt: null,
      nextRunAt: null,
    };
  }
  return {
    id: BUILTIN_LOOK_AROUND_ID,
    botId,
    kind: BUILTIN_LOOK_AROUND_ID,
    name: 'Look Around',
    enabled: false,
    schedule: '0 */6 * * *',
    modelId: 'claude-3-5-haiku',
    consecutiveFailures: 0,
    configJson: { readOnly: true, autoPauseAfterFailures: 3 },
    lastRunAt: null,
    nextRunAt: null,
  };
}

export function useBotAutomations(botId: string) {
  const transport = useBackendTransport();
  return useQuery({
    queryKey: botAutomationsQueryKeys.list(botId),
    enabled: botId.trim().length > 0,
    queryFn: async () => {
      const result = await transport.call('bot_v2.automations_list', { botId });
      return (result ?? []) as BotAutomationRecord[];
    },
  });
}

export function useUpdateBotAutomation() {
  const transport = useBackendTransport();
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: async (input: UpdateBotAutomationInput) => {
      const payload: Record<string, unknown> = {
        botId: input.botId,
        automationId: input.automationId,
      };
      if (input.enabled !== undefined) payload.enabled = input.enabled;
      if (input.schedule !== undefined) payload.schedule = input.schedule;
      if (input.modelId !== undefined) payload.modelId = input.modelId;
      if (input.configJson !== undefined) payload.configJson = input.configJson;

      const result = await transport.call('bot_v2.automation_update', payload);
      return result as BotAutomationRecord;
    },
    onSuccess: (_data, variables) => {
      void queryClient.invalidateQueries({
        queryKey: botAutomationsQueryKeys.list(variables.botId),
      });
    },
  });
}
