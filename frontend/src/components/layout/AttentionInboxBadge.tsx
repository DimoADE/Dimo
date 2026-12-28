import { useEffect, useMemo, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import {
  CircleAlert,
  Eye,
  Inbox,
  MessageCircleQuestion,
  ShieldQuestion,
  X,
  XCircle,
  ZapOff,
  type LucideIcon,
} from 'lucide-react';
import {
  AttentionItemKind,
  type AttentionDismissal,
  type AttentionInbox,
  type AttentionItem,
} from 'shared/types';
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from '@/components/ui/popover';
import {
  PulseInteractionCard,
  type PulseInteractionLabels,
} from '@/components/kanban/PulseInteractionForm';
import { attentionApi } from '@/lib/api/attention';
import { useOpenProjectSession } from '@/hooks/useOpenProjectSession';
import { usePulseDeckSnapshot } from '@/hooks/usePulseDeckSnapshot';
import { backendListen } from '@/lib/backendTransport';
import { getInvokeErrorMessage } from '@/lib/errors';
import { cn } from '@/lib/utils';
import { useWindowVisible } from '@/stores/windowFocusStore';

type SessionAttentionKind =
  | 'permission'
  | 'question'
  | 'notice'
  | 'warning'
  | 'error'
  | 'completed';

type SessionAttentionPayload = {
  projectId: string;
  workspaceId: string;
  sessionId: string;
  kind: SessionAttentionKind;
  title?: string | null;
  message?: string | null;
};

const POLL_MS = 15_000;
const inboxQueryKey = ['attention-inbox'] as const;

function occurrenceKey({
  kind,
  sessionId,
  happenedAtMs,
}: AttentionItem | AttentionDismissal) {
  return `${kind}:${sessionId}:${happenedAtMs}`;
}

const KIND_PRESENTATION: Record<
  AttentionItemKind,
  { icon: LucideIcon; labelKey: string; tone: 'blocking' | 'error' | 'info' }
> = {
  [AttentionItemKind.PENDING_PERMISSION]: {
    icon: ShieldQuestion,
    labelKey: 'attentionInbox.kindPermission',
    tone: 'blocking',
  },
  [AttentionItemKind.PENDING_QUESTION]: {
    icon: MessageCircleQuestion,
    labelKey: 'attentionInbox.kindQuestion',
    tone: 'blocking',
  },
  [AttentionItemKind.SESSION_NOTICE]: {
    icon: CircleAlert,
    labelKey: 'attentionInbox.kindNotice',
    tone: 'info',
  },
  [AttentionItemKind.TURN_COMPLETED]: {
    icon: Eye,
    labelKey: 'attentionInbox.kindCompleted',
    tone: 'info',
  },
  [AttentionItemKind.TURN_FAILED]: {
    icon: XCircle,
    labelKey: 'attentionInbox.kindFailed',
    tone: 'error',
  },
  [AttentionItemKind.TURN_INTERRUPTED]: {
    icon: ZapOff,
    labelKey: 'attentionInbox.kindInterrupted',
    tone: 'error',
  },
  [AttentionItemKind.IN_REVIEW]: {
    icon: Eye,
    labelKey: 'attentionInbox.kindInReview',
    tone: 'info',
  },
};

function useRelativeTime() {
  const { t } = useTranslation('statusbar');
  return (timestampMs: number | null) => {
    if (timestampMs === null) return null;
    const diffMs = Date.now() - timestampMs;
    if (diffMs < 60_000) {
      return t('attentionInbox.justNow', { defaultValue: 'just now' });
    }
    const minutes = Math.floor(diffMs / 60_000);
    if (minutes < 60) {
      return t('attentionInbox.minutesAgo', {
        count: minutes,
        defaultValue: `${minutes} min ago`,
      });
    }
    const hours = Math.floor(minutes / 60);
    if (hours < 24) {
      return t('attentionInbox.hoursAgo', {
        count: hours,
        defaultValue: `${hours} h ago`,
      });
    }
    const days = Math.floor(hours / 24);
    return t('attentionInbox.daysAgo', {
      count: days,
      defaultValue: `${days} d ago`,
    });
  };
}

function AttentionItemRow({
  item,
  onOpen,
  onDismiss,
}: {
  item: AttentionItem;
  onOpen: (item: AttentionItem) => void;
  onDismiss: (item: AttentionItem) => void;
}) {
  const { t } = useTranslation('statusbar');
  const relativeTime = useRelativeTime();
  const presentation = KIND_PRESENTATION[item.kind];
  const Icon = presentation.icon;
  const dismissLabel = t('attentionInbox.dismissItem', {
    defaultValue: 'Dismiss',
  });
  const title =
    item.sessionName ??
    item.agentType ??
    t('attentionInbox.unnamedSession', { defaultValue: 'Untitled session' });

  return (
    <div className="group flex w-full items-start gap-1 rounded-md transition-colors hover:bg-muted">
      <button
        type="button"
        onClick={() => onOpen(item)}
        className="flex min-w-0 flex-1 items-start gap-2.5 rounded-sm px-2 py-1.5 text-left focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
      >
        <Icon
          className={cn(
            'mt-0.5 size-4 shrink-0',
            presentation.tone === 'blocking'
              ? 'text-warning'
              : presentation.tone === 'error'
                ? 'text-destructive'
                : 'text-muted-foreground'
          )}
        />
        <span className="min-w-0 flex-1">
          <span className="flex items-baseline justify-between gap-2">
            <span className="truncate text-xs font-medium text-foreground">
              {title}
            </span>
            <span className="shrink-0 text-2xs text-muted-foreground tabular-nums">
              {relativeTime(item.happenedAtMs)}
            </span>
          </span>
          <span className="mt-0.5 flex items-center gap-1.5 text-xs text-muted-foreground">
            <span
              className={cn(
                presentation.tone === 'blocking' && 'text-warning',
                presentation.tone === 'error' && 'text-destructive'
              )}
            >
              {t(presentation.labelKey)}
            </span>
            <span className="opacity-50">·</span>
            <span className="truncate">{item.projectName}</span>
          </span>
          {item.detail ? (
            <span className="mt-0.5 block truncate text-xs text-muted-foreground/80">
              {item.detail}
            </span>
          ) : null}
        </span>
      </button>
      {presentation.tone !== 'blocking' ? (
        <button
          type="button"
          data-testid="attention-item-dismiss"
          onClick={() => onDismiss(item)}
          title={dismissLabel}
          aria-label={`${dismissLabel}: ${title}`}
          className="mt-1.5 mr-1 shrink-0 rounded-sm p-1 text-muted-foreground opacity-0 transition-opacity group-hover:opacity-100 hover:bg-muted-foreground/15 hover:text-foreground focus-visible:opacity-100 focus-visible:ring-2 focus-visible:ring-ring"
        >
          <X className="size-3.5" />
        </button>
      ) : null}
    </div>
  );
}

/**
 * Cross-project "needs me" inbox (status bar): inline Pulse user approvals &
 * typed ask-forms first, then pending permissions/questions, failed/interrupted
 * turns, and sessions waiting for review.
 */
export function AttentionInboxBadge() {
  const { t } = useTranslation('statusbar');
  const [open, setOpen] = useState(false);
  const [confirmClear, setConfirmClear] = useState(false);
  const [overlay, setOverlay] = useState<AttentionItem[]>([]);
  const [pending, setPending] = useState<Set<string>>(() => new Set());
  const [dismissError, setDismissError] = useState<string | null>(null);
  const [resolvedPulseIds, setResolvedPulseIds] = useState<Set<string>>(
    () => new Set()
  );
  const [pushSubscribed, setPushSubscribed] = useState(false);
  const windowVisible = useWindowVisible();
  const openProjectSession = useOpenProjectSession();
  const queryClient = useQueryClient();

  const { data } = useQuery({
    queryKey: inboxQueryKey,
    queryFn: () => attentionApi.list(),
    refetchInterval: !pushSubscribed && windowVisible ? POLL_MS : false,
    refetchOnWindowFocus: true,
    meta: { suppressGlobalError: true },
  });

  const { snapshot: pulseSnapshot, invalidateSnapshot } =
    usePulseDeckSnapshot();

  useEffect(() => {
    const pendingList = pulseSnapshot?.pendingInteractions;
    if (!pendingList) return;
    const activePendingIds = new Set(
      pendingList
        .filter((item) => !item.resolvedAt && item.status !== 'resolved')
        .map((item) => item.id)
    );
    setResolvedPulseIds((prev) => {
      if (prev.size === 0) return prev;
      let changed = false;
      const next = new Set<string>();
      prev.forEach((id) => {
        if (activePendingIds.has(id)) {
          next.add(id);
        } else {
          changed = true;
        }
      });
      return changed ? next : prev;
    });
  }, [pulseSnapshot?.pendingInteractions]);

  useEffect(() => {
    const disposers: Array<() => void> = [];
    let cancelled = false;
    let pushFailed = false;
    const refresh = () => {
      void queryClient.invalidateQueries({ queryKey: inboxQueryKey });
    };
    const listen = async <T,>(event: string, handler: (payload: T) => void) => {
      try {
        const dispose = await backendListen(event, handler);
        if (cancelled) dispose();
        else disposers.push(dispose);
      } catch {
        // A partial subscription must not disable the polling fallback.
        pushFailed = true;
        if (!cancelled) setPushSubscribed(false);
      }
    };
    void listen('workspace-sessions-changed', refresh);
    void listen('attention-inbox-changed', refresh);
    void listen<SessionAttentionPayload>(
      'desktop-session-attention',
      (payload) => {
        if (cancelled) return;
        if (!pushFailed) setPushSubscribed(true);
        refresh();
        if (
          payload.kind === 'permission' ||
          payload.kind === 'question' ||
          payload.kind === 'error'
        ) {
          return;
        }
        const kind =
          payload.kind === 'completed'
            ? AttentionItemKind.TURN_COMPLETED
            : AttentionItemKind.SESSION_NOTICE;
        setOverlay((current) => [
          {
            kind,
            sessionId: payload.sessionId,
            workspaceId: payload.workspaceId,
            taskId: payload.sessionId,
            projectId: payload.projectId,
            projectName: '',
            sessionName: payload.title ?? null,
            agentType: null,
            detail: payload.message ?? payload.title ?? null,
            happenedAtMs: Date.now(),
          },
          ...current.filter(
            (item) => item.sessionId !== payload.sessionId || item.kind !== kind
          ),
        ]);
      }
    );
    return () => {
      cancelled = true;
      setPushSubscribed(false);
      disposers.forEach((dispose) => dispose());
    };
  }, [queryClient]);

  const pendingPulseInteractions = useMemo(
    () =>
      (pulseSnapshot?.pendingInteractions ?? []).filter(
        (item) =>
          !resolvedPulseIds.has(item.id) &&
          !item.resolvedAt &&
          item.status !== 'resolved'
      ),
    [pulseSnapshot?.pendingInteractions, resolvedPulseIds]
  );

  const pulseLabels = useMemo<PulseInteractionLabels>(
    () => ({
      approve: t('attentionInbox.pulseApprove', { defaultValue: 'Approve' }),
      reject: t('attentionInbox.pulseReject', { defaultValue: 'Reject' }),
      acknowledge: t('attentionInbox.pulseAcknowledge', {
        defaultValue: 'Acknowledge',
      }),
      submit: t('attentionInbox.pulseSubmit', { defaultValue: 'Submit' }),
      decisionNoteAria: t('attentionInbox.pulseDecisionNote', {
        defaultValue: 'Decision note',
      }),
      decisionNotePlaceholder: t('attentionInbox.pulseOptionalNote', {
        defaultValue: 'Optional note…',
      }),
      noteRequiredError: t('attentionInbox.pulseNoteRequired', {
        defaultValue: 'Note is required for this decision.',
      }),
      selectPlaceholder: t('attentionInbox.pulseSelectPlaceholder', {
        defaultValue: 'Select…',
      }),
    }),
    [t]
  );

  const serverItems = pending.size
    ? (data?.items.filter((item) => !pending.has(occurrenceKey(item))) ?? [])
    : (data?.items ?? []);
  const items = [
    ...overlay.filter(
      (extra) => !serverItems.some((item) => item.sessionId === extra.sessionId)
    ),
    ...serverItems,
  ];
  const pulseBlockingCount = pendingPulseInteractions.filter(
    (item) => item.kind === 'approval' || item.kind === 'ask_form'
  ).length;
  const blockingCount = (data?.blockingCount ?? 0) + pulseBlockingCount;
  const totalCount = items.length + pendingPulseInteractions.length;
  const dismissible = items.filter(
    (item) => KIND_PRESENTATION[item.kind].tone !== 'blocking'
  );
  const dismissibleCount = dismissible.length;

  const handleOpen = (item: AttentionItem) => {
    setOpen(false);
    setConfirmClear(false);
    setOverlay((current) => current.filter((extra) => extra !== item));
    openProjectSession({
      projectId: item.projectId,
      workspaceId: item.workspaceId,
      sessionId: item.sessionId,
    });
  };

  const handlePulseResolved = (id: string) => {
    setResolvedPulseIds((prev) => {
      const next = new Set(prev);
      next.add(id);
      return next;
    });
    void invalidateSnapshot();
  };

  const dismiss = async (targets: AttentionItem[]) => {
    setConfirmClear(false);
    setDismissError(null);
    // A new push for the same session must survive this click.
    if (overlay.length) {
      const selected = new Set(targets);
      setOverlay((current) => current.filter((extra) => !selected.has(extra)));
    }
    const batch: AttentionDismissal[] = [];
    for (const { kind, sessionId, happenedAtMs } of targets) {
      if (
        kind === AttentionItemKind.TURN_FAILED ||
        kind === AttentionItemKind.TURN_INTERRUPTED ||
        kind === AttentionItemKind.IN_REVIEW
      ) {
        batch.push({ kind, sessionId, happenedAtMs });
      }
    }
    if (!batch.length) return;

    const keys = new Set(batch.map(occurrenceKey));
    setPending((current) => new Set([...current, ...keys]));
    try {
      await attentionApi.dismiss({ items: batch });
      queryClient.setQueryData<AttentionInbox>(
        inboxQueryKey,
        (current) =>
          current && {
            ...current,
            items: current.items.filter(
              (item) => !keys.has(occurrenceKey(item))
            ),
          }
      );
    } catch (error) {
      setDismissError(getInvokeErrorMessage(error));
    } finally {
      // Do not restore a stale snapshot over newer events or concurrent dismissals.
      setPending((current) => {
        const next = new Set(current);
        keys.forEach((key) => next.delete(key));
        return next;
      });
      void queryClient.invalidateQueries({ queryKey: inboxQueryKey });
    }
  };

  return (
    <Popover
      open={open}
      onOpenChange={(next) => {
        setOpen(next);
        if (!next) setConfirmClear(false);
      }}
    >
      <PopoverTrigger asChild>
        <button
          type="button"
          title={t('attentionInbox.title', {
            defaultValue: 'Needs your attention',
          })}
          data-testid="attention-inbox-trigger"
          className={cn(
            'inline-flex items-center gap-1 rounded-full px-1.5 text-[10px] tabular-nums transition-colors hover:opacity-80',
            blockingCount > 0
              ? 'text-warning'
              : totalCount > 0
                ? 'text-foreground'
                : 'text-muted-foreground'
          )}
        >
          <Inbox className="h-3 w-3" />
          {totalCount > 0 ? totalCount : null}
        </button>
      </PopoverTrigger>
      <PopoverContent
        align="end"
        side="top"
        className="w-96 border border-border bg-popover p-2"
        sideOffset={6}
      >
        <div className="mb-1 flex items-center justify-between gap-2 px-2 pt-1">
          <span className="text-xs font-semibold text-foreground">
            {t('attentionInbox.title', {
              defaultValue: 'Needs your attention',
            })}
          </span>
          <span className="flex items-center gap-2">
            {blockingCount > 0 ? (
              <span className="text-2xs text-warning tabular-nums">
                {t('attentionInbox.blockingCount', {
                  count: blockingCount,
                  defaultValue: `${blockingCount} blocking an agent`,
                })}
              </span>
            ) : null}
            {dismissibleCount > 0 ? (
              confirmClear ? (
                <span className="flex shrink-0 items-center gap-1">
                  <button
                    type="button"
                    data-testid="attention-clear-confirm"
                    onClick={() => void dismiss(dismissible)}
                    className="rounded-sm px-1.5 py-0.5 text-xs font-medium text-destructive tabular-nums transition-colors hover:bg-destructive/15 focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    {t('attentionInbox.clearConfirm', {
                      count: dismissibleCount,
                      defaultValue: `Clear ${dismissibleCount}`,
                    })}
                  </button>
                  <button
                    type="button"
                    data-testid="attention-clear-cancel"
                    onClick={() => setConfirmClear(false)}
                    className="rounded-sm px-1.5 py-0.5 text-xs text-muted-foreground transition-colors hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    {t('attentionInbox.clearCancel', {
                      defaultValue: 'Cancel',
                    })}
                  </button>
                </span>
              ) : (
                <button
                  type="button"
                  data-testid="attention-clear-all"
                  onClick={() => setConfirmClear(true)}
                  className="shrink-0 rounded-sm px-1.5 py-0.5 text-xs text-muted-foreground transition-colors hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
                >
                  {t('attentionInbox.clearAll', {
                    defaultValue: 'Clear all',
                  })}
                </button>
              )
            ) : null}
          </span>
        </div>
        {dismissError !== null ? (
          <p
            role="alert"
            className="break-words px-2 py-1 text-xs text-destructive"
          >
            {t('attentionInbox.dismissFailed', {
              message: dismissError,
              defaultValue: `Couldn't dismiss items. Try again. ${dismissError}`,
            })}
          </p>
        ) : null}
        {totalCount === 0 ? (
          <div className="px-2 py-4 text-center text-xs text-muted-foreground">
            {t('attentionInbox.empty', {
              defaultValue: 'Nothing needs your attention right now',
            })}
          </div>
        ) : (
          <div className="max-h-80 overflow-y-auto">
            {pendingPulseInteractions.map((interaction) => (
              <PulseInteractionCard
                key={`pulse:${interaction.id}`}
                interaction={interaction}
                onResolved={handlePulseResolved}
                labels={pulseLabels}
                className="mb-1.5"
              />
            ))}
            {items.map((item) => (
              <AttentionItemRow
                key={`${item.kind}:${item.sessionId}`}
                item={item}
                onOpen={handleOpen}
                onDismiss={(target) => void dismiss([target])}
              />
            ))}
          </div>
        )}
      </PopoverContent>
    </Popover>
  );
}
