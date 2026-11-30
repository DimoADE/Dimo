import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import type {
  BotConnectorBindingRecord,
  BotConnectorOffer,
  BotRecord,
} from 'shared/types';
import { AgentIcon, getAgentName } from '@/components/agents/AgentIcon';
import { ComposerPrimaryActionButton } from '@/components/tasks/follow-up/ComposerPrimaryActionButton';
import { SessionComposerFrame } from '@/components/tasks/follow-up/SessionComposerFrame';
import { SessionComposerInput } from '@/components/tasks/follow-up/SessionComposerInput';
import { MemberBotAvatar } from '@/features/collaboration/MemberBotAvatar';
import { memberMessageClusters } from '@/features/collaboration/messageCluster';
import '@/features/collaboration/collaboration.css';
import { useBotItemsQuery, type BotItemWithWorkers } from '../api';
import { useBotAvatar } from '../api/botAvatarStore';
import {
  BotChatMessageRow,
  parseDimoConversationLinks,
  type ParsedMessageSegment,
} from './BotChatMessageRow';
import { BotTaskPlanCard } from './BotTaskPlanCard';
import { ConnectorOfferCard } from './ConnectorOfferCard';
import { useBotChat } from './useBotChat';

export { parseDimoConversationLinks, type ParsedMessageSegment };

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

export function BotChatTab({
  bot,
  messages,
  items,
  pendingOffers = [],
  onOpenWorkerTimeline,
  onSelectItem,
  onSendMessage,
  onOfferAccepted,
  onOfferDismissed,
  renderCoordinatorTimeline,
}: BotChatTabProps) {
  const { t } = useTranslation('bots');
  const avatar = useBotAvatar(bot.id, bot.name);
  const [draft, setDraft] = useState('');
  const [sending, setSending] = useState(false);
  const [sendError, setSendError] = useState<string | null>(null);
  const [dismissedOffers, setDismissedOffers] = useState<Set<string>>(
    () => new Set()
  );
  const replaceDraftRef = useRef<((next: string) => void) | null>(null);
  const logRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    setDraft('');
    setSendError(null);
  }, [bot.id]);

  const useLiveChat = !onSendMessage && !messages && !renderCoordinatorTimeline;
  const liveChat = useBotChat({
    botId: bot.id,
    enabled: useLiveChat,
  });

  const resolvedMessages = useMemo(
    () => messages ?? (useLiveChat ? liveChat.messages : []),
    [liveChat.messages, messages, useLiveChat]
  );
  const effectiveSend =
    onSendMessage ?? (useLiveChat ? liveChat.sendMessage : undefined);

  const messageClusters = useMemo(
    () =>
      memberMessageClusters(
        resolvedMessages.map((msg) => ({
          fromYou: msg.role === 'user',
          authorKey: msg.role === 'user' ? 'you' : bot.id,
        }))
      ),
    [bot.id, resolvedMessages]
  );

  useEffect(() => {
    const el = logRef.current;
    if (!el) return;
    el.scrollTop = el.scrollHeight;
  }, [resolvedMessages.length]);

  const itemsQuery = useBotItemsQuery(items ? null : bot.id);
  const activeItems = (items ?? itemsQuery.data ?? []).filter(
    ({ item }) => item.status !== 'dismissed'
  );

  const visibleOffers = pendingOffers.filter(
    (offer) => !dismissedOffers.has(offer.offerId)
  );

  const submitDraft = async (rawValue?: string) => {
    const trimmed = (rawValue ?? draft).trim();
    if (!trimmed || !effectiveSend || sending) return;
    setSending(true);
    setSendError(null);
    try {
      await effectiveSend(trimmed);
      setDraft('');
    } catch (error) {
      setSendError(
        error instanceof Error ? error.message : t('chat.sendError')
      );
    } finally {
      setSending(false);
    }
  };

  const handleDismissOffer = (offerId: string) => {
    setDismissedOffers((prev) => new Set(prev).add(offerId));
    onOfferDismissed?.(offerId);
  };

  const composerDisabled = sending || !effectiveSend;
  const agentName = bot.defaultAgentId
    ? getAgentName(bot.defaultAgentId)
    : null;

  return (
    <section
      className="collaboration-thread flex h-full min-h-0 flex-1 flex-col"
      data-header-member-bar="external"
      aria-label={t('chat.conversationAria')}
    >
      <div className="collaboration-thread-body">
        <div ref={logRef} className="collaboration-thread-log">
          {renderCoordinatorTimeline ? (
            <div className="collaboration-thread-content">
              {renderCoordinatorTimeline(bot)}
            </div>
          ) : resolvedMessages.length === 0 &&
            activeItems.length === 0 &&
            visibleOffers.length === 0 ? (
            <div className="collaboration-default-space-empty">
              <MemberBotAvatar config={avatar} className="h-16 w-16" />
              <div className="flex flex-col items-center gap-2 text-center">
                <p className="text-sm font-semibold text-foreground">
                  {t('chat.emptyTitle', { name: bot.name })}
                </p>
                <span className="collaboration-empty-member-pill">
                  {t('chat.emptyHint')}
                </span>
              </div>
            </div>
          ) : (
            <div className="collaboration-thread-content">
              {resolvedMessages.map((message, index) => (
                <BotChatMessageRow
                  key={message.id}
                  id={message.id}
                  fromYou={message.role === 'user'}
                  content={message.content}
                  cluster={messageClusters[index] ?? null}
                  authorName={bot.name}
                  avatar={avatar}
                  agentId={bot.defaultAgentId}
                  modelLabel={bot.defaultModel}
                  onOpenWorkerTimeline={onOpenWorkerTimeline}
                />
              ))}

              {activeItems.length > 0 && (
                <div
                  className="space-y-2.5 pt-2"
                  aria-label={t('chat.taskPlansAria')}
                >
                  <div className="text-xs font-medium text-muted-foreground">
                    {t('chat.taskPlansHeading')}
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
                <div
                  className="space-y-2.5 pt-2"
                  aria-label={t('chat.connectorOffersAria')}
                >
                  <div className="text-xs font-medium text-muted-foreground">
                    {t('chat.connectorOffersHeading')}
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
          )}
        </div>
      </div>

      {!renderCoordinatorTimeline && (
        <div
          className="collaboration-composer-wrap"
          data-testid="bot-chat-composer"
        >
          {sendError ? (
            <p className="collaboration-error" role="alert">
              {sendError}
            </p>
          ) : null}

          <SessionComposerFrame>
            <SessionComposerInput
              value={draft}
              disabled={composerDisabled}
              placeholder={t('chat.composerPlaceholder', { name: bot.name })}
              replaceValueRef={replaceDraftRef}
              context={{
                sessionId: `bot-v2-chat-${bot.id}`,
              }}
              onChange={setDraft}
              onSubmit={(value) => {
                if (composerDisabled || !value.trim()) return false;
                void submitDraft(value);
                return true;
              }}
              onAttachImages={() => {}}
            />

            <div className="flex flex-wrap items-center gap-1.5 pt-0.5">
              {agentName || bot.defaultModel ? (
                <span className="inline-flex items-center gap-1.5 px-1.5 text-2xs text-muted-foreground">
                  {bot.defaultAgentId ? (
                    <AgentIcon
                      agent={bot.defaultAgentId}
                      className="h-3.5 w-3.5 shrink-0 opacity-80"
                    />
                  ) : null}
                  <span>
                    {agentName && bot.defaultModel
                      ? `${agentName} · ${bot.defaultModel}`
                      : agentName || bot.defaultModel}
                  </span>
                </span>
              ) : null}
              <div className="flex-1" />
              <ComposerPrimaryActionButton
                action="send"
                label={t('chat.send')}
                pending={sending}
                disabled={!draft.trim() || composerDisabled}
                onClick={() => void submitDraft(draft)}
              />
            </div>
          </SessionComposerFrame>
        </div>
      )}
    </section>
  );
}
