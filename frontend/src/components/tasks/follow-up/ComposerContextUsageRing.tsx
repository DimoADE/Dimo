import { memo, useCallback, useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from '@/components/ui/popover';
import { cn } from '@/lib/utils';
import {
  formatContextTokenCount,
  type ComposerContextUsageSummary,
} from './composerContextUsage';

const RING_SIZE = 14;
const RING_STROKE = 1.75;
const RING_RADIUS = (RING_SIZE - RING_STROKE) / 2;
const RING_CIRCUMFERENCE = 2 * Math.PI * RING_RADIUS;
const HOVER_OPEN_DELAY_MS = 150;
const HOVER_CLOSE_DELAY_MS = 100;

interface ComposerContextUsageRingProps {
  summary: ComposerContextUsageSummary;
}

export const ComposerContextUsageRing = memo(function ComposerContextUsageRing({
  summary,
}: ComposerContextUsageRingProps) {
  const { t } = useTranslation(['tasks']);
  const [open, setOpen] = useState(false);
  const hoverTimerRef = useRef<number | null>(null);
  const pinnedRef = useRef(false);

  const clearHoverTimer = useCallback(() => {
    if (hoverTimerRef.current !== null) {
      window.clearTimeout(hoverTimerRef.current);
      hoverTimerRef.current = null;
    }
  }, []);

  useEffect(() => clearHoverTimer, [clearHoverTimer]);

  const scheduleOpen = useCallback(
    (nextOpen: boolean, delayMs: number) => {
      clearHoverTimer();
      hoverTimerRef.current = window.setTimeout(() => {
        hoverTimerRef.current = null;
        setOpen(nextOpen);
      }, delayMs);
    },
    [clearHoverTimer]
  );

  const handleOpenChange = useCallback(
    (nextOpen: boolean) => {
      clearHoverTimer();
      if (!nextOpen) {
        pinnedRef.current = false;
      }
      setOpen(nextOpen);
    },
    [clearHoverTimer]
  );

  const handlePointerEnter = useCallback(
    (event: React.PointerEvent) => {
      if (event.pointerType !== 'mouse') return;
      if (pinnedRef.current) {
        clearHoverTimer();
        return;
      }
      scheduleOpen(true, HOVER_OPEN_DELAY_MS);
    },
    [clearHoverTimer, scheduleOpen]
  );

  const handlePointerLeave = useCallback(
    (event: React.PointerEvent) => {
      if (event.pointerType !== 'mouse' || pinnedRef.current) return;
      scheduleOpen(false, HOVER_CLOSE_DELAY_MS);
    },
    [scheduleOpen]
  );

  const usedLabel = formatContextTokenCount(summary.usedTokens);
  const windowLabel = formatContextTokenCount(summary.windowTokens);
  const triggerAriaLabel = t('tasks:contextUsage.triggerLabel', {
    percentage: summary.percentage,
    used: usedLabel,
    window: windowLabel,
  });
  const dashOffset =
    RING_CIRCUMFERENCE * (1 - summary.filledPercentage / 100);

  return (
    <Popover open={open} onOpenChange={handleOpenChange}>
      <PopoverTrigger asChild>
        <button
          type="button"
          data-testid="composer-context-usage-trigger"
          data-critical={summary.critical ? 'true' : 'false'}
          aria-label={triggerAriaLabel}
          className={cn(
            'composer-cockpit-footer-trigger shrink-0 justify-center px-1.5',
            summary.critical &&
              'text-destructive hover:text-destructive data-[state=open]:text-destructive'
          )}
          onPointerEnter={handlePointerEnter}
          onPointerLeave={handlePointerLeave}
          onMouseDown={(event) => {
            // Keep composer textarea focus intact when clicking the ring.
            event.preventDefault();
          }}
          onClick={(event) => {
            event.preventDefault();
            clearHoverTimer();
            if (open && pinnedRef.current) {
              pinnedRef.current = false;
              setOpen(false);
              return;
            }
            pinnedRef.current = true;
            setOpen(true);
          }}
          onKeyDown={(event) => {
            if (event.key === 'Escape') {
              clearHoverTimer();
              pinnedRef.current = false;
            }
          }}
        >
          <svg
            width={RING_SIZE}
            height={RING_SIZE}
            viewBox={`0 0 ${RING_SIZE} ${RING_SIZE}`}
            className="-rotate-90"
            aria-hidden="true"
          >
            <circle
              cx={RING_SIZE / 2}
              cy={RING_SIZE / 2}
              r={RING_RADIUS}
              fill="none"
              stroke="currentColor"
              strokeWidth={RING_STROKE}
              className="opacity-25"
            />
            <circle
              cx={RING_SIZE / 2}
              cy={RING_SIZE / 2}
              r={RING_RADIUS}
              fill="none"
              stroke="currentColor"
              strokeWidth={RING_STROKE}
              strokeDasharray={RING_CIRCUMFERENCE}
              strokeDashoffset={dashOffset}
              strokeLinecap="round"
            />
          </svg>
        </button>
      </PopoverTrigger>
      <PopoverContent
        side="top"
        align="end"
        sideOffset={8}
        data-testid="composer-context-usage-popover"
        className="w-72 rounded-lg p-3.5"
        onOpenAutoFocus={(event) => event.preventDefault()}
        onCloseAutoFocus={(event) => event.preventDefault()}
        onPointerEnter={handlePointerEnter}
        onPointerLeave={handlePointerLeave}
      >
        <div className="flex items-baseline justify-between gap-3">
          <span className="text-sm font-medium text-foreground">
            {t('tasks:contextUsage.title')}
          </span>
          <span className="text-sm text-muted-foreground tabular-nums">
            {usedLabel}/{windowLabel}
          </span>
        </div>

        <div
          role="progressbar"
          aria-valuenow={Math.round(summary.filledPercentage)}
          aria-valuemin={0}
          aria-valuemax={100}
          className="mt-2.5 h-1.5 w-full overflow-hidden rounded-full bg-muted"
        >
          <div
            className={cn(
              'h-full rounded-full transition-all duration-300 ease-out',
              summary.critical ? 'bg-destructive' : 'bg-foreground'
            )}
            style={{ width: `${summary.filledPercentage}%` }}
          />
        </div>

        {summary.countedRows.length > 0 ? (
          <ul
            className="mt-3 space-y-1.5 text-sm"
            data-testid="composer-context-usage-counted-rows"
          >
            {summary.countedRows.map((row) => (
              <li
                key={row.name}
                className="flex items-baseline justify-between gap-3"
              >
                <span className="min-w-0 truncate text-foreground">
                  {row.name}
                </span>
                <span className="shrink-0 text-muted-foreground tabular-nums">
                  {row.percentage}%
                </span>
              </li>
            ))}
          </ul>
        ) : (
          <p className="mt-2.5 text-xs text-muted-foreground tabular-nums">
            {t('tasks:contextUsage.usedPercentage', {
              percentage: summary.percentage,
            })}
          </p>
        )}

        {summary.deferredRows.length > 0 ? (
          <div
            className="mt-3 border-t border-border pt-3"
            data-testid="composer-context-usage-deferred-section"
          >
            <p className="text-xs text-muted-foreground">
              {t('tasks:contextUsage.deferredNote')}
            </p>
            <ul className="mt-2 space-y-1.5 text-sm">
              {summary.deferredRows.map((row) => (
                <li
                  key={row.name}
                  className="flex items-baseline justify-between gap-3"
                >
                  <span className="min-w-0 truncate text-muted-foreground">
                    {row.name}
                  </span>
                  <span className="shrink-0 text-muted-foreground tabular-nums">
                    {formatContextTokenCount(row.tokens)}
                  </span>
                </li>
              ))}
            </ul>
          </div>
        ) : null}

        {summary.estimated ? (
          <p
            className="mt-2.5 text-xs text-muted-foreground"
            data-testid="composer-context-usage-estimated-note"
          >
            {t('tasks:contextUsage.estimatedNote')}
          </p>
        ) : null}
      </PopoverContent>
    </Popover>
  );
});
