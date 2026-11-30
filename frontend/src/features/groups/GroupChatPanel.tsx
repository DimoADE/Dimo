import { useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { ArrowUpRight, AtSign, MessageSquare, Send } from 'lucide-react';
import type { BotRecord, GroupMembershipV2Record } from 'shared/types';

import { Button } from '@/components/ui/button';
import { Textarea } from '@/components/ui/textarea';
import { formatLocaleDateTime } from '@/features/bots/api/botFormatters';

import {
  useSendGroupChat,
  type GroupDispatchedTurn,
} from './useGlobalGroups';

interface GroupChatEntry {
  id: string;
  content: string;
  createdAt: string;
  routedBotIds: string[];
  dispatchedTurns: GroupDispatchedTurn[];
}

export interface GroupChatPanelProps {
  groupId: string;
  groupName: string;
  memberships: GroupMembershipV2Record[];
  availableBots: BotRecord[];
  onNavigateToBot?: (botId: string) => void;
}

export function GroupChatPanel({
  groupId,
  groupName,
  memberships,
  availableBots,
  onNavigateToBot,
}: GroupChatPanelProps) {
  const { t, i18n } = useTranslation('bots');
  const sendGroupChat = useSendGroupChat();

  const [draft, setDraft] = useState('');
  const [entries, setEntries] = useState<GroupChatEntry[]>([]);
  const [sendError, setSendError] = useState<string | null>(null);
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);

  useEffect(() => {
    setDraft('');
    setEntries([]);
    setSendError(null);
  }, [groupId]);

  const botsById = useMemo(() => {
    const map = new Map<string, BotRecord>();
    for (const bot of availableBots) {
      map.set(bot.id, bot);
    }
    return map;
  }, [availableBots]);

  const memberBots = useMemo(
    () =>
      memberships
        .map((m) => botsById.get(m.botId))
        .filter((bot): bot is BotRecord => Boolean(bot)),
    [botsById, memberships]
  );

  const handleInsertMention = (slug: string) => {
    const token = `@${slug} `;
    setDraft((prev) => {
      if (!prev) return token;
      return prev.endsWith(' ') ? `${prev}${token}` : `${prev} ${token}`;
    });
    textareaRef.current?.focus();
  };

  const handleSend = async () => {
    const trimmed = draft.trim();
    if (!trimmed || sendGroupChat.isPending) return;
    setSendError(null);

    try {
      const result = await sendGroupChat.mutateAsync({
        groupId,
        content: trimmed,
      });
      setEntries((prev) => [
        ...prev,
        {
          id: `${Date.now()}-${prev.length}`,
          content: trimmed,
          createdAt: new Date().toISOString(),
          routedBotIds: result.routedBotIds ?? [],
          dispatchedTurns: result.dispatchedTurns ?? [],
        },
      ]);
      setDraft('');
    } catch (err) {
      setSendError(
        err instanceof Error ? err.message : t('groups.chat.sendError')
      );
    }
  };

  const handleKeyDown = (event: React.KeyboardEvent<HTMLTextAreaElement>) => {
    if (event.key === 'Enter' && !event.shiftKey) {
      event.preventDefault();
      void handleSend();
    }
  };

  return (
    <section
      aria-label={t('groups.chat.title')}
      className="settings-surface flex min-h-[360px] flex-col gap-3 rounded-lg p-4"
      data-testid="group-chat-panel"
    >
      <div>
        <div className="flex items-center gap-2">
          <MessageSquare className="h-4 w-4 text-muted-foreground" />
          <h3 className="text-sm font-semibold text-foreground">
            {t('groups.chat.title')}
          </h3>
        </div>
        <p className="mt-0.5 text-xs text-muted-foreground">
          {t('groups.chat.subtitle')}
        </p>
      </div>

      {memberBots.length > 0 && (
        <div className="flex flex-wrap items-center gap-1.5">
          <span className="text-2xs text-muted-foreground">
            {t('groups.chat.mentionHint')}
          </span>
          {memberBots.map((bot) => (
            <button
              key={bot.id}
              type="button"
              onClick={() => handleInsertMention(bot.slug)}
              className="inline-flex items-center gap-0.5 rounded-md bg-[var(--surface-control)] px-2 py-0.5 font-mono text-2xs text-foreground transition-colors hover:bg-[var(--surface-control-hover)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)]"
            >
              <AtSign className="h-3 w-3 text-muted-foreground" />
              {bot.slug}
            </button>
          ))}
        </div>
      )}

      <div className="flex min-h-[160px] flex-1 flex-col gap-2.5 overflow-y-auto rounded-md bg-[var(--surface-panel-subtle)] p-3">
        {entries.length === 0 ? (
          <p className="my-auto text-center text-xs text-muted-foreground">
            {t('groups.chat.empty')}
          </p>
        ) : (
          entries.map((entry) => (
            <article
              key={entry.id}
              className="flex flex-col gap-1.5 rounded-md bg-[var(--surface-panel)] px-3 py-2.5"
            >
              <div className="flex items-center justify-between gap-2 text-2xs text-muted-foreground">
                <span className="font-medium text-foreground">
                  {t('groups.chat.you')}
                </span>
                <span>{formatLocaleDateTime(entry.createdAt, i18n.language)}</span>
              </div>
              <p className="whitespace-pre-wrap text-sm text-foreground">
                {entry.content}
              </p>

              <div className="flex flex-wrap items-center gap-1.5 pt-1 text-2xs text-muted-foreground">
                <span>
                  {entry.routedBotIds.length > 0
                    ? t('groups.chat.routedTo', {
                        count: entry.routedBotIds.length,
                      })
                    : t('groups.chat.noBotsRouted')}
                </span>
                {entry.dispatchedTurns.map((turn) => {
                  const bot = botsById.get(turn.botId);
                  const botLabel = bot?.name ?? turn.botId;
                  return onNavigateToBot ? (
                    <button
                      key={`${turn.botId}-${turn.turnId}`}
                      type="button"
                      onClick={() => onNavigateToBot(turn.botId)}
                      className="inline-flex items-center gap-0.5 rounded-md bg-[var(--surface-control)] px-2 py-0.5 text-2xs font-medium text-foreground transition-colors hover:bg-[var(--surface-control-hover)]"
                    >
                      {t('groups.chat.openBot', { name: botLabel })}
                      <ArrowUpRight className="h-3 w-3" />
                    </button>
                  ) : (
                    <span
                      key={`${turn.botId}-${turn.turnId}`}
                      className="rounded-md bg-[var(--surface-control)] px-2 py-0.5 text-2xs font-medium text-foreground"
                    >
                      {botLabel}
                    </span>
                  );
                })}
              </div>
            </article>
          ))
        )}
      </div>

      {sendError && (
        <p role="alert" className="text-xs text-[var(--status-danger-text)]">
          {sendError}
        </p>
      )}

      <div className="flex flex-col gap-2">
        <Textarea
          ref={textareaRef}
          aria-label={t('groups.chat.composerAria')}
          className="min-h-[76px] text-sm"
          value={draft}
          onChange={(event) => setDraft(event.target.value)}
          onKeyDown={handleKeyDown}
          placeholder={t('groups.chat.composerPlaceholder', {
            name: groupName,
          })}
          disabled={sendGroupChat.isPending}
        />
        <div className="flex items-center justify-between gap-2">
          <span className="text-2xs text-muted-foreground">
            {t('groups.chat.composerHint')}
          </span>
          <Button
            type="button"
            variant="primary"
            size="sm"
            disabled={!draft.trim() || sendGroupChat.isPending}
            onClick={() => void handleSend()}
          >
            <Send className="h-3.5 w-3.5" />
            {sendGroupChat.isPending
              ? t('groups.chat.sending')
              : t('groups.chat.send')}
          </Button>
        </div>
      </div>
    </section>
  );
}
