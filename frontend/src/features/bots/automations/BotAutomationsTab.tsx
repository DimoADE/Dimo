import { useMemo } from 'react';
import { useTranslation } from 'react-i18next';
import { AlertTriangle, Clock, Workflow, Zap } from 'lucide-react';
import type { BotAutomationRecord } from 'shared/types';

import { EmptyState } from '@/components/ui/empty-state';
import { Switch } from '@/components/ui/switch';
import { BotAutomationsPanel } from '@/features/collaboration/BotAutomationsPanel';

import { formatLocaleDateTime } from '../api';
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

export interface BotAutomationsTabProps {
  botId: string;
  botName?: string;
  initialCreateKind?: 'event' | 'schedule' | null;
  createNonce?: number;
}

export function BotAutomationsTab({
  botId,
  botName,
  initialCreateKind = null,
  createNonce,
}: BotAutomationsTabProps) {
  const { t, i18n } = useTranslation('bots');
  const {
    data: automations = [],
    isLoading,
    error: loadError,
  } = useBotAutomations(botId);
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

  const formatAutomationKind = (kind: string): string => {
    if (kind === 'pulse_rule') return t('automations.kind.pulse_rule');
    if (kind === 'workflow') return t('automations.kind.workflow');
    return kind.replaceAll('_', ' ');
  };

  const actionError = updateAutomation.error ?? loadError;

  return (
    <div className="flex flex-col gap-4">
      <div>
        <h2 className="text-base font-semibold text-foreground">
          {botName
            ? t('automations.titleWithBot', { botName })
            : t('automations.title')}
        </h2>
        <p className="text-xs text-muted-foreground">
          {t('automations.subtitle')}
        </p>
      </div>

      {actionError && (
        <div
          role="alert"
          className="rounded-md border border-[var(--border-subtle)] bg-[hsl(var(--destructive)/0.1)] px-3 py-2 text-xs text-[var(--status-danger-text)]"
        >
          {actionError instanceof Error
            ? actionError.message
            : t('automations.actionError')}
        </div>
      )}

      {isLoading ? (
        <div className="settings-surface rounded-lg p-6 text-center text-xs text-muted-foreground">
          {t('automations.loading')}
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
            data-testid="bot-pulse-automations-section"
            className="settings-surface rounded-lg p-3.5"
          >
            <BotAutomationsPanel
              memberId={botId}
              botName={botName ?? botId}
              initialCreateKind={initialCreateKind}
              createRequestNonce={createNonce}
            />
          </section>

          <section
            aria-label={t('automations.customTitle')}
            className="settings-surface rounded-lg p-3.5"
          >
            <div className="mb-2.5 flex items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <Zap
                  className="h-4 w-4 text-muted-foreground"
                  aria-hidden="true"
                />
                <div>
                  <div className="flex items-center gap-2">
                    <h3 className="text-sm font-semibold text-foreground">
                      {t('automations.customTitle')}
                    </h3>
                    <span className="rounded-full bg-[var(--surface-control)] px-2 py-0.5 text-2xs font-medium text-muted-foreground">
                      {customAutomations.length}
                    </span>
                  </div>
                  <p className="text-xs text-muted-foreground">
                    {t('automations.customSubtitle')}
                  </p>
                </div>
              </div>
            </div>

            {customAutomations.length === 0 ? (
              <EmptyState
                size="compact"
                icon={<Workflow />}
                title={t('automations.customEmptyTitle')}
                description={t('automations.customEmptyHint')}
              />
            ) : (
              <div className="flex flex-col gap-1.5">
                {customAutomations.map((item) => (
                  <div
                    key={item.id}
                    className="flex flex-wrap items-center justify-between gap-3 rounded-md px-2.5 py-2 transition-colors hover:bg-[var(--surface-control-hover)]"
                  >
                    <div className="min-w-0 flex-1">
                      <div className="flex flex-wrap items-center gap-2">
                        <span className="text-sm font-medium text-foreground">
                          {item.name}
                        </span>
                        <span className="text-2xs text-muted-foreground">
                          {formatAutomationKind(item.kind)}
                        </span>
                        {item.consecutiveFailures > 0 && (
                          <span className="inline-flex items-center gap-1 rounded-full bg-[var(--color-error-muted)] px-2 py-0.5 text-2xs font-medium text-[var(--status-danger-text)]">
                            <AlertTriangle
                              className="h-3 w-3"
                              aria-hidden="true"
                            />
                            {t('automations.failuresCount', {
                              count: item.consecutiveFailures,
                            })}
                          </span>
                        )}
                      </div>
                      <div className="mt-0.5 flex flex-wrap items-center gap-3 text-xs text-muted-foreground">
                        <span className="font-mono">{item.id}</span>
                        {item.schedule && (
                          <span className="inline-flex items-center gap-1 font-mono">
                            <Clock className="h-3 w-3" aria-hidden="true" />
                            {item.schedule}
                          </span>
                        )}
                        {item.modelId && (
                          <span>
                            {t('automations.modelMeta', {
                              model: item.modelId,
                            })}
                          </span>
                        )}
                        {item.lastRunAt && (
                          <span>
                            {t('automations.card.lastRun', {
                              time: formatLocaleDateTime(
                                item.lastRunAt,
                                i18n.language
                              ),
                            })}
                          </span>
                        )}
                      </div>
                    </div>

                    <Switch
                      aria-label={t('automations.toggleAria', {
                        name: item.name,
                      })}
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
