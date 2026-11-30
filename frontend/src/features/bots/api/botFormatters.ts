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
