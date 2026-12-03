import { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Clock, Trash2, Zap } from 'lucide-react';
import type { EventSourceKind } from '@/lib/api/pulse';

import {
  AstryxSelect,
  type AstryxSelectOption,
} from '@/components/ui/astryx-select';
import { Button } from '@/components/ui/button';
import { Switch } from '@/components/ui/switch';
import { cn } from '@/lib/utils';

import { formatLocaleDateTime } from '../api';
import {
  getBotAvatar,
  useBotAvatarVersion,
} from '../api/botAvatarStore';
import { MemberBotAvatar } from '@/features/collaboration/MemberBotAvatar';
import {
  buildCronFromEditableSchedule,
  buildIntervalSecondsFromEditableSchedule,
  formatHumanInterval,
  formatHumanSchedule,
  parseEditableSchedule,
  parseEditableScheduleFromInterval,
  type EditableSchedule,
  type EditableScheduleKind,
} from './scheduleFormat';

export const EVENT_SOURCE_OPTIONS: ReadonlyArray<{
  value: EventSourceKind;
  labelKey: string;
}> = [
  { value: 'github', labelKey: 'automations.eventSources.github' },
  { value: 'feishu', labelKey: 'automations.eventSources.feishu' },
  { value: 'jira', labelKey: 'automations.eventSources.jira' },
  { value: 'webhook_standard', labelKey: 'automations.eventSources.webhook' },
  { value: 'sdk_custom', labelKey: 'automations.eventSources.custom' },
  { value: 'system_internal', labelKey: 'automations.eventSources.system' },
];

const HOUR_INTERVAL_OPTIONS = [1, 2, 3, 4, 6, 8, 12] as const;
const MINUTE_INTERVAL_OPTIONS = [5, 10, 15, 30, 45] as const;
const WEEKDAY_KEYS = [
  'automations.weekdays.sun',
  'automations.weekdays.mon',
  'automations.weekdays.tue',
  'automations.weekdays.wed',
  'automations.weekdays.thu',
  'automations.weekdays.fri',
  'automations.weekdays.sat',
] as const;

export interface AutomationTaskOwner {
  botId: string;
  name: string;
}

export interface AutomationTaskRowModel {
  id: string;
  title: string;
  /** Optional concise description for built-in or user-authored tasks. */
  description?: string | null;
  /** Optional responsible bot (used by Group automations). */
  owner?: AutomationTaskOwner | null;
  triggerKind: 'schedule' | 'event';
  enabled: boolean;
  /** Standard 5-field cron expression (for schedule tasks). */
  scheduleCron: string | null;
  /** Interval seconds fallback (for Pulse interval rules). */
  intervalSeconds: number | null;
  /** Event source kind (for event tasks). */
  eventSource: EventSourceKind | null;
  /** Status presentation */
  statusKind: 'active' | 'paused' | 'failed' | 'auto_paused';
  statusLabel: string;
  statusTestId?: string;
  runCount: number;
  lastRunAt: string | null;
  canEditTrigger: boolean;
  canDelete: boolean;
}

export interface AutomationTaskRowProps {
  task: AutomationTaskRowModel;
  isUpdating: boolean;
  /** Optional selectable responsible bots for inline editing (Group automations). */
  ownerOptions?: ReadonlyArray<AutomationTaskOwner>;
  onToggleEnabled: (nextEnabled: boolean) => void;
  onSaveSchedule?: (nextCron: string, nextOwnerBotId?: string) => void;
  onSaveInterval?: (everySeconds: number, nextOwnerBotId?: string) => void;
  onSaveEventSource?: (
    nextSource: EventSourceKind,
    nextOwnerBotId?: string
  ) => void;
  onDelete?: () => void;
}

export function eventSourceLabelKey(
  source: EventSourceKind | null | undefined
): string {
  switch (source) {
    case 'github':
      return 'automations.eventSources.github';
    case 'feishu':
      return 'automations.eventSources.feishu';
    case 'jira':
      return 'automations.eventSources.jira';
    case 'webhook_standard':
    case 'webhook_custom':
      return 'automations.eventSources.webhook';
    case 'sdk_custom':
      return 'automations.eventSources.custom';
    case 'system_internal':
      return 'automations.eventSources.system';
    default:
      return 'automations.eventSources.any';
  }
}

export function ScheduleEditorFields({
  value,
  onChange,
  idPrefix,
}: {
  value: EditableSchedule;
  onChange: (next: EditableSchedule) => void;
  idPrefix: string;
}) {
  const { t } = useTranslation('bots');

  const frequencyOptions = useMemo<AstryxSelectOption[]>(
    () => [
      { value: 'daily', label: t('automations.scheduleEditor.daily') },
      { value: 'weekdays', label: t('automations.scheduleEditor.weekdays') },
      { value: 'weekly', label: t('automations.scheduleEditor.weekly') },
      {
        value: 'every_hours',
        label: t('automations.scheduleEditor.everyHours'),
      },
      {
        value: 'every_minutes',
        label: t('automations.scheduleEditor.everyMinutes'),
      },
    ],
    [t]
  );

  const weekdayOptions = useMemo<AstryxSelectOption[]>(
    () =>
      WEEKDAY_KEYS.map((key, idx) => ({
        value: String(idx),
        label: t(key as never),
      })),
    [t]
  );

  const hourOptions = useMemo<AstryxSelectOption[]>(() => {
    const list = HOUR_INTERVAL_OPTIONS.includes(
      value.intervalHours as (typeof HOUR_INTERVAL_OPTIONS)[number]
    )
      ? HOUR_INTERVAL_OPTIONS
      : [...HOUR_INTERVAL_OPTIONS, value.intervalHours].sort((a, b) => a - b);
    return list.map((hours) => ({
      value: String(hours),
      label: t('automations.scheduleEditor.hoursOption', { count: hours }),
    }));
  }, [t, value.intervalHours]);

  const minuteOptions = useMemo<AstryxSelectOption[]>(() => {
    const list = MINUTE_INTERVAL_OPTIONS.includes(
      value.intervalMinutes as (typeof MINUTE_INTERVAL_OPTIONS)[number]
    )
      ? MINUTE_INTERVAL_OPTIONS
      : [...MINUTE_INTERVAL_OPTIONS, value.intervalMinutes].sort(
          (a, b) => a - b
        );
    return list.map((mins) => ({
      value: String(mins),
      label: t('automations.scheduleEditor.minutesOption', { count: mins }),
    }));
  }, [t, value.intervalMinutes]);

  return (
    <div className="flex flex-wrap items-center gap-1.5">
      <AstryxSelect
        id={`${idPrefix}-freq`}
        size="compact"
        ariaLabel={t('automations.scheduleEditor.frequencyAria')}
        className="w-auto min-w-[110px]"
        value={value.kind}
        options={frequencyOptions}
        onChange={(next) =>
          onChange({
            ...value,
            kind: next as EditableScheduleKind,
          })
        }
      />

      {value.kind === 'weekly' && (
        <AstryxSelect
          id={`${idPrefix}-weekday`}
          size="compact"
          ariaLabel={t('automations.scheduleEditor.weekdayAria')}
          className="w-auto min-w-[96px]"
          value={String(value.weekday)}
          options={weekdayOptions}
          onChange={(next) => onChange({ ...value, weekday: Number(next) })}
        />
      )}

      {(value.kind === 'daily' ||
        value.kind === 'weekdays' ||
        value.kind === 'weekly') && (
        <input
          id={`${idPrefix}-time`}
          type="time"
          aria-label={t('automations.scheduleEditor.timeAria')}
          className="raised-control h-7 rounded-md px-2 text-xs text-foreground tabular-nums"
          value={value.time}
          onChange={(event) =>
            onChange({ ...value, time: event.target.value || '09:00' })
          }
        />
      )}

      {value.kind === 'every_hours' && (
        <AstryxSelect
          id={`${idPrefix}-hours`}
          size="compact"
          ariaLabel={t('automations.scheduleEditor.intervalAria')}
          className="w-auto min-w-[100px]"
          value={String(value.intervalHours)}
          options={hourOptions}
          onChange={(next) =>
            onChange({ ...value, intervalHours: Number(next) })
          }
        />
      )}

      {value.kind === 'every_minutes' && (
        <AstryxSelect
          id={`${idPrefix}-minutes`}
          size="compact"
          ariaLabel={t('automations.scheduleEditor.intervalAria')}
          className="w-auto min-w-[100px]"
          value={String(value.intervalMinutes)}
          options={minuteOptions}
          onChange={(next) =>
            onChange({ ...value, intervalMinutes: Number(next) })
          }
        />
      )}
    </div>
  );
}

function parseTaskEditableSchedule(
  task: Pick<AutomationTaskRowModel, 'scheduleCron' | 'intervalSeconds'>
): EditableSchedule {
  if (task.scheduleCron) {
    return parseEditableSchedule(task.scheduleCron);
  }
  if (task.intervalSeconds != null) {
    return parseEditableScheduleFromInterval(task.intervalSeconds);
  }
  return parseEditableSchedule(null);
}

export function AutomationTaskRow({
  task,
  isUpdating,
  ownerOptions,
  onToggleEnabled,
  onSaveSchedule,
  onSaveInterval,
  onSaveEventSource,
  onDelete,
}: AutomationTaskRowProps) {
  const { t, i18n } = useTranslation('bots');
  const avatarVersion = useBotAvatarVersion();
  const [editing, setEditing] = useState(false);
  const [draftSchedule, setDraftSchedule] = useState<EditableSchedule>(() =>
    parseTaskEditableSchedule(task)
  );
  const [draftSource, setDraftSource] = useState<EventSourceKind>(
    task.eventSource ?? 'webhook_standard'
  );
  const [draftOwnerBotId, setDraftOwnerBotId] = useState<string>(
    task.owner?.botId ?? ownerOptions?.[0]?.botId ?? ''
  );

  useEffect(() => {
    if (!editing) {
      setDraftSchedule(
        parseTaskEditableSchedule({
          scheduleCron: task.scheduleCron,
          intervalSeconds: task.intervalSeconds,
        })
      );
      setDraftSource(task.eventSource ?? 'webhook_standard');
      setDraftOwnerBotId(task.owner?.botId ?? ownerOptions?.[0]?.botId ?? '');
    }
  }, [
    editing,
    ownerOptions,
    task.eventSource,
    task.intervalSeconds,
    task.owner?.botId,
    task.scheduleCron,
  ]);

  const ownerSelectOptions = useMemo<AstryxSelectOption[]>(() => {
    if (!ownerOptions || ownerOptions.length === 0) return [];
    const options = ownerOptions.map((member) => ({
      value: member.botId,
      label: member.name,
    }));
    if (
      task.owner &&
      !ownerOptions.some((member) => member.botId === task.owner?.botId)
    ) {
      options.push({ value: task.owner.botId, label: task.owner.name });
    }
    return options;
  }, [ownerOptions, task.owner]);

  const triggerLabel =
    task.triggerKind === 'schedule'
      ? task.scheduleCron
        ? formatHumanSchedule(task.scheduleCron, i18n.language)
        : task.intervalSeconds
          ? formatHumanInterval(task.intervalSeconds, i18n.language)
          : t('automations.card.notScheduled')
      : t(eventSourceLabelKey(task.eventSource) as never);

  const statusToneClass =
    task.statusKind === 'auto_paused' || task.statusKind === 'failed'
      ? 'text-[var(--status-danger-text)]'
      : task.statusKind === 'active'
        ? 'text-[var(--status-success-text)]'
        : 'text-muted-foreground';

  const statusDotClass =
    task.statusKind === 'auto_paused' || task.statusKind === 'failed'
      ? 'bg-[hsl(var(--destructive))]'
      : task.statusKind === 'active'
        ? 'bg-[hsl(var(--success))]'
        : 'bg-muted-foreground/50';

  const handleSave = () => {
    const nextOwner =
      ownerSelectOptions.length > 0 && draftOwnerBotId
        ? draftOwnerBotId
        : undefined;
    const isIntervalSchedule =
      task.triggerKind === 'schedule' &&
      !task.scheduleCron &&
      task.intervalSeconds != null;
    if (isIntervalSchedule && onSaveInterval) {
      const nextSeconds =
        buildIntervalSecondsFromEditableSchedule(draftSchedule);
      if (nextSeconds !== null) {
        onSaveInterval(nextSeconds, nextOwner);
      } else if (onSaveSchedule) {
        onSaveSchedule(buildCronFromEditableSchedule(draftSchedule), nextOwner);
      }
    } else if (task.triggerKind === 'schedule' && onSaveSchedule) {
      onSaveSchedule(buildCronFromEditableSchedule(draftSchedule), nextOwner);
    } else if (task.triggerKind === 'event' && onSaveEventSource) {
      onSaveEventSource(draftSource, nextOwner);
    }
    setEditing(false);
  };

  return (
    <div
      data-testid={`automation-task-row-${task.id}`}
      data-automation-id={task.id}
      className="flex flex-col gap-2 px-4 py-3"
    >
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0 flex-1 space-y-1">
          <div className="flex flex-wrap items-center gap-2">
            <span className="truncate text-sm font-medium text-foreground">
              {task.title}
            </span>

            {!editing &&
              (task.canEditTrigger ? (
                <button
                  type="button"
                  data-testid={`automation-edit-trigger-${task.id}`}
                  onClick={() => setEditing(true)}
                  className="inline-flex items-center gap-1 rounded-md bg-[var(--surface-control)] px-2 py-0.5 text-xs text-foreground transition-colors hover:bg-[var(--surface-control-hover)]"
                >
                  {task.triggerKind === 'schedule' ? (
                    <Clock
                      className="h-3 w-3 shrink-0 text-muted-foreground"
                      aria-hidden="true"
                    />
                  ) : (
                    <Zap
                      className="h-3 w-3 shrink-0 text-muted-foreground"
                      aria-hidden="true"
                    />
                  )}
                  <span className="tabular-nums">{triggerLabel}</span>
                </button>
              ) : (
                <span className="inline-flex items-center gap-1 text-xs text-muted-foreground">
                  {task.triggerKind === 'schedule' ? (
                    <Clock className="h-3 w-3 shrink-0" aria-hidden="true" />
                  ) : (
                    <Zap className="h-3 w-3 shrink-0" aria-hidden="true" />
                  )}
                  <span className="tabular-nums">{triggerLabel}</span>
                </span>
              ))}

            {!editing && task.owner ? (
              task.canEditTrigger && ownerSelectOptions.length > 0 ? (
                <button
                  type="button"
                  data-testid={`automation-owner-${task.id}`}
                  onClick={() => setEditing(true)}
                  title={`${t('automations.ownerLabel')}: ${task.owner.name}`}
                  className="inline-flex max-w-[180px] items-center gap-1.5 rounded-md bg-[var(--surface-control)] px-2 py-0.5 text-xs text-foreground transition-colors hover:bg-[var(--surface-control-hover)]"
                >
                  <MemberBotAvatar
                    config={getBotAvatar(
                      task.owner.botId,
                      task.owner.name,
                      avatarVersion
                    )}
                    animated={false}
                    className="h-3.5 w-3.5 shrink-0"
                  />
                  <span className="truncate">{task.owner.name}</span>
                </button>
              ) : (
                <span
                  data-testid={`automation-owner-${task.id}`}
                  title={`${t('automations.ownerLabel')}: ${task.owner.name}`}
                  className="inline-flex max-w-[180px] items-center gap-1.5 rounded-md bg-[var(--surface-control)] px-2 py-0.5 text-xs text-foreground"
                >
                  <MemberBotAvatar
                    config={getBotAvatar(
                      task.owner.botId,
                      task.owner.name,
                      avatarVersion
                    )}
                    animated={false}
                    className="h-3.5 w-3.5 shrink-0"
                  />
                  <span className="truncate">{task.owner.name}</span>
                </span>
              )
            ) : null}
          </div>

          {task.description ? (
            <p className="text-xs text-muted-foreground leading-relaxed">
              {task.description}
            </p>
          ) : null}

          <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-xs text-muted-foreground tabular-nums">
            <span
              data-testid={task.statusTestId}
              className={cn(
                'inline-flex items-center gap-1.5 font-medium',
                statusToneClass
              )}
            >
              <span
                className={cn('h-1.5 w-1.5 rounded-full', statusDotClass)}
                aria-hidden="true"
              />
              {task.statusLabel}
            </span>
            <span aria-hidden="true">·</span>
            <span>{t('automations.runCount', { count: task.runCount })}</span>
            <span aria-hidden="true">·</span>
            <span>
              {t('automations.card.lastRun', {
                time: task.lastRunAt
                  ? formatLocaleDateTime(task.lastRunAt, i18n.language)
                  : t('automations.card.neverRun'),
              })}
            </span>
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-1.5 pt-0.5">
          {task.canDelete && onDelete ? (
            <button
              type="button"
              data-testid={`automation-delete-${task.id}`}
              aria-label={t('automations.deleteAria', { name: task.title })}
              disabled={isUpdating}
              onClick={onDelete}
              className="rounded-md p-1 text-muted-foreground transition-colors hover:bg-[var(--surface-control-hover)] hover:text-[var(--status-danger-text)] disabled:opacity-50"
            >
              <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
            </button>
          ) : null}
          <Switch
            aria-label={t('automations.toggleAria', { name: task.title })}
            checked={task.enabled}
            disabled={isUpdating}
            onCheckedChange={onToggleEnabled}
          />
        </div>
      </div>

      {editing && (
        <div
          data-testid={`automation-trigger-editor-${task.id}`}
          className="flex flex-wrap items-center justify-between gap-2 rounded-md bg-[var(--surface-panel-subtle)] px-2.5 py-2"
        >
          <div className="flex flex-wrap items-center gap-1.5">
            {task.triggerKind === 'schedule' ? (
              <ScheduleEditorFields
                idPrefix={`sched-${task.id}`}
                value={draftSchedule}
                onChange={setDraftSchedule}
              />
            ) : (
              <AstryxSelect
                size="compact"
                ariaLabel={t('automations.eventSourceAria')}
                className="w-auto min-w-[130px]"
                value={draftSource}
                options={EVENT_SOURCE_OPTIONS.map((option) => ({
                  value: option.value,
                  label: t(option.labelKey as never),
                }))}
                onChange={(next) => setDraftSource(next as EventSourceKind)}
              />
            )}

            {ownerSelectOptions.length > 0 ? (
              <AstryxSelect
                id={`owner-${task.id}`}
                size="compact"
                ariaLabel={t('automations.ownerAria')}
                className="w-auto min-w-[130px]"
                value={draftOwnerBotId}
                options={ownerSelectOptions}
                onChange={setDraftOwnerBotId}
              />
            ) : null}
          </div>

          <div className="flex items-center gap-1.5">
            <Button
              type="button"
              variant="ghost"
              size="xs"
              onClick={() => setEditing(false)}
            >
              {t('common.cancel')}
            </Button>
            <Button
              type="button"
              variant="primary"
              size="xs"
              disabled={isUpdating}
              onClick={handleSave}
            >
              {t('common.save')}
            </Button>
          </div>
        </div>
      )}
    </div>
  );
}
