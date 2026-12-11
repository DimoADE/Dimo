import { useEffect, useMemo, useState } from 'react';
import { ArrowRightLeft, Bot, Check, Loader2, Search } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import type { BotRecord } from 'shared/types';
import { Button } from '@/components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { toast } from '@/components/ui/toast';
import { MemberBotAvatar } from '@/features/collaboration/MemberBotAvatar';
import { cn } from '@/lib/utils';
import { getBotAvatar } from '../api/botAvatarStore';
import {
  useBotsQuery,
  useHandSessionToBotMutation,
  useTransferWorkerMutation,
  type SessionHandToBotResult,
  type WorkerTransferResult,
} from '../api';

export interface BotHandoffDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  mode: 'bot-to-bot' | 'session-to-bot';
  /** Display title of the worker or workspace session being handed off. */
  title?: string | null;
  /** Optional branch / worktree metadata preview. */
  subtitle?: string | null;
  /** Required when `mode === 'bot-to-bot'`. */
  workerRunId?: string | null;
  /** Required when `mode === 'session-to-bot'`. */
  conversationId?: string | null;
  /** Optional bot ID to exclude (e.g. current owner bot for bot-to-bot transfer). */
  excludeBotId?: string | null;
  /** Optional pre-loaded bots list; falls back to `useBotsQuery()`. */
  bots?: readonly BotRecord[];
  onSuccess?: (
    result: WorkerTransferResult | SessionHandToBotResult,
    targetBot: BotRecord
  ) => void;
}

export function BotHandoffDialog({
  open,
  onOpenChange,
  mode,
  title,
  subtitle,
  workerRunId = null,
  conversationId = null,
  excludeBotId = null,
  bots: explicitBots,
  onSuccess,
}: BotHandoffDialogProps) {
  const { t } = useTranslation('bots');
  const { data: queriedBots = [], isLoading } = useBotsQuery(undefined, {
    enabled: open && !explicitBots,
  });
  const transferMutation = useTransferWorkerMutation();
  const handSessionMutation = useHandSessionToBotMutation();

  const [query, setQuery] = useState('');
  const [selectedBotId, setSelectedBotId] = useState<string | null>(null);
  const [note, setNote] = useState('');
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    setQuery('');
    setSelectedBotId(null);
    setNote('');
    setError(null);
  }, [open, workerRunId, conversationId, mode]);

  const candidateBots = useMemo(() => {
    const source = explicitBots ?? queriedBots;
    return source.filter(
      (b) => b.status !== 'archived' && b.id !== excludeBotId
    );
  }, [excludeBotId, explicitBots, queriedBots]);

  const filteredBots = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return candidateBots;
    return candidateBots.filter(
      (b) =>
        b.name.toLowerCase().includes(q) || b.slug.toLowerCase().includes(q)
    );
  }, [candidateBots, query]);

  const submitting =
    transferMutation.isPending || handSessionMutation.isPending;

  const handleConfirm = async () => {
    if (!selectedBotId || submitting) return;
    const targetBot = candidateBots.find((b) => b.id === selectedBotId);
    if (!targetBot) return;

    setError(null);
    const trimmedNote = note.trim() || null;

    try {
      if (mode === 'bot-to-bot') {
        if (!workerRunId) return;
        const result = await transferMutation.mutateAsync({
          workerRunId,
          targetBotId: targetBot.id,
          note: trimmedNote,
        });
        toast.success(
          t('workers.handoff.transferSuccess', { name: targetBot.name })
        );
        onSuccess?.(result, targetBot);
        onOpenChange(false);
      } else {
        if (!conversationId) return;
        const result = await handSessionMutation.mutateAsync({
          conversationId,
          targetBotId: targetBot.id,
          title: title ?? null,
          note: trimmedNote,
        });
        toast.success(
          t('workers.handoff.handOffSuccess', { name: targetBot.name })
        );
        onSuccess?.(result, targetBot);
        onOpenChange(false);
      }
    } catch (err) {
      setError(
        err instanceof Error ? err.message : t('workers.handoff.errorFallback')
      );
    }
  };

  const isTransfer = mode === 'bot-to-bot';
  const dialogTitle = isTransfer
    ? t('workers.handoff.transferTitle')
    : t('workers.handoff.sessionTitle');
  const dialogDescription = isTransfer
    ? t('workers.handoff.transferDescription')
    : t('workers.handoff.sessionDescription');
  const confirmLabel = isTransfer
    ? t('workers.handoff.confirmTransfer')
    : t('workers.handoff.confirmHandOff');

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-w-md" data-testid="bot-handoff-dialog">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2 text-base">
            {isTransfer ? (
              <ArrowRightLeft className="h-4 w-4 text-muted-foreground" />
            ) : (
              <Bot className="h-4 w-4 text-muted-foreground" />
            )}
            <span>{dialogTitle}</span>
          </DialogTitle>
          <DialogDescription>{dialogDescription}</DialogDescription>
        </DialogHeader>

        <div className="space-y-3">
          {(title || subtitle) && (
            <div className="rounded-lg border border-[var(--border-subtle)] bg-[var(--surface-subtle)] px-3 py-2 text-xs">
              {title ? (
                <p className="truncate font-medium text-foreground">{title}</p>
              ) : null}
              {subtitle ? (
                <p className="mt-0.5 truncate font-mono text-[11px] text-muted-foreground">
                  {subtitle}
                </p>
              ) : null}
            </div>
          )}

          {candidateBots.length > 5 ? (
            <div className="relative">
              <Search className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground" />
              <Input
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={t('workers.handoff.searchPlaceholder')}
                className="h-8 pl-8 text-xs"
              />
            </div>
          ) : null}

          <div
            className="max-h-56 space-y-1 overflow-y-auto pr-0.5"
            data-testid="bot-handoff-list"
            role="radiogroup"
            aria-label={dialogTitle}
          >
            {isLoading && filteredBots.length === 0 ? (
              <div className="flex items-center justify-center py-6 text-xs text-muted-foreground">
                <Loader2 className="mr-1.5 h-3.5 w-3.5 animate-spin" />
                {t('workers.handoff.submitting')}
              </div>
            ) : filteredBots.length === 0 ? (
              <p className="py-6 text-center text-xs text-muted-foreground">
                {t('workers.handoff.noBots')}
              </p>
            ) : (
              filteredBots.map((targetBot) => {
                const selected = selectedBotId === targetBot.id;
                const targetAvatar = getBotAvatar(targetBot.id, targetBot.name);
                return (
                  <button
                    key={targetBot.id}
                    type="button"
                    role="radio"
                    aria-checked={selected}
                    data-testid={`bot-handoff-option-${targetBot.id}`}
                    disabled={submitting}
                    onClick={() => setSelectedBotId(targetBot.id)}
                    className={cn(
                      'flex w-full items-center gap-2.5 rounded-lg border px-2.5 py-2 text-left transition-colors',
                      selected
                        ? 'border-foreground/30 bg-[var(--surface-control)]'
                        : 'border-transparent hover:bg-[var(--surface-subtle)]'
                    )}
                  >
                    <span
                      className={cn(
                        'flex h-4 w-4 shrink-0 items-center justify-center rounded-full border transition-colors',
                        selected
                          ? 'border-foreground bg-foreground text-background'
                          : 'border-[var(--border-subtle)] bg-background'
                      )}
                    >
                      {selected ? <Check className="h-2.5 w-2.5" /> : null}
                    </span>
                    <MemberBotAvatar
                      config={targetAvatar}
                      animated={false}
                      className="h-6 w-6 shrink-0"
                    />
                    <span className="min-w-0 flex-1 truncate text-sm font-medium text-foreground">
                      {targetBot.name}
                    </span>
                    {targetBot.defaultAgentId ? (
                      <span className="shrink-0 font-mono text-[11px] text-muted-foreground">
                        {targetBot.defaultAgentId}
                      </span>
                    ) : null}
                  </button>
                );
              })
            )}
          </div>

          <Input
            value={note}
            onChange={(e) => setNote(e.target.value)}
            disabled={submitting}
            data-testid="bot-handoff-note-input"
            placeholder={t('workers.handoff.notePlaceholder')}
            className="h-8 text-xs"
            onKeyDown={(e) => {
              if (e.key === 'Enter' && selectedBotId && !submitting) {
                e.preventDefault();
                void handleConfirm();
              }
            }}
          />

          {error ? (
            <p
              role="alert"
              className="text-xs text-[var(--status-danger-text)]"
            >
              {error}
            </p>
          ) : null}
        </div>

        <DialogFooter>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            disabled={submitting}
            onClick={() => onOpenChange(false)}
          >
            {t('workers.handoff.cancel')}
          </Button>
          <Button
            type="button"
            variant="primary"
            size="sm"
            data-testid="bot-handoff-confirm"
            disabled={!selectedBotId || submitting}
            onClick={() => void handleConfirm()}
          >
            {submitting ? (
              <>
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
                {t('workers.handoff.submitting')}
              </>
            ) : (
              confirmLabel
            )}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
