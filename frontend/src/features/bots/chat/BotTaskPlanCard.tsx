import { useTranslation } from 'react-i18next';
import { ArrowUpRight, GitBranch, Layers } from 'lucide-react';
import type { BotItemRecord, BotWorkerRunRecord } from 'shared/types';
import { cn } from '@/lib/utils';
import {
  ITEM_STATUS_META,
  WORKER_STATUS_META,
} from '../items-workers/statusMeta';

export interface BotTaskPlanCardProps {
  item: BotItemRecord;
  workers: BotWorkerRunRecord[];
  onOpenWorkerTimeline?: (
    conversationId: string,
    targetEnvironmentId: string | null,
    targetProjectId?: string | null
  ) => void;
  onSelectItem?: (itemId: string) => void;
}

export function formatWorkerConversationUri(conversationId: string): string {
  return `dimo://conversation/${conversationId}`;
}

export function BotTaskPlanCard({
  item,
  workers,
  onOpenWorkerTimeline,
  onSelectItem,
}: BotTaskPlanCardProps) {
  const { t } = useTranslation('bots');
  const itemMeta = ITEM_STATUS_META[item.status];
  const completedCount = workers.filter((w) => w.status === 'completed').length;

  return (
    <section
      data-testid={`bot-task-plan-card-${item.id}`}
      className="settings-surface rounded-lg border border-[var(--border-subtle)] p-3.5 space-y-2.5"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 items-center gap-2">
          <Layers
            className="h-4 w-4 shrink-0 text-muted-foreground"
            aria-hidden="true"
          />
          <button
            type="button"
            onClick={() => onSelectItem?.(item.id)}
            className="truncate text-left text-sm font-semibold text-foreground hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)] rounded-sm"
          >
            {item.title}
          </button>
        </div>

        <div className="flex items-center gap-2">
          <span className="text-xs text-muted-foreground">
            {t('chat.taskPlan.doneCount', {
              completed: completedCount,
              total: workers.length,
            })}
          </span>
          <span
            className={cn(
              'inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-xs font-medium',
              itemMeta.badgeClass
            )}
          >
            <span
              className={cn('h-1.5 w-1.5 rounded-full', itemMeta.dotClass)}
              aria-hidden="true"
            />
            {t(itemMeta.labelKey as never)}
          </span>
        </div>
      </div>

      {item.summary && (
        <p className="text-xs leading-relaxed text-muted-foreground">
          {item.summary}
        </p>
      )}

      {workers.length > 0 && (
        <div
          className="flex flex-wrap gap-1.5"
          aria-label={t('chat.taskPlan.workersForItemAria', {
            title: item.title,
          })}
        >
          {workers.map((worker) => {
            const workerMeta = WORKER_STATUS_META[worker.status];
            const isFailed = worker.status === 'failed';
            const uri = worker.conversationId
              ? formatWorkerConversationUri(worker.conversationId)
              : null;

            return (
              <button
                key={worker.id}
                type="button"
                disabled={!worker.conversationId || !onOpenWorkerTimeline}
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
                className="raised-control inline-flex h-7 max-w-full items-center gap-1.5 rounded-md px-2 text-xs text-foreground disabled:opacity-60 disabled:cursor-not-allowed"
              >
                <span
                  data-testid={`bot-task-plan-worker-dot-${worker.id}`}
                  className={cn(
                    'h-1.5 w-1.5 shrink-0 rounded-full',
                    isFailed ? 'bg-destructive' : workerMeta.dotClass
                  )}
                  aria-hidden="true"
                />
                <span
                  className={cn(
                    'truncate font-medium',
                    isFailed && 'text-destructive'
                  )}
                >
                  {worker.roleLabel ?? worker.agentId}
                </span>
                {worker.gitBranch && (
                  <span className="inline-flex items-center gap-0.5 font-mono text-2xs text-muted-foreground">
                    <GitBranch className="h-2.5 w-2.5" aria-hidden="true" />
                    {worker.gitBranch}
                  </span>
                )}
                {uri && (
                  <ArrowUpRight
                    className="h-3 w-3 shrink-0 text-muted-foreground"
                    aria-hidden="true"
                  />
                )}
              </button>
            );
          })}
        </div>
      )}
    </section>
  );
}
