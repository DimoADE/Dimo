import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import type {
  BotConnectorBindingRecord,
  BotConnectorOffer,
  BotRecord,
} from 'shared/types';
import { MemberBotAvatar } from '@/features/collaboration/MemberBotAvatar';
import { memberMessageClusters } from '@/features/collaboration/messageCluster';
import '@/features/collaboration/collaboration.css';
import type { PromptEnhancementContextMessage } from '@/lib/api/config';
import { useBotItemsQuery, type BotItemWithWorkers } from '../api';
import { useBotAvatar } from '../api/botAvatarStore';
import {
  BotChatMessageRow,
  parseDimoConversationLinks,
  type ParsedMessageSegment,
} from './BotChatMessageRow';
import { BotTaskPlanCard } from './BotTaskPlanCard';
import { BotV2SessionSettings } from './BotV2SessionSettings';
import { CollaborationV2Composer } from './CollaborationV2Composer';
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
  const [sending, setSending] = useState(false);
  const [sendError, setSendError] = useState<string | null>(null);
  const [dismissedOffers, setDismissedOffers] = useState<Set<string>>(
    () => new Set()
  );
  const logRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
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

  const promptContextMessages = useMemo<PromptEnhancementContextMessage[]>(
    () =>
      resolvedMessages.slice(-10).map((msg) => ({
        role: msg.role === 'user' ? 'user' : 'assistant',
        content: msg.content,
        timestamp: msg.createdAt ?? null,
      })),
    [resolvedMessages]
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

  const handleSend = async (content: string) => {
    if (!effectiveSend || sending) return;
    setSending(true);
    setSendError(null);
    try {
      await effectiveSend(content);
    } catch (error) {
      const msg =
        error instanceof Error ? error.message : t('chat.sendError');
      setSendError(msg);
      throw error;
    } finally {
      setSending(false);
    }
  };

  const handleDismissOffer = (offerId: string) => {
    setDismissedOffers((prev) => new Set(prev).add(offerId));
    onOfferDismissed?.(offerId);
  };

  const composerDisabled = sending || !effectiveSend;

  return (
    <section
      className="collaboration-thread flex h-full min-h-0 flex-1 flex-col"
      data-floating-capsule="true"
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
        <CollaborationV2Composer
          scopeKey={bot.id}
          sessionId={liveChat.conversationId ?? `bot-v2-chat-${bot.id}`}
          placeholder={t('chat.composerPlaceholder', { name: bot.name })}
          sendLabel={t('chat.send')}
          disabled={composerDisabled}
          sending={sending}
          error={sendError}
          onErrorChange={setSendError}
          contextMessages={promptContextMessages}
          sessionSettingsSlot={
            <BotV2SessionSettings
              bot={bot}
              conversationId={liveChat.conversationId}
              disabled={composerDisabled}
            />
          }
          onSend={handleSend}
          testId="bot-chat-composer"
        />
      )}
    </section>
  );
}
