import { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
  ArrowUpRight,
  ChevronDown,
  ChevronRight,
  ChevronUp,
  GitBranch,
  Layers,
} from 'lucide-react';
import type { BotItemRecord, BotWorkerRunRecord } from 'shared/types';
import { cn } from '@/lib/utils';
import {
  ITEM_STATUS_META,
  WORKER_STATUS_META,
} from '../items-workers/statusMeta';
import { formatWorkerConversationUri } from './BotTaskPlanCard';

export interface BotWorkersComposerDockItem {
  item: BotItemRecord;
  workers: BotWorkerRunRecord[];
}

export interface BotWorkersComposerDockProps {
  scopeKey?: string;
  items: BotWorkersComposerDockItem[];
  onOpenWorkerTimeline?: (
    conversationId: string,
    targetEnvironmentId: string | null,
    targetProjectId?: string | null
  ) => void;
  onSelectItem?: (itemId: string) => void;
}

function isBatchCompleted(entry: BotWorkersComposerDockItem): boolean {
  const hasLiveOrBlockedWorker = entry.workers.some(
    (worker) =>
      worker.status === 'running' ||
      worker.status === 'preparing' ||
      worker.status === 'waiting_for_input' ||
      worker.status === 'usage_limit_paused' ||
      worker.status === 'failed'
  );
  if (hasLiveOrBlockedWorker) {
    return false;
  }
  if (entry.item.status === 'done') {
    return true;
  }
  return (
    entry.workers.length > 0 &&
    entry.workers.every(
      (worker) =>
        worker.status === 'completed' || worker.status === 'handed_over'
    )
  );
}

function resolveDockDotTone(
  items: BotWorkersComposerDockItem[]
): 'live' | 'warn' | 'success' | 'info' {
  const allWorkers = items.flatMap((entry) => entry.workers);
  if (
    allWorkers.some(
      (worker) => worker.status === 'running' || worker.status === 'preparing'
    )
  ) {
    return 'live';
  }
  if (
    allWorkers.some(
      (worker) =>
        worker.status === 'failed' ||
        worker.status === 'waiting_for_input' ||
        worker.status === 'usage_limit_paused'
    ) ||
    items.some(({ item }) => item.status === 'needs_you')
  ) {
    return 'warn';
  }
  if (
    allWorkers.length > 0 &&
    allWorkers.every(
      (worker) =>
        worker.status === 'completed' || worker.status === 'handed_over'
    )
  ) {
    return 'success';
  }
  if (items.some(({ item }) => item.status === 'working')) {
    return 'live';
  }
  return 'info';
}

export function BotWorkersComposerDock({
  scopeKey,
  items,
  onOpenWorkerTimeline,
  onSelectItem,
}: BotWorkersComposerDockProps) {
  const { t } = useTranslation('bots');
  const [expanded, setExpanded] = useState(true);
  // Explicit user overrides per batch item.id (true = expanded, false = collapsed).
  const [batchExpandedOverrides, setBatchExpandedOverrides] = useState<
    Record<string, boolean>
  >({});

  useEffect(() => {
    setExpanded(true);
    setBatchExpandedOverrides({});
  }, [scopeKey]);

  const orderedItems = useMemo(() => {
    if (items.length <= 1) return items;
    const active: BotWorkersComposerDockItem[] = [];
    const completed: BotWorkersComposerDockItem[] = [];
    for (const entry of items) {
      if (isBatchCompleted(entry)) {
        completed.push(entry);
      } else {
        active.push(entry);
      }
    }
    return [...active, ...completed];
  }, [items]);

  if (orderedItems.length === 0) {
    return null;
  }

  const allWorkers = orderedItems.flatMap((entry) => entry.workers);
  const completedCount = allWorkers.filter(
    (worker) => worker.status === 'completed' || worker.status === 'handed_over'
  ).length;
  const countBadge =
    allWorkers.length > 0
      ? `${completedCount}/${allWorkers.length}`
      : String(orderedItems.length);
  const dotTone = resolveDockDotTone(orderedItems);
  const hasMultipleBatches = orderedItems.length > 1;
  const hasAnyActiveBatch = orderedItems.some(
    (entry) => !isBatchCompleted(entry)
  );

  const isBatchExpanded = (entry: BotWorkersComposerDockItem): boolean => {
    const override = batchExpandedOverrides[entry.item.id];
    if (override !== undefined) {
      return override;
    }
    // Single batch is always expanded by default. When multiple batches coexist
    // and at least one is still active, auto-collapse completed batches so the
    // live batch stays front and center while completed batches remain 1-click away.
    if (hasMultipleBatches && hasAnyActiveBatch && isBatchCompleted(entry)) {
      return false;
    }
    return true;
  };

  const toggleBatch = (entry: BotWorkersComposerDockItem) => {
    const next = !isBatchExpanded(entry);
    setBatchExpandedOverrides((prev) => ({
      ...prev,
      [entry.item.id]: next,
    }));
  };

  return (
    <div
      className="composer-cockpit-dock"
      data-testid="bot-workers-composer-dock"
      role="region"
      aria-label={t('chat.workersDock.regionLabel')}
    >
      <div
        className="composer-cockpit-tabbar"
        role="tablist"
        aria-orientation="horizontal"
        aria-label={t('chat.workersDock.regionLabel')}
      >
        <div className="composer-cockpit-tabs">
          <div
            className={cn('composer-cockpit-tab-wrap', expanded && 'is-active')}
            data-active={expanded ? 'true' : undefined}
            data-tab-id="workers"
          >
            <button
              type="button"
              role="tab"
              aria-selected={expanded}
              aria-controls={expanded ? 'bot-workers-dock-panel' : undefined}
              className="composer-cockpit-tab"
              data-testid="bot-workers-dock-tab"
              onClick={() => setExpanded((current) => !current)}
            >
              <span
                className={cn('composer-cockpit-dot', `is-${dotTone}`)}
                aria-hidden="true"
              />
              <span>{t('chat.workersDock.tabLabel')}</span>
              <span className="composer-cockpit-count tabular-nums">
                {countBadge}
              </span>
            </button>
          </div>
        </div>

        <button
          type="button"
          className="composer-cockpit-collapse"
          onClick={() => setExpanded((current) => !current)}
          aria-expanded={expanded}
          aria-controls="bot-workers-dock-panel"
          data-testid="bot-workers-dock-toggle"
        >
          <span>
            {expanded
              ? t('chat.workersDock.collapse')
              : t('chat.workersDock.expand')}
          </span>
          {expanded ? (
            <ChevronDown className="h-3 w-3" aria-hidden="true" />
          ) : (
            <ChevronUp className="h-3 w-3" aria-hidden="true" />
          )}
        </button>
      </div>

      {expanded ? (
        <div
          id="bot-workers-dock-panel"
          role="tabpanel"
          data-testid="bot-workers-dock-panel"
          className="composer-cockpit-panel"
        >
          {orderedItems.map((entry) => {
            const { item, workers } = entry;
            const itemMeta = ITEM_STATUS_META[item.status];
            const itemCompleted = workers.filter(
              (worker) =>
                worker.status === 'completed' || worker.status === 'handed_over'
            ).length;
            const batchExpanded = isBatchExpanded(entry);
            const batchWorkersRegionId = `bot-workers-batch-list-${item.id}`;

            return (
              <div
                key={item.id}
                data-testid={`bot-task-plan-card-${item.id}`}
                data-batch-expanded={batchExpanded ? 'true' : 'false'}
              >
                <div className="composer-cockpit-subbar flex items-center justify-between gap-2 px-3 py-1 text-[11px]">
                  <div className="flex min-w-0 items-center gap-1">
                    {workers.length > 0 ? (
                      <button
                        type="button"
                        onClick={() => toggleBatch(entry)}
                        aria-expanded={batchExpanded}
                        aria-controls={batchWorkersRegionId}
                        aria-label={
                          batchExpanded
                            ? t('chat.workersDock.collapseBatch', {
                                title: item.title,
                              })
                            : t('chat.workersDock.expandBatch', {
                                title: item.title,
                              })
                        }
                        data-testid={`bot-workers-batch-toggle-${item.id}`}
                        className="inline-flex h-4 w-4 shrink-0 items-center justify-center rounded-sm text-muted-foreground transition-colors hover:bg-[var(--surface-control-hover)] hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)]"
                      >
                        {batchExpanded ? (
                          <ChevronDown className="h-3 w-3" aria-hidden="true" />
                        ) : (
                          <ChevronRight
                            className="h-3 w-3"
                            aria-hidden="true"
                          />
                        )}
                      </button>
                    ) : null}
                    <Layers
                      className="h-3 w-3 shrink-0 text-muted-foreground"
                      aria-hidden="true"
                    />
                    <button
                      type="button"
                      onClick={() => {
                        if (onSelectItem) {
                          onSelectItem(item.id);
                        } else if (workers.length > 0) {
                          toggleBatch(entry);
                        }
                      }}
                      title={item.summary || item.title}
                      className="truncate text-left font-medium text-foreground hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)] rounded-sm"
                    >
                      {item.title}
                    </button>
                  </div>

                  <div className="flex shrink-0 items-center gap-2 tabular-nums">
                    {workers.length > 0 ? (
                      <span className="text-muted-foreground">
                        {t('chat.taskPlan.doneCount', {
                          completed: itemCompleted,
                          total: workers.length,
                        })}
                      </span>
                    ) : null}
                    <span className="inline-flex items-center gap-1 text-muted-foreground">
                      <span
                        className={cn(
                          'h-1.5 w-1.5 rounded-full',
                          itemMeta.dotClass
                        )}
                        aria-hidden="true"
                      />
                      {t(itemMeta.labelKey as never)}
                    </span>
                  </div>
                </div>

                {workers.length > 0 && batchExpanded ? (
                  <div
                    id={batchWorkersRegionId}
                    data-testid={batchWorkersRegionId}
                    aria-label={t('chat.taskPlan.workersForItemAria', {
                      title: item.title,
                    })}
                  >
                    {workers.map((worker) => {
                      const workerMeta = WORKER_STATUS_META[worker.status];
                      const isFailed = worker.status === 'failed';
                      const isRunning =
                        worker.status === 'running' ||
                        worker.status === 'preparing';
                      const workerLabel = worker.roleLabel ?? worker.agentId;
                      const uri = worker.conversationId
                        ? formatWorkerConversationUri(worker.conversationId)
                        : null;

                      return (
                        <button
                          key={worker.id}
                          type="button"
                          disabled={
                            !worker.conversationId || !onOpenWorkerTimeline
                          }
                          title={uri ?? t('chat.taskPlan.workerPreparing')}
                          data-worker-uri={uri ?? undefined}
                          onClick={() => {
                            if (worker.conversationId && onOpenWorkerTimeline) {
                              onOpenWorkerTimeline(
                                worker.conversationId,
                                worker.targetEnvironmentId,
                                worker.targetProjectId
                              );
                            }
                          }}
                          className="composer-cockpit-row w-full text-left transition-colors hover:bg-[var(--surface-control-hover)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-[var(--focus-ring)] disabled:cursor-not-allowed disabled:opacity-60"
                        >
                          <span
                            data-testid={`bot-task-plan-worker-dot-${worker.id}`}
                            className={cn(
                              'h-1.5 w-1.5 shrink-0 rounded-full',
                              isFailed
                                ? 'bg-destructive'
                                : workerMeta.dotClass,
                              isRunning && 'animate-pulse'
                            )}
                            aria-hidden="true"
                          />
                          <span
                            className={cn(
                              'min-w-0 flex-1 truncate font-medium text-foreground',
                              isFailed && 'text-destructive'
                            )}
                          >
                            {workerLabel}
                          </span>
                          {worker.gitBranch ? (
                            <span className="inline-flex shrink-0 items-center gap-0.5 font-mono text-[11px] text-muted-foreground">
                              <GitBranch
                                className="h-2.5 w-2.5"
                                aria-hidden="true"
                              />
                              {worker.gitBranch}
                            </span>
                          ) : null}
                          <span
                            className={cn(
                              'shrink-0 text-[11px]',
                              isFailed
                                ? 'text-destructive'
                                : 'text-muted-foreground'
                            )}
                          >
                            {t(workerMeta.labelKey as never)}
                          </span>
                          {uri ? (
                            <ArrowUpRight
                              className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
                              aria-hidden="true"
                            />
                          ) : null}
                        </button>
                      );
                    })}
                  </div>
                ) : null}
              </div>
            );
          })}
        </div>
      ) : null}
    </div>
  );
}
