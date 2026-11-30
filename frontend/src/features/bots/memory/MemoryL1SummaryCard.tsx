import { useMemo } from 'react';
import {
  BookOpen,
  Calendar,
  FileEdit,
  FileText,
  Pin,
  Sparkles,
} from 'lucide-react';
import type { BotMemorySnapshot } from 'shared/types';

import { Button } from '@/components/ui/button';
import { EmptyState } from '@/components/ui/empty-state';
import { cn } from '@/lib/utils';

import {
  analyzeMemoryMarkdown,
  getLineCapPercent,
  getLineCapSeverity,
  MEMORY_HARD_LINE_CAP,
  MEMORY_SOFT_LINE_CAP,
} from './memoryMetrics';

export interface MemoryL1SummaryCardProps {
  snapshot: BotMemorySnapshot | undefined;
  isLoading: boolean;
  onOpenHomeFile?: (relativePath: string) => void;
}

function getFileDisplayName(relativePath: string): string {
  const normalized = relativePath.replaceAll('\\', '/');
  const parts = normalized.split('/');
  return parts[parts.length - 1] ?? normalized;
}

export function MemoryL1SummaryCard({
  snapshot,
  isLoading,
  onOpenHomeFile,
}: MemoryL1SummaryCardProps) {
  const analysis = useMemo(
    () => analyzeMemoryMarkdown(snapshot?.memoryMarkdown ?? ''),
    [snapshot?.memoryMarkdown]
  );

  const lineCount = snapshot?.memoryLineCount ?? analysis.lineCount;
  const severity = getLineCapSeverity(lineCount);
  const fillPercent = getLineCapPercent(lineCount);
  const softMarkerPercent = Math.round(
    (MEMORY_SOFT_LINE_CAP / MEMORY_HARD_LINE_CAP) * 100
  );

  const severityLabel =
    severity === 'hard_exceeded'
      ? 'Over hard cap'
      : severity === 'soft_exceeded'
        ? 'Above soft cap'
        : 'Within soft cap';

  const severityBadgeClass =
    severity === 'hard_exceeded'
      ? 'bg-[hsl(var(--destructive)/0.14)] text-[var(--status-danger-text)]'
      : severity === 'soft_exceeded'
        ? 'bg-[hsl(var(--warning)/0.16)] text-[var(--status-warning-text)]'
        : 'bg-[hsl(var(--success)/0.14)] text-[var(--status-success-text)]';

  const gaugeFillClass =
    severity === 'hard_exceeded'
      ? 'bg-[hsl(var(--destructive))]'
      : severity === 'soft_exceeded'
        ? 'bg-[hsl(var(--warning))]'
        : 'bg-[hsl(var(--success))]';

  return (
    <section
      aria-label="L1 memory summary"
      className="settings-surface flex flex-col gap-3 rounded-lg p-3.5 text-foreground"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <h3 className="text-sm font-semibold text-foreground">
            L1 Hot Memory Summary
          </h3>
          {snapshot?.memorySha256 ? (
            <span
              title={`MEMORY.md SHA-256: ${snapshot.memorySha256}`}
              className="rounded-full bg-[var(--surface-control)] px-2 py-0.5 font-mono text-[10px] text-muted-foreground"
            >
              #{snapshot.memorySha256.slice(0, 8)}
            </span>
          ) : null}
        </div>

        <div className="flex items-center gap-1.5">
          <Button
            type="button"
            variant="secondary"
            size="sm"
            onClick={() => onOpenHomeFile?.('SOUL.md')}
            disabled={!onOpenHomeFile}
          >
            <Sparkles className="size-3.5" />
            Edit SOUL.md
          </Button>
          <Button
            type="button"
            variant="secondary"
            size="sm"
            onClick={() => onOpenHomeFile?.('MEMORY.md')}
            disabled={!onOpenHomeFile}
          >
            <FileEdit className="size-3.5" />
            Edit MEMORY.md
          </Button>
        </div>
      </div>

      {isLoading && !snapshot ? (
        <div className="grid grid-cols-1 gap-2 sm:grid-cols-3">
          <div className="h-14 rounded-md bg-[var(--surface-control)]" />
          <div className="h-14 rounded-md bg-[var(--surface-control)]" />
          <div className="h-14 rounded-md bg-[var(--surface-control)]" />
        </div>
      ) : (
        <>
          <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-3">
            <div className="rounded-md border border-[var(--border-subtle)] bg-[var(--surface-content)] px-3 py-2">
              <div className="flex items-center gap-1.5 text-[11px] font-medium text-muted-foreground">
                <Pin className="size-3.5" />
                <span>Pinned Undated Rules</span>
              </div>
              <p
                data-testid="pinned-rules-count"
                className="mt-1 font-mono text-lg font-semibold text-foreground"
              >
                {analysis.pinnedUndatedCount}
              </p>
              <p className="text-[11px] text-muted-foreground">
                Protected from auto-archival
              </p>
            </div>

            <div className="rounded-md border border-[var(--border-subtle)] bg-[var(--surface-content)] px-3 py-2">
              <div className="flex items-center gap-1.5 text-[11px] font-medium text-muted-foreground">
                <Calendar className="size-3.5" />
                <span>Dated Facts</span>
              </div>
              <p
                data-testid="dated-facts-count"
                className="mt-1 font-mono text-lg font-semibold text-foreground"
              >
                {analysis.datedFactsCount}
              </p>
              <p className="text-[11px] text-muted-foreground">
                Tagged with [YYYY-MM-DD]
              </p>
            </div>

            <div className="rounded-md border border-[var(--border-subtle)] bg-[var(--surface-content)] px-3 py-2">
              <div className="flex items-center gap-1.5 text-[11px] font-medium text-muted-foreground">
                <BookOpen className="size-3.5" />
                <span>L2 Topics &amp; L3 Journals</span>
              </div>
              <p className="mt-1 font-mono text-lg font-semibold text-foreground">
                {snapshot?.topicFiles.length ?? 0}{' '}
                <span className="text-xs font-normal text-muted-foreground">
                  topics · {snapshot?.journalFiles.length ?? 0} journals
                </span>
              </p>
              <p className="text-[11px] text-muted-foreground">
                Loaded on demand from Bot Home
              </p>
            </div>
          </div>

          <div
            data-testid="memory-line-cap-gauge"
            className="flex flex-col gap-1.5 rounded-md border border-[var(--border-subtle)] bg-[var(--surface-content)] px-3 py-2.5"
          >
            <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
              <div className="flex items-center gap-2">
                <span className="font-medium text-foreground">
                  MEMORY.md Line Cap Gauge
                </span>
                <span
                  className={cn(
                    'rounded-full px-2 py-0.5 text-[10px] font-medium',
                    severityBadgeClass
                  )}
                >
                  {severityLabel}
                </span>
              </div>
              <span className="font-mono text-xs text-muted-foreground">
                <strong className="text-foreground">{lineCount}</strong> /{' '}
                {MEMORY_SOFT_LINE_CAP} soft · {MEMORY_HARD_LINE_CAP} hard lines
              </span>
            </div>

            <div
              role="progressbar"
              aria-label="MEMORY.md line cap usage"
              aria-valuenow={lineCount}
              aria-valuemin={0}
              aria-valuemax={MEMORY_HARD_LINE_CAP}
              className="relative h-2 w-full overflow-hidden rounded-full bg-[var(--surface-control)]"
            >
              <div
                className={cn(
                  'h-full rounded-full transition-all duration-200',
                  gaugeFillClass
                )}
                style={{ width: `${fillPercent}%` }}
              />
              <span
                aria-hidden="true"
                title={`Soft cap: ${MEMORY_SOFT_LINE_CAP} lines`}
                className="absolute bottom-0 top-0 w-px bg-foreground/45"
                style={{ left: `${softMarkerPercent}%` }}
              />
            </div>
          </div>

          <div className="flex flex-col gap-1.5">
            <div className="flex items-center justify-between">
              <span className="text-xs font-medium text-muted-foreground">
                L2 Topic Files (memory/topics/)
              </span>
              <span className="font-mono text-[11px] text-muted-foreground">
                {snapshot?.topicFiles.length ?? 0}
              </span>
            </div>

            {snapshot && snapshot.topicFiles.length > 0 ? (
              <div className="divide-y divide-[var(--border-subtle)] rounded-md border border-[var(--border-subtle)] bg-[var(--surface-content)]">
                {snapshot.topicFiles.map((topic) => (
                  <button
                    key={topic.relativePath}
                    type="button"
                    disabled={!onOpenHomeFile}
                    onClick={() => onOpenHomeFile?.(topic.relativePath)}
                    className="flex w-full items-center justify-between gap-2 px-2.5 py-1.5 text-left text-xs transition-colors hover:bg-[var(--surface-control-hover)] disabled:cursor-default disabled:hover:bg-transparent"
                  >
                    <span className="flex min-w-0 items-center gap-1.5">
                      <FileText className="size-3.5 shrink-0 text-muted-foreground" />
                      <span className="truncate font-mono text-foreground">
                        {getFileDisplayName(topic.relativePath)}
                      </span>
                    </span>
                    <span className="shrink-0 font-mono text-[11px] text-muted-foreground">
                      {topic.relativePath}
                    </span>
                  </button>
                ))}
              </div>
            ) : (
              <EmptyState
                size="compact"
                title="No topic files yet"
                description="Deep L2 notes under memory/topics/ will appear here."
                className="rounded-md border border-[var(--border-subtle)] bg-[var(--surface-content)]"
              />
            )}
          </div>
        </>
      )}
    </section>
  );
}
