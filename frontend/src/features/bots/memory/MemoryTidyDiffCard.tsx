import {
  Archive,
  ArrowRight,
  GitMerge,
  Plus,
  ShieldAlert,
  Sparkles,
} from 'lucide-react';
import type { MemoryTidyDiffSummary } from 'shared/types';

import { cn } from '@/lib/utils';

export interface MemoryTidyDiffCardProps {
  summary: MemoryTidyDiffSummary;
  className?: string;
}

export function MemoryTidyDiffCard({
  summary,
  className,
}: MemoryTidyDiffCardProps) {
  const lineDelta = summary.lineCountAfter - summary.lineCountBefore;
  const lineDeltaLabel =
    lineDelta === 0
      ? '0 lines'
      : lineDelta > 0
        ? `+${lineDelta} lines`
        : `${lineDelta} lines`;

  return (
    <div
      data-testid="memory-tidy-diff-card"
      className={cn(
        'flex flex-col gap-2 rounded-md border border-[var(--border-subtle)] bg-[var(--surface-content)] p-2.5',
        className
      )}
    >
      <div className="flex flex-wrap items-center gap-1.5 text-[11px]">
        <span className="inline-flex items-center gap-1 rounded-full bg-[hsl(var(--success)/0.14)] px-2 py-0.5 font-medium text-[var(--status-success-text)]">
          <Plus className="size-3" />
          Added {summary.addedCount}
        </span>
        <span className="inline-flex items-center gap-1 rounded-full bg-[hsl(var(--info)/0.14)] px-2 py-0.5 font-medium text-[var(--status-info-text)]">
          <GitMerge className="size-3" />
          Merged {summary.updatedCount}
        </span>
        <span className="inline-flex items-center gap-1 rounded-full bg-[hsl(var(--warning)/0.16)] px-2 py-0.5 font-medium text-[var(--status-warning-text)]">
          <Archive className="size-3" />
          Archived {summary.archivedCount}
        </span>
        {summary.salvagedDecisionsCount > 0 ? (
          <span className="inline-flex items-center gap-1 rounded-full bg-[var(--surface-control)] px-2 py-0.5 font-medium text-foreground">
            <Sparkles className="size-3" />
            Salvaged {summary.salvagedDecisionsCount}
          </span>
        ) : null}
        {summary.blockedByReaddGuardCount > 0 ? (
          <span className="inline-flex items-center gap-1 rounded-full bg-[hsl(var(--destructive)/0.12)] px-2 py-0.5 font-medium text-[var(--status-danger-text)]">
            <ShieldAlert className="size-3" />
            Re-add blocked {summary.blockedByReaddGuardCount}
          </span>
        ) : null}

        <span className="ml-auto inline-flex items-center gap-1 font-mono text-[11px] text-muted-foreground">
          <span>{summary.lineCountBefore}</span>
          <ArrowRight className="size-3" />
          <span className="font-semibold text-foreground">
            {summary.lineCountAfter}
          </span>
          <span>({lineDeltaLabel})</span>
        </span>
      </div>

      {summary.notes.length > 0 ? (
        <ul className="space-y-1 border-t border-[var(--border-subtle)] pt-2 text-xs text-muted-foreground">
          {summary.notes.map((note, idx) => (
            <li key={`${idx}-${note.slice(0, 24)}`} className="flex gap-1.5">
              <span aria-hidden="true" className="text-muted-foreground/70">
                •
              </span>
              <span>{note}</span>
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  );
}
