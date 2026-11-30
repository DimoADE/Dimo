import {
  Fragment,
  useState,
  type FormEvent,
  type KeyboardEvent,
  type ReactNode,
} from 'react';
import { ArrowUpRight, Bot, Send } from 'lucide-react';
import type {
  BotConnectorBindingRecord,
  BotConnectorOffer,
  BotRecord,
} from 'shared/types';
import { Button } from '@/components/ui/button';
import { cn } from '@/lib/utils';
import { useBotItemsQuery, type BotItemWithWorkers } from '../api';

import { BotTaskPlanCard } from './BotTaskPlanCard';
import { ConnectorOfferCard } from './ConnectorOfferCard';

export interface BotChatMessage {
  id: string;
  role: 'user' | 'coordinator';
  content: string;
  createdAt?: string;
}

export interface BotChatTabProps {
  bot: BotRecord;
  messages?: BotChatMessage[];
  /** Optional explicit task items; falls back to `useBotItemsQuery(bot.id)`. */
  items?: BotItemWithWorkers[];
  pendingOffers?: BotConnectorOffer[];
  onOpenWorkerTimeline?: (
    conversationId: string,
    targetEnvironmentId: string | null
  ) => void;
  onSelectItem?: (itemId: string) => void;
  onSendMessage?: (text: string) => void | Promise<void>;
  onOfferAccepted?: (
    offer: BotConnectorOffer,
    binding: BotConnectorBindingRecord
  ) => void;
  onOfferDismissed?: (offerId: string) => void;
  /** Optional slot for embedding Dimo's unified Coordinator ConversationTimeline. */
  renderCoordinatorTimeline?: (bot: BotRecord) => ReactNode;
}

const DIMO_CONVERSATION_URI_RE =
  /(dimo:\/\/conversation\/([a-zA-Z0-9_-]+)(?:\?env=([a-zA-Z0-9_-]+))?)/g;

export interface ParsedMessageSegment {
  type: 'text' | 'worker_uri';
  value: string;
  conversationId?: string;
  targetEnvironmentId?: string | null;
}

export function parseDimoConversationLinks(
  text: string
): ParsedMessageSegment[] {
  const segments: ParsedMessageSegment[] = [];
  let cursor = 0;
  for (const match of text.matchAll(DIMO_CONVERSATION_URI_RE)) {
    const start = match.index ?? 0;
    if (start > cursor) {
      segments.push({ type: 'text', value: text.slice(cursor, start) });
    }
    segments.push({
      type: 'worker_uri',
      value: match[1],
      conversationId: match[2],
      targetEnvironmentId: match[3] ?? null,
    });
    cursor = start + match[0].length;
  }
  if (cursor < text.length) {
    segments.push({ type: 'text', value: text.slice(cursor) });
  }
  return segments;
}

export function BotChatTab({
  bot,
  messages = [],
  items,
  pendingOffers = [],
  onOpenWorkerTimeline,
  onSelectItem,
  onSendMessage,
  onOfferAccepted,
  onOfferDismissed,
  renderCoordinatorTimeline,
}: BotChatTabProps) {
  const [draft, setDraft] = useState('');
  const [sending, setSending] = useState(false);
  const [dismissedOffers, setDismissedOffers] = useState<Set<string>>(
    () => new Set()
  );

  const itemsQuery = useBotItemsQuery(items ? null : bot.id);
  const activeItems = (items ?? itemsQuery.data ?? []).filter(
    ({ item }) => item.status !== 'dismissed'
  );

  const visibleOffers = pendingOffers.filter(
    (offer) => !dismissedOffers.has(offer.offerId)
  );

  const submitDraft = async () => {
    const trimmed = draft.trim();
    if (!trimmed || !onSendMessage || sending) return;
    setSending(true);
    try {
      await onSendMessage(trimmed);
      setDraft('');
    } finally {
      setSending(false);
    }
  };

  const handleFormSubmit = (event: FormEvent) => {
    event.preventDefault();
    void submitDraft();
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing) {
      event.preventDefault();
      void submitDraft();
    }
  };

  const handleDismissOffer = (offerId: string) => {
    setDismissedOffers((prev) => new Set(prev).add(offerId));
    onOfferDismissed?.(offerId);
  };

  return (
    <div className="flex h-full min-h-0 flex-col bg-[var(--surface-content)]">
      <div className="flex-1 overflow-y-auto px-4 py-4 space-y-4">
        {renderCoordinatorTimeline ? (
          renderCoordinatorTimeline(bot)
        ) : messages.length > 0 ? (
          <div className="space-y-3" aria-label="Coordinator conversation">
            {messages.map((message) => {
              const isUser = message.role === 'user';
              const segments = parseDimoConversationLinks(message.content);
              return (
                <div
                  key={message.id}
                  className={cn(
                    'flex',
                    isUser ? 'justify-end' : 'justify-start'
                  )}
                >
                  <div
                    className={cn(
                      'max-w-[80%] rounded-lg px-3.5 py-2.5 text-sm leading-relaxed',
                      isUser
                        ? 'bg-[var(--surface-topbar)] text-foreground'
                        : 'settings-surface border border-[var(--border-subtle)] text-foreground'
                    )}
                  >
                    {!isUser && (
                      <div className="mb-1 flex items-center gap-1.5 text-xs font-medium text-muted-foreground">
                        <Bot className="h-3.5 w-3.5" aria-hidden="true" />
                        <span>{bot.name}</span>
                      </div>
                    )}
                    <div className="whitespace-pre-wrap break-words">
                      {segments.map((segment, index) =>
                        segment.type === 'worker_uri' &&
                        segment.conversationId ? (
                          <button
                            key={`${message.id}-uri-${index}`}
                            type="button"
                            onClick={() =>
                              onOpenWorkerTimeline?.(
                                segment.conversationId!,
                                segment.targetEnvironmentId ?? null
                              )
                            }
                            className="raised-control mx-0.5 inline-flex h-6 items-center gap-1 rounded-sm px-1.5 font-mono text-xs text-foreground align-baseline"
                          >
                            <span>{segment.value}</span>
                            <ArrowUpRight
                              className="h-3 w-3 text-muted-foreground"
                              aria-hidden="true"
                            />
                          </button>
                        ) : (
                          <Fragment key={`${message.id}-txt-${index}`}>
                            {segment.value}
                          </Fragment>
                        )
                      )}
                    </div>
                  </div>
                </div>
              );
            })}
          </div>
        ) : (
          <div className="settings-surface rounded-lg border border-[var(--border-subtle)] p-5 space-y-1.5">
            <div className="flex items-center gap-2 text-sm font-semibold text-foreground">
              <Bot className="h-4 w-4 text-muted-foreground" aria-hidden="true" />
              <span>{bot.name} Coordinator</span>
            </div>
            <p className="text-xs text-muted-foreground">
              Describe a goal or multi-repo task. The Coordinator plans work in{' '}
              <span className="font-mono text-foreground">{bot.homePath}</span>{' '}
              and dispatches observable Workers across your projects and paired
              hosts.
            </p>
          </div>
        )}

        {activeItems.length > 0 && (
          <div className="space-y-2.5" aria-label="Active task plans">
            <div className="text-xs font-medium text-muted-foreground">
              Task Plans
            </div>
            {activeItems.map(({ item, workers }) => (
              <BotTaskPlanCard
                key={item.id}
                item={item}
                workers={workers}
                onOpenWorkerTimeline={onOpenWorkerTimeline}
                onSelectItem={onSelectItem}
              />
            ))}
          </div>
        )}

        {visibleOffers.length > 0 && (
          <div className="space-y-2.5" aria-label="Connector offers">
            <div className="text-xs font-medium text-muted-foreground">
              Suggested Connectors
            </div>
            {visibleOffers.map((offer) => (
              <ConnectorOfferCard
                key={offer.offerId}
                offer={offer}
                onAccepted={(binding) => onOfferAccepted?.(offer, binding)}
                onDismiss={handleDismissOffer}
              />
            ))}
          </div>
        )}
      </div>

      {!renderCoordinatorTimeline && (
        <form
          onSubmit={handleFormSubmit}
          className="border-t border-[var(--border-subtle)] bg-[var(--surface-topbar)] p-3"
        >
          <div className="flex items-end gap-2 rounded-lg border border-[var(--border-strong)] bg-[var(--surface-raised-control)] px-3 py-2 focus-within:border-[hsl(var(--primary))]">
            <textarea
              value={draft}
              onChange={(event) => setDraft(event.target.value)}
              onKeyDown={handleKeyDown}
              placeholder={`Message ${bot.name}...`}
              rows={2}
              disabled={!onSendMessage || sending}
              aria-label={`Message ${bot.name}`}
              className="min-h-[40px] max-h-[140px] flex-1 resize-none border-0 bg-transparent text-sm text-foreground placeholder:text-muted-foreground focus:outline-none"
            />
            <Button
              type="submit"
              variant="primary"
              size="sm"
              disabled={!onSendMessage || sending || !draft.trim()}
            >
              <Send className="h-3.5 w-3.5" aria-hidden="true" />
              Send
            </Button>
          </div>
        </form>
      )}
    </div>
  );
}
