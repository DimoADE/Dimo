import { useEffect, useState } from 'react';
import type { ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import {
  ArrowUp,
  Check,
  ChevronDown,
  ChevronsDown,
  ChevronsUp,
  Clock,
  Loader2,
  Pencil,
  Trash2,
  X,
} from 'lucide-react';
import type { QueuedMessage } from './sessionComposerQueue';
import type { ComposerSteerChannel } from './sessionComposerSteering';
import { cn } from '@/lib/utils';

export function formatCountdownTimer(
  deliverAt: string | null | undefined,
  nowMs: number
): string {
  if (!deliverAt) return '00:00';
  const targetMs = Date.parse(deliverAt);
  if (!Number.isFinite(targetMs)) return '00:00';
  const remainingSec = Math.max(0, Math.ceil((targetMs - nowMs) / 1000));
  const hours = Math.floor(remainingSec / 3600);
  const minutes = Math.floor((remainingSec % 3600) / 60);
  const seconds = remainingSec % 60;
  const mm = String(minutes).padStart(2, '0');
  const ss = String(seconds).padStart(2, '0');
  if (hours > 0) {
    return `${String(hours).padStart(2, '0')}:${mm}:${ss}`;
  }
  return `${mm}:${ss}`;
}

interface MessageQueueIndicatorProps {
  isQueued?: boolean;
  queuedMessages?: QueuedMessage[];
  delayedMessages?: QueuedMessage[];
  editingMessageId?: string | null;
  isAttemptRunning?: boolean;
  canSteerQueued?: boolean;
  steerChannel?: ComposerSteerChannel | null;
  steeringQueued?: boolean;
  embedded?: boolean;
  onSteerQueuedMessage?: (message: QueuedMessage) => void;
  onEditQueuedMessage?: (message: QueuedMessage) => void;
  onCancelEditQueuedMessage?: () => void;
  onDeleteQueuedMessage?: (message: QueuedMessage) => void;
  onMoveQueuedMessage?: (message: QueuedMessage, direction: -1 | 1) => void;
  onDelayQueuedMessage?: (message: QueuedMessage, delaySeconds: number) => void;
}

export function MessageQueueIndicator({
  isQueued,
  queuedMessages = [],
  delayedMessages = [],
  editingMessageId = null,
  isAttemptRunning,
  canSteerQueued = false,
  steerChannel = null,
  steeringQueued = false,
  embedded = false,
  onSteerQueuedMessage,
  onEditQueuedMessage,
  onCancelEditQueuedMessage,
  onDeleteQueuedMessage,
  onMoveQueuedMessage,
  onDelayQueuedMessage,
}: MessageQueueIndicatorProps) {
  const { t } = useTranslation(['tasks', 'common']);
  const [expanded, setExpanded] = useState(false);
  const [delayedExpanded, setDelayedExpanded] = useState(true);
  const [delayingMessageId, setDelayingMessageId] = useState<string | null>(
    null
  );
  const [delayMinutesInput, setDelayMinutesInput] = useState('5');
  const [nowMs, setNowMs] = useState(() => Date.now());

  const hasNormalQueue =
    (isQueued ?? queuedMessages.length > 0) && queuedMessages.length > 0;
  const hasDelayedQueue = delayedMessages.length > 0;

  useEffect(() => {
    if (!hasDelayedQueue) return;
    setNowMs(Date.now());
    const timer = window.setInterval(() => {
      setNowMs(Date.now());
    }, 1000);
    return () => window.clearInterval(timer);
  }, [hasDelayedQueue]);

  if (!hasNormalQueue && !hasDelayedQueue) return null;

  const submitDelayMinutes = (message: QueuedMessage) => {
    const minutes = Number(delayMinutesInput.trim());
    if (!Number.isFinite(minutes) || minutes <= 0) return;
    const delaySeconds = Math.max(1, Math.round(minutes * 60));
    onDelayQueuedMessage?.(message, delaySeconds);
    setDelayingMessageId(null);
  };

  const firstQueuedIndex = queuedMessages.findIndex(
    (item) => item.status === 'queued'
  );
  const headQueuedMessage =
    firstQueuedIndex >= 0 ? queuedMessages[firstQueuedIndex] : null;
  const isHeadEditing = Boolean(
    headQueuedMessage &&
      (headQueuedMessage.isEditing || editingMessageId === headQueuedMessage.id)
  );
  const isHeadBlockingQueue = Boolean(
    headQueuedMessage &&
      (headQueuedMessage.blockedByEdit ||
        (isHeadEditing && isAttemptRunning === false))
  );

  const renderNormalItems = (listClassName: string) => (
    <ol className={listClassName}>
      {queuedMessages.map((message, index) => {
        const claimed = message.status === 'claimed';
        const isEditing = Boolean(
          message.isEditing || editingMessageId === message.id
        );
        const isBlocked = Boolean(
          message.blockedByEdit ||
            (isHeadBlockingQueue &&
              message.status === 'queued' &&
              index >= firstQueuedIndex)
        );
        const isTrailingBlocked = isBlocked && !isEditing;
        const isDelayInputOpen = delayingMessageId === message.id;
        return (
          <li
            key={message.id}
            className={
              embedded
                ? 'composer-cockpit-row'
                : 'flex min-h-9 items-center gap-2 px-2.5 py-1.5'
            }
          >
            <span className="w-4 flex-none text-center text-[11px] tabular-nums text-muted-foreground">
              {claimed ? (
                <Loader2
                  className="mx-auto h-3 w-3 animate-spin motion-reduce:animate-none"
                  aria-label={t('messageQueue.sending')}
                />
              ) : (
                index + 1
              )}
            </span>
            <span className="min-w-0 flex-1 truncate text-xs text-foreground">
              {message.data.message || t('messageQueue.attachmentOnly')}
            </span>
            {isEditing && isBlocked ? (
              <span
                data-testid={`queued-edit-blocked-badge-${message.id}`}
                className="inline-flex flex-none items-center rounded bg-warning/15 px-1.5 py-0.5 text-[10px] font-medium text-warning"
              >
                {t('messageQueue.editBlocked')}
              </span>
            ) : isEditing ? (
              <span
                data-testid={`queued-editing-badge-${message.id}`}
                className="inline-flex flex-none items-center rounded bg-warning/15 px-1.5 py-0.5 text-[10px] font-medium text-warning"
              >
                {t('messageQueue.editing')}
              </span>
            ) : isTrailingBlocked ? (
              <span
                data-testid={`queued-blocked-badge-${message.id}`}
                className="inline-flex flex-none items-center rounded bg-warning/15 px-1.5 py-0.5 text-[10px] font-medium text-warning"
              >
                {t('messageQueue.blockedByEdit')}
              </span>
            ) : null}
            {message.data.images.length > 0 ? (
              <span className="flex-none text-[11px] tabular-nums text-muted-foreground">
                +{message.data.images.length}
              </span>
            ) : null}
            <div className="flex flex-none items-center gap-0.5">
              {isEditing && onCancelEditQueuedMessage ? (
                <QueueAction
                  label={t('messageQueue.cancelEdit')}
                  testId={`cancel-edit-queued-message-${message.id}`}
                  disabled={claimed}
                  onClick={onCancelEditQueuedMessage}
                >
                  <X className="h-3.5 w-3.5" />
                </QueueAction>
              ) : (
                <QueueAction
                  label={t('messageQueue.editMessage')}
                  disabled={claimed || !onEditQueuedMessage}
                  onClick={() => onEditQueuedMessage?.(message)}
                >
                  <Pencil className="h-3.5 w-3.5" />
                </QueueAction>
              )}
              <div
                className="inline-flex items-center gap-0.5"
                onBlur={(event) => {
                  if (
                    isDelayInputOpen &&
                    !event.currentTarget.contains(
                      event.relatedTarget as Node | null
                    )
                  ) {
                    setDelayingMessageId(null);
                  }
                }}
              >
                <QueueAction
                  label={t('messageQueue.delaySend')}
                  testId={`delay-queued-message-${message.id}`}
                  disabled={
                    claimed || isBlocked || isEditing || !onDelayQueuedMessage
                  }
                  onClick={() => {
                    if (isDelayInputOpen) {
                      setDelayingMessageId(null);
                    } else {
                      setDelayMinutesInput('5');
                      setDelayingMessageId(message.id);
                    }
                  }}
                >
                  <Clock className="h-3.5 w-3.5" />
                </QueueAction>
                {isDelayInputOpen ? (
                  <>
                    <input
                      type="number"
                      min={1}
                      step={1}
                      autoFocus
                      data-testid={`delay-minutes-input-${message.id}`}
                      value={delayMinutesInput}
                      onChange={(event) =>
                        setDelayMinutesInput(event.target.value)
                      }
                      onKeyDown={(event) => {
                        if (event.key === 'Enter') {
                          event.preventDefault();
                          event.stopPropagation();
                          submitDelayMinutes(message);
                        } else if (event.key === 'Escape') {
                          event.preventDefault();
                          event.stopPropagation();
                          setDelayingMessageId(null);
                        }
                      }}
                      placeholder={t('messageQueue.delayMinutesPlaceholder')}
                      aria-label={t('messageQueue.delayMinutesPlaceholder')}
                      className="h-6 w-12 rounded border border-border bg-background px-1.5 text-[11px] tabular-nums text-foreground focus:border-primary focus:outline-none"
                    />
                    <span className="select-none px-0.5 text-[11px] text-muted-foreground">
                      {t('messageQueue.delayMinutesUnit')}
                    </span>
                    <QueueAction
                      label={t('messageQueue.confirmDelay')}
                      testId={`confirm-delay-queued-message-${message.id}`}
                      disabled={
                        !Number.isFinite(Number(delayMinutesInput.trim())) ||
                        Number(delayMinutesInput.trim()) <= 0
                      }
                      onClick={() => submitDelayMinutes(message)}
                    >
                      <Check className="h-3.5 w-3.5" />
                    </QueueAction>
                  </>
                ) : null}
              </div>
              <QueueAction
                label={t('messageQueue.deleteMessage')}
                disabled={claimed || !onDeleteQueuedMessage}
                onClick={() => onDeleteQueuedMessage?.(message)}
              >
                <Trash2 className="h-3.5 w-3.5" />
              </QueueAction>
              {canSteerQueued ? (
                <QueueAction
                  testId={`steer-queued-message-${message.id}`}
                  label={
                    steerChannel === 'interrupt_restart'
                      ? t('messageQueue.steerInterruptRestart')
                      : t('messageQueue.steer')
                  }
                  disabled={
                    claimed ||
                    isBlocked ||
                    isEditing ||
                    steeringQueued ||
                    !onSteerQueuedMessage
                  }
                  onClick={() => onSteerQueuedMessage?.(message)}
                >
                  <ArrowUp className="h-3.5 w-3.5" />
                </QueueAction>
              ) : null}
              <QueueAction
                label={t('messageQueue.moveUp')}
                disabled={
                  claimed ||
                  isBlocked ||
                  isEditing ||
                  index === 0 ||
                  !onMoveQueuedMessage
                }
                onClick={() => onMoveQueuedMessage?.(message, -1)}
              >
                <ChevronsUp className="h-3.5 w-3.5" />
              </QueueAction>
              <QueueAction
                label={t('messageQueue.moveDown')}
                disabled={
                  claimed ||
                  isBlocked ||
                  isEditing ||
                  index === queuedMessages.length - 1 ||
                  !onMoveQueuedMessage
                }
                onClick={() => onMoveQueuedMessage?.(message, 1)}
              >
                <ChevronsDown className="h-3.5 w-3.5" />
              </QueueAction>
            </div>
          </li>
        );
      })}
    </ol>
  );

  const renderDelayedItems = (listClassName: string) => (
    <ol className={listClassName}>
      {delayedMessages.map((message, index) => {
        const claimed = message.status === 'claimed';
        const isEditing = Boolean(
          message.isEditing || editingMessageId === message.id
        );
        return (
          <li
            key={message.id}
            className={
              embedded
                ? 'composer-cockpit-row'
                : 'flex min-h-9 items-center gap-2 px-2.5 py-1.5'
            }
          >
            <span className="w-4 flex-none text-center text-[11px] tabular-nums text-muted-foreground">
              {claimed ? (
                <Loader2
                  className="mx-auto h-3 w-3 animate-spin motion-reduce:animate-none"
                  aria-label={t('messageQueue.sending')}
                />
              ) : (
                index + 1
              )}
            </span>
            <span className="min-w-0 flex-1 truncate text-xs text-foreground">
              {message.data.message || t('messageQueue.attachmentOnly')}
            </span>
            {isEditing ? (
              <span
                data-testid={`queued-editing-badge-${message.id}`}
                className="inline-flex flex-none items-center rounded bg-warning/15 px-1.5 py-0.5 text-[10px] font-medium text-warning"
              >
                {t('messageQueue.editing')}
              </span>
            ) : null}
            {message.data.images.length > 0 ? (
              <span className="flex-none text-[11px] tabular-nums text-muted-foreground">
                +{message.data.images.length}
              </span>
            ) : null}
            <div className="flex flex-none items-center gap-1">
              <span
                className="inline-flex items-center gap-1 rounded bg-info/10 px-1.5 py-0.5 font-mono text-[11px] font-medium tabular-nums text-info"
                data-testid={`delayed-countdown-${message.id}`}
              >
                <Clock className="h-3 w-3" />
                {formatCountdownTimer(message.deliverAt, nowMs)}
              </span>
              {isEditing && onCancelEditQueuedMessage ? (
                <QueueAction
                  label={t('messageQueue.cancelEdit')}
                  testId={`cancel-edit-queued-message-${message.id}`}
                  disabled={claimed}
                  onClick={onCancelEditQueuedMessage}
                >
                  <X className="h-3.5 w-3.5" />
                </QueueAction>
              ) : onEditQueuedMessage ? (
                <QueueAction
                  label={t('messageQueue.editMessage')}
                  disabled={claimed}
                  onClick={() => onEditQueuedMessage(message)}
                >
                  <Pencil className="h-3.5 w-3.5" />
                </QueueAction>
              ) : null}
              {onDeleteQueuedMessage ? (
                <QueueAction
                  label={t('messageQueue.deleteMessage')}
                  disabled={claimed}
                  onClick={() => onDeleteQueuedMessage(message)}
                >
                  <Trash2 className="h-3.5 w-3.5" />
                </QueueAction>
              ) : null}
            </div>
          </li>
        );
      })}
    </ol>
  );

  if (embedded) {
    return (
      <div className="composer-cockpit-section">
        {hasNormalQueue ? (
          <div data-testid="normal-message-queue">
            {renderNormalItems('m-0 list-none p-0')}
          </div>
        ) : null}
        {hasDelayedQueue ? (
          <div data-testid="delayed-message-queue">
            {hasNormalQueue ? (
              <div className="composer-cockpit-subbar flex items-center gap-1.5 px-3 py-1 text-[11px] tabular-nums text-muted-foreground">
                <Clock className="h-3 w-3 flex-none text-info" />
                <span>
                  {t('messageQueue.delayedDescriptionCount', {
                    count: delayedMessages.length,
                  })}
                </span>
              </div>
            ) : null}
            {renderDelayedItems('m-0 list-none p-0')}
          </div>
        ) : null}
      </div>
    );
  }

  return (
    <div className="space-y-1.5">
      {hasNormalQueue ? (
        <div
          className="overflow-hidden rounded-lg border border-border bg-muted/55 text-sm text-muted-foreground"
          data-testid="normal-message-queue"
        >
          <button
            type="button"
            className="flex min-h-8 w-full items-center gap-2 px-2.5 text-left hover:bg-muted/80"
            onClick={() => setExpanded((value) => !value)}
            aria-expanded={expanded}
          >
            <Clock className="h-3.5 w-3.5 flex-none" />
            <span className="min-w-0 flex-1 truncate font-medium text-foreground/90">
              {t('messageQueue.descriptionCount', {
                count: queuedMessages.length,
              })}
            </span>
            <ChevronDown
              className={cn(
                'h-3.5 w-3.5 flex-none transition-transform motion-reduce:transition-none',
                expanded && 'rotate-180'
              )}
            />
          </button>

          {expanded
            ? renderNormalItems('divide-y divide-border border-t border-border')
            : null}
        </div>
      ) : null}

      {hasDelayedQueue ? (
        <div
          className="overflow-hidden rounded-lg border border-border bg-muted/55 text-sm text-muted-foreground"
          data-testid="delayed-message-queue"
        >
          <button
            type="button"
            className="flex min-h-8 w-full items-center gap-2 px-2.5 text-left hover:bg-muted/80"
            onClick={() => setDelayedExpanded((value) => !value)}
            aria-expanded={delayedExpanded}
          >
            <Clock className="h-3.5 w-3.5 flex-none text-info" />
            <span className="min-w-0 flex-1 truncate font-medium text-foreground/90">
              {t('messageQueue.delayedDescriptionCount', {
                count: delayedMessages.length,
              })}
            </span>
            <ChevronDown
              className={cn(
                'h-3.5 w-3.5 flex-none transition-transform motion-reduce:transition-none',
                delayedExpanded && 'rotate-180'
              )}
            />
          </button>

          {delayedExpanded
            ? renderDelayedItems(
                'divide-y divide-border border-t border-border'
              )
            : null}
        </div>
      ) : null}
    </div>
  );
}

function QueueAction({
  label,
  testId,
  disabled,
  onClick,
  children,
}: {
  label: string;
  testId?: string;
  disabled: boolean;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      data-testid={testId}
      className="rounded-md p-1 hover:bg-background/80 disabled:cursor-not-allowed disabled:opacity-35"
      onClick={onClick}
      disabled={disabled}
      aria-label={label}
      title={label}
    >
      {children}
    </button>
  );
}
