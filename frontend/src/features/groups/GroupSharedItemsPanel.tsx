import { useMemo, useState } from 'react';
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

import { useGroupSharedItems } from './useGlobalGroups';

const STATUS_FILTERS: Array<{ value: BotItemStatus | 'all'; label: string }> = [
  { value: 'all', label: 'All' },
  { value: 'open', label: 'Open' },
  { value: 'working', label: 'Working' },
  { value: 'needs_you', label: 'Needs You' },
  { value: 'waiting', label: 'Waiting' },
  { value: 'done', label: 'Done' },
];

function renderStatusPill(status: BotItemStatus) {
  switch (status) {
    case 'working':
      return (
        <span className="inline-flex items-center gap-1 rounded-full bg-[hsl(var(--info)/0.14)] px-2 py-0.5 text-2xs font-medium text-foreground">
          <Loader2 className="h-3 w-3 animate-spin" />
          Working
        </span>
      );
    case 'needs_you':
      return (
        <span className="inline-flex items-center gap-1 rounded-full bg-[hsl(var(--warning)/0.18)] px-2 py-0.5 text-2xs font-medium text-[var(--status-warning-text)]">
          <AlertCircle className="h-3 w-3" />
          Needs You
        </span>
      );
    case 'waiting':
      return (
        <span className="inline-flex items-center gap-1 rounded-full bg-[var(--surface-control)] px-2 py-0.5 text-2xs font-medium text-muted-foreground">
          <Clock className="h-3 w-3" />
          Waiting
        </span>
      );
    case 'done':
      return (
        <span className="inline-flex items-center gap-1 rounded-full bg-[hsl(var(--success)/0.14)] px-2 py-0.5 text-2xs font-medium text-[var(--status-success-text)]">
          <CheckCircle2 className="h-3 w-3" />
          Done
        </span>
      );
    case 'dismissed':
      return (
        <span className="inline-flex items-center gap-1 rounded-full bg-[var(--surface-control)] px-2 py-0.5 text-2xs font-medium text-muted-foreground">
          <XCircle className="h-3 w-3" />
          Dismissed
        </span>
      );
    case 'open':
    default:
      return (
        <span className="inline-flex items-center gap-1 rounded-full bg-[var(--surface-control)] px-2 py-0.5 text-2xs font-medium text-foreground">
          <Circle className="h-3 w-3" />
          Open
        </span>
      );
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
  const [statusFilter, setStatusFilter] = useState<BotItemStatus | 'all'>('all');
  const [botFilter, setBotFilter] = useState<string>('all');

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
      aria-label="Shared Group Items"
      className="settings-surface flex flex-col gap-3 rounded-lg p-4"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <Layers className="h-4 w-4 text-muted-foreground" />
          <h3 className="text-sm font-semibold text-foreground">
            Shared Group Items
          </h3>
          <span className="rounded-full bg-[var(--surface-control)] px-2 py-0.5 text-2xs font-medium text-muted-foreground">
            {visibleItems.length}
          </span>
        </div>

        <select
          aria-label="Filter items by member Bot"
          className="raised-control h-7 rounded-md px-2 text-xs text-foreground"
          value={botFilter}
          onChange={(e) => setBotFilter(e.target.value)}
        >
          <option value="all">All member Bots</option>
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
              {filter.label}
            </button>
          );
        })}
      </div>

      {isLoading ? (
        <p className="py-6 text-center text-xs text-muted-foreground">
          Loading shared group items…
        </p>
      ) : visibleItems.length === 0 ? (
        <EmptyState
          size="compact"
          icon={<Layers />}
          title="No shared items yet"
          description="Items created or dispatched by any member Bot inside this Group Space appear here."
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
                    {renderStatusPill(item.status)}
                    <span className="truncate text-sm font-medium text-foreground">
                      {item.title}
                    </span>
                  </div>
                  <div className="flex items-center gap-1.5">
                    <span className="rounded-full bg-[var(--surface-control)] px-2 py-0.5 text-2xs font-medium text-foreground">
                      {botLabel}
                    </span>
                    <span className="rounded-full bg-[var(--surface-control)] px-2 py-0.5 text-2xs font-medium text-muted-foreground">
                      {item.priority}
                    </span>
                  </div>
                </div>

                {item.summary && (
                  <p className="line-clamp-2 text-xs text-muted-foreground">
                    {item.summary}
                  </p>
                )}

                {item.status === 'needs_you' && item.needsYouReason && (
                  <p className="text-xs font-medium text-[var(--status-warning-text)]">
                    Needs You: {item.needsYouReason}
                  </p>
                )}

                <div className="flex flex-wrap items-center gap-3 text-2xs text-muted-foreground">
                  <span>Source: {item.sourceKind}</span>
                  <span className="font-mono">v{item.version}</span>
                  <span>Updated {item.updatedAt}</span>
                </div>
              </div>
            );
          })}
        </div>
      )}
    </section>
  );
}
