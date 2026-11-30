import { useTranslation } from 'react-i18next';
import { ChevronDown, ChevronRight, Layers, Play } from 'lucide-react';
import type {
  BotItemRecord,
  BotWorkerRunRecord,
  WorkspaceTopologySnapshot,
} from 'shared/types';
import { Button } from '@/components/ui/button';
import { cn } from '@/lib/utils';

import { translateItemSourceKind } from '../api';
import { NeedsYouResolutionCard } from './NeedsYouResolutionCard';
import { ITEM_PRIORITY_LABEL_KEYS, ITEM_STATUS_META } from './statusMeta';
import { WorkerSwimlaneRow } from './WorkerSwimlaneRow';

export interface BotItemRowProps {
  item: BotItemRecord;
  workers: BotWorkerRunRecord[];
  topology?: WorkspaceTopologySnapshot | null;
  expanded: boolean;
  selectedWorkerId: string | null;
  pendingWorkerId?: string | null;
  nowMs?: number;
  onToggleExpand: (itemId: string) => void;
  onInspectWorker: (worker: BotWorkerRunRecord) => void;
  onSteerWorker: (worker: BotWorkerRunRecord) => void;
  onCancelWorker: (worker: BotWorkerRunRecord) => void;
  onHandOverWorker: (worker: BotWorkerRunRecord) => void;
  onDispatchWorker?: (item: BotItemRecord) => void;
  onItemResolved?: (updated: BotItemRecord) => void;
}

export function BotItemRow({
  item,
  workers,
  topology,
  expanded,
  selectedWorkerId,
  pendingWorkerId,
  nowMs,
  onToggleExpand,
  onInspectWorker,
  onSteerWorker,
  onCancelWorker,
  onHandOverWorker,
  onDispatchWorker,
  onItemResolved,
}: BotItemRowProps) {
  const { t } = useTranslation('bots');
  const statusMeta = ITEM_STATUS_META[item.status];
  const activeWorkerCount = workers.filter(
    (worker) =>
      worker.status === 'preparing' ||
      worker.status === 'running' ||
      worker.status === 'waiting_for_input' ||
      worker.status === 'usage_limit_paused'
  ).length;

  return (
    <div
      data-testid={`bot-item-row-${item.id}`}
      className="settings-surface rounded-lg border border-[var(--border-subtle)] overflow-hidden"
    >
      <button
        type="button"
        onClick={() => onToggleExpand(item.id)}
        aria-expanded={expanded}
        className="flex w-full items-center justify-between gap-3 px-3.5 py-2.5 text-left transition-colors duration-[120ms] hover:bg-[var(--surface-control)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)]"
      >
        <div className="flex min-w-0 items-center gap-2.5">
          {expanded ? (
            <ChevronDown
              className="h-4 w-4 shrink-0 text-muted-foreground"
              aria-hidden="true"
            />
          ) : (
            <ChevronRight
              className="h-4 w-4 shrink-0 text-muted-foreground"
              aria-hidden="true"
            />
          )}

          <span
            className={cn(
              'inline-flex shrink-0 items-center gap-1.5 rounded-full px-2 py-0.5 text-xs font-medium',
              statusMeta.badgeClass
            )}
          >
            <span
              className={cn('h-1.5 w-1.5 rounded-full', statusMeta.dotClass)}
              aria-hidden="true"
            />
            {t(statusMeta.labelKey as never)}
          </span>

          <span className="truncate text-sm font-semibold text-foreground">
            {item.title}
          </span>

          {item.priority !== 'normal' && (
            <span className="text-xs font-medium text-muted-foreground">
              {t(ITEM_PRIORITY_LABEL_KEYS[item.priority] as never)}
            </span>
          )}
        </div>

        <div className="flex shrink-0 items-center gap-2.5 text-xs text-muted-foreground">
          <span>{translateItemSourceKind(t, item.sourceKind)}</span>
          <span className="inline-flex items-center gap-1 rounded-full bg-[var(--surface-control)] px-2 py-0.5 text-foreground">
            <Layers className="h-3 w-3 text-muted-foreground" aria-hidden="true" />
            {activeWorkerCount > 0
              ? t('items.activeWorkersCount', {
                  active: activeWorkerCount,
                  total: workers.length,
                })
              : t('items.workersCount', { count: workers.length })}
          </span>
        </div>
      </button>

      {expanded && (
        <div className="px-3.5 pb-3.5 pt-1 space-y-2.5">
          <div className="flex flex-wrap items-start justify-between gap-2">
            {item.summary ? (
              <p className="flex-1 text-xs leading-relaxed text-muted-foreground">
                {item.summary}
              </p>
            ) : (
              <span />
            )}
            {onDispatchWorker && item.status !== 'done' && item.status !== 'dismissed' && (
              <Button
                type="button"
                variant="secondary"
                size="xs"
                onClick={() => onDispatchWorker(item)}
              >
                <Play className="h-3 w-3" aria-hidden="true" />
                {t('items.dispatchWorker')}
              </Button>
            )}
          </div>

          {item.status === 'needs_you' && (
            <NeedsYouResolutionCard item={item} onResolved={onItemResolved} />
          )}

          {workers.length > 0 ? (
            <div
              className="space-y-2"
              aria-label={t('items.workersForItemAria', { title: item.title })}
            >
              {workers.map((worker) => (
                <WorkerSwimlaneRow
                  key={worker.id}
                  worker={worker}
                  topology={topology}
                  selected={selectedWorkerId === worker.id}
                  waitingUntil={item.waitingUntil}
                  nowMs={nowMs}
                  isActionPending={pendingWorkerId === worker.id}
                  onInspect={onInspectWorker}
                  onSteer={onSteerWorker}
                  onCancel={onCancelWorker}
                  onHandOver={onHandOverWorker}
                />
              ))}
            </div>
          ) : (
            <div className="rounded-md bg-[var(--surface-control)] px-3 py-2 text-xs text-muted-foreground">
              {t('items.noWorkers')}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
