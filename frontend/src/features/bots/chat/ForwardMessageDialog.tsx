import { useEffect, useMemo, useState } from 'react';
import { Check, Forward, Loader2, Search } from 'lucide-react';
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
import { MemberBotAvatar } from '@/features/collaboration/MemberBotAvatar';
import { useBackendTransport } from '@/lib/transport';
import { cn } from '@/lib/utils';
import { getBotAvatar } from '../api/botAvatarStore';
import { sendBotChat } from '../api/botV2Api';
import { useBotsQuery } from '../api/botV2Queries';
import {
  formatForwardedMessagePayload,
  recordMessageForwards,
} from './forwardedMessage';

export interface ForwardMessageDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  scopeKey: string;
  messageId: string;
  content: string;
  /** Human-readable source label shown on the receiving Bot side (e.g. current Bot or Group name). */
  sourceLabel: string;
  /** Optional bot ID to exclude (e.g. the current Bot in a 1-on-1 DM). */
  excludeBotId?: string | null;
  /** Optional pre-loaded bots list; falls back to `useBotsQuery()`. */
  bots?: readonly BotRecord[];
}

export function ForwardMessageDialog({
  open,
  onOpenChange,
  scopeKey,
  messageId,
  content,
  sourceLabel,
  excludeBotId = null,
  bots: explicitBots,
}: ForwardMessageDialogProps) {
  const { t } = useTranslation('bots');
  const transport = useBackendTransport();
  const { data: queriedBots = [] } = useBotsQuery(undefined, {
    enabled: open && !explicitBots,
  });

  const [query, setQuery] = useState('');
  const [selectedBotIds, setSelectedBotIds] = useState<string[]>([]);
  const [note, setNote] = useState('');
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    setQuery('');
    setSelectedBotIds([]);
    setNote('');
    setSubmitting(false);
    setError(null);
  }, [open, messageId]);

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

  const toggleBot = (botId: string) => {
    setSelectedBotIds((prev) =>
      prev.includes(botId)
        ? prev.filter((id) => id !== botId)
        : [...prev, botId]
    );
  };

  const handleConfirm = async () => {
    if (selectedBotIds.length === 0 || submitting) return;
    const selectedBots = candidateBots.filter((b) =>
      selectedBotIds.includes(b.id)
    );
    if (selectedBots.length === 0) return;

    setSubmitting(true);
    setError(null);
    const payload = formatForwardedMessagePayload({
      fromLabel: sourceLabel,
      content,
      note,
    });

    const results = await Promise.allSettled(
      selectedBots.map(async (target) => {
        await sendBotChat(transport, target.id, payload);
        return { botId: target.id, botName: target.name };
      })
    );

    const succeeded: Array<{ botId: string; botName: string }> = [];
    const failedNames: string[] = [];

    results.forEach((res, idx) => {
      if (res.status === 'fulfilled') {
        succeeded.push(res.value);
      } else {
        failedNames.push(selectedBots[idx]?.name ?? selectedBots[idx]?.id ?? '');
      }
    });

    if (succeeded.length > 0) {
      recordMessageForwards(scopeKey, messageId, succeeded);
    }

    setSubmitting(false);
    if (failedNames.length > 0) {
      setError(
        t('chat.forward.partialError', {
          names: failedNames.join('、'),
          defaultValue: `Failed to forward to: ${failedNames.join(', ')}`,
        })
      );
      return;
    }
    onOpenChange(false);
  };

  const previewText = content.trim().replace(/\s+/g, ' ');

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        className="max-w-md"
        data-testid="forward-message-dialog"
      >
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2 text-base">
            <Forward className="h-4 w-4 text-muted-foreground" />
            <span>
              {t('chat.forward.dialogTitle', {
                defaultValue: 'Forward to assistant',
              })}
            </span>
          </DialogTitle>
          <DialogDescription>
            {t('chat.forward.dialogDescription', {
              defaultValue:
                'Choose one or more assistants to receive this message.',
            })}
          </DialogDescription>
        </DialogHeader>

        <div className="space-y-3">
          {previewText ? (
            <div className="rounded-lg border border-[var(--border-subtle)] bg-[var(--surface-subtle)] px-3 py-2 text-xs text-muted-foreground">
              <p className="line-clamp-2 break-words">{previewText}</p>
            </div>
          ) : null}

          {candidateBots.length > 5 ? (
            <div className="relative">
              <Search className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground" />
              <Input
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={t('chat.forward.searchPlaceholder', {
                  defaultValue: 'Search assistants…',
                })}
                className="h-8 pl-8 text-xs"
              />
            </div>
          ) : null}

          <div
            className="max-h-56 space-y-1 overflow-y-auto pr-0.5"
            data-testid="forward-bot-list"
          >
            {filteredBots.length === 0 ? (
              <p className="py-6 text-center text-xs text-muted-foreground">
                {t('chat.forward.noBots', {
                  defaultValue: 'No other assistants available to forward to.',
                })}
              </p>
            ) : (
              filteredBots.map((targetBot) => {
                const checked = selectedBotIds.includes(targetBot.id);
                const targetAvatar = getBotAvatar(targetBot.id, targetBot.name);
                return (
                  <button
                    key={targetBot.id}
                    type="button"
                    data-testid={`forward-bot-option-${targetBot.id}`}
                    aria-pressed={checked}
                    disabled={submitting}
                    onClick={() => toggleBot(targetBot.id)}
                    className={cn(
                      'flex w-full items-center gap-2.5 rounded-lg border px-2.5 py-2 text-left transition-colors',
                      checked
                        ? 'border-foreground/30 bg-[var(--surface-control)]'
                        : 'border-transparent hover:bg-[var(--surface-subtle)]'
                    )}
                  >
                    <span
                      className={cn(
                        'flex h-4 w-4 shrink-0 items-center justify-center rounded border transition-colors',
                        checked
                          ? 'border-foreground bg-foreground text-background'
                          : 'border-[var(--border-subtle)] bg-background'
                      )}
                    >
                      {checked ? <Check className="h-3 w-3" /> : null}
                    </span>
                    <MemberBotAvatar
                      config={targetAvatar}
                      animated={false}
                      className="h-6 w-6 shrink-0"
                    />
                    <span className="min-w-0 flex-1 truncate text-sm font-medium text-foreground">
                      {targetBot.name}
                    </span>
                  </button>
                );
              })
            )}
          </div>

          <Input
            value={note}
            onChange={(e) => setNote(e.target.value)}
            disabled={submitting}
            data-testid="forward-note-input"
            placeholder={t('chat.forward.notePlaceholder', {
              defaultValue: 'Add a note (optional)…',
            })}
            className="h-8 text-xs"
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

        <DialogFooter className="gap-2">
          <Button
            type="button"
            variant="ghost"
            size="sm"
            disabled={submitting}
            onClick={() => onOpenChange(false)}
          >
            {t('common.cancel', { defaultValue: 'Cancel' })}
          </Button>
          <Button
            type="button"
            size="sm"
            data-testid="forward-confirm-btn"
            disabled={selectedBotIds.length === 0 || submitting}
            onClick={() => void handleConfirm()}
          >
            {submitting ? (
              <Loader2 className="mr-1.5 h-3.5 w-3.5 animate-spin" />
            ) : (
              <Forward className="mr-1.5 h-3.5 w-3.5" />
            )}
            {selectedBotIds.length > 0
              ? t('chat.forward.confirmCount', {
                  count: selectedBotIds.length,
                  defaultValue: `Forward (${selectedBotIds.length})`,
                })
              : t('chat.forward.confirm', { defaultValue: 'Forward' })}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
