import { useTranslation } from 'react-i18next';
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
  const { t } = useTranslation('bots');
  const lineDelta = summary.lineCountAfter - summary.lineCountBefore;
  const lineDeltaLabel =
    lineDelta === 0
      ? t('memory.diff.linesDeltaZero')
      : lineDelta > 0
        ? t('memory.diff.linesDeltaPos', { count: lineDelta })
        : t('memory.diff.linesDeltaNeg', { count: lineDelta });

  return (
    <div
      data-testid="memory-tidy-diff-card"
      className={cn(
        'flex flex-col gap-2 rounded-md bg-[var(--surface-panel-subtle)] p-2.5',
        className
      )}
    >
      <div className="flex flex-wrap items-center gap-2 text-2xs">
        <span className="inline-flex items-center gap-1 font-medium text-[var(--status-success-text)]">
          <Plus className="size-3" aria-hidden="true" />
          {t('memory.diff.added', { count: summary.addedCount })}
        </span>
        <span className="inline-flex items-center gap-1 font-medium text-[var(--status-info-text)]">
          <GitMerge className="size-3" aria-hidden="true" />
          {t('memory.diff.merged', { count: summary.updatedCount })}
        </span>
        <span className="inline-flex items-center gap-1 font-medium text-[var(--status-warning-text)]">
          <Archive className="size-3" aria-hidden="true" />
          {t('memory.diff.archived', { count: summary.archivedCount })}
        </span>
        {summary.salvagedDecisionsCount > 0 ? (
          <span className="inline-flex items-center gap-1 font-medium text-foreground">
            <Sparkles className="size-3" aria-hidden="true" />
            {t('memory.diff.salvaged', {
              count: summary.salvagedDecisionsCount,
            })}
          </span>
        ) : null}
        {summary.blockedByReaddGuardCount > 0 ? (
          <span className="inline-flex items-center gap-1 font-medium text-[var(--status-danger-text)]">
            <ShieldAlert className="size-3" aria-hidden="true" />
            {t('memory.diff.blocked', {
              count: summary.blockedByReaddGuardCount,
            })}
          </span>
        ) : null}

        <span className="ml-auto inline-flex items-center gap-1 font-mono text-2xs text-muted-foreground">
          <span>{summary.lineCountBefore}</span>
          <ArrowRight className="size-3" aria-hidden="true" />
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
