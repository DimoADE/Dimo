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
  streaming?: boolean;
  model?: string | null;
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
  const isWorking = useLiveChat && liveChat.isWorking;
  const lastMessage = resolvedMessages[resolvedMessages.length - 1] ?? null;
  const showWorkingBubble =
    isWorking &&
    !(lastMessage?.role === 'coordinator' && lastMessage.streaming);

  const workingStatusLabel = useLiveChat
    ? liveChat.activeToolName
      ? t('chat.workingTool', { tool: liveChat.activeToolName })
      : liveChat.isConnecting
        ? t('chat.connecting')
        : t('chat.thinking')
    : t('chat.thinking');

  const displayedError =
    sendError ?? (useLiveChat ? liveChat.timelineError : null);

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

  const lastMessageLength = lastMessage?.content.length ?? 0;

  useEffect(() => {
    const el = logRef.current;
    if (!el) return;
    el.scrollTop = el.scrollHeight;
  }, [resolvedMessages.length, lastMessageLength, showWorkingBubble]);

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
            !showWorkingBubble &&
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
                  modelLabel={message.model ?? bot.defaultModel}
                  streaming={Boolean(message.streaming)}
                  onOpenWorkerTimeline={onOpenWorkerTimeline}
                />
              ))}

              {showWorkingBubble ? (
                <article
                  className="collaboration-message"
                  data-testid="bot-chat-working-indicator"
                  aria-live="polite"
                >
                  <div className="collaboration-message-row">
                    <div className="collaboration-message-avatar-slot">
                      <span className="collaboration-message-avatar">
                        <MemberBotAvatar
                          config={avatar}
                          animated
                          sessionActive
                          className="h-10 w-10"
                        />
                      </span>
                    </div>
                    <div className="collaboration-message-main">
                      <div className="collaboration-message-header">
                        <p
                          className="collaboration-message-name"
                          style={{ color: avatar.color }}
                        >
                          {bot.name}
                        </p>
                      </div>
                      <div className="conv-entry-item conv-assistant-msg collaboration-member-msg px-4 py-1.5 text-sm">
                        <div className="collaboration-bubble-outer-row collaboration-bubble-outer-row--member">
                          <div className="collaboration-bubble-shell">
                            <div className="conv-assistant-body collaboration-member-bubble text-muted-foreground animate-pulse">
                              {workingStatusLabel}
                            </div>
                          </div>
                        </div>
                      </div>
                    </div>
                  </div>
                </article>
              ) : null}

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
          stopLabel={t('chat.stop')}
          disabled={composerDisabled}
          sending={sending}
          isWorking={isWorking}
          error={displayedError}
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
          onStop={useLiveChat ? liveChat.cancelTurn : undefined}
          testId="bot-chat-composer"
        />
      )}
    </section>
  );
}
