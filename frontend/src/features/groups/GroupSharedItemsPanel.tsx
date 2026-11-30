import { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
  AlertCircle,
  CheckCircle2,
  Circle,
  Clock,
  Layers,
  Loader2,
  XCircle,
} from 'lucide-react';
import type {
  BotItemRecord,
  BotItemStatus,
  BotRecord,
  GroupMembershipV2Record,
} from 'shared/types';

import { EmptyState } from '@/components/ui/empty-state';
import {
  formatLocaleDateTime,
  translateItemPriority,
  translateItemSourceKind,
  translateItemStatus,
} from '@/features/bots/api/botFormatters';

import { useGroupSharedItems } from './useGlobalGroups';

const STATUS_FILTERS: Array<{
  value: BotItemStatus | 'all';
  labelKey: string;
}> = [
  { value: 'all', labelKey: 'items.filters.all' },
  { value: 'open', labelKey: 'items.filters.open' },
  { value: 'working', labelKey: 'items.filters.working' },
  { value: 'needs_you', labelKey: 'items.filters.needsYou' },
  { value: 'waiting', labelKey: 'items.filters.waiting' },
  { value: 'done', labelKey: 'items.filters.done' },
];

function StatusIcon({ status }: { status: BotItemStatus }) {
  switch (status) {
    case 'working':
      return <Loader2 className="h-3 w-3 animate-spin" />;
    case 'needs_you':
      return <AlertCircle className="h-3 w-3" />;
    case 'waiting':
      return <Clock className="h-3 w-3" />;
    case 'done':
      return <CheckCircle2 className="h-3 w-3" />;
    case 'dismissed':
      return <XCircle className="h-3 w-3" />;
    case 'open':
    default:
      return <Circle className="h-3 w-3" />;
  }
}

function statusPillTone(status: BotItemStatus): string {
  switch (status) {
    case 'working':
      return 'bg-[hsl(var(--info)/0.14)] text-foreground';
    case 'needs_you':
      return 'bg-[hsl(var(--warning)/0.18)] text-[var(--status-warning-text)]';
    case 'done':
      return 'bg-[hsl(var(--success)/0.14)] text-[var(--status-success-text)]';
    case 'waiting':
    case 'dismissed':
      return 'bg-[var(--surface-control)] text-muted-foreground';
    case 'open':
    default:
      return 'bg-[var(--surface-control)] text-foreground';
  }
}

export interface GroupSharedItemsPanelProps {
  groupId: string;
  memberships: GroupMembershipV2Record[];
  availableBots: BotRecord[];
  onSelectItem?: (item: BotItemRecord) => void;
}

export function GroupSharedItemsPanel({
  groupId,
  memberships,
  availableBots,
  onSelectItem,
}: GroupSharedItemsPanelProps) {
  const { t, i18n } = useTranslation('bots');
  const [statusFilter, setStatusFilter] = useState<BotItemStatus | 'all'>('all');
  const [botFilter, setBotFilter] = useState<string>('all');

  useEffect(() => {
    setBotFilter('all');
  }, [groupId]);

  const { data: items = [], isLoading } = useGroupSharedItems(
    groupId,
    statusFilter === 'all' ? null : statusFilter
  );

  const botsById = useMemo(() => {
    const map = new Map<string, BotRecord>();
    for (const bot of availableBots) {
      map.set(bot.id, bot);
    }
    return map;
  }, [availableBots]);

  const visibleItems = useMemo(() => {
    if (botFilter === 'all') return items;
    return items.filter((item) => item.botId === botFilter);
  }, [items, botFilter]);

  return (
    <section
      aria-label={t('groups.items.sectionAria')}
      className="settings-surface flex flex-col gap-3 rounded-lg p-4"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <Layers className="h-4 w-4 text-muted-foreground" />
          <h3 className="text-sm font-semibold text-foreground">
            {t('groups.items.title')}
          </h3>
          <span className="rounded-full bg-[var(--surface-control)] px-2 py-0.5 text-2xs font-medium text-muted-foreground">
            {visibleItems.length}
          </span>
        </div>

        <select
          aria-label={t('groups.items.filterByBotAria')}
          className="raised-control h-7 rounded-md px-2 text-xs text-foreground"
          value={botFilter}
          onChange={(e) => setBotFilter(e.target.value)}
        >
          <option value="all">{t('groups.items.allMemberBots')}</option>
          {memberships.map((m) => (
            <option key={m.botId} value={m.botId}>
              {botsById.get(m.botId)?.name ?? m.botId}
            </option>
          ))}
        </select>
      </div>

      <div className="flex flex-wrap items-center gap-1">
        {STATUS_FILTERS.map((filter) => {
          const active = statusFilter === filter.value;
          return (
            <button
              key={filter.value}
              type="button"
              onClick={() => setStatusFilter(filter.value)}
              className={`rounded-full px-2.5 py-1 text-xs font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)] ${
                active
                  ? 'bg-primary text-[var(--primary-control-foreground)]'
                  : 'bg-[var(--surface-control)] text-muted-foreground hover:bg-[var(--surface-control-hover)] hover:text-foreground'
              }`}
            >
              {t(filter.labelKey as never)}
            </button>
          );
        })}
      </div>

      {isLoading ? (
        <p className="py-6 text-center text-xs text-muted-foreground">
          {t('groups.items.loading')}
        </p>
      ) : visibleItems.length === 0 ? (
        <EmptyState
          size="compact"
          icon={<Layers />}
          title={t('groups.items.empty')}
          description={t('groups.items.emptyHint')}
        />
      ) : (
        <div className="flex flex-col gap-1.5">
          {visibleItems.map((item) => {
            const bot = botsById.get(item.botId);
            const botLabel = bot?.name ?? item.botId;

            return (
              <div
                key={item.id}
                role={onSelectItem ? 'button' : undefined}
                tabIndex={onSelectItem ? 0 : undefined}
                onClick={onSelectItem ? () => onSelectItem(item) : undefined}
                onKeyDown={
                  onSelectItem
                    ? (e) => {
                        if (e.key === 'Enter' || e.key === ' ') {
                          e.preventDefault();
                          onSelectItem(item);
                        }
                      }
                    : undefined
                }
                className="flex flex-col gap-1 rounded-md px-2.5 py-2 transition-colors hover:bg-[var(--surface-control-hover)]"
              >
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex min-w-0 flex-wrap items-center gap-1.5">
                    <span
                      className={`inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-2xs font-medium ${statusPillTone(item.status)}`}
                    >
                      <StatusIcon status={item.status} />
                      {translateItemStatus(t, item.status)}
                    </span>
                    <span className="truncate text-sm font-medium text-foreground">
                      {item.title}
                    </span>
                  </div>
                  <div className="flex items-center gap-2 text-2xs text-muted-foreground">
                    <span className="font-medium text-foreground">
                      {botLabel}
                    </span>
                    <span>{translateItemPriority(t, item.priority)}</span>
                  </div>
                </div>

                {item.summary && (
                  <p className="line-clamp-2 text-xs text-muted-foreground">
                    {item.summary}
                  </p>
                )}

                {item.status === 'needs_you' && item.needsYouReason && (
                  <p className="text-xs font-medium text-[var(--status-warning-text)]">
                    {t('groups.items.needsYouPrefix', {
                      reason: item.needsYouReason,
                    })}
                  </p>
                )}

                <div className="flex flex-wrap items-center gap-3 text-2xs text-muted-foreground">
                  <span>
                    {t('groups.items.sourceLabel', {
                      source: translateItemSourceKind(t, item.sourceKind),
                    })}
                  </span>
                  <span className="font-mono">v{item.version}</span>
                  <span>
                    {t('groups.items.updatedLabel', {
                      time: formatLocaleDateTime(item.updatedAt, i18n.language),
                    })}
                  </span>
                </div>
              </div>
            );
          })}
        </div>
      )}
    </section>
  );
}
