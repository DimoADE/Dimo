import type {
  BotItemPriority,
  BotItemStatus,
  BotStatus,
  BotWorkerStatus,
} from 'shared/types';

export interface StatusPresentation {
  label: string;
  badgeClass: string;
  dotClass: string;
}

export const BOT_STATUS_META: Record<BotStatus, StatusPresentation> = {
  active: {
    label: 'Active',
    badgeClass:
      'bg-[hsl(var(--success)/0.14)] text-[var(--status-success-text)]',
    dotClass: 'bg-[hsl(var(--success))]',
  },
  paused: {
    label: 'Paused',
    badgeClass:
      'bg-[hsl(var(--warning)/0.14)] text-[var(--status-warning-text)]',
    dotClass: 'bg-[hsl(var(--warning))]',
  },
  archived: {
    label: 'Archived',
    badgeClass: 'bg-[var(--surface-control)] text-muted-foreground',
    dotClass: 'bg-muted-foreground',
  },
};

export const ITEM_STATUS_META: Record<BotItemStatus, StatusPresentation> = {
  needs_you: {
    label: 'Needs You',
    badgeClass:
      'bg-[hsl(var(--warning)/0.16)] text-[var(--status-warning-text)]',
    dotClass: 'bg-[hsl(var(--warning))]',
  },
  working: {
    label: 'Working',
    badgeClass: 'bg-[hsl(var(--info)/0.16)] text-[var(--status-info-text)]',
    dotClass: 'bg-[hsl(var(--info))]',
  },
  waiting: {
    label: 'Waiting',
    badgeClass: 'bg-[var(--surface-control)] text-muted-foreground',
    dotClass: 'bg-muted-foreground',
  },
  open: {
    label: 'Open',
    badgeClass: 'bg-[var(--surface-control)] text-foreground',
    dotClass: 'bg-muted-foreground',
  },
  done: {
    label: 'Done',
    badgeClass:
      'bg-[hsl(var(--success)/0.14)] text-[var(--status-success-text)]',
    dotClass: 'bg-[hsl(var(--success))]',
  },
  dismissed: {
    label: 'Dismissed',
    badgeClass: 'bg-[var(--surface-control)] text-muted-foreground',
    dotClass: 'bg-muted-foreground',
  },
};

export const WORKER_STATUS_META: Record<BotWorkerStatus, StatusPresentation> = {
  preparing: {
    label: 'Preparing',
    badgeClass: 'bg-[hsl(var(--info)/0.14)] text-[var(--status-info-text)]',
    dotClass: 'bg-[hsl(var(--info))]',
  },
  running: {
    label: 'Running',
    badgeClass: 'bg-[hsl(var(--info)/0.16)] text-[var(--status-info-text)]',
    dotClass: 'bg-[hsl(var(--info))]',
  },
  waiting_for_input: {
    label: 'Waiting Input',
    badgeClass:
      'bg-[hsl(var(--warning)/0.16)] text-[var(--status-warning-text)]',
    dotClass: 'bg-[hsl(var(--warning))]',
  },
  usage_limit_paused: {
    label: 'Usage Limit Paused',
    badgeClass:
      'bg-[hsl(var(--warning)/0.16)] text-[var(--status-warning-text)]',
    dotClass: 'bg-[hsl(var(--warning))]',
  },
  completed: {
    label: 'Completed',
    badgeClass:
      'bg-[hsl(var(--success)/0.14)] text-[var(--status-success-text)]',
    dotClass: 'bg-[hsl(var(--success))]',
  },
  failed: {
    label: 'Failed',
    badgeClass:
      'bg-[hsl(var(--destructive)/0.14)] text-[var(--status-danger-text)]',
    dotClass: 'bg-[hsl(var(--destructive))]',
  },
  cancelled: {
    label: 'Cancelled',
    badgeClass: 'bg-[var(--surface-control)] text-muted-foreground',
    dotClass: 'bg-muted-foreground',
  },
  handed_over: {
    label: 'Handed Over',
    badgeClass:
      'bg-[hsl(var(--success)/0.14)] text-[var(--status-success-text)]',
    dotClass: 'bg-[hsl(var(--success))]',
  },
};

export const ITEM_PRIORITY_LABELS: Record<BotItemPriority, string> = {
  low: 'Low',
  normal: 'Normal',
  high: 'High',
  urgent: 'Urgent',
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
 * Formats an ISO reset timestamp into a deterministic countdown string
 * without relying on `setInterval` timers.
 */
export function formatUsageLimitCountdown(
  resetAtIso: string | null | undefined,
  nowMs: number = Date.now()
): string | null {
  if (!resetAtIso) return null;
  const targetMs = Date.parse(resetAtIso);
  if (Number.isNaN(targetMs)) return null;

  const remainingSec = Math.max(0, Math.ceil((targetMs - nowMs) / 1000));
  if (remainingSec === 0) {
    return 'Resuming soon';
  }
  const hours = Math.floor(remainingSec / 3600);
  const minutes = Math.floor((remainingSec % 3600) / 60);
  const seconds = remainingSec % 60;

  if (hours > 0) {
    return `Resumes in ${hours}h ${minutes}m`;
  }
  if (minutes > 0) {
    return `Resumes in ${minutes}m ${seconds}s`;
  }
  return `Resumes in ${seconds}s`;
}
