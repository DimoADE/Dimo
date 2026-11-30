import { useState } from 'react';
import {
  AlertCircle,
  Brain,
  FlaskConical,
  Play,
  RefreshCw,
  X,
} from 'lucide-react';
import type { MemoryTidyRunRecord } from 'shared/types';

import { Button } from '@/components/ui/button';
import { cn } from '@/lib/utils';

import { MemoryL1SummaryCard } from './MemoryL1SummaryCard';
import { formatLossRatio } from './memoryMetrics';
import { MemoryTidyDiffCard } from './MemoryTidyDiffCard';
import { MemoryTidyHistoryList } from './MemoryTidyHistoryList';
import { ReaddGuardPanel } from './ReaddGuardPanel';
import {
  useBotMemorySnapshot,
  useMemoryReaddGuard,
  useMemoryTidyHistory,
  useRunMemoryTidy,
  useUndoMemoryTidy,
} from './useBotMemory';

export interface BotMemoryTabProps {
  botId: string;
  historyLimit?: number;
  onOpenHomeFile?: (relativePath: string) => void;
  className?: string;
}

export function BotMemoryTab({
  botId,
  historyLimit = 20,
  onOpenHomeFile,
  className,
}: BotMemoryTabProps) {
  const [dryRunPreview, setDryRunPreview] =
    useState<MemoryTidyRunRecord | null>(null);
  const [activeRunMode, setActiveRunMode] = useState<'dry' | 'live' | null>(
    null
  );
  const [undoingRunId, setUndoingRunId] = useState<string | null>(null);

  const snapshotQuery = useBotMemorySnapshot(botId);
  const historyQuery = useMemoryTidyHistory(botId, historyLimit);
  const readdGuardQuery = useMemoryReaddGuard(botId);
  const tidyMutation = useRunMemoryTidy(botId);
  const undoMutation = useUndoMemoryTidy(botId);

  const isRefreshing =
    snapshotQuery.isFetching ||
    historyQuery.isFetching ||
    readdGuardQuery.isFetching;

  const handleRefresh = () => {
    void snapshotQuery.refetch();
    void historyQuery.refetch();
    void readdGuardQuery.refetch();
  };

  const handleRunTidy = async (dryRun: boolean) => {
    setActiveRunMode(dryRun ? 'dry' : 'live');
    try {
      const record = await tidyMutation.mutateAsync({ dryRun });
      if (dryRun) {
        setDryRunPreview(record);
      } else {
        setDryRunPreview(null);
      }
    } finally {
      setActiveRunMode(null);
    }
  };

  const handleUndo = async (runId: string) => {
    setUndoingRunId(runId);
    try {
      await undoMutation.mutateAsync({ runId });
    } finally {
      setUndoingRunId(null);
    }
  };

  return (
    <div
      aria-label="Bot memory and tidy-up panel"
      className={cn('flex flex-col gap-3', className)}
    >
      <header className="settings-surface flex flex-wrap items-center justify-between gap-2 rounded-lg px-3.5 py-2.5 text-foreground">
        <div className="flex items-center gap-2">
          <span className="grid size-7 shrink-0 place-items-center rounded-md bg-[var(--surface-control)] text-muted-foreground">
            <Brain className="size-4" />
          </span>
          <div>
            <h2 className="text-sm font-semibold text-foreground">
              Memory &amp; Guarded Tidy-Up
            </h2>
            <p className="text-[11px] text-muted-foreground">
              Four-tier file memory with tool-free consolidation, loss cap, and
              one-click undo
            </p>
          </div>
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
          <Button
            type="button"
            variant="secondary"
            size="sm"
            disabled={isRefreshing}
            onClick={handleRefresh}
          >
            <RefreshCw
              className={cn('size-3.5', isRefreshing && 'animate-spin')}
            />
            Refresh
          </Button>
          <Button
            type="button"
            variant="secondary"
            size="sm"
            disabled={tidyMutation.isPending}
            isLoading={tidyMutation.isPending && activeRunMode === 'dry'}
            onClick={() => void handleRunTidy(true)}
          >
            <FlaskConical className="size-3.5" />
            Dry-Run Preview
          </Button>
          <Button
            type="button"
            variant="primary"
            size="sm"
            disabled={tidyMutation.isPending}
            isLoading={tidyMutation.isPending && activeRunMode === 'live'}
            onClick={() => void handleRunTidy(false)}
          >
            <Play className="size-3.5" />
            Run Tidy-Up Now
          </Button>
        </div>
      </header>

      {tidyMutation.error ? (
        <div
          role="alert"
          className="flex items-center gap-2 rounded-lg border border-[var(--border-subtle)] bg-[hsl(var(--destructive)/0.1)] px-3 py-2 text-xs text-[var(--status-danger-text)]"
        >
          <AlertCircle className="size-3.5 shrink-0" />
          <span>Memory tidy-up failed: {tidyMutation.error.message}</span>
        </div>
      ) : null}

      {dryRunPreview ? (
        <section
          aria-label="Dry-run preview"
          data-testid="dry-run-preview-card"
          className="settings-surface flex flex-col gap-2 rounded-lg border border-[var(--border-strong)] p-3.5"
        >
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <span className="rounded-full bg-[hsl(var(--info)/0.14)] px-2 py-0.5 text-[11px] font-medium text-[var(--status-info-text)]">
                Dry-Run Preview
              </span>
              {dryRunPreview.lossRatio != null ? (
                <span className="rounded-full bg-[var(--surface-control)] px-2 py-0.5 font-mono text-[11px] text-muted-foreground">
                  Estimated Loss {formatLossRatio(dryRunPreview.lossRatio)}
                </span>
              ) : null}
            </div>
            <div className="flex items-center gap-1.5">
              <Button
                type="button"
                variant="primary"
                size="sm"
                disabled={tidyMutation.isPending}
                onClick={() => void handleRunTidy(false)}
              >
                Apply Tidy-Up
              </Button>
              <button
                type="button"
                aria-label="Dismiss dry-run preview"
                onClick={() => setDryRunPreview(null)}
                className="rounded-sm p-1 text-muted-foreground hover:bg-[var(--surface-control-hover)] hover:text-foreground"
              >
                <X className="size-3.5" />
              </button>
            </div>
          </div>

          {dryRunPreview.diffSummary ? (
            <MemoryTidyDiffCard summary={dryRunPreview.diffSummary} />
          ) : null}
          {dryRunPreview.errorMessage ? (
            <p className="text-xs text-[var(--status-danger-text)]">
              {dryRunPreview.errorMessage}
            </p>
          ) : null}
        </section>
      ) : null}

      {snapshotQuery.error ? (
        <div
          role="alert"
          className="rounded-lg border border-[var(--border-subtle)] bg-[hsl(var(--destructive)/0.1)] px-3 py-2 text-xs text-[var(--status-danger-text)]"
        >
          Failed to load memory snapshot: {snapshotQuery.error.message}
        </div>
      ) : null}

      <MemoryL1SummaryCard
        snapshot={snapshotQuery.data}
        isLoading={snapshotQuery.isLoading}
        onOpenHomeFile={onOpenHomeFile}
      />

      <MemoryTidyHistoryList
        runs={historyQuery.data ?? []}
        isLoading={historyQuery.isLoading}
        undoingRunId={undoingRunId}
        undoError={undoMutation.error}
        onUndo={handleUndo}
      />

      <ReaddGuardPanel
        entries={readdGuardQuery.data ?? []}
        isLoading={readdGuardQuery.isLoading}
      />
    </div>
  );
}
