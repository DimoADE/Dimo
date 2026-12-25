import { Check } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import type { AgentInstanceOption } from '@/lib/providerInstancesApi';
import { cn } from '@/lib/utils';

const OPTION_ROW_CLASS =
  'flex w-full items-center justify-between gap-2.5 rounded-sm px-2 py-1.5 text-left transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)] disabled:pointer-events-none disabled:opacity-50';

function formatCooldownClock(iso: string | null | undefined): string | null {
  if (!iso) return null;
  const ms = Date.parse(iso);
  if (!Number.isFinite(ms) || ms <= Date.now()) return null;
  const dt = new Date(ms);
  const hh = String(dt.getHours()).padStart(2, '0');
  const mm = String(dt.getMinutes()).padStart(2, '0');
  return `${hh}:${mm}`;
}

export function SessionInstanceChoices({
  options,
  activeInstanceId,
  disabled,
  autoFailoverEnabled,
  onSelectInstance,
  onToggleAutoFailover,
  onAfterSelect,
}: {
  options: AgentInstanceOption[];
  activeInstanceId: string;
  disabled?: boolean;
  autoFailoverEnabled?: boolean;
  onSelectInstance: (instanceId: string) => void;
  onToggleAutoFailover?: (enabled: boolean) => void;
  onAfterSelect: () => void;
}) {
  const { t } = useTranslation(['tasks', 'settings']);
  return (
    <>
      {options.map((option) => {
        const active = option.instanceId === activeInstanceId;
        const cooldownClock = formatCooldownClock(option.rateLimitedUntil);
        return (
          <button
            key={option.instanceId}
            type="button"
            role="menuitem"
            data-testid={`session-settings-instance-option-${option.instanceId}`}
            disabled={disabled}
            onClick={() => {
              onSelectInstance(option.instanceId);
              onAfterSelect();
            }}
            className={cn(OPTION_ROW_CLASS, active && 'bg-accent/55')}
          >
            <span className="flex min-w-0 flex-1 items-center gap-1.5">
              <span
                className={cn(
                  'truncate text-[13px] text-foreground',
                  active && 'font-medium'
                )}
              >
                {option.displayName}
              </span>
              {option.isDefault ? (
                <span className="shrink-0 rounded bg-primary/10 px-1.5 py-0.5 text-[10px] font-medium text-primary">
                  {t('settings:providerInstances.defaultBadge', {
                    defaultValue: '默认',
                  })}
                </span>
              ) : null}
              {cooldownClock ? (
                <span className="shrink-0 rounded bg-amber-500/15 px-1.5 py-0.5 font-mono text-[10px] font-medium tabular-nums text-amber-600 dark:text-amber-400">
                  {t('settings:providerInstances.cooldownBadge', {
                    time: cooldownClock,
                    defaultValue: `限额至 ${cooldownClock}`,
                  })}
                </span>
              ) : null}
            </span>
            {active ? (
              <Check className="h-3.5 w-3.5 shrink-0 text-foreground" />
            ) : null}
          </button>
        );
      })}
      {onToggleAutoFailover ? (
        <div className="mt-1 border-t border-border/60 pt-1">
          <button
            type="button"
            role="menuitemcheckbox"
            aria-checked={Boolean(autoFailoverEnabled)}
            data-testid="session-settings-auto-failover-toggle"
            disabled={disabled}
            onClick={() => onToggleAutoFailover(!autoFailoverEnabled)}
            className={OPTION_ROW_CLASS}
          >
            <span className="truncate text-[12px] text-muted-foreground">
              {t('settings:providerInstances.autoFailoverOnLimit', {
                defaultValue: '限额自动切号',
              })}
            </span>
            <span
              className={cn(
                'shrink-0 rounded px-1.5 py-0.5 text-[10px] font-medium',
                autoFailoverEnabled
                  ? 'bg-emerald-500/15 text-emerald-600 dark:text-emerald-400'
                  : 'bg-muted text-muted-foreground'
              )}
            >
              {autoFailoverEnabled
                ? t('sessionSettings.on')
                : t('sessionSettings.off')}
            </span>
          </button>
        </div>
      ) : null}
    </>
  );
}
