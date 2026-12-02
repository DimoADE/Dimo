import { useEffect, useMemo, useState, type FormEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { useQueryClient } from '@tanstack/react-query';
import {
  AlertCircle,
  CheckCircle2,
  Circle,
  Clock,
  Layers,
  Loader2,
  Plus,
  XCircle,
} from 'lucide-react';
import type {
  BotItemRecord,
  BotItemStatus,
  BotRecord,
  GroupMembershipV2Record,
} from 'shared/types';

import {
  AstryxSelect,
  type AstryxSelectOption,
} from '@/components/ui/astryx-select';
import { Button } from '@/components/ui/button';
import { EmptyState } from '@/components/ui/empty-state';
import { Input } from '@/components/ui/input';
import {
  formatLocaleDateTime,
  translateItemPriority,
  translateItemSourceKind,
  translateItemStatus,
} from '@/features/bots/api/botFormatters';
import { useCreateBotItemMutation } from '@/features/bots/api';
import { NeedsYouResolutionCard } from '@/features/bots/items-workers/NeedsYouResolutionCard';

import { globalGroupsQueryKeys, useGroupSharedItems } from './useGlobalGroups';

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
  const queryClient = useQueryClient();
  const createItemMutation = useCreateBotItemMutation();
  const [statusFilter, setStatusFilter] = useState<BotItemStatus | 'all'>(
    'all'
  );
  const [botFilter, setBotFilter] = useState<string>('all');
  const [showCreateForm, setShowCreateForm] = useState(false);
  const [newTitle, setNewTitle] = useState('');
  const [newSummary, setNewSummary] = useState('');
  const [newBotId, setNewBotId] = useState('');
  const [createError, setCreateError] = useState<string | null>(null);

  useEffect(() => {
    setBotFilter('all');
    setShowCreateForm(false);
    setNewTitle('');
    setNewSummary('');
    setNewBotId(memberships[0]?.botId ?? '');
    setCreateError(null);
  }, [groupId, memberships]);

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

  const memberBotOptions = useMemo<AstryxSelectOption[]>(
    () =>
      memberships.map((m) => ({
        value: m.botId,
        label: botsById.get(m.botId)?.name ?? m.botId,
      })),
    [botsById, memberships]
  );

  const botFilterOptions = useMemo<AstryxSelectOption[]>(
    () => [
      { value: 'all', label: t('groups.items.allMemberBots') },
      ...memberBotOptions,
    ],
    [memberBotOptions, t]
  );

  const groupItemsQueryPrefix = useMemo(
    () => globalGroupsQueryKeys.items(groupId).slice(0, 3),
    [groupId]
  );

  const visibleItems = useMemo(() => {
    if (botFilter === 'all') return items;
    return items.filter((item) => item.botId === botFilter);
  }, [items, botFilter]);

  const handleCreateItem = async (event: FormEvent) => {
    event.preventDefault();
    const trimmedTitle = newTitle.trim();
    const targetBotId = newBotId || memberships[0]?.botId || '';
    if (!trimmedTitle || !targetBotId) return;
    setCreateError(null);
    try {
      await createItemMutation.mutateAsync({
        botId: targetBotId,
        groupId,
        parentItemId: null,
        title: trimmedTitle,
        summary: newSummary.trim(),
        status: 'open',
        priority: 'normal',
        sourceKind: 'user',
        sourceRef: null,
        needsYouReason: null,
        needsYouPayload: null,
        waitingUntil: null,
        waitingEventTopic: null,
      });
      await queryClient.invalidateQueries({
        queryKey: groupItemsQueryPrefix,
      });
      setNewTitle('');
      setNewSummary('');
      setShowCreateForm(false);
    } catch (err) {
      setCreateError(
        err instanceof Error ? err.message : t('items.createError', { defaultValue: 'Failed to create item.' })
      );
    }
  };

  return (
    <section
      aria-label={t('groups.items.sectionAria')}
      className="settings-surface flex flex-col gap-3 rounded-lg p-4"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <Layers className="h-3.5 w-3.5 text-muted-foreground" />
          <h3 className="text-xs font-semibold text-foreground">
            {t('groups.items.title')}
          </h3>
          <span className="font-mono text-2xs tabular-nums text-muted-foreground">
            {visibleItems.length}
          </span>
        </div>

        <div className="flex items-center gap-2">
          <AstryxSelect
            size="compact"
            ariaLabel={t('groups.items.filterByBotAria')}
            className="w-auto min-w-[140px]"
            value={botFilter}
            options={botFilterOptions}
            onChange={setBotFilter}
          />
          {memberships.length > 0 && (
            <Button
              type="button"
              variant="secondary"
              size="xs"
              data-testid="group-shared-item-new-btn"
              onClick={() => setShowCreateForm((open) => !open)}
            >
              <Plus className="h-3.5 w-3.5" aria-hidden="true" />
              {t('groups.items.newItem', { defaultValue: 'New Item' })}
            </Button>
          )}
        </div>
      </div>

      {showCreateForm && memberships.length > 0 && (
        <form
          onSubmit={(e) => void handleCreateItem(e)}
          className="flex flex-col gap-2 rounded-md border border-[var(--border-subtle)] bg-[var(--surface-control)] p-3"
          data-testid="group-shared-item-create-form"
        >
          <div className="flex flex-wrap gap-2">
            <Input
              value={newTitle}
              onChange={(e) => setNewTitle(e.target.value)}
              placeholder={t('groups.items.newTitlePlaceholder', {
                defaultValue: 'Item title...',
              })}
              className="h-7 min-w-[180px] flex-1 px-2 text-xs"
              autoFocus
            />
            <AstryxSelect
              size="compact"
              ariaLabel={t('groups.items.assigneeBotAria', {
                defaultValue: 'Owner Bot',
              })}
              className="w-auto min-w-[140px]"
              value={newBotId || memberships[0]?.botId || ''}
              options={memberBotOptions}
              onChange={setNewBotId}
            />
          </div>
          <Input
            value={newSummary}
            onChange={(e) => setNewSummary(e.target.value)}
            placeholder={t('groups.items.newSummaryPlaceholder', {
              defaultValue: 'Optional summary or acceptance criteria...',
            })}
            className="h-7 px-2 text-xs"
          />
          {createError && (
            <p role="alert" className="text-xs text-[var(--status-danger-text)]">
              {createError}
            </p>
          )}
          <div className="flex justify-end gap-1.5">
            <Button
              type="button"
              variant="ghost"
              size="xs"
              onClick={() => setShowCreateForm(false)}
            >
              {t('common.cancel')}
            </Button>
            <Button
              type="submit"
              variant="primary"
              size="xs"
              disabled={!newTitle.trim() || createItemMutation.isPending}
            >
              {t('common.create', { defaultValue: 'Create' })}
            </Button>
          </div>
        </form>
      )}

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
        <div className="divide-y divide-[var(--border-subtle)]">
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
                className="flex flex-col gap-1 px-2 py-2.5 transition-colors hover:bg-[var(--surface-control-hover)]"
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

                {item.status === 'needs_you' && (
                  <div
                    className="mt-1"
                    onClick={(e) => e.stopPropagation()}
                    onKeyDown={(e) => e.stopPropagation()}
                  >
                    <NeedsYouResolutionCard
                      item={item}
                      onResolved={() => {
                        void queryClient.invalidateQueries({
                          queryKey: groupItemsQueryPrefix,
                        });
                      }}
                    />
                  </div>
                )}

                <div className="flex flex-wrap items-center gap-3 text-2xs tabular-nums text-muted-foreground">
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
