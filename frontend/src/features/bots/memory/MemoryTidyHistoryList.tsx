import { useTranslation } from 'react-i18next';
import {
  AlertCircle,
  CheckCircle2,
  Clock,
  History,
  RotateCcw,
  ShieldX,
  Undo2,
} from 'lucide-react';
import type { MemoryTidyRunRecord, MemoryTidyRunStatus } from 'shared/types';

import { Button } from '@/components/ui/button';
import { EmptyState } from '@/components/ui/empty-state';
import { cn } from '@/lib/utils';

import {
  formatIsoTimestamp,
  formatLossRatio,
  isLossRatioExceeded,
} from './memoryMetrics';
import { MemoryTidyDiffCard } from './MemoryTidyDiffCard';

export interface MemoryTidyHistoryListProps {
  runs: MemoryTidyRunRecord[];
  isLoading: boolean;
  undoingRunId: string | null;
  undoError: Error | null;
  onUndo: (runId: string) => Promise<void> | void;
}

function getStatusPresentation(status: MemoryTidyRunStatus): {
  labelKey: string;
  textClass: string;
  icon: React.ReactNode;
} {
  switch (status) {
    case 'committed':
      return {
        labelKey: 'memory.history.status.committed',
        textClass: 'text-[var(--status-success-text)]',
        icon: <CheckCircle2 className="size-3" aria-hidden="true" />,
      };
    case 'running':
      return {
        labelKey: 'memory.history.status.running',
        textClass: 'text-[var(--status-info-text)]',
        icon: <Clock className="size-3" aria-hidden="true" />,
      };
    case 'rejected':
      return {
        labelKey: 'memory.history.status.rejected',
        textClass: 'text-[var(--status-warning-text)]',
        icon: <ShieldX className="size-3" aria-hidden="true" />,
      };
    case 'undone':
      return {
        labelKey: 'memory.history.status.undone',
        textClass: 'text-muted-foreground',
        icon: <Undo2 className="size-3" aria-hidden="true" />,
      };
    case 'failed':
      return {
        labelKey: 'memory.history.status.failed',
        textClass: 'text-[var(--status-danger-text)]',
        icon: <AlertCircle className="size-3" aria-hidden="true" />,
      };
  }
}

export function MemoryTidyHistoryList({
  runs,
  isLoading,
  undoingRunId,
  undoError,
  onUndo,
}: MemoryTidyHistoryListProps) {
  const { t, i18n } = useTranslation('bots');

  return (
    <section
      aria-label={t('memory.history.title')}
      className="settings-surface flex flex-col gap-3 rounded-lg p-3.5 text-foreground"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <History className="size-4 text-muted-foreground" aria-hidden="true" />
          <h3 className="text-sm font-semibold text-foreground">
            {t('memory.history.title')}
          </h3>
          <span className="rounded-full bg-[var(--surface-control)] px-2 py-0.5 font-mono text-2xs font-medium text-muted-foreground">
            {runs.length}
          </span>
        </div>
        <span className="text-2xs text-muted-foreground">
          {t('memory.history.lossGuardHint')}
        </span>
      </div>

      {undoError ? (
        <div
          role="alert"
          className="flex items-center gap-2 rounded-md border border-[var(--border-subtle)] bg-[hsl(var(--destructive)/0.1)] px-3 py-2 text-xs text-[var(--status-danger-text)]"
        >
          <AlertCircle className="size-3.5 shrink-0" aria-hidden="true" />
          <span>
            {t('memory.history.undoFailed')}: {undoError.message}
          </span>
        </div>
      ) : null}

      {isLoading && runs.length === 0 ? (
        <div className="space-y-2">
          <div className="h-20 rounded-md bg-[var(--surface-control)]" />
          <div className="h-20 rounded-md bg-[var(--surface-control)]" />
        </div>
      ) : runs.length === 0 ? (
        <EmptyState
          size="compact"
          icon={<History />}
          title={t('memory.history.empty')}
          description={t('memory.history.emptyHint')}
          className="rounded-md bg-[var(--surface-panel-subtle)]"
        />
      ) : (
        <ol className="flex flex-col gap-2.5">
          {runs.map((run) => {
            const statusMeta = getStatusPresentation(run.status);
            const lossExceeded = isLossRatioExceeded(run.lossRatio);
            const canUndo =
              run.status === 'committed' && run.undoSnapshotPath != null;
            const isUndoing = undoingRunId === run.id;

            return (
              <li
                key={run.id}
                data-testid={`tidy-run-${run.id}`}
                className="flex flex-col gap-2 rounded-md border border-[var(--border-subtle)] bg-[var(--surface-panel)] p-3"
              >
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-2">
                    <span
                      className={cn(
                        'inline-flex items-center gap-1 text-2xs font-medium',
                        statusMeta.textClass
                      )}
                    >
                      {statusMeta.icon}
                      {t(statusMeta.labelKey as never)}
                    </span>

                    {run.lossRatio != null ? (
                      <span
                        data-testid={`loss-ratio-${run.id}`}
                        className={cn(
                          'font-mono text-2xs font-medium',
                          lossExceeded
                            ? 'text-[var(--status-danger-text)]'
                            : 'text-muted-foreground'
                        )}
                      >
                        {t('memory.history.lossLabel', {
                          ratio: formatLossRatio(run.lossRatio),
                        })}
                      </span>
                    ) : null}

                    <span className="font-mono text-2xs text-muted-foreground">
                      {formatIsoTimestamp(run.createdAt, i18n.language)}
                    </span>

                    <span
                      title={`${run.preHash}${run.postHash ? ` -> ${run.postHash}` : ''}`}
                      className="font-mono text-2xs text-muted-foreground"
                    >
                      #{run.preHash.slice(0, 7)}
                      {run.postHash ? ` → #${run.postHash.slice(0, 7)}` : ''}
                    </span>
                  </div>

                  {run.status === 'committed' ? (
                    <Button
                      type="button"
                      variant="secondary"
                      size="sm"
                      disabled={!canUndo || undoingRunId != null}
                      isLoading={isUndoing}
                      title={
                        canUndo
                          ? t('memory.history.restoreSnapshotTitle', {
                              path: run.undoSnapshotPath ?? '',
                            })
                          : t('memory.history.noUndoSnapshot')
                      }
                      onClick={() => void onUndo(run.id)}
                    >
                      <RotateCcw className="size-3.5" aria-hidden="true" />
                      {t('memory.history.undo')}
                    </Button>
                  ) : null}
                </div>

                {run.diffSummary ? (
                  <MemoryTidyDiffCard summary={run.diffSummary} />
                ) : null}

                {run.errorMessage ? (
                  <p
                    role="alert"
                    className="rounded-sm bg-[hsl(var(--destructive)/0.08)] px-2.5 py-1.5 text-xs text-[var(--status-danger-text)]"
                  >
                    {run.errorMessage}
                  </p>
                ) : null}
              </li>
            );
          })}
        </ol>
      )}
    </section>
  );
}
