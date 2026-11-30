import type { TFunction } from 'i18next';
import type {
  BotItemPriority,
  BotItemStatus,
  BotStatus,
  BotWorkerStatus,
} from 'shared/types';

export interface StatusPresentation {
  labelKey: string;
  badgeClass: string;
  dotClass: string;
}

export const BOT_STATUS_META: Record<BotStatus, StatusPresentation> = {
  active: {
    labelKey: 'botStatus.active',
    badgeClass:
      'bg-[hsl(var(--success)/0.14)] text-[var(--status-success-text)]',
    dotClass: 'bg-[hsl(var(--success))]',
  },
  paused: {
    labelKey: 'botStatus.paused',
    badgeClass:
      'bg-[hsl(var(--warning)/0.14)] text-[var(--status-warning-text)]',
    dotClass: 'bg-[hsl(var(--warning))]',
  },
  archived: {
    labelKey: 'botStatus.archived',
    badgeClass: 'bg-[var(--surface-control)] text-muted-foreground',
    dotClass: 'bg-muted-foreground',
  },
};

export const ITEM_STATUS_META: Record<BotItemStatus, StatusPresentation> = {
  needs_you: {
    labelKey: 'items.status.needs_you',
    badgeClass:
      'bg-[hsl(var(--warning)/0.16)] text-[var(--status-warning-text)]',
    dotClass: 'bg-[hsl(var(--warning))]',
  },
  working: {
    labelKey: 'items.status.working',
    badgeClass: 'bg-[hsl(var(--info)/0.16)] text-[var(--status-info-text)]',
    dotClass: 'bg-[hsl(var(--info))]',
  },
  waiting: {
    labelKey: 'items.status.waiting',
    badgeClass: 'bg-[var(--surface-control)] text-muted-foreground',
    dotClass: 'bg-muted-foreground',
  },
  open: {
    labelKey: 'items.status.open',
    badgeClass: 'bg-[var(--surface-control)] text-foreground',
    dotClass: 'bg-muted-foreground',
  },
  done: {
    labelKey: 'items.status.done',
    badgeClass:
      'bg-[hsl(var(--success)/0.14)] text-[var(--status-success-text)]',
    dotClass: 'bg-[hsl(var(--success))]',
  },
  dismissed: {
    labelKey: 'items.status.dismissed',
    badgeClass: 'bg-[var(--surface-control)] text-muted-foreground',
    dotClass: 'bg-muted-foreground',
  },
};

export const WORKER_STATUS_META: Record<BotWorkerStatus, StatusPresentation> = {
  preparing: {
    labelKey: 'workers.status.preparing',
    badgeClass: 'bg-[hsl(var(--info)/0.14)] text-[var(--status-info-text)]',
    dotClass: 'bg-[hsl(var(--info))]',
  },
  running: {
    labelKey: 'workers.status.running',
    badgeClass: 'bg-[hsl(var(--info)/0.16)] text-[var(--status-info-text)]',
    dotClass: 'bg-[hsl(var(--info))]',
  },
  waiting_for_input: {
    labelKey: 'workers.status.waiting_for_input',
    badgeClass:
      'bg-[hsl(var(--warning)/0.16)] text-[var(--status-warning-text)]',
    dotClass: 'bg-[hsl(var(--warning))]',
  },
  usage_limit_paused: {
    labelKey: 'workers.status.usage_limit_paused',
    badgeClass:
      'bg-[hsl(var(--warning)/0.16)] text-[var(--status-warning-text)]',
    dotClass: 'bg-[hsl(var(--warning))]',
  },
  completed: {
    labelKey: 'workers.status.completed',
    badgeClass:
      'bg-[hsl(var(--success)/0.14)] text-[var(--status-success-text)]',
    dotClass: 'bg-[hsl(var(--success))]',
  },
  failed: {
    labelKey: 'workers.status.failed',
    badgeClass:
      'bg-[hsl(var(--destructive)/0.14)] text-[var(--status-danger-text)]',
    dotClass: 'bg-[hsl(var(--destructive))]',
  },
  cancelled: {
    labelKey: 'workers.status.cancelled',
    badgeClass: 'bg-[var(--surface-control)] text-muted-foreground',
    dotClass: 'bg-muted-foreground',
  },
  handed_over: {
    labelKey: 'workers.status.handed_over',
    badgeClass:
      'bg-[hsl(var(--success)/0.14)] text-[var(--status-success-text)]',
    dotClass: 'bg-[hsl(var(--success))]',
  },
};

export const ITEM_PRIORITY_LABEL_KEYS: Record<BotItemPriority, string> = {
  low: 'items.priority.low',
  normal: 'items.priority.normal',
  high: 'items.priority.high',
  urgent: 'items.priority.urgent',
};

export function isTerminalWorkerStatus(status: BotWorkerStatus): boolean {
  return (
    status === 'completed' ||
    status === 'failed' ||
    status === 'cancelled' ||
    status === 'handed_over'
  );
}

/**
 * Formats an ISO reset timestamp into a deterministic localized countdown string
 * without relying on `setInterval` timers.
 */
export function formatUsageLimitCountdown(
  resetAtIso: string | null | undefined,
  t: TFunction<'bots'>,
  nowMs: number = Date.now()
): string | null {
  if (!resetAtIso) return null;
  const targetMs = Date.parse(resetAtIso);
  if (Number.isNaN(targetMs)) return null;

  const remainingSec = Math.max(0, Math.ceil((targetMs - nowMs) / 1000));
  if (remainingSec === 0) {
    return t('workers.usageLimitedReady');
  }
  const hours = Math.floor(remainingSec / 3600);
  const minutes = Math.floor((remainingSec % 3600) / 60);
  const seconds = remainingSec % 60;

  let duration: string;
  if (hours > 0) {
    duration = `${hours}h ${minutes}m`;
  } else if (minutes > 0) {
    duration = `${minutes}m ${seconds}s`;
  } else {
    duration = `${seconds}s`;
  }

  return t('workers.usageLimitedCountdown', { duration });
}
