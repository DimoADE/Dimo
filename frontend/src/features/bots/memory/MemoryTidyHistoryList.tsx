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

function getStatusBadge(status: MemoryTidyRunStatus): {
  label: string;
  className: string;
  icon: React.ReactNode;
} {
  switch (status) {
    case 'committed':
      return {
        label: 'Committed',
        className:
          'bg-[hsl(var(--success)/0.14)] text-[var(--status-success-text)]',
        icon: <CheckCircle2 className="size-3" />,
      };
    case 'running':
      return {
        label: 'Running',
        className: 'bg-[hsl(var(--info)/0.14)] text-[var(--status-info-text)]',
        icon: <Clock className="size-3" />,
      };
    case 'rejected':
      return {
        label: 'Rejected',
        className:
          'bg-[hsl(var(--warning)/0.16)] text-[var(--status-warning-text)]',
        icon: <ShieldX className="size-3" />,
      };
    case 'undone':
      return {
        label: 'Undone',
        className: 'bg-[var(--surface-control)] text-muted-foreground',
        icon: <Undo2 className="size-3" />,
      };
    case 'failed':
      return {
        label: 'Failed',
        className:
          'bg-[hsl(var(--destructive)/0.14)] text-[var(--status-danger-text)]',
        icon: <AlertCircle className="size-3" />,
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
  return (
    <section
      aria-label="Memory tidy-up history"
      className="settings-surface flex flex-col gap-3 rounded-lg p-3.5 text-foreground"
    >
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <History className="size-4 text-muted-foreground" />
          <h3 className="text-sm font-semibold text-foreground">
            Tidy-Up History &amp; Undo
          </h3>
          <span className="rounded-full bg-[var(--surface-control)] px-2 py-0.5 font-mono text-[10px] font-medium text-muted-foreground">
            {runs.length}
          </span>
        </div>
        <span className="text-[11px] text-muted-foreground">
          Loss guard ≤ 25% · latest 30 snapshots retained
        </span>
      </div>

      {undoError ? (
        <div
          role="alert"
          className="flex items-center gap-2 rounded-md border border-[var(--border-subtle)] bg-[hsl(var(--destructive)/0.1)] px-3 py-2 text-xs text-[var(--status-danger-text)]"
        >
          <AlertCircle className="size-3.5 shrink-0" />
          <span>Undo failed: {undoError.message}</span>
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
          title="No tidy-up runs recorded"
          description="Run a dry-run preview or trigger tidy-up now to consolidate dated facts with one-click undo."
          className="rounded-md border border-[var(--border-subtle)] bg-[var(--surface-content)]"
        />
      ) : (
        <ol className="flex flex-col gap-2.5">
          {runs.map((run) => {
            const statusMeta = getStatusBadge(run.status);
            const lossExceeded = isLossRatioExceeded(run.lossRatio);
            const canUndo =
              run.status === 'committed' && run.undoSnapshotPath != null;
            const isUndoing = undoingRunId === run.id;

            return (
              <li
                key={run.id}
                data-testid={`tidy-run-${run.id}`}
                className="flex flex-col gap-2 rounded-md border border-[var(--border-subtle)] bg-[var(--surface-card-strong)] p-3"
              >
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span
                      className={cn(
                        'inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[11px] font-medium',
                        statusMeta.className
                      )}
                    >
                      {statusMeta.icon}
                      {statusMeta.label}
                    </span>

                    {run.lossRatio != null ? (
                      <span
                        data-testid={`loss-ratio-${run.id}`}
                        className={cn(
                          'rounded-full px-2 py-0.5 font-mono text-[11px] font-medium',
                          lossExceeded
                            ? 'bg-[hsl(var(--destructive)/0.14)] text-[var(--status-danger-text)]'
                            : 'bg-[var(--surface-control)] text-muted-foreground'
                        )}
                      >
                        Loss {formatLossRatio(run.lossRatio)}
                      </span>
                    ) : null}

                    <span className="font-mono text-[11px] text-muted-foreground">
                      {formatIsoTimestamp(run.createdAt)}
                    </span>

                    <span
                      title={`Pre-hash: ${run.preHash}${run.postHash ? ` -> Post-hash: ${run.postHash}` : ''}`}
                      className="font-mono text-[10px] text-muted-foreground"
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
                          ? `Restore pre-tidy snapshot (${run.undoSnapshotPath})`
                          : 'No undo snapshot available'
                      }
                      onClick={() => void onUndo(run.id)}
                    >
                      <RotateCcw className="size-3.5" />
                      Undo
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
