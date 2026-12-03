import type { TFunction } from 'i18next';
import type {
  BotItemPriority,
  BotItemSourceKind,
  BotItemStatus,
  BotStatus,
  BotWorkerStatus,
  ConnectorAccountStatus,
  ConnectorAuthKind,
  ConnectorBindingKind,
  GroupGovernanceMode,
  GroupMemberRole,
  WhoCanAskPolicy,
} from 'shared/types';

export function formatLocaleDateTime(
  iso: string | null | undefined,
  language: string,
  fallback = ''
): string {
  if (!iso) return fallback;
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) {
    return iso;
  }
  try {
    return new Intl.DateTimeFormat(language || undefined, {
      year: 'numeric',
      month: 'short',
      day: 'numeric',
      hour: '2-digit',
      minute: '2-digit',
    }).format(date);
  } catch {
    return date.toLocaleString();
  }
}

export function formatCompactRelativeTime(
  iso: string | null | undefined,
  t: (
    key:
      | 'sidebar.relativeTime.now'
      | 'sidebar.relativeTime.minutes'
      | 'sidebar.relativeTime.hours'
      | 'sidebar.relativeTime.days'
      | 'sidebar.relativeTime.months'
      | 'sidebar.relativeTime.years',
    options?: { count?: number; defaultValue?: string }
  ) => string
): string {
  if (!iso) return '';
  const ts = Date.parse(iso);
  if (!Number.isFinite(ts)) return '';
  const diffSec = Math.max(0, Math.floor((Date.now() - ts) / 1000));
  if (diffSec < 60) {
    return t('sidebar.relativeTime.now', { defaultValue: 'now' });
  }
  const diffMin = Math.floor(diffSec / 60);
  if (diffMin < 60) {
    return t('sidebar.relativeTime.minutes', {
      count: diffMin,
      defaultValue: `${diffMin}m`,
    });
  }
  const diffHour = Math.floor(diffMin / 60);
  if (diffHour < 24) {
    return t('sidebar.relativeTime.hours', {
      count: diffHour,
      defaultValue: `${diffHour}h`,
    });
  }
  const diffDay = Math.floor(diffHour / 24);
  if (diffDay < 30) {
    return t('sidebar.relativeTime.days', {
      count: diffDay,
      defaultValue: `${diffDay}d`,
    });
  }
  if (diffDay < 365) {
    const diffMonth = Math.max(1, Math.floor(diffDay / 30));
    return t('sidebar.relativeTime.months', {
      count: diffMonth,
      defaultValue: `${diffMonth}mo`,
    });
  }
  const diffYear = Math.max(1, Math.floor(diffDay / 365));
  return t('sidebar.relativeTime.years', {
    count: diffYear,
    defaultValue: `${diffYear}y`,
  });
}

export function translateBotStatus(
  t: TFunction<'bots'>,
  status: BotStatus | string
): string {
  return t(`botStatus.${status}` as never, { defaultValue: status });
}

export function translateItemStatus(
  t: TFunction<'bots'>,
  status: BotItemStatus | string
): string {
  return t(`items.status.${status}` as never, { defaultValue: status });
}

export function translateItemPriority(
  t: TFunction<'bots'>,
  priority: BotItemPriority | string
): string {
  return t(`items.priority.${priority}` as never, { defaultValue: priority });
}

export function translateItemSourceKind(
  t: TFunction<'bots'>,
  sourceKind: BotItemSourceKind | string
): string {
  return t(`items.sourceKind.${sourceKind}` as never, {
    defaultValue: sourceKind,
  });
}

export function translateWorkerStatus(
  t: TFunction<'bots'>,
  status: BotWorkerStatus | string
): string {
  return t(`workers.status.${status}` as never, { defaultValue: status });
}

export function translateConnectorKind(
  t: TFunction<'bots'>,
  kind: ConnectorBindingKind | string
): string {
  return t(`connectors.kind.${kind}` as never, { defaultValue: kind });
}

export function translateAccountStatus(
  t: TFunction<'bots'>,
  status: ConnectorAccountStatus | string
): string {
  return t(`connectors.vault.status.${status}` as never, {
    defaultValue: status,
  });
}

export function translateAuthKind(
  t: TFunction<'bots'>,
  authKind: ConnectorAuthKind | string
): string {
  return t(`connectors.vault.authKind.${authKind}` as never, {
    defaultValue: authKind,
  });
}

export function translateWhoCanAsk(
  t: TFunction<'bots'>,
  policy: WhoCanAskPolicy | string
): string {
  return t(`connectors.whoCanAsk.${policy}.label` as never, {
    defaultValue: policy,
  });
}

export function translateGroupStatus(
  t: TFunction<'bots'>,
  status: BotStatus | string
): string {
  return t(`groups.status.${status}` as never, { defaultValue: status });
}

export function translateGroupGovernanceShort(
  t: TFunction<'bots'>,
  mode: GroupGovernanceMode | string
): string {
  return t(`groups.governance.${mode}.short` as never, { defaultValue: mode });
}

export function translateGroupMemberRole(
  t: TFunction<'bots'>,
  role: GroupMemberRole | string
): string {
  return t(`groups.members.role.${role}` as never, { defaultValue: role });
}
