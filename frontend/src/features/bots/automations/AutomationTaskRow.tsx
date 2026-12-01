import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Clock, Trash2, Zap } from 'lucide-react';
import type { EventSourceKind } from '@/lib/api/pulse';

import { Button } from '@/components/ui/button';
import { Switch } from '@/components/ui/switch';
import { cn } from '@/lib/utils';

import { formatLocaleDateTime } from '../api';
import {
  buildCronFromEditableSchedule,
  formatHumanInterval,
  formatHumanSchedule,
  parseEditableSchedule,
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

export interface AutomationTaskRowModel {
  id: string;
  title: string;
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
  onToggleEnabled: (nextEnabled: boolean) => void;
  onSaveSchedule?: (nextCron: string) => void;
  onSaveEventSource?: (nextSource: EventSourceKind) => void;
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
  const selectClass =
    'raised-control h-7 rounded-md px-2 text-xs text-foreground';

  return (
    <div className="flex flex-wrap items-center gap-1.5">
      <select
        id={`${idPrefix}-freq`}
        aria-label={t('automations.scheduleEditor.frequencyAria')}
        className={selectClass}
        value={value.kind}
        onChange={(event) =>
          onChange({
            ...value,
            kind: event.target.value as EditableScheduleKind,
          })
        }
      >
        <option value="daily">{t('automations.scheduleEditor.daily')}</option>
        <option value="weekdays">
          {t('automations.scheduleEditor.weekdays')}
        </option>
        <option value="weekly">{t('automations.scheduleEditor.weekly')}</option>
        <option value="every_hours">
          {t('automations.scheduleEditor.everyHours')}
        </option>
        <option value="every_minutes">
          {t('automations.scheduleEditor.everyMinutes')}
        </option>
      </select>

      {value.kind === 'weekly' && (
        <select
          id={`${idPrefix}-weekday`}
          aria-label={t('automations.scheduleEditor.weekdayAria')}
          className={selectClass}
          value={value.weekday}
          onChange={(event) =>
            onChange({ ...value, weekday: Number(event.target.value) })
          }
        >
          {WEEKDAY_KEYS.map((key, idx) => (
            <option key={key} value={idx}>
              {t(key as never)}
            </option>
          ))}
        </select>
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
        <select
          id={`${idPrefix}-hours`}
          aria-label={t('automations.scheduleEditor.intervalAria')}
          className={selectClass}
          value={value.intervalHours}
          onChange={(event) =>
            onChange({ ...value, intervalHours: Number(event.target.value) })
          }
        >
          {HOUR_INTERVAL_OPTIONS.map((hours) => (
            <option key={hours} value={hours}>
              {t('automations.scheduleEditor.hoursOption', { count: hours })}
            </option>
          ))}
        </select>
      )}

      {value.kind === 'every_minutes' && (
        <select
          id={`${idPrefix}-minutes`}
          aria-label={t('automations.scheduleEditor.intervalAria')}
          className={selectClass}
          value={value.intervalMinutes}
          onChange={(event) =>
            onChange({ ...value, intervalMinutes: Number(event.target.value) })
          }
        >
          {MINUTE_INTERVAL_OPTIONS.map((mins) => (
            <option key={mins} value={mins}>
              {t('automations.scheduleEditor.minutesOption', { count: mins })}
            </option>
          ))}
        </select>
      )}
    </div>
  );
}

export function AutomationTaskRow({
  task,
  isUpdating,
  onToggleEnabled,
  onSaveSchedule,
  onSaveEventSource,
  onDelete,
}: AutomationTaskRowProps) {
  const { t, i18n } = useTranslation('bots');
  const [editing, setEditing] = useState(false);
  const [draftSchedule, setDraftSchedule] = useState<EditableSchedule>(() =>
    parseEditableSchedule(task.scheduleCron)
  );
  const [draftSource, setDraftSource] = useState<EventSourceKind>(
    task.eventSource ?? 'webhook_standard'
  );

  useEffect(() => {
    if (!editing) {
      setDraftSchedule(parseEditableSchedule(task.scheduleCron));
      setDraftSource(task.eventSource ?? 'webhook_standard');
    }
  }, [editing, task.eventSource, task.scheduleCron]);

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
    if (task.triggerKind === 'schedule' && onSaveSchedule) {
      onSaveSchedule(buildCronFromEditableSchedule(draftSchedule));
    } else if (task.triggerKind === 'event' && onSaveEventSource) {
      onSaveEventSource(draftSource);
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
          </div>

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
          {task.triggerKind === 'schedule' ? (
            <ScheduleEditorFields
              idPrefix={`sched-${task.id}`}
              value={draftSchedule}
              onChange={setDraftSchedule}
            />
          ) : (
            <select
              aria-label={t('automations.eventSourceAria')}
              className="raised-control h-7 rounded-md px-2 text-xs text-foreground"
              value={draftSource}
              onChange={(event) =>
                setDraftSource(event.target.value as EventSourceKind)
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
