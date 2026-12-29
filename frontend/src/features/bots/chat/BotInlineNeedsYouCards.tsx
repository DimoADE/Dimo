import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
  AlertCircle,
  ChevronDown,
  ChevronRight,
  RotateCcw,
  X,
} from 'lucide-react';
import type { BotItemRecord } from 'shared/types';
import { Button } from '@/components/ui/button';
import { NeedsYouResolutionCard } from '../items-workers/NeedsYouResolutionCard';

export interface BotWakeFailureNotice {
  id: string;
  eventKind: string;
  reason: string;
  retryable: boolean;
}

export interface WakeFailureBannerProps {
  botName: string;
  failure: BotWakeFailureNotice;
  testId?: string;
  onDismiss?: (id: string) => void;
  onRetry?: (failure: BotWakeFailureNotice) => void;
}

export function WakeFailureBanner({
  botName,
  failure,
  testId = 'bot-chat-wake-failure',
  onDismiss,
  onRetry,
}: WakeFailureBannerProps) {
  const { t } = useTranslation('bots');
  return (
    <div
      role="alert"
      data-testid={testId}
      className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-[var(--status-warning-border)] bg-[var(--status-warning-bg)] px-3 py-2 text-xs"
    >
      <div className="flex min-w-0 flex-1 items-center gap-2">
        <AlertCircle
          className="h-3.5 w-3.5 shrink-0 text-[var(--status-warning-text)]"
          aria-hidden="true"
        />
        <span className="truncate text-foreground">
          {t('chat.internalWakeFailed', {
            bot: botName,
            reason: failure.reason,
            defaultValue: `${botName} could not resume automatically: ${failure.reason}`,
          })}
        </span>
      </div>
      <div className="flex shrink-0 items-center gap-1">
        {failure.retryable && onRetry ? (
          <Button
            type="button"
            size="xs"
            variant="outline"
            onClick={() => onRetry(failure)}
          >
            <RotateCcw className="mr-1 h-3 w-3" aria-hidden="true" />
            {t('common.retry', { defaultValue: 'Retry' })}
          </Button>
        ) : null}
        {onDismiss ? (
          <Button
            type="button"
            size="xs"
            variant="ghost"
            aria-label={t('common.dismiss', { defaultValue: 'Dismiss' })}
            onClick={() => onDismiss(failure.id)}
          >
            <X className="h-3 w-3" aria-hidden="true" />
          </Button>
        ) : null}
      </div>
    </div>
  );
}

export interface BotInlineNeedsYouCardsProps {
  botName: string;
  items: BotItemRecord[];
  wakeFailures?: BotWakeFailureNotice[];
  onDismissWakeFailure?: (id: string) => void;
  onRetryWakeFailure?: (failure: BotWakeFailureNotice) => void;
}

export function BotInlineNeedsYouCards({
  botName,
  items,
  wakeFailures = [],
  onDismissWakeFailure,
  onRetryWakeFailure,
}: BotInlineNeedsYouCardsProps) {
  const { t } = useTranslation('bots');
  const [expanded, setExpanded] = useState(false);

  useEffect(() => {
    if (items.length <= 1 && expanded) {
      setExpanded(false);
    }
  }, [expanded, items.length]);

  if (items.length === 0 && wakeFailures.length === 0) {
    return null;
  }

  const visibleItems =
    items.length > 1 && !expanded ? items.slice(0, 1) : items;

  return (
    <div
      className="flex flex-col gap-2 py-2"
      data-testid="bot-chat-inline-needs-you-section"
    >
      {wakeFailures.map((failure) => (
        <WakeFailureBanner
          key={failure.id}
          botName={botName}
          failure={failure}
          onDismiss={onDismissWakeFailure}
          onRetry={onRetryWakeFailure}
        />
      ))}

      {items.length > 1 ? (
        <button
          type="button"
          data-testid="bot-chat-inline-needs-you-toggle"
          onClick={() => setExpanded((prev) => !prev)}
          className="inline-flex w-fit items-center gap-1 rounded-md px-1.5 py-0.5 text-xs font-medium text-muted-foreground transition-colors hover:bg-[var(--surface-control)] hover:text-foreground"
        >
          {expanded ? (
            <ChevronDown className="h-3.5 w-3.5" aria-hidden="true" />
          ) : (
            <ChevronRight className="h-3.5 w-3.5" aria-hidden="true" />
          )}
          <span className="tabular-nums">
            {expanded
              ? t('chat.needsYouInline.collapse', {
                  count: items.length,
                  defaultValue: `Show fewer (${items.length} pending)`,
                })
              : t('chat.needsYouInline.expand', {
                  count: items.length - 1,
                  defaultValue: `Show ${items.length - 1} more pending confirmation(s)`,
                })}
          </span>
        </button>
      ) : null}

      {visibleItems.map((item) => (
        <div
          key={item.id}
          data-testid={`bot-chat-inline-needs-you-card-${item.id}`}
          className="flex flex-col gap-1"
        >
          <div className="px-1 text-xs font-medium text-foreground">
            {item.title}
          </div>
          <NeedsYouResolutionCard item={item} />
        </div>
      ))}
    </div>
  );
}
