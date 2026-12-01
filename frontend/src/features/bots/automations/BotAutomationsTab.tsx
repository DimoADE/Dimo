import { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { BotAutomationRecord, JsonValue } from 'shared/types';

import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import {
  buildBotPulseProposalSpec,
  defaultEventTypeForSource,
  detectLocalTimezone,
  isTemporalSourceKind,
} from '@/features/collaboration/collaborationPulseEvents';
import { usePulseDeckSnapshot } from '@/hooks/usePulseDeckSnapshot';
import {
  pulseApi,
  type EventSourceKind,
  type PulseRuleView,
} from '@/lib/api/pulse';

import {
  AutomationTaskRow,
  EVENT_SOURCE_OPTIONS,
  ScheduleEditorFields,
  type AutomationTaskRowModel,
} from './AutomationTaskRow';
import {
  buildCronFromEditableSchedule,
  parseEditableSchedule,
  type EditableSchedule,
} from './scheduleFormat';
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

function readConfigObject(
  value: JsonValue | null | undefined
): Record<string, unknown> {
  if (value && typeof value === 'object' && !Array.isArray(value)) {
    return value as Record<string, unknown>;
  }
  return {};
}

function extractRecordRunCount(record: BotAutomationRecord): number {
  const cfg = readConfigObject(record.configJson);
  const rawCount = cfg.runCount ?? cfg.matchedCount ?? cfg.executions;
  if (
    typeof rawCount === 'number' &&
    Number.isFinite(rawCount) &&
    rawCount >= 0
  ) {
    return Math.round(rawCount);
  }
  return record.lastRunAt ? 1 : 0;
}

function extractRecordEventSource(
  record: BotAutomationRecord
): EventSourceKind | null {
  const cfg = readConfigObject(record.configJson);
  const raw = cfg.eventSource ?? cfg.sourceKind;
  if (typeof raw === 'string' && raw.trim()) {
    return raw.trim() as EventSourceKind;
  }
  return null;
}

function isPulseRuleSchedule(rule: PulseRuleView): boolean {
  if (
    rule.spec.temporal?.kind === 'cron' ||
    rule.spec.temporal?.kind === 'interval' ||
    rule.spec.temporal?.kind === 'once'
  ) {
    return true;
  }
  return rule.spec.filter.sourceKinds.some(isTemporalSourceKind);
}

export function BotAutomationsTab({
  botId,
  botName,
  initialCreateKind = null,
  createNonce,
}: BotAutomationsTabProps) {
  const { t } = useTranslation('bots');
  const {
    data: automations = [],
    isLoading,
    error: loadError,
  } = useBotAutomations(botId);
  const updateAutomation = useUpdateBotAutomation();
  const {
    snapshot: pulseSnapshot,
    setSnapshotData,
    invalidateSnapshot,
  } = usePulseDeckSnapshot(null, {
    enabled: Boolean(botId),
    refetchInterval: false,
  });

  const [creatingKind, setCreatingKind] = useState<'event' | 'schedule' | null>(
    initialCreateKind
  );
  const [createTitle, setCreateTitle] = useState('');
  const [createSchedule, setCreateSchedule] = useState<EditableSchedule>(() =>
    parseEditableSchedule('0 9 * * *')
  );
  const [createSource, setCreateSource] = useState<EventSourceKind>('github');
  const [savingPulse, setSavingPulse] = useState(false);
  const [pulseActionError, setPulseActionError] = useState<string | null>(null);

  useEffect(() => {
    if (!initialCreateKind) return;
    setCreatingKind(initialCreateKind);
    setCreateTitle('');
    setCreateSchedule(parseEditableSchedule('0 9 * * *'));
    setCreateSource('github');
    setPulseActionError(null);
  }, [createNonce, initialCreateKind]);

  const pulseRules = useMemo<PulseRuleView[]>(() => {
    if (!botId) return [];
    const allRules = pulseSnapshot?.rules ?? [];
    return allRules.filter((rule) =>
      rule.spec.targets.some(
        (target) => target.kind === 'bot' && target.memberId === botId
      )
    );
  }, [botId, pulseSnapshot?.rules]);

  const { memoryTidyUp, lookAround, customRecords, pulseOnlyRules } =
    useMemo(() => {
      const foundMemory = automations.find(isBuiltinMemoryTidyUp);
      const foundLookAround = automations.find(isBuiltinLookAround);
      const pulseById = new Set(pulseRules.map((rule) => rule.id));
      const custom = automations.filter(
        (item) =>
          !isBuiltinMemoryTidyUp(item) &&
          !isBuiltinLookAround(item) &&
          !pulseById.has(item.id)
      );
      return {
        memoryTidyUp:
          foundMemory ??
          createDefaultBuiltinAutomation(botId, BUILTIN_MEMORY_TIDY_UP_ID),
        lookAround:
          foundLookAround ??
          createDefaultBuiltinAutomation(botId, BUILTIN_LOOK_AROUND_ID),
        customRecords: custom,
        pulseOnlyRules: pulseRules,
      };
    }, [automations, botId, pulseRules]);

  const handleToggleRecord = (
    record: BotAutomationRecord,
    nextEnabled: boolean
  ) => {
    setPulseActionError(null);
    updateAutomation.mutate({
      botId,
      automationId: record.id,
      enabled: nextEnabled,
      schedule: record.schedule,
    });
  };

  const handleSaveRecordSchedule = (
    record: BotAutomationRecord,
    nextCron: string
  ) => {
    setPulseActionError(null);
    updateAutomation.mutate({
      botId,
      automationId: record.id,
      enabled: record.enabled,
      schedule: nextCron,
    });
  };

  const handleSaveRecordEventSource = (
    record: BotAutomationRecord,
    nextSource: EventSourceKind
  ) => {
    setPulseActionError(null);
    const existingCfg = readConfigObject(record.configJson);
    updateAutomation.mutate({
      botId,
      automationId: record.id,
      enabled: record.enabled,
      schedule: record.schedule,
      configJson: { ...existingCfg, eventSource: nextSource } as JsonValue,
    });
  };

  const handleTogglePulseRule = async (
    rule: PulseRuleView,
    nextEnabled: boolean
  ) => {
    setPulseActionError(null);
    setSavingPulse(true);
    try {
      const updated =
        nextEnabled && rule.spec.evalMode === 'off'
          ? await pulseApi.setRuleMode(rule.id, 'auto')
          : await pulseApi.setRuleEnabled(rule.id, nextEnabled);
      setSnapshotData((prev) =>
        prev
          ? {
              ...prev,
              rules: prev.rules.map((item) =>
                item.id === rule.id ? updated : item
              ),
            }
          : prev
      );
      void invalidateSnapshot();
    } catch (error) {
      setPulseActionError(
        error instanceof Error ? error.message : t('automations.actionError')
      );
    } finally {
      setSavingPulse(false);
    }
  };

  const handleSavePulseSchedule = async (
    rule: PulseRuleView,
    nextCron: string
  ) => {
    setPulseActionError(null);
    setSavingPulse(true);
    try {
      const saved = await pulseApi.saveRule({
        id: rule.id,
        enabled: rule.enabled,
        draftOnly: rule.draftOnly,
        mandateOrigin: rule.mandateOrigin,
        webhookRouteId: rule.webhookRouteId ?? null,
        spec: {
          ...rule.spec,
          temporal: {
            kind: 'cron',
            expression: nextCron,
            timezone:
              rule.spec.temporal?.kind === 'cron'
                ? rule.spec.temporal.timezone
                : detectLocalTimezone(),
            catchUpOnce: true,
          },
          filter: {
            ...rule.spec.filter,
            sourceKinds: ['time_cron'],
            eventTypes: [defaultEventTypeForSource('time_cron')],
          },
        },
      });
      setSnapshotData((prev) =>
        prev
          ? {
              ...prev,
              rules: prev.rules.map((item) =>
                item.id === rule.id ? saved : item
              ),
            }
          : prev
      );
      void invalidateSnapshot();
    } catch (error) {
      setPulseActionError(
        error instanceof Error ? error.message : t('automations.actionError')
      );
    } finally {
      setSavingPulse(false);
    }
  };

  const handleSavePulseEventSource = async (
    rule: PulseRuleView,
    nextSource: EventSourceKind
  ) => {
    setPulseActionError(null);
    setSavingPulse(true);
    try {
      const saved = await pulseApi.saveRule({
        id: rule.id,
        enabled: rule.enabled,
        draftOnly: rule.draftOnly,
        mandateOrigin: rule.mandateOrigin,
        webhookRouteId: rule.webhookRouteId ?? null,
        spec: {
          ...rule.spec,
          temporal: null,
          filter: {
            ...rule.spec.filter,
            sourceKinds: [nextSource],
            eventTypes: [defaultEventTypeForSource(nextSource)],
          },
        },
      });
      setSnapshotData((prev) =>
        prev
          ? {
              ...prev,
              rules: prev.rules.map((item) =>
                item.id === rule.id ? saved : item
              ),
            }
          : prev
      );
      void invalidateSnapshot();
    } catch (error) {
      setPulseActionError(
        error instanceof Error ? error.message : t('automations.actionError')
      );
    } finally {
      setSavingPulse(false);
    }
  };

  const handleDeletePulseRule = async (ruleId: string) => {
    setPulseActionError(null);
    setSavingPulse(true);
    try {
      await pulseApi.deleteRule(ruleId);
      setSnapshotData((prev) =>
        prev
          ? {
              ...prev,
              rules: prev.rules.filter((item) => item.id !== ruleId),
            }
          : prev
      );
      void invalidateSnapshot();
    } catch (error) {
      setPulseActionError(
        error instanceof Error ? error.message : t('automations.actionError')
      );
    } finally {
      setSavingPulse(false);
    }
  };

  const handleCreateTask = async (event: React.FormEvent) => {
    event.preventDefault();
    if (!creatingKind) return;
    const trimmedTitle = createTitle.trim();
    if (!trimmedTitle) return;

    setPulseActionError(null);
    setSavingPulse(true);
    try {
      const sourceKind: EventSourceKind =
        creatingKind === 'schedule' ? 'time_cron' : createSource;
      const baseSpec = buildBotPulseProposalSpec({
        memberId: botId,
        botName: botName ?? botId,
        sourceKind,
      });
      const spec = {
        ...baseSpec,
        name: trimmedTitle,
        temporal:
          creatingKind === 'schedule'
            ? {
                kind: 'cron' as const,
                expression: buildCronFromEditableSchedule(createSchedule),
                timezone: detectLocalTimezone(),
                catchUpOnce: true,
              }
            : null,
      };
      const saved = await pulseApi.saveRule({
        enabled: true,
        draftOnly: false,
        mandateOrigin: 'explicit_human',
        spec,
      });
      setSnapshotData((prev) =>
        prev
          ? {
              ...prev,
              rules: [saved, ...prev.rules.filter((r) => r.id !== saved.id)],
            }
          : prev
      );
      void invalidateSnapshot();
      setCreatingKind(null);
      setCreateTitle('');
    } catch (error) {
      setPulseActionError(
        error instanceof Error ? error.message : t('automations.actionError')
      );
    } finally {
      setSavingPulse(false);
    }
  };

  const buildRecordRowModel = (
    record: BotAutomationRecord,
    overrideTitle?: string
  ): AutomationTaskRowModel => {
    const isLookAround = isBuiltinLookAround(record);
    const failures = record.consecutiveFailures;
    const isAutoPaused = isLookAround && failures >= 3;
    const isScheduled =
      isBuiltinMemoryTidyUp(record) || isLookAround || Boolean(record.schedule);

    let statusKind: AutomationTaskRowModel['statusKind'] = record.enabled
      ? 'active'
      : 'paused';
    let statusLabel = record.enabled
      ? t('automations.status.active')
      : t('automations.status.paused');

    if (isAutoPaused) {
      statusKind = 'auto_paused';
      statusLabel = t('automations.card.autoPaused', { count: failures });
    } else if (failures > 0) {
      statusKind = 'failed';
      statusLabel = t('automations.failuresCount', { count: failures });
    }

    return {
      id: record.id,
      title: overrideTitle ?? record.name,
      triggerKind: isScheduled ? 'schedule' : 'event',
      enabled: record.enabled,
      scheduleCron: record.schedule,
      intervalSeconds: null,
      eventSource: extractRecordEventSource(record),
      statusKind,
      statusLabel,
      statusTestId: isLookAround
        ? `${BUILTIN_LOOK_AROUND_ID}-failures`
        : undefined,
      runCount: extractRecordRunCount(record),
      lastRunAt: record.lastRunAt,
      canEditTrigger: true,
      canDelete: false,
    };
  };

  const buildPulseRowModel = (rule: PulseRuleView): AutomationTaskRowModel => {
    const enabled = rule.enabled && rule.spec.evalMode !== 'off';
    const isScheduled = isPulseRuleSchedule(rule);
    const taskMeta = rule.spec.taskMeta;
    const failed = taskMeta?.lastRunStatus === 'failed';
    const cron =
      rule.spec.temporal?.kind === 'cron'
        ? rule.spec.temporal.expression
        : null;
    const intervalSeconds =
      rule.spec.temporal?.kind === 'interval'
        ? rule.spec.temporal.everySeconds
        : null;
    const eventSource =
      rule.spec.filter.sourceKinds.find(
        (kind) => !isTemporalSourceKind(kind)
      ) ?? null;

    const statusKind: AutomationTaskRowModel['statusKind'] = failed
      ? 'failed'
      : enabled
        ? 'active'
        : 'paused';
    const statusLabel = failed
      ? t('automations.status.failed')
      : enabled
        ? t('automations.status.active')
        : t('automations.status.paused');

    return {
      id: rule.id,
      title: rule.spec.name,
      triggerKind: isScheduled ? 'schedule' : 'event',
      enabled,
      scheduleCron: cron,
      intervalSeconds,
      eventSource,
      statusKind,
      statusLabel,
      runCount: rule.matchedCount,
      lastRunAt: taskMeta?.lastRunAt ?? null,
      canEditTrigger: true,
      canDelete: true,
    };
  };

  const actionError = pulseActionError ?? updateAutomation.error ?? loadError;
  const isMutating = updateAutomation.isPending || savingPulse;

  return (
    <div className="flex flex-col gap-3" data-testid="bot-automations-list">
      {actionError && (
        <div
          role="alert"
          className="rounded-md bg-[hsl(var(--destructive)/0.1)] px-3 py-2 text-xs text-[var(--status-danger-text)]"
        >
          {typeof actionError === 'string'
            ? actionError
            : actionError instanceof Error
              ? actionError.message
              : t('automations.actionError')}
        </div>
      )}

      {creatingKind && (
        <form
          onSubmit={(event) => void handleCreateTask(event)}
          data-testid="automation-quick-create-form"
          className="settings-surface flex flex-col gap-2.5 rounded-lg p-3.5"
        >
          <div className="text-xs font-semibold text-foreground">
            {creatingKind === 'schedule'
              ? t('automations.quickCreate.scheduleTitle')
              : t('automations.quickCreate.eventTitle')}
          </div>
          <Input
            value={createTitle}
            onChange={(event) => setCreateTitle(event.target.value)}
            placeholder={t('automations.quickCreate.titlePlaceholder')}
            aria-label={t('automations.quickCreate.titleLabel')}
            className="h-8 text-xs"
            autoFocus
          />
          <div className="flex flex-wrap items-center justify-between gap-2">
            {creatingKind === 'schedule' ? (
              <ScheduleEditorFields
                idPrefix="quick-create-sched"
                value={createSchedule}
                onChange={setCreateSchedule}
              />
            ) : (
              <select
                aria-label={t('automations.eventSourceAria')}
                className="raised-control h-7 rounded-md px-2 text-xs text-foreground"
                value={createSource}
                onChange={(event) =>
                  setCreateSource(event.target.value as EventSourceKind)
                }
              >
                {EVENT_SOURCE_OPTIONS.map((option) => (
                  <option key={option.value} value={option.value}>
                    {t(option.labelKey as never)}
                  </option>
                ))}
              </select>
            )}

            <div className="flex items-center gap-1.5">
              <Button
                type="button"
                variant="ghost"
                size="xs"
                onClick={() => setCreatingKind(null)}
              >
                {t('common.cancel')}
              </Button>
              <Button
                type="submit"
                variant="primary"
                size="xs"
                disabled={savingPulse || !createTitle.trim()}
              >
                {t('common.save')}
              </Button>
            </div>
          </div>
        </form>
      )}

      {isLoading ? (
        <div className="settings-surface rounded-lg p-6 text-center text-xs text-muted-foreground">
          {t('automations.loading')}
        </div>
      ) : (
        <div className="settings-surface divide-y divide-[var(--border-subtle)] rounded-lg">
          <AutomationTaskRow
            task={buildRecordRowModel(
              memoryTidyUp,
              t('automations.builtin.memory_tidy.title')
            )}
            isUpdating={isMutating}
            onToggleEnabled={(next) => handleToggleRecord(memoryTidyUp, next)}
            onSaveSchedule={(cron) =>
              handleSaveRecordSchedule(memoryTidyUp, cron)
            }
          />
          <AutomationTaskRow
            task={buildRecordRowModel(
              lookAround,
              t('automations.builtin.look_around.title')
            )}
            isUpdating={isMutating}
            onToggleEnabled={(next) => handleToggleRecord(lookAround, next)}
            onSaveSchedule={(cron) =>
              handleSaveRecordSchedule(lookAround, cron)
            }
          />
          {customRecords.map((record) => (
            <AutomationTaskRow
              key={record.id}
              task={buildRecordRowModel(record)}
              isUpdating={isMutating}
              onToggleEnabled={(next) => handleToggleRecord(record, next)}
              onSaveSchedule={(cron) => handleSaveRecordSchedule(record, cron)}
              onSaveEventSource={(source) =>
                handleSaveRecordEventSource(record, source)
              }
            />
          ))}
          {pulseOnlyRules.map((rule) => (
            <AutomationTaskRow
              key={rule.id}
              task={buildPulseRowModel(rule)}
              isUpdating={isMutating}
              onToggleEnabled={(next) => void handleTogglePulseRule(rule, next)}
              onSaveSchedule={(cron) =>
                void handleSavePulseSchedule(rule, cron)
              }
              onSaveEventSource={(source) =>
                void handleSavePulseEventSource(rule, source)
              }
              onDelete={() => void handleDeletePulseRule(rule.id)}
            />
          ))}
        </div>
      )}
    </div>
  );
}
