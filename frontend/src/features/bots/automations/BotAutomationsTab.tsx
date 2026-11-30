import { useMemo } from 'react';
import { AlertTriangle, Clock, Workflow, Zap } from 'lucide-react';
import type { BotAutomationRecord } from 'shared/types';

import { EmptyState } from '@/components/ui/empty-state';
import { Switch } from '@/components/ui/switch';

import { BuiltinAutomationCard } from './BuiltinAutomationCard';
import {
  BUILTIN_LOOK_AROUND_ID,
  BUILTIN_MEMORY_TIDY_UP_ID,
  createDefaultBuiltinAutomation,
  isBuiltinLookAround,
  isBuiltinMemoryTidyUp,
  useBotAutomations,
  useUpdateBotAutomation,
} from './useBotAutomations';

function formatAutomationKind(kind: string): string {
  switch (kind) {
    case 'pulse_rule':
      return 'Pulse Rule';
    case 'workflow':
      return 'Workflow';
    default:
      return kind.replaceAll('_', ' ');
  }
}

export interface BotAutomationsTabProps {
  botId: string;
  botName?: string;
}

export function BotAutomationsTab({ botId, botName }: BotAutomationsTabProps) {
  const { data: automations = [], isLoading } = useBotAutomations(botId);
  const updateAutomation = useUpdateBotAutomation();

  const { memoryTidyUp, lookAround, customAutomations } = useMemo(() => {
    const foundMemory = automations.find(isBuiltinMemoryTidyUp);
    const foundLookAround = automations.find(isBuiltinLookAround);
    const custom = automations.filter(
      (item) => !isBuiltinMemoryTidyUp(item) && !isBuiltinLookAround(item)
    );
    return {
      memoryTidyUp:
        foundMemory ??
        createDefaultBuiltinAutomation(botId, BUILTIN_MEMORY_TIDY_UP_ID),
      lookAround:
        foundLookAround ??
        createDefaultBuiltinAutomation(botId, BUILTIN_LOOK_AROUND_ID),
      customAutomations: custom,
    };
  }, [automations, botId]);

  const handleToggle = (record: BotAutomationRecord, nextEnabled: boolean) => {
    updateAutomation.mutate({
      botId,
      automationId: record.id,
      enabled: nextEnabled,
      schedule: record.schedule,
      modelId: record.modelId,
    });
  };

  const handleSaveSettings = (
    record: BotAutomationRecord,
    patch: { schedule: string | null; modelId: string | null }
  ) => {
    updateAutomation.mutate({
      botId,
      automationId: record.id,
      enabled: record.enabled,
      schedule: patch.schedule,
      modelId: patch.modelId,
    });
  };

  return (
    <div className="flex flex-col gap-4">
      <div>
        <h2 className="text-base font-semibold text-foreground">
          {botName ? `${botName} · Automations` : 'Bot Automations'}
        </h2>
        <p className="text-xs text-muted-foreground">
          Built-in maintenance loops plus custom Pulse rules and Workflows
          stored in this Bot Home.
        </p>
      </div>

      {isLoading ? (
        <div className="settings-surface rounded-lg p-6 text-center text-xs text-muted-foreground">
          Loading Bot automations…
        </div>
      ) : (
        <>
          <div className="grid grid-cols-1 gap-3 lg:grid-cols-2">
            <BuiltinAutomationCard
              automation={memoryTidyUp}
              variant="memory-tidy-up"
              isUpdating={updateAutomation.isPending}
              onToggleEnabled={(next) => handleToggle(memoryTidyUp, next)}
              onSaveSettings={(patch) =>
                handleSaveSettings(memoryTidyUp, patch)
              }
            />
            <BuiltinAutomationCard
              automation={lookAround}
              variant="look-around"
              isUpdating={updateAutomation.isPending}
              onToggleEnabled={(next) => handleToggle(lookAround, next)}
              onSaveSettings={(patch) => handleSaveSettings(lookAround, patch)}
            />
          </div>

          <section
            aria-label="Custom Pulse Rules and Workflows"
            className="settings-surface rounded-lg p-3.5"
          >
            <div className="mb-2.5 flex items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <Zap className="h-4 w-4 text-muted-foreground" />
                <div>
                  <div className="flex items-center gap-2">
                    <h3 className="text-sm font-semibold text-foreground">
                      Custom Pulse Rules & Workflows
                    </h3>
                    <span className="rounded-full bg-[var(--surface-control)] px-2 py-0.5 text-2xs font-medium text-muted-foreground">
                      {customAutomations.length}
                    </span>
                  </div>
                  <p className="text-xs text-muted-foreground">
                    Event-driven rules and DAG workflows targeting this Bot.
                  </p>
                </div>
              </div>
            </div>

            {customAutomations.length === 0 ? (
              <EmptyState
                size="compact"
                icon={<Workflow />}
                title="No custom automations yet"
                description="Add JSON rules under automations/ or attach a Pulse rule or Workflow to this Bot."
              />
            ) : (
              <div className="flex flex-col gap-1.5">
                {customAutomations.map((item) => (
                  <div
                    key={item.id}
                    className="flex flex-wrap items-center justify-between gap-3 rounded-md px-2.5 py-2 transition-colors hover:bg-[var(--surface-control-hover)]"
                  >
                    <div className="min-w-0 flex-1">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <span className="text-sm font-medium text-foreground">
                          {item.name}
                        </span>
                        <span className="rounded-full bg-[var(--surface-control)] px-2 py-0.5 text-2xs font-medium text-muted-foreground">
                          {formatAutomationKind(item.kind)}
                        </span>
                        {item.consecutiveFailures > 0 && (
                          <span className="inline-flex items-center gap-1 rounded-full bg-[var(--color-error-muted)] px-2 py-0.5 text-2xs font-medium text-[var(--status-danger-text)]">
                            <AlertTriangle className="h-3 w-3" />
                            {item.consecutiveFailures} failures
                          </span>
                        )}
                      </div>
                      <div className="mt-0.5 flex flex-wrap items-center gap-3 text-xs text-muted-foreground">
                        <span className="font-mono">{item.id}</span>
                        {item.schedule && (
                          <span className="inline-flex items-center gap-1 font-mono">
                            <Clock className="h-3 w-3" />
                            {item.schedule}
                          </span>
                        )}
                        {item.modelId && <span>Model: {item.modelId}</span>}
                        {item.lastRunAt && <span>Last: {item.lastRunAt}</span>}
                      </div>
                    </div>

                    <Switch
                      aria-label={`Toggle ${item.name}`}
                      checked={item.enabled}
                      disabled={updateAutomation.isPending}
                      onCheckedChange={(next) => handleToggle(item, next)}
                    />
                  </div>
                ))}
              </div>
            )}
          </section>
        </>
      )}
    </div>
  );
}
