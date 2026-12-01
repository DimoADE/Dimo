import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent,
  type ReactNode,
} from 'react';
import { useTranslation } from 'react-i18next';
import { ChevronDown } from 'lucide-react';
import type {
  AgentElicitationResponse,
  AgentPermissionResponse,
  BotConnectorBindingRecord,
  BotConnectorOffer,
  BotRecord,
  ConversationPermissionView,
  ConversationQuestionRequest,
} from 'shared/types';
import { ProductContextMenu } from '@/components/context-menu/ProductContextMenu';
import type { ProductContextMenuItem } from '@/components/context-menu/contextMenuTypes';
import { ConversationSelectionToolbar } from '@/components/NormalizedConversation/ConversationSelectionToolbar';
import {
  PermissionRequestStack,
  type PermissionStackItem,
} from '@/components/NormalizedConversation/conversation/PermissionRequestCard';
import { ConversationMessageNav } from '@/components/NormalizedConversation/thread/ConversationMessageNav';
import type { ConversationMessageNavEntry } from '@/components/NormalizedConversation/thread/messageNavEntries';
import { AgentQuestionCard } from '@/components/tasks/follow-up/AgentQuestionCard';
import type { AtReferenceMember } from '@/components/tasks/follow-up/composerAtReferences';
import { ComposerContextUsageRing } from '@/components/tasks/follow-up/ComposerContextUsageRing';
import { useComposerContextUsage } from '@/components/tasks/follow-up/composerContextUsage';
import {
  isCollabThreadLogAtBottom,
  scrollCollabThreadLogToBottom,
} from '@/features/collaboration/collaborationThreadLog';
import { MemberBotAvatar } from '@/features/collaboration/MemberBotAvatar';
import {
  buildMemberMentionContextValue,
  CollaborationMemberMentionContext,
} from '@/features/collaboration/MemberMentionChip';
import { buildMessageBubbleMenuItems } from '@/features/collaboration/messageBubbleMenu';
import { memberMessageClusters } from '@/features/collaboration/messageCluster';
import type { MessageDeliveryTickStatus } from '@/features/collaboration/SpaceMessageBody';
import '@/features/collaboration/collaboration.css';
import type { PromptEnhancementContextMessage } from '@/lib/api/config';
import {
  useBotItemsQuery,
  useBotsQuery,
  type BotItemWithWorkers,
} from '../api';
import {
  getBotAvatar,
  toggleBotMessageReaction,
  useBotAvatar,
  useBotAvatarVersion,
  useBotMessageReactions,
} from '../api/botAvatarStore';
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
  deliveryStatus?: MessageDeliveryTickStatus;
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

async function copyText(value: string): Promise<void> {
  if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(value);
      return;
    } catch {
      // Fallback below
    }
  }
  if (typeof document !== 'undefined') {
    const textarea = document.createElement('textarea');
    textarea.value = value;
    textarea.setAttribute('readonly', '');
    textarea.style.position = 'fixed';
    textarea.style.opacity = '0';
    document.body.appendChild(textarea);
    textarea.select();
    try {
      document.execCommand('copy');
    } catch {
      // Ignore copy failure
    }
    document.body.removeChild(textarea);
  }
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
  const avatarVersion = useBotAvatarVersion();
  const botsQuery = useBotsQuery();
  const reactionScopeKey = `bot:${bot.id}`;
  const reactionsByMessageId = useBotMessageReactions(reactionScopeKey);

  const [sending, setSending] = useState(false);
  const [sendError, setSendError] = useState<string | null>(null);
  const [dismissedOffers, setDismissedOffers] = useState<Set<string>>(
    () => new Set()
  );
  const [replyingTo, setReplyingTo] = useState<{
    id: string;
    text: string;
  } | null>(null);
  const [bubbleMenu, setBubbleMenu] = useState<{
    x: number;
    y: number;
    items: ProductContextMenuItem[];
  } | null>(null);
  const [atBottom, setAtBottom] = useState(true);
  const [activeNavIndex, setActiveNavIndex] = useState<number | null>(null);
  const [respondingPermissionId, setRespondingPermissionId] = useState<
    string | null
  >(null);
  const [respondingQuestionId, setRespondingQuestionId] = useState<
    string | null
  >(null);
  const [dismissedQuestionIds, setDismissedQuestionIds] = useState<Set<string>>(
    () => new Set()
  );

  const logRef = useRef<HTMLDivElement | null>(null);
  const stickToBottomRef = useRef(true);
  const draftRef = useRef('');
  const replaceDraftRef = useRef<((next: string) => void) | null>(null);

  const useLiveChat = !onSendMessage && !messages && !renderCoordinatorTimeline;
  const liveChat = useBotChat({
    botId: bot.id,
    enabled: useLiveChat,
  });
  const botContextUsage = useComposerContextUsage(
    useLiveChat ? liveChat.conversationId : null
  );

  useEffect(() => {
    setSendError(null);
    setReplyingTo(null);
    setBubbleMenu(null);
    setAtBottom(true);
    setActiveNavIndex(null);
    stickToBottomRef.current = true;
    setDismissedQuestionIds(new Set());
  }, [bot.id, liveChat.conversationId]);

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
    (Boolean(liveChat.activeToolName) ||
      !(lastMessage?.role === 'coordinator' && lastMessage.streaming));

  const workingStatusLabel = useLiveChat
    ? liveChat.activeToolName
      ? t('chat.workingTool', { tool: liveChat.activeToolName })
      : liveChat.isConnecting
        ? t('chat.connecting')
        : t('chat.thinking')
    : t('chat.thinking');

  const displayedError =
    sendError ?? (useLiveChat ? liveChat.timelineError : null);

  const mentionableBots = useMemo<BotRecord[]>(() => {
    const active = (botsQuery.data ?? []).filter(
      (item) => item.status !== 'archived'
    );
    if (active.some((item) => item.id === bot.id)) {
      return active;
    }
    return [bot, ...active];
  }, [bot, botsQuery.data]);

  const spaceMemberRefs = useMemo<AtReferenceMember[]>(() => {
    void avatarVersion;
    return mentionableBots.map((item) => ({
      id: item.id,
      nickname: item.name,
      detail: item.slug && item.slug !== item.name ? `@${item.slug}` : undefined,
      avatar: getBotAvatar(item.id, item.name),
      isLead: item.isSupervisor,
    }));
  }, [avatarVersion, mentionableBots]);

  const mentionContextValue = useMemo(() => {
    void avatarVersion;
    const entriesList = mentionableBots.flatMap((item) => {
      const itemAvatar =
        item.id === bot.id ? avatar : getBotAvatar(item.id, item.name);
      return [
        { nickname: item.name, avatar: itemAvatar },
        { nickname: item.slug, avatar: itemAvatar },
      ];
    });
    return buildMemberMentionContextValue(entriesList, true);
  }, [avatar, avatarVersion, bot.id, mentionableBots]);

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

  const navEntries = useMemo<ConversationMessageNavEntry[]>(() => {
    const entries: ConversationMessageNavEntry[] = [];
    resolvedMessages.forEach((msg, index) => {
      if (msg.role !== 'user') return;
      const singleLine = msg.content.replace(/\s+/g, ' ').trim();
      const ordinal = entries.length + 1;
      entries.push({
        key: `bot-msg-${msg.id}`,
        index,
        ordinal,
        preview:
          singleLine.length > 80
            ? `${singleLine.slice(0, 80)}…`
            : singleLine || `#${ordinal}`,
        additions: 0,
        deletions: 0,
      });
    });
    return entries;
  }, [resolvedMessages]);

  const handleLogScroll = useCallback(() => {
    const el = logRef.current;
    if (!el) return;
    const isNearBottom = isCollabThreadLogAtBottom(el);
    stickToBottomRef.current = isNearBottom;
    setAtBottom(isNearBottom);
  }, []);

  const handleJumpToBottom = useCallback(() => {
    const el = logRef.current;
    if (!el) return;
    stickToBottomRef.current = true;
    setAtBottom(true);
    scrollCollabThreadLogToBottom(el, 'smooth');
  }, []);

  const handleSelectNavIndex = useCallback(
    (messageIndex: number) => {
      setActiveNavIndex(messageIndex);
      const targetMsg = resolvedMessages[messageIndex];
      const container = logRef.current;
      if (!targetMsg || !container) return;
      const targetEl = container.querySelector<HTMLElement>(
        `[data-testid="bot-chat-msg-${CSS.escape(targetMsg.id)}"]`
      );
      targetEl?.scrollIntoView({ behavior: 'smooth', block: 'center' });
    },
    [resolvedMessages]
  );

  const lastMessageLength = lastMessage?.content.length ?? 0;

  useEffect(() => {
    const el = logRef.current;
    if (!el || !stickToBottomRef.current) return;
    scrollCollabThreadLogToBottom(el, 'auto');
  }, [resolvedMessages.length, lastMessageLength, showWorkingBubble]);

  const itemsQuery = useBotItemsQuery(items ? null : bot.id);
  const activeItems = (items ?? itemsQuery.data ?? []).filter(
    ({ item }) => item.status !== 'dismissed'
  );

  const visibleOffers = pendingOffers.filter(
    (offer) => !dismissedOffers.has(offer.offerId)
  );

  const pendingPermissions = useMemo<ConversationPermissionView[]>(() => {
    if (!useLiveChat) return [];
    const pending: ConversationPermissionView[] = [];
    for (const entry of liveChat.sideRows) {
      if (
        entry.row.kind === 'permission_request' &&
        entry.row.request.status === 'pending'
      ) {
        pending.push(entry.row.request);
      }
    }
    return pending;
  }, [liveChat.sideRows, useLiveChat]);

  const pendingQuestions = useMemo<ConversationQuestionRequest[]>(() => {
    if (!useLiveChat) return [];
    const pending: ConversationQuestionRequest[] = [];
    for (const entry of liveChat.sideRows) {
      if (
        entry.row.kind === 'question_request' &&
        !entry.row.response &&
        !dismissedQuestionIds.has(entry.row.request.question_id)
      ) {
        pending.push(entry.row.request);
      }
    }
    return pending;
  }, [dismissedQuestionIds, liveChat.sideRows, useLiveChat]);

  const handleRespondPermission = useCallback(
    (permissionId: string, response: AgentPermissionResponse) => {
      setRespondingPermissionId(permissionId);
      void liveChat
        .respondPermission(permissionId, response)
        .finally(() => {
          setRespondingPermissionId((prev) =>
            prev === permissionId ? null : prev
          );
        });
    },
    [liveChat]
  );

  const handleRespondQuestion = useCallback(
    async (questionId: string, response: AgentElicitationResponse) => {
      setRespondingQuestionId(questionId);
      try {
        await liveChat.respondQuestion(questionId, response);
      } finally {
        setRespondingQuestionId((prev) => (prev === questionId ? null : prev));
      }
    },
    [liveChat]
  );

  const permissionStackItems = useMemo<PermissionStackItem[]>(
    () =>
      pendingPermissions.map((request) => ({
        request,
        responding: respondingPermissionId === request.permission_id,
        onRespond: handleRespondPermission,
      })),
    [handleRespondPermission, pendingPermissions, respondingPermissionId]
  );

  const composerOverlay =
    permissionStackItems.length > 0 || pendingQuestions.length > 0 ? (
      <div className="mb-1.5 flex flex-col gap-1.5">
        {permissionStackItems.length > 0 ? (
          <PermissionRequestStack items={permissionStackItems} />
        ) : null}
        {pendingQuestions.map((question) => (
          <AgentQuestionCard
            key={question.question_id}
            request={question}
            responding={respondingQuestionId === question.question_id}
            onRespond={handleRespondQuestion}
            onDismiss={(qId) =>
              setDismissedQuestionIds((prev) => new Set(prev).add(qId))
            }
          />
        ))}
      </div>
    ) : null;

  const handleQuoteSelection = useCallback((selectedText: string) => {
    const trimmed = selectedText.trim();
    if (!trimmed) return;
    const quoted = trimmed
      .split('\n')
      .map((line) => `> ${line}`)
      .join('\n');
    const current = draftRef.current;
    const next = current.trim() ? `${current}\n\n${quoted}\n\n` : `${quoted}\n\n`;
    replaceDraftRef.current?.(next);
  }, []);

  const openMessageContextMenu = useCallback(
    (event: MouseEvent<HTMLElement>, message: BotChatMessage) => {
      event.preventDefault();
      event.stopPropagation();
      const items = buildMessageBubbleMenuItems({
        canCopyRequestId: Boolean(message.id),
        onReact: (emoji) =>
          toggleBotMessageReaction(reactionScopeKey, message.id, emoji),
        onReply: () =>
          setReplyingTo({ id: message.id, text: message.content }),
        onCopy: () => void copyText(message.content),
        onCopyRequestId: () => void copyText(message.id),
      });
      setBubbleMenu({ x: event.clientX, y: event.clientY, items });
    },
    [reactionScopeKey]
  );

  const handleSend = async (content: string) => {
    if (!effectiveSend || sending) return;
    stickToBottomRef.current = true;
    setAtBottom(true);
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
    <CollaborationMemberMentionContext.Provider value={mentionContextValue}>
      <section
        className="collaboration-thread flex h-full min-h-0 flex-1 flex-col"
        data-floating-capsule="true"
        aria-label={t('chat.conversationAria')}
      >
        <div className="collaboration-thread-body relative">
          <div
            ref={logRef}
            className="collaboration-thread-log"
            onScroll={handleLogScroll}
          >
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
                    deliveryStatus={
                      message.role === 'user'
                        ? (message.deliveryStatus ?? 'delivered')
                        : null
                    }
                    reactions={reactionsByMessageId[message.id] ?? null}
                    onBubbleContextMenu={(event) =>
                      openMessageContextMenu(event, message)
                    }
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
                        onAccepted={(binding) =>
                          onOfferAccepted?.(offer, binding)
                        }
                        onDismiss={handleDismissOffer}
                      />
                    ))}
                  </div>
                )}
              </div>
            )}
          </div>

          {navEntries.length > 1 ? (
            <ConversationMessageNav
              entries={navEntries}
              activeIndex={activeNavIndex}
              onSelect={handleSelectNavIndex}
            />
          ) : null}

          {!atBottom && resolvedMessages.length > 0 ? (
            <button
              type="button"
              className="collaboration-jump-bottom"
              data-testid="collaboration-jump-bottom"
              aria-label={t('chat.jumpToBottom')}
              title={t('chat.jumpToBottom')}
              onClick={handleJumpToBottom}
            >
              <ChevronDown className="h-4 w-4" aria-hidden="true" />
            </button>
          ) : null}

          <ConversationSelectionToolbar
            rootRef={logRef}
            conversationId={liveChat.conversationId}
            onQuote={handleQuoteSelection}
          />

          {bubbleMenu ? (
            <ProductContextMenu
              x={bubbleMenu.x}
              y={bubbleMenu.y}
              items={bubbleMenu.items}
              onClose={() => setBubbleMenu(null)}
              ariaLabel={t('chat.messageActions')}
            />
          ) : null}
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
            spaceMembers={spaceMemberRefs}
            externalReplaceDraftRef={replaceDraftRef}
            onDraftChange={(next) => {
              draftRef.current = next;
            }}
            replyingTo={replyingTo}
            onDismissReply={() => setReplyingTo(null)}
            overlay={composerOverlay}
            sessionSettingsSlot={
              <BotV2SessionSettings
                bot={bot}
                conversationId={liveChat.conversationId}
                disabled={composerDisabled}
              />
            }
            footer={
              botContextUsage ? (
                <div
                  className="composer-cockpit-footer"
                  data-testid="bot-chat-context-footer"
                >
                  <div className="composer-cockpit-footer-left" />
                  <div className="composer-cockpit-footer-right">
                    <ComposerContextUsageRing summary={botContextUsage} />
                  </div>
                </div>
              ) : undefined
            }
            onSend={handleSend}
            onStop={useLiveChat ? liveChat.cancelTurn : undefined}
            testId="bot-chat-composer"
          />
        )}
      </section>
    </CollaborationMemberMentionContext.Provider>
  );
}
