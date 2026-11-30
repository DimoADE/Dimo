import { useEffect, useState } from 'react';
import {
  AlertTriangle,
  Clock,
  Eye,
  ShieldCheck,
  Sparkles,
} from 'lucide-react';
import type { BotAutomationRecord } from 'shared/types';

import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Switch } from '@/components/ui/switch';

import {
  BUILTIN_LOOK_AROUND_ID,
  CRON_SCHEDULE_PRESETS,
  LIGHTWEIGHT_MODEL_PRESETS,
} from './useBotAutomations';

export interface BuiltinAutomationCardProps {
  automation: BotAutomationRecord;
  variant: 'memory-tidy-up' | 'look-around';
  isUpdating: boolean;
  onToggleEnabled: (nextEnabled: boolean) => void;
  onSaveSettings: (patch: { schedule: string | null; modelId: string | null }) => void;
}

export function BuiltinAutomationCard({
  automation,
  variant,
  isUpdating,
  onToggleEnabled,
  onSaveSettings,
}: BuiltinAutomationCardProps) {
  const [schedule, setSchedule] = useState(automation.schedule ?? '');
  const [modelId, setModelId] = useState(automation.modelId ?? '');

  useEffect(() => {
    setSchedule(automation.schedule ?? '');
    setModelId(automation.modelId ?? '');
  }, [automation.schedule, automation.modelId]);

  const isDirty =
    schedule.trim() !== (automation.schedule ?? '') ||
    modelId !== (automation.modelId ?? '');

  const isLookAround = variant === 'look-around';
  const failures = automation.consecutiveFailures;
  const isAutoPaused = isLookAround && failures >= 3;

  const modelOptions = LIGHTWEIGHT_MODEL_PRESETS.some(
    (preset) => preset.value === modelId
  )
    ? LIGHTWEIGHT_MODEL_PRESETS
    : [
        ...LIGHTWEIGHT_MODEL_PRESETS,
        ...(modelId ? [{ value: modelId, label: `${modelId} (custom)` }] : []),
      ];

  return (
    <article
      data-automation-id={automation.id}
      className="settings-surface flex flex-col gap-3 rounded-lg p-4"
    >
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0 space-y-1">
          <div className="flex flex-wrap items-center gap-2">
            {isLookAround ? (
              <Eye className="h-4 w-4 text-muted-foreground" />
            ) : (
              <Sparkles className="h-4 w-4 text-muted-foreground" />
            )}
            <h3 className="text-sm font-semibold text-foreground">
              {automation.name}
            </h3>
            <span className="rounded-full bg-[var(--surface-control)] px-2 py-0.5 font-mono text-2xs font-medium text-muted-foreground">
              {automation.id}
            </span>
            {isLookAround ? (
              <span className="inline-flex items-center gap-1 rounded-full bg-[hsl(var(--info)/0.14)] px-2 py-0.5 text-2xs font-medium text-foreground">
                <ShieldCheck className="h-3 w-3" />
                Read-only
              </span>
            ) : (
              <span className="inline-flex items-center gap-1 rounded-full bg-[hsl(var(--success)/0.14)] px-2 py-0.5 text-2xs font-medium text-[var(--status-success-text)]">
                Default ON
              </span>
            )}
          </div>

          <p className="text-xs text-muted-foreground">
            {isLookAround
              ? 'Read-only background inspection that emits deduplicated Suggestion items. Auto-pauses after 3 consecutive failures.'
              : 'Tool-free nightly consolidation of MEMORY.md with Re-add Guard, 25% loss ceiling, and 30-run undo snapshots.'}
          </p>
        </div>

        <div className="flex shrink-0 items-center gap-2">
          <span className="text-xs text-muted-foreground">
            {automation.enabled ? 'On' : 'Off'}
          </span>
          <Switch
            aria-label={`Toggle ${automation.name}`}
            checked={automation.enabled}
            disabled={isUpdating}
            onCheckedChange={onToggleEnabled}
          />
        </div>
      </div>

      {isLookAround && (
        <div
          data-testid={`${BUILTIN_LOOK_AROUND_ID}-failures`}
          className={`flex items-center justify-between gap-2 rounded-md px-2.5 py-1.5 text-xs ${
            isAutoPaused
              ? 'bg-[var(--color-error-muted)] text-[var(--status-danger-text)]'
              : failures > 0
                ? 'bg-[hsl(var(--warning)/0.16)] text-[var(--status-warning-text)]'
                : 'bg-[var(--surface-control)] text-muted-foreground'
          }`}
        >
          <span className="inline-flex items-center gap-1.5 font-medium">
            <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
            {isAutoPaused
              ? `Auto-paused after ${failures} consecutive failures`
              : failures > 0
                ? `${failures} / 3 consecutive failures before auto-pause`
                : '0 consecutive failures · Healthy'}
          </span>
          <span className="font-mono text-2xs">{failures}/3</span>
        </div>
      )}

      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <div className="flex flex-col gap-1.5">
          <Label htmlFor={`cron-${variant}`}>Cron Schedule</Label>
          <Input
            id={`cron-${variant}`}
            list={`cron-presets-${variant}`}
            className="font-mono"
            value={schedule}
            onChange={(e) => setSchedule(e.target.value)}
            placeholder="0 3 * * *"
          />
          <datalist id={`cron-presets-${variant}`}>
            {CRON_SCHEDULE_PRESETS.map((preset) => (
              <option key={preset.value} value={preset.value}>
                {preset.label}
              </option>
            ))}
          </datalist>
        </div>

        <div className="flex flex-col gap-1.5">
          <Label htmlFor={`model-${variant}`}>Lightweight Model</Label>
          <select
            id={`model-${variant}`}
            className="raised-control h-8 w-full rounded-md px-2.5 text-sm text-foreground"
            value={modelId}
            onChange={(e) => setModelId(e.target.value)}
          >
            {modelOptions.map((opt) => (
              <option key={opt.value || 'default'} value={opt.value}>
                {opt.label}
              </option>
            ))}
          </select>
        </div>
      </div>

      <div className="flex flex-wrap items-center justify-between gap-2 pt-0.5">
        <div className="flex flex-wrap items-center gap-3 text-xs text-muted-foreground">
          <span className="inline-flex items-center gap-1">
            <Clock className="h-3 w-3" />
            Last run: {automation.lastRunAt ?? 'Never'}
          </span>
          {automation.nextRunAt && (
            <span>Next: {automation.nextRunAt}</span>
          )}
        </div>

        <Button
          variant="secondary"
          size="xs"
          disabled={!isDirty || isUpdating}
          onClick={() =>
            onSaveSettings({
              schedule: schedule.trim() || null,
              modelId: modelId || null,
            })
          }
        >
          Save Schedule & Model
        </Button>
      </div>
    </article>
  );
}
