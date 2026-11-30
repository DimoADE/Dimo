import { useEffect, useMemo, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { Plus } from 'lucide-react';
import type { BotItemRecord, BotItemStatus, BotWorkerRunRecord } from 'shared/types';
import { Button } from '@/components/ui/button';
import { cn } from '@/lib/utils';
import { useBotItemsQuery, useBotTopologyQuery, useCancelWorkerMutation, useHandOverWorkerMutation, type WorkerHandOverResult } from '../api';
import { BotItemRow } from './BotItemRow';
import { CreateItemDialog } from './CreateItemDialog';
import { DispatchWorkerDialog } from './DispatchWorkerDialog';
import { WorkerInspectorDrawer } from './WorkerInspectorDrawer';

export type BotItemsStatusFilter =
  | 'all'
  | 'needs_you'
  | 'working'
  | 'waiting'
  | 'open'
  | 'done';

const STATUS_FILTERS: ReadonlyArray<{
  id: BotItemsStatusFilter;
  labelKey: string;
}> = [
  { id: 'all', labelKey: 'items.filters.all' },
  { id: 'needs_you', labelKey: 'items.filters.needsYou' },
  { id: 'working', labelKey: 'items.filters.working' },
  { id: 'waiting', labelKey: 'items.filters.waiting' },
  { id: 'open', labelKey: 'items.filters.open' },
  { id: 'done', labelKey: 'items.filters.done' },
];

export interface BotItemsWorkersTabProps {
  botId: string;
  botName?: string;
  initialFilter?: BotItemsStatusFilter;
  nowMs?: number;
  onOpenConversation?: (
    conversationId: string,
    targetEnvironmentId: string | null
  ) => void;
  renderConversationTimeline?: (
    conversationId: string,
    targetEnvironmentId: string | null
  ) => ReactNode;
  onWorkerHandedOver?: (result: WorkerHandOverResult) => void;
}

export function BotItemsWorkersTab({
  botId,
  botName,
  initialFilter = 'all',
  nowMs,
  onOpenConversation,
  renderConversationTimeline,
  onWorkerHandedOver,
}: BotItemsWorkersTabProps) {
  const { t } = useTranslation('bots');
  const [statusFilter, setStatusFilter] =
    useState<BotItemsStatusFilter>(initialFilter);
  const [expandedIds, setExpandedIds] = useState<Record<string, boolean>>({});
  const [selectedWorkerId, setSelectedWorkerId] = useState<string | null>(null);
  const [focusSteer, setFocusSteer] = useState(false);
  const [pendingWorkerId, setPendingWorkerId] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [createOpen, setCreateOpen] = useState(false);
  const [dispatchTargetItem, setDispatchTargetItem] =
    useState<BotItemRecord | null>(null);

  useEffect(() => {
    setSelectedWorkerId(null);
    setActionError(null);
    setDispatchTargetItem(null);
  }, [botId]);

  const itemsQuery = useBotItemsQuery(botId);
  const topologyQuery = useBotTopologyQuery();
  const cancelMutation = useCancelWorkerMutation();
  const handOverMutation = useHandOverWorkerMutation();

  const entries = useMemo(() => itemsQuery.data ?? [], [itemsQuery.data]);

  const countsByStatus = useMemo(() => {
    const counts: Record<BotItemsStatusFilter, number> = {
      all: entries.length,
      needs_you: 0,
      working: 0,
      waiting: 0,
      open: 0,
      done: 0,
    };
    for (const { item } of entries) {
      if (item.status in counts) {
        counts[item.status as Exclude<BotItemStatus, 'dismissed'>] += 1;
      }
    }
    return counts;
  }, [entries]);

  const filteredEntries = useMemo(() => {
    if (statusFilter === 'all') return entries;
    return entries.filter(({ item }) => item.status === statusFilter);
  }, [entries, statusFilter]);

  const selectedWorker = useMemo<BotWorkerRunRecord | null>(() => {
    if (!selectedWorkerId) return null;
    for (const entry of entries) {
      const match = entry.workers.find((w) => w.id === selectedWorkerId);
      if (match) return match;
    }
    return null;
  }, [entries, selectedWorkerId]);

  const isExpanded = (itemId: string, status: BotItemStatus) => {
    if (itemId in expandedIds) {
      return expandedIds[itemId];
    }
    return status === 'needs_you' || status === 'working';
  };

  const handleToggleExpand = (itemId: string) => {
    setExpandedIds((prev) => {
      const entry = entries.find((e) => e.item.id === itemId);
      const current =
        itemId in prev
          ? prev[itemId]
          : entry?.item.status === 'needs_you' ||
            entry?.item.status === 'working';
      return { ...prev, [itemId]: !current };
    });
  };

  const handleInspectWorker = (worker: BotWorkerRunRecord) => {
    setSelectedWorkerId(worker.id);
    setFocusSteer(false);
  };

  const handleSteerWorker = (worker: BotWorkerRunRecord) => {
    setSelectedWorkerId(worker.id);
    setFocusSteer(true);
  };

  const handleCancelWorker = async (worker: BotWorkerRunRecord) => {
    setActionError(null);
    setPendingWorkerId(worker.id);
    try {
      await cancelMutation.mutateAsync({ workerRunId: worker.id });
    } catch (error) {
      setActionError(error instanceof Error ? error.message : t('workers.inspector.cancelError'));
    } finally {
      setPendingWorkerId(null);
    }
  };

  const handleHandOverWorker = async (worker: BotWorkerRunRecord) => {
    setActionError(null);
    setPendingWorkerId(worker.id);
    try {
      const result = await handOverMutation.mutateAsync(worker.id);
      onWorkerHandedOver?.(result);
    } catch (error) {
      setActionError(error instanceof Error ? error.message : t('workers.inspector.handOverError'));
    } finally {
      setPendingWorkerId(null);
    }
  };

  return (
    <div className="flex h-full min-h-0 flex-col bg-[var(--surface-content)]">
      <div className="flex flex-wrap items-center justify-between gap-2 bg-[var(--surface-panel-subtle)] px-4 py-2">
        <div
          role="tablist"
          aria-label={t('items.filterAria')}
          className="flex flex-wrap items-center gap-1.5"
        >
          {STATUS_FILTERS.map((filter) => {
            const active = statusFilter === filter.id;
            const count = countsByStatus[filter.id];
            return (
              <button
                key={filter.id}
                type="button"
                role="tab"
                aria-selected={active}
                onClick={() => setStatusFilter(filter.id)}
                className={cn(
                  'inline-flex h-7 items-center gap-1.5 rounded-full px-2.5 text-xs font-medium transition-colors duration-[120ms]',
                  active
                    ? 'bg-primary text-[var(--primary-control-foreground)]'
                    : 'bg-[var(--surface-control)] text-muted-foreground hover:bg-[var(--surface-control-hover)] hover:text-foreground'
                )}
              >
                <span>{t(filter.labelKey as never)}</span>
                <span
                  className={cn(
                    'rounded-full px-1.5 text-2xs leading-4',
                    active
                      ? 'bg-[var(--surface-control)] text-foreground'
                      : 'bg-[var(--surface-content)] text-foreground'
                  )}
                >
                  {count}
                </span>
              </button>
            );
          })}
        </div>

        <Button
          type="button"
          variant="secondary"
          size="xs"
          data-testid="bot-items-new-button"
          onClick={() => setCreateOpen(true)}
        >
          <Plus className="h-3.5 w-3.5" aria-hidden="true" />
          {t('items.newItem')}
        </Button>
      </div>

      {actionError && (
        <div
          role="alert"
          className="border-b border-[var(--border-subtle)] bg-[hsl(var(--destructive)/0.12)] px-4 py-2 text-xs text-[var(--status-danger-text)]"
        >
          {actionError}
        </div>
      )}

      <div className="flex min-h-0 flex-1 overflow-hidden">
        <div className="flex-1 overflow-y-auto p-4 space-y-2.5">
          {itemsQuery.isLoading ? (
            <div className="text-xs text-muted-foreground">
              {t('items.loading')}
            </div>
          ) : filteredEntries.length === 0 ? (
            <div className="settings-surface rounded-lg border border-[var(--border-subtle)] p-6 text-center text-xs text-muted-foreground">
              {entries.length === 0
                ? t('items.emptyAllHint')
                : t('items.emptyFiltered')}
            </div>
          ) : (
            filteredEntries.map(({ item, workers }) => (
              <BotItemRow
                key={item.id}
                item={item}
                workers={workers}
                topology={topologyQuery.data}
                expanded={isExpanded(item.id, item.status)}
                selectedWorkerId={selectedWorkerId}
                pendingWorkerId={pendingWorkerId}
                nowMs={nowMs}
                onToggleExpand={handleToggleExpand}
                onInspectWorker={handleInspectWorker}
                onSteerWorker={handleSteerWorker}
                onCancelWorker={(w) => void handleCancelWorker(w)}
                onHandOverWorker={(w) => void handleHandOverWorker(w)}
                onDispatchWorker={(target) => setDispatchTargetItem(target)}
              />
            ))
          )}
        </div>

        {selectedWorker && (
          <div className="w-[420px] max-w-[50%] shrink-0 min-h-0">
            <WorkerInspectorDrawer
              worker={selectedWorker}
              focusSteer={focusSteer}
              onClose={() => setSelectedWorkerId(null)}
              onOpenConversation={onOpenConversation}
              renderConversationTimeline={renderConversationTimeline}
              onHandedOver={onWorkerHandedOver}
            />
          </div>
        )}
      </div>

      <CreateItemDialog
        open={createOpen}
        botId={botId}
        botName={botName}
        onClose={() => setCreateOpen(false)}
      />

      <DispatchWorkerDialog
        open={Boolean(dispatchTargetItem)}
        item={dispatchTargetItem}
        topology={topologyQuery.data}
        onClose={() => setDispatchTargetItem(null)}
      />
    </div>
  );
}
