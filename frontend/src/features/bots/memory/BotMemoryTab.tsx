import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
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
  const { t } = useTranslation('bots');
  const [dryRunPreview, setDryRunPreview] =
    useState<MemoryTidyRunRecord | null>(null);
  const [activeRunMode, setActiveRunMode] = useState<'dry' | 'live' | null>(
    null
  );
  const [undoingRunId, setUndoingRunId] = useState<string | null>(null);

  useEffect(() => {
    setDryRunPreview(null);
    setActiveRunMode(null);
    setUndoingRunId(null);
  }, [botId]);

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
    } catch {
      // Mutation error state renders inline alert.
    } finally {
      setActiveRunMode(null);
    }
  };

  const handleUndo = async (runId: string) => {
    setUndoingRunId(runId);
    try {
      await undoMutation.mutateAsync({ runId });
    } catch {
      // Mutation error state renders inline alert.
    } finally {
      setUndoingRunId(null);
    }
  };

  return (
    <div
      aria-label={t('memory.title')}
      className={cn('flex flex-col gap-3', className)}
    >
      <header className="settings-surface flex flex-wrap items-center justify-between gap-2 rounded-lg px-3.5 py-2.5 text-foreground">
        <div className="flex items-center gap-2">
          <span className="grid size-7 shrink-0 place-items-center rounded-md bg-[var(--surface-control)] text-muted-foreground">
            <Brain className="size-4" aria-hidden="true" />
          </span>
          <div>
            <h2 className="text-sm font-semibold text-foreground">
              {t('memory.title')}
            </h2>
            <p className="text-2xs text-muted-foreground">
              {t('memory.subtitle')}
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
              aria-hidden="true"
            />
            {t('common.refresh')}
          </Button>
          <Button
            type="button"
            variant="secondary"
            size="sm"
            disabled={tidyMutation.isPending}
            isLoading={tidyMutation.isPending && activeRunMode === 'dry'}
            onClick={() => void handleRunTidy(true)}
          >
            <FlaskConical className="size-3.5" aria-hidden="true" />
            {tidyMutation.isPending && activeRunMode === 'dry'
              ? t('memory.previewing')
              : t('memory.previewTidy')}
          </Button>
          <Button
            type="button"
            variant="primary"
            size="sm"
            disabled={tidyMutation.isPending}
            isLoading={tidyMutation.isPending && activeRunMode === 'live'}
            onClick={() => void handleRunTidy(false)}
          >
            <Play className="size-3.5" aria-hidden="true" />
            {tidyMutation.isPending && activeRunMode === 'live'
              ? t('memory.tidying')
              : t('memory.tidyNow')}
          </Button>
        </div>
      </header>

      {tidyMutation.error ? (
        <div
          role="alert"
          className="flex items-center gap-2 rounded-lg border border-[var(--border-subtle)] bg-[hsl(var(--destructive)/0.1)] px-3 py-2 text-xs text-[var(--status-danger-text)]"
        >
          <AlertCircle className="size-3.5 shrink-0" aria-hidden="true" />
          <span>
            {t('memory.tidyError')}: {tidyMutation.error.message}
          </span>
        </div>
      ) : null}

      {dryRunPreview ? (
        <section
          aria-label={t('memory.diff.title')}
          data-testid="dry-run-preview-card"
          className="settings-surface flex flex-col gap-2 rounded-lg border border-[var(--border-strong)] p-3.5"
        >
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <span className="text-xs font-semibold text-[var(--status-info-text)]">
                {t('memory.diff.title')}
              </span>
              {dryRunPreview.lossRatio != null ? (
                <span className="font-mono text-2xs text-muted-foreground">
                  {t('memory.estimatedLoss', {
                    ratio: formatLossRatio(dryRunPreview.lossRatio),
                  })}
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
                {t('memory.diff.apply')}
              </Button>
              <button
                type="button"
                aria-label={t('memory.dismissPreview')}
                onClick={() => setDryRunPreview(null)}
                className="rounded-sm p-1 text-muted-foreground hover:bg-[var(--surface-control-hover)] hover:text-foreground"
              >
                <X className="size-3.5" aria-hidden="true" />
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
          {t('memory.loadError')}: {snapshotQuery.error.message}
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
