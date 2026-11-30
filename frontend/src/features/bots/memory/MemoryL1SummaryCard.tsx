import { useMemo } from 'react';
import { useTranslation } from 'react-i18next';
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
  const { t } = useTranslation('bots');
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
      ? t('memory.l1.statusOverLimit')
      : severity === 'soft_exceeded'
        ? t('memory.l1.statusNearLimit')
        : t('memory.l1.statusOk');

  const severityTextClass =
    severity === 'hard_exceeded'
      ? 'text-[var(--status-danger-text)]'
      : severity === 'soft_exceeded'
        ? 'text-[var(--status-warning-text)]'
        : 'text-[var(--status-success-text)]';

  const gaugeFillClass =
    severity === 'hard_exceeded'
      ? 'bg-[hsl(var(--destructive))]'
      : severity === 'soft_exceeded'
        ? 'bg-[hsl(var(--warning))]'
        : 'bg-[hsl(var(--success))]';

  return (
    <section
      aria-label={t('memory.l1.title')}
      className="settings-surface flex flex-col gap-3 rounded-lg p-3.5 text-foreground"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <h3 className="text-sm font-semibold text-foreground">
            {t('memory.l1.title')}
          </h3>
          {snapshot?.memorySha256 ? (
            <span
              title={`MEMORY.md SHA-256: ${snapshot.memorySha256}`}
              className="font-mono text-2xs text-muted-foreground"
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
            <Sparkles className="size-3.5" aria-hidden="true" />
            {t('memory.l1.editSoul')}
          </Button>
          <Button
            type="button"
            variant="secondary"
            size="sm"
            onClick={() => onOpenHomeFile?.('MEMORY.md')}
            disabled={!onOpenHomeFile}
          >
            <FileEdit className="size-3.5" aria-hidden="true" />
            {t('memory.l1.editMemory')}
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
            <div className="rounded-md bg-[var(--surface-panel-subtle)] px-3 py-2">
              <div className="flex items-center gap-1.5 text-2xs font-medium text-muted-foreground">
                <Pin className="size-3.5" aria-hidden="true" />
                <span>{t('memory.l1.pinnedRulesLabel')}</span>
              </div>
              <p
                data-testid="pinned-rules-count"
                className="mt-1 font-mono text-lg font-semibold text-foreground"
              >
                {analysis.pinnedUndatedCount}
              </p>
              <p className="text-2xs text-muted-foreground">
                {t('memory.l1.pinnedRulesHint')}
              </p>
            </div>

            <div className="rounded-md bg-[var(--surface-panel-subtle)] px-3 py-2">
              <div className="flex items-center gap-1.5 text-2xs font-medium text-muted-foreground">
                <Calendar className="size-3.5" aria-hidden="true" />
                <span>{t('memory.l1.datedFactsLabel')}</span>
              </div>
              <p
                data-testid="dated-facts-count"
                className="mt-1 font-mono text-lg font-semibold text-foreground"
              >
                {analysis.datedFactsCount}
              </p>
              <p className="text-2xs text-muted-foreground">
                {t('memory.l1.datedFactsHint')}
              </p>
            </div>

            <div className="rounded-md bg-[var(--surface-panel-subtle)] px-3 py-2">
              <div className="flex items-center gap-1.5 text-2xs font-medium text-muted-foreground">
                <BookOpen className="size-3.5" aria-hidden="true" />
                <span>{t('memory.l1.topicsJournalsLabel')}</span>
              </div>
              <p className="mt-1 text-sm font-semibold text-foreground">
                {t('memory.l1.topicsJournalsValue', {
                  topics: snapshot?.topicFiles.length ?? 0,
                  journals: snapshot?.journalFiles.length ?? 0,
                })}
              </p>
              <p className="text-2xs text-muted-foreground">
                {t('memory.l1.topicsJournalsHint')}
              </p>
            </div>
          </div>

          <div
            data-testid="memory-line-cap-gauge"
            className="flex flex-col gap-1.5 rounded-md bg-[var(--surface-panel-subtle)] px-3 py-2.5"
          >
            <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
              <div className="flex items-center gap-2">
                <span className="font-medium text-foreground">
                  {t('memory.l1.lineCapTitle')}
                </span>
                <span className={cn('text-2xs font-medium', severityTextClass)}>
                  {severityLabel}
                </span>
              </div>
              <span className="font-mono text-xs text-muted-foreground">
                {t('memory.l1.lineCapSummary', {
                  count: lineCount,
                  soft: MEMORY_SOFT_LINE_CAP,
                  hard: MEMORY_HARD_LINE_CAP,
                })}
              </span>
            </div>

            <div
              role="progressbar"
              aria-label={t('memory.l1.lineCapProgressAria')}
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
                title={t('memory.l1.lineCapSoftTitle', {
                  soft: MEMORY_SOFT_LINE_CAP,
                })}
                className="absolute bottom-0 top-0 w-px bg-foreground/45"
                style={{ left: `${softMarkerPercent}%` }}
              />
            </div>
          </div>

          <div className="flex flex-col gap-1.5">
            <div className="flex items-center justify-between">
              <span className="text-xs font-medium text-muted-foreground">
                {t('memory.l1.topicFilesTitle')}
              </span>
              <span className="rounded-full bg-[var(--surface-control)] px-1.5 py-0.5 font-mono text-2xs text-muted-foreground">
                {snapshot?.topicFiles.length ?? 0}
              </span>
            </div>

            {snapshot && snapshot.topicFiles.length > 0 ? (
              <div className="space-y-1">
                {snapshot.topicFiles.map((topic) => (
                  <button
                    key={topic.relativePath}
                    type="button"
                    disabled={!onOpenHomeFile}
                    onClick={() => onOpenHomeFile?.(topic.relativePath)}
                    className="flex w-full items-center justify-between gap-2 rounded-md bg-[var(--surface-panel-subtle)] px-2.5 py-1.5 text-left text-xs transition-colors hover:bg-[var(--surface-control-hover)] disabled:cursor-default disabled:hover:bg-[var(--surface-panel-subtle)]"
                  >
                    <span className="flex min-w-0 items-center gap-1.5">
                      <FileText
                        className="size-3.5 shrink-0 text-muted-foreground"
                        aria-hidden="true"
                      />
                      <span className="truncate font-mono text-foreground">
                        {getFileDisplayName(topic.relativePath)}
                      </span>
                    </span>
                    <span className="shrink-0 font-mono text-2xs text-muted-foreground">
                      {topic.relativePath}
                    </span>
                  </button>
                ))}
              </div>
            ) : (
              <EmptyState
                size="compact"
                title={t('memory.l1.noTopicFiles')}
                description={t('memory.l1.noTopicFilesHint')}
                className="rounded-md bg-[var(--surface-panel-subtle)]"
              />
            )}
          </div>
        </>
      )}
    </section>
  );
}
