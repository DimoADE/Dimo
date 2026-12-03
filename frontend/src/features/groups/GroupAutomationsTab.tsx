import { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Zap } from 'lucide-react';
import type { BotRecord, GroupMembershipV2Record } from 'shared/types';

import {
  AstryxSelect,
  type AstryxSelectOption,
} from '@/components/ui/astryx-select';
import { Button } from '@/components/ui/button';
import { EmptyState } from '@/components/ui/empty-state';
import { Input } from '@/components/ui/input';
import {
  AutomationTaskRow,
  EVENT_SOURCE_OPTIONS,
  ScheduleEditorFields,
  type AutomationTaskOwner,
  type AutomationTaskRowModel,
} from '@/features/bots/automations/AutomationTaskRow';
import {
  buildCronFromEditableSchedule,
  parseEditableSchedule,
  type EditableSchedule,
} from '@/features/bots/automations/scheduleFormat';
import {
  buildGroupPulseProposalSpec,
  defaultEventTypeForSource,
  detectLocalTimezone,
  isTemporalSourceKind,
} from '@/features/collaboration/collaborationPulseEvents';
import { usePulseDeckSnapshot } from '@/hooks/usePulseDeckSnapshot';
import {
  pulseApi,
  type EventSourceKind,
  type GroupDispatchMode,
  type PulseRuleSpec,
  type PulseRuleView,
} from '@/lib/api/pulse';

export interface GroupAutomationsTabProps {
  groupId: string;
  groupName: string;
  memberships: GroupMembershipV2Record[];
  availableBots: BotRecord[];
  leadBotId: string | null;
}

const EVENT_TOPIC_SUGGESTIONS: Partial<
  Record<EventSourceKind, readonly string[]>
> = {
  github: [
    'github.pull_request.opened',
    'github.pull_request.synchronize',
    'github.issues.opened',
    'github.issue_comment.created',
    'github.push',
  ],
  feishu: ['feishu.im.message.receive_v1', 'feishu.drive.file.edit_v1'],
  jira: ['jira.issue.created', 'jira.issue.updated', 'jira.comment.created'],
  webhook_standard: ['webhook.event', 'alert.triggered', 'deploy.finished'],
  sdk_custom: ['custom.event'],
  system_internal: ['system.task.completed', 'system.alert'],
};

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

function extractRuleOwnerBotId(
  rule: PulseRuleView,
  groupId: string
): string | null {
  const groupTarget = rule.spec.targets.find(
    (target) => target.kind === 'group' && target.spaceId === groupId
  );
  if (!groupTarget || groupTarget.kind !== 'group') return null;
  const mode = groupTarget.dispatchMode;
  switch (mode.type) {
    case 'specific_seat':
      return mode.memberId || null;
    case 'moderator_triage':
      return mode.moderatorMemberId || null;
    case 'mention_seats':
      return mode.memberIds[0] ?? null;
    default:
      return null;
  }
}

function withUpdatedGroupOwner(
  spec: PulseRuleSpec,
  groupId: string,
  nextOwnerBotId?: string
): PulseRuleSpec {
  if (!nextOwnerBotId) return spec;
  const dispatchMode: GroupDispatchMode = {
    type: 'specific_seat',
    memberId: nextOwnerBotId,
  };
  return {
    ...spec,
    targets: spec.targets.map((target) =>
      target.kind === 'group' && target.spaceId === groupId
        ? { ...target, dispatchMode }
        : target
    ),
  };
}

export function GroupAutomationsTab({
  groupId,
  groupName,
  memberships,
  availableBots,
  leadBotId,
}: GroupAutomationsTabProps) {
  const { t } = useTranslation('bots');
  const {
    snapshot: pulseSnapshot,
    isLoading,
    error: loadError,
    setSnapshotData,
    invalidateSnapshot,
  } = usePulseDeckSnapshot(null, {
    enabled: Boolean(groupId),
    refetchInterval: false,
  });

  const botsById = useMemo(
    () => new Map(availableBots.map((bot) => [bot.id, bot])),
    [availableBots]
  );

  const ownerOptions = useMemo<AutomationTaskOwner[]>(() => {
    const ordered = [...memberships].sort((a, b) => {
      const aLead = a.botId === leadBotId ? 0 : 1;
      const bLead = b.botId === leadBotId ? 0 : 1;
      return aLead - bLead;
    });
    return ordered.map((member) => ({
      botId: member.botId,
      name: botsById.get(member.botId)?.name ?? member.botId,
    }));
  }, [botsById, leadBotId, memberships]);

  const ownerSelectOptions = useMemo<AstryxSelectOption[]>(
    () =>
      ownerOptions.map((member) => ({
        value: member.botId,
        label: member.name,
      })),
    [ownerOptions]
  );

  const defaultOwnerBotId = leadBotId ?? ownerOptions[0]?.botId ?? '';

  const [creatingKind, setCreatingKind] = useState<'event' | 'schedule' | null>(
    null
  );
  const [createTitle, setCreateTitle] = useState('');
  const [createPrompt, setCreatePrompt] = useState('');
  const [createOwnerBotId, setCreateOwnerBotId] = useState(defaultOwnerBotId);
  const [createSchedule, setCreateSchedule] = useState<EditableSchedule>(() =>
    parseEditableSchedule('0 9 * * *')
  );
  const [createSource, setCreateSource] = useState<EventSourceKind>('github');
  const [createEventTopic, setCreateEventTopic] = useState(() =>
    defaultEventTypeForSource('github')
  );
  const [savingPulse, setSavingPulse] = useState(false);
  const [pulseActionError, setPulseActionError] = useState<string | null>(null);

  useEffect(() => {
    setCreatingKind(null);
    setPulseActionError(null);
    setCreateOwnerBotId(defaultOwnerBotId);
  }, [groupId, defaultOwnerBotId]);

  useEffect(() => {
    if (
      createOwnerBotId &&
      ownerOptions.some((member) => member.botId === createOwnerBotId)
    ) {
      return;
    }
    setCreateOwnerBotId(defaultOwnerBotId);
  }, [createOwnerBotId, defaultOwnerBotId, ownerOptions]);

  const groupRules = useMemo<PulseRuleView[]>(() => {
    if (!groupId) return [];
    const allRules = pulseSnapshot?.rules ?? [];
    return allRules.filter((rule) =>
      rule.spec.targets.some(
        (target) => target.kind === 'group' && target.spaceId === groupId
      )
    );
  }, [groupId, pulseSnapshot?.rules]);

  const handleTogglePulseRule = async (
    rule: PulseRuleView,
    nextEnabled: boolean
  ) => {
    setPulseActionError(null);
    setSavingPulse(true);
    try {
      const saved = await pulseApi.saveRule({
        id: rule.id,
        enabled: nextEnabled,
        draftOnly: false,
        mandateOrigin: rule.mandateOrigin,
        webhookRouteId: rule.webhookRouteId ?? null,
        spec: {
          ...rule.spec,
          evalMode: nextEnabled ? 'auto' : 'off',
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

  const handleSavePulseSchedule = async (
    rule: PulseRuleView,
    nextCron: string,
    nextOwnerBotId?: string
  ) => {
    setPulseActionError(null);
    setSavingPulse(true);
    try {
      const timezone =
        rule.spec.temporal?.kind === 'cron'
          ? rule.spec.temporal.timezone
          : detectLocalTimezone();
      const baseSpec = withUpdatedGroupOwner(
        rule.spec,
        groupId,
        nextOwnerBotId
      );
      const saved = await pulseApi.saveRule({
        id: rule.id,
        enabled: rule.enabled,
        draftOnly: rule.draftOnly,
        mandateOrigin: rule.mandateOrigin,
        webhookRouteId: rule.webhookRouteId ?? null,
        spec: {
          ...baseSpec,
          temporal: {
            kind: 'cron',
            expression: nextCron,
            timezone,
            catchUpOnce: true,
          },
          filter: {
            ...baseSpec.filter,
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

  const handleSavePulseInterval = async (
    rule: PulseRuleView,
    everySeconds: number,
    nextOwnerBotId?: string
  ) => {
    setPulseActionError(null);
    setSavingPulse(true);
    try {
      const baseSpec = withUpdatedGroupOwner(
        rule.spec,
        groupId,
        nextOwnerBotId
      );
      const saved = await pulseApi.saveRule({
        id: rule.id,
        enabled: rule.enabled,
        draftOnly: rule.draftOnly,
        mandateOrigin: rule.mandateOrigin,
        webhookRouteId: rule.webhookRouteId ?? null,
        spec: {
          ...baseSpec,
          temporal: {
            kind: 'interval',
            everySeconds,
            skipIfBusy:
              rule.spec.temporal?.kind === 'interval'
                ? rule.spec.temporal.skipIfBusy
                : true,
          },
          filter: {
            ...baseSpec.filter,
            sourceKinds: ['time_interval'],
            eventTypes: [defaultEventTypeForSource('time_interval')],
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
    nextSource: EventSourceKind,
    nextOwnerBotId?: string
  ) => {
    setPulseActionError(null);
    setSavingPulse(true);
    try {
      const baseSpec = withUpdatedGroupOwner(
        rule.spec,
        groupId,
        nextOwnerBotId
      );
      const saved = await pulseApi.saveRule({
        id: rule.id,
        enabled: rule.enabled,
        draftOnly: rule.draftOnly,
        mandateOrigin: rule.mandateOrigin,
        webhookRouteId: rule.webhookRouteId ?? null,
        spec: {
          ...baseSpec,
          temporal: null,
          filter: {
            ...baseSpec.filter,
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
    const ownerBotId = createOwnerBotId.trim();
    if (!trimmedTitle || !ownerBotId) return;

    setPulseActionError(null);
    setSavingPulse(true);
    try {
      const sourceKind: EventSourceKind =
        creatingKind === 'schedule' ? 'time_cron' : createSource;
      const trimmedPrompt = createPrompt.trim();
      const baseSpec = buildGroupPulseProposalSpec({
        spaceId: groupId,
        spaceName: groupName,
        dispatchMode: { type: 'specific_seat', memberId: ownerBotId },
        sourceKind,
        evalMode: 'auto',
        description: trimmedPrompt,
      });
      const resolvedEventTopic =
        creatingKind === 'event'
          ? createEventTopic.trim() || defaultEventTypeForSource(sourceKind)
          : defaultEventTypeForSource('time_cron');
      const spec: PulseRuleSpec = {
        ...baseSpec,
        name: trimmedTitle,
        filter: {
          ...baseSpec.filter,
          eventTypes: resolvedEventTopic ? [resolvedEventTopic] : [],
        },
        temporal:
          creatingKind === 'schedule'
            ? {
                kind: 'cron',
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
      setCreatePrompt('');
      setCreateOwnerBotId(defaultOwnerBotId);
      setCreateEventTopic(defaultEventTypeForSource('github'));
    } catch (error) {
      setPulseActionError(
        error instanceof Error ? error.message : t('automations.actionError')
      );
    } finally {
      setSavingPulse(false);
    }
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

    const ownerBotId = extractRuleOwnerBotId(rule, groupId);
    const owner: AutomationTaskOwner | null = ownerBotId
      ? {
          botId: ownerBotId,
          name: botsById.get(ownerBotId)?.name ?? ownerBotId,
        }
      : null;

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
      description: rule.spec.description ?? null,
      owner,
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

  const actionError = pulseActionError ?? loadError;
  const topicSuggestions = EVENT_TOPIC_SUGGESTIONS[createSource] ?? [
    defaultEventTypeForSource(createSource),
  ];

  return (
    <div className="flex flex-col gap-3" data-testid="group-automations-list">
      <div className="flex flex-wrap items-center justify-end gap-1.5">
        <Button
          type="button"
          variant="ghost"
          size="xs"
          data-testid="automation-create-schedule-btn"
          onClick={() => {
            setCreatingKind('schedule');
            setCreateTitle('');
            setCreatePrompt('');
            setCreateOwnerBotId(defaultOwnerBotId);
            setPulseActionError(null);
          }}
        >
          {t('automations.quickCreate.scheduleTitle')}
        </Button>
        <Button
          type="button"
          variant="ghost"
          size="xs"
          data-testid="automation-create-event-btn"
          onClick={() => {
            setCreatingKind('event');
            setCreateTitle('');
            setCreatePrompt('');
            setCreateOwnerBotId(defaultOwnerBotId);
            setCreateEventTopic(defaultEventTypeForSource(createSource));
            setPulseActionError(null);
          }}
        >
          {t('automations.quickCreate.eventTitle')}
        </Button>
      </div>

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
          <textarea
            value={createPrompt}
            onChange={(event) => setCreatePrompt(event.target.value)}
            placeholder={t('automations.quickCreate.promptPlaceholder')}
            aria-label={t('automations.quickCreate.promptLabel')}
            rows={2}
            className="w-full resize-y rounded-md border border-[var(--border-subtle)] bg-[var(--surface-input)] px-2.5 py-1.5 text-xs text-foreground placeholder:text-muted-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring"
          />

          <div className="flex flex-wrap items-center gap-2">
            <label
              htmlFor="automation-create-owner"
              className="text-xs text-muted-foreground"
            >
              {t('automations.ownerLabel')}
            </label>
            <AstryxSelect
              id="automation-create-owner"
              size="compact"
              ariaLabel={t('automations.ownerAria')}
              placeholder={t('automations.ownerPlaceholder')}
              className="w-auto min-w-[150px]"
              value={createOwnerBotId}
              disabled={ownerSelectOptions.length === 0}
              options={ownerSelectOptions}
              onChange={setCreateOwnerBotId}
            />
            {ownerSelectOptions.length === 0 ? (
              <span className="text-2xs text-muted-foreground">
                {t('automations.ownerRequiredHint')}
              </span>
            ) : null}
          </div>

          <div className="flex flex-wrap items-center justify-between gap-2">
            {creatingKind === 'schedule' ? (
              <ScheduleEditorFields
                idPrefix="quick-create-sched"
                value={createSchedule}
                onChange={setCreateSchedule}
              />
            ) : (
              <div className="flex flex-1 flex-wrap items-center gap-1.5">
                <AstryxSelect
                  id="automation-create-source"
                  size="compact"
                  ariaLabel={t('automations.eventSourceAria')}
                  className="w-auto min-w-[130px]"
                  value={createSource}
                  options={EVENT_SOURCE_OPTIONS.map(
                    (option): AstryxSelectOption => ({
                      value: option.value,
                      label: t(option.labelKey as never),
                    })
                  )}
                  onChange={(next) => {
                    const nextSource = next as EventSourceKind;
                    setCreateSource(nextSource);
                    setCreateEventTopic(defaultEventTypeForSource(nextSource));
                  }}
                />
                <Input
                  value={createEventTopic}
                  onChange={(event) => setCreateEventTopic(event.target.value)}
                  placeholder={t(
                    'automations.quickCreate.eventTopicPlaceholder'
                  )}
                  aria-label={t('automations.quickCreate.eventTopicLabel')}
                  list="group-automation-event-topic-suggestions"
                  className="h-7 min-w-[180px] flex-1 font-mono text-xs"
                />
                <datalist id="group-automation-event-topic-suggestions">
                  {topicSuggestions.map((topic) => (
                    <option key={topic} value={topic} />
                  ))}
                </datalist>
              </div>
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
                disabled={
                  savingPulse ||
                  !createTitle.trim() ||
                  !createOwnerBotId.trim()
                }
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
      ) : groupRules.length === 0 ? (
        <div className="settings-surface rounded-lg p-6">
          <EmptyState
            size="compact"
            icon={<Zap />}
            title={t('groups.automations.emptyTitle')}
            description={t('groups.automations.emptyHint')}
          />
        </div>
      ) : (
        <div className="settings-surface divide-y divide-[var(--border-subtle)] rounded-lg">
          {groupRules.map((rule) => (
            <AutomationTaskRow
              key={rule.id}
              task={buildPulseRowModel(rule)}
              ownerOptions={ownerOptions}
              isUpdating={savingPulse}
              onToggleEnabled={(next) => void handleTogglePulseRule(rule, next)}
              onSaveSchedule={(cron, nextOwner) =>
                void handleSavePulseSchedule(rule, cron, nextOwner)
              }
              onSaveInterval={(everySeconds, nextOwner) =>
                void handleSavePulseInterval(rule, everySeconds, nextOwner)
              }
              onSaveEventSource={(source, nextOwner) =>
                void handleSavePulseEventSource(rule, source, nextOwner)
              }
              onDelete={() => void handleDeletePulseRule(rule.id)}
            />
          ))}
        </div>
      )}
    </div>
  );
}
