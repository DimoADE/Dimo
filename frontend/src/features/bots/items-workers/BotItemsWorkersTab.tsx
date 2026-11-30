import { useMemo, useState, type ReactNode } from 'react';
import type { BotItemStatus, BotWorkerRunRecord } from 'shared/types';
import { cn } from '@/lib/utils';
import {
  useBotItemsQuery,
  useBotTopologyQuery,
  useCancelWorkerMutation,
  useHandOverWorkerMutation,
  type WorkerHandOverResult,
} from '../api';

import { BotItemRow } from './BotItemRow';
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
  label: string;
}> = [
  { id: 'all', label: 'All' },
  { id: 'needs_you', label: 'Needs You' },
  { id: 'working', label: 'Working' },
  { id: 'waiting', label: 'Waiting' },
  { id: 'open', label: 'Open' },
  { id: 'done', label: 'Done' },
];

export interface BotItemsWorkersTabProps {
  botId: string;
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
  initialFilter = 'all',
  nowMs,
  onOpenConversation,
  renderConversationTimeline,
  onWorkerHandedOver,
}: BotItemsWorkersTabProps) {
  const [statusFilter, setStatusFilter] =
    useState<BotItemsStatusFilter>(initialFilter);
  const [expandedIds, setExpandedIds] = useState<Record<string, boolean>>({});
  const [selectedWorkerId, setSelectedWorkerId] = useState<string | null>(null);
  const [focusSteer, setFocusSteer] = useState(false);
  const [pendingWorkerId, setPendingWorkerId] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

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
      setActionError(
        error instanceof Error ? error.message : 'Failed to cancel worker.'
      );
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
      setActionError(
        error instanceof Error ? error.message : 'Failed to hand over worker.'
      );
    } finally {
      setPendingWorkerId(null);
    }
  };

  return (
    <div className="flex h-full min-h-0 flex-col bg-[var(--surface-content)]">
      <div
        role="tablist"
        aria-label="Filter items by status"
        className="flex flex-wrap items-center gap-1.5 border-b border-[var(--border-subtle)] bg-[var(--surface-topbar)] px-4 py-2"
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
              <span>{filter.label}</span>
              <span
                className={cn(
                  'rounded-full px-1.5 text-[10px] leading-4',
                  active
                    ? 'bg-[var(--surface-control)]'
                    : 'bg-[var(--surface-content)] text-foreground'
                )}
              >
                {count}
              </span>
            </button>
          );
        })}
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
              Loading items and workers...
            </div>
          ) : filteredEntries.length === 0 ? (
            <div className="settings-surface rounded-lg border border-[var(--border-subtle)] p-6 text-center text-xs text-muted-foreground">
              No items in this view.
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
    </div>
  );
}
