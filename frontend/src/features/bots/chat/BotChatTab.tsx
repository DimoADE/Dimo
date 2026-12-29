import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent,
} from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import type {
  AgentElicitationResponse,
  AgentPermissionResponse,
  BotConnectorBindingRecord,
  BotConnectorOffer,
  ConversationDelegationView,
  ConversationPermissionView,
  ConversationQuestionRequest,
  ExecutorProfileId,
  GoogleSetupCardEntry,
  GoogleSetupSnapshot,
} from 'shared/types';
import type { ProductContextMenuItem } from '@/components/context-menu/contextMenuTypes';
import { useCanvasPanelHeaderSlot } from '@/components/kanban/canvas/CanvasPanelHeaderSlotContext';
import type { TimelineQuestion } from '@/components/NormalizedConversation/TurnActivity';
import type { WorkspaceWithSession } from '@/types/attempt';
import { useBotToolCallDisplayMode } from '@/lib/botToolCallDisplay';
import {
  PermissionRequestStack,
  type PermissionStackItem,
} from '@/components/NormalizedConversation/conversation/PermissionRequestCard';
import {
  PluginConfirmStack,
  useConversationPluginConfirms,
} from '@/components/NormalizedConversation/conversation/PluginConfirmCard';
import type { ConversationMessageNavEntry } from '@/components/NormalizedConversation/thread/messageNavEntries';
import { AgentQuestionCard } from '@/components/tasks/follow-up/AgentQuestionCard';
import { useComposerContextUsage } from '@/components/tasks/follow-up/composerContextUsage';
import {
  isCollabThreadLogAtBottom,
  scrollCollabThreadLogToBottom,
} from '@/features/collaboration/collaborationThreadLog';
import { buildMemberMentionContextValue } from '@/features/collaboration/MemberMentionChip';
import { buildMessageBubbleMenuItems } from '@/features/collaboration/messageBubbleMenu';
import { memberMessageClusters } from '@/features/collaboration/messageCluster';
import '@/features/collaboration/collaboration.css';
import { useConversationAvailableCommands } from '@/features/conversation/useConversationAvailableCommands';
import type { PromptEnhancementContextMessage } from '@/lib/api/config';
import { sessionsApi } from '@/lib/api/sessions';
import { useBackendTransport } from '@/lib/transport';
import {
  botV2Keys,
  useBotChatSessionsQuery,
  useBotItemsQuery,
  useDeleteBotChatSessionMutation,
  useNewBotChatSessionMutation,
  useSwitchBotChatSessionMutation,
  useUpdateBotMutation,
} from '../api';
import { useBotAvatar } from '../api/botAvatarStore';
import {
  decideConnectorOffer,
  getGoogleSetup,
  listConnectorOffers,
  startGoogleSetup,
} from '../api/botV2Api';
import { copyText } from '../lib/botUiUtils';
import {
  parseDimoConversationLinks,
  type ParsedMessageSegment,
} from './BotChatMessageRow';
import { useScopeMessageForwards } from './forwardedMessage';
import { type BotWakeFailureNotice } from './BotInlineNeedsYouCards';
import { useBotHostEvents } from '../api/useBotHostEvents';
import { useBotV2SessionControls } from './BotV2SessionSettings';
import { type ComposerSendAttachments } from './CollaborationV2Composer';
import {
  isGroupOriginOffer,
  resolveGuidedOfferProvider,
} from './SafeMcpOfferCard';
import type { GuidedConnectorProviderId } from '../connectors/guidedConnectorProviders';
import { useBotChat } from './useBotChat';

export { parseDimoConversationLinks, type ParsedMessageSegment };

import {
  BotChatTabView,
  normalizePersistedOffer,
  parseIsoTimeMs,
  type BotChatMessage,
  type BotChatTabProps,
  type NormalizedConnectorOffer,
} from './BotChatTabView';

export type { BotChatMessage, BotChatTabProps };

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
  onOpenConnectors,
  renderCoordinatorTimeline,
  isVisible = true,
}: BotChatTabProps) {
  const { t } = useTranslation(['bots', 'panels']);
  const inCanvasHeader = useCanvasPanelHeaderSlot() !== null;
  const transport = useBackendTransport();
  const queryClient = useQueryClient();
  const avatar = useBotAvatar(bot.id, bot.name);
  const updateBotMutation = useUpdateBotMutation();
  const newSessionMutation = useNewBotChatSessionMutation();
  const switchSessionMutation = useSwitchBotChatSessionMutation();
  const deleteSessionMutation = useDeleteBotChatSessionMutation();
  const forwardScopeKey = `bot:${bot.id}`;
  const forwardsByMessageId = useScopeMessageForwards(forwardScopeKey);

  const [sending, setSending] = useState(false);
  const [sendError, setSendError] = useState<string | null>(null);
  const [dismissedOffers, setDismissedOffers] = useState<Set<string>>(
    () => new Set()
  );
  const [expandedGuidedOffers, setExpandedGuidedOffers] = useState<Set<string>>(
    () => new Set()
  );
  const [startingGoogleOfferId, setStartingGoogleOfferId] = useState<
    string | null
  >(null);
  const [googleStartError, setGoogleStartError] = useState<string | null>(null);
  const [offerAnchorById, setOfferAnchorById] = useState<
    Record<string, number>
  >({});
  const [resumeError, setResumeError] = useState<string | null>(null);
  const [sessionPopoverOpen, setSessionPopoverOpen] = useState(false);
  const [sessionActionError, setSessionActionError] = useState<string | null>(
    null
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
  const [forwardingMessage, setForwardingMessage] = useState<{
    id: string;
    content: string;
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
  const contentRef = useRef<HTMLDivElement | null>(null);
  const sessionSwitcherRef = useRef<HTMLDivElement | null>(null);
  const firstSeenOfferAtRef = useRef<Map<string, number>>(new Map());
  const stickToBottomRef = useRef(true);
  const pinningRef = useRef(false);
  const smoothPinningRef = useRef(false);
  const lastLogScrollTopRef = useRef(0);
  const pinRafRef = useRef<number | null>(null);
  const scrollRafRef = useRef<number | null>(null);
  const draftRef = useRef('');
  const replaceDraftRef = useRef<((next: string) => void) | null>(null);

  const chatSessionsQuery = useBotChatSessionsQuery(
    sessionPopoverOpen && !renderCoordinatorTimeline ? bot.id : null
  );

  const useLiveChat = !onSendMessage && !messages && !renderCoordinatorTimeline;
  const toolCallDisplayMode = useBotToolCallDisplayMode();
  const isFullToolCallDisplay = toolCallDisplayMode === 'full';
  const liveChat = useBotChat({
    botId: bot.id,
    enabled: useLiveChat,
    toolCallDisplayMode,
  });
  const botContextUsage = useComposerContextUsage(
    useLiveChat ? liveChat.conversationId : null
  );

  const pinLogToBottom = useCallback((behavior: ScrollBehavior = 'auto') => {
    const el = logRef.current;
    if (!el) return;
    if (pinRafRef.current !== null && typeof window !== 'undefined') {
      window.cancelAnimationFrame(pinRafRef.current);
      pinRafRef.current = null;
    }
    smoothPinningRef.current = behavior === 'smooth';
    pinningRef.current = behavior === 'auto';
    scrollCollabThreadLogToBottom(el, behavior);
    lastLogScrollTopRef.current = el.scrollTop;
    if (behavior === 'auto' && typeof window !== 'undefined') {
      pinRafRef.current = window.requestAnimationFrame(() => {
        pinRafRef.current = null;
        if (stickToBottomRef.current && logRef.current) {
          scrollCollabThreadLogToBottom(logRef.current, 'auto');
          lastLogScrollTopRef.current = logRef.current.scrollTop;
        }
        pinningRef.current = false;
      });
    }
  }, []);

  useEffect(
    () => () => {
      if (typeof window !== 'undefined') {
        if (pinRafRef.current !== null) {
          window.cancelAnimationFrame(pinRafRef.current);
          pinRafRef.current = null;
        }
        if (scrollRafRef.current !== null) {
          window.cancelAnimationFrame(scrollRafRef.current);
          scrollRafRef.current = null;
        }
      }
    },
    []
  );

  useEffect(() => {
    if (isVisible) return;
    if (typeof window !== 'undefined') {
      if (pinRafRef.current !== null) {
        window.cancelAnimationFrame(pinRafRef.current);
        pinRafRef.current = null;
      }
      if (scrollRafRef.current !== null) {
        window.cancelAnimationFrame(scrollRafRef.current);
        scrollRafRef.current = null;
      }
    }
    pinningRef.current = false;
  }, [isVisible]);

  useLayoutEffect(() => {
    setSendError(null);
    setReplyingTo(null);
    setBubbleMenu(null);
    setAtBottom(true);
    setActiveNavIndex(null);
    stickToBottomRef.current = true;
    setDismissedQuestionIds(new Set());
    if (isVisible) {
      pinLogToBottom('auto');
    }
  }, [bot.id, isVisible, liveChat.conversationId, pinLogToBottom]);

  const resolvedMessages = useMemo(
    () => messages ?? (useLiveChat ? liveChat.messages : []),
    [liveChat.messages, messages, useLiveChat]
  );
  const effectiveSend =
    onSendMessage ?? (useLiveChat ? liveChat.sendMessage : undefined);
  const isWorking = useLiveChat && liveChat.isWorking;
  const lastMessage = resolvedMessages[resolvedMessages.length - 1] ?? null;
  const lastMarkedViewedKeyRef = useRef<string | null>(null);

  useEffect(() => {
    const convId = liveChat.conversationId?.trim();
    if (!isVisible || !useLiveChat || !convId || isWorking) return;
    if (resolvedMessages.length === 0) return;
    const viewedKey = `${convId}:${lastMessage?.id ?? resolvedMessages.length}`;
    if (lastMarkedViewedKeyRef.current === viewedKey) return;
    lastMarkedViewedKeyRef.current = viewedKey;
    void sessionsApi
      .markViewed(convId)
      .then(() => {
        void queryClient.invalidateQueries({
          queryKey: botV2Keys.chatSessions(bot.id),
        });
      })
      .catch(() => undefined);
  }, [
    bot.id,
    isVisible,
    isWorking,
    lastMessage?.id,
    liveChat.conversationId,
    queryClient,
    resolvedMessages.length,
    useLiveChat,
  ]);

  const fullTurnAttempt = useMemo<WorkspaceWithSession | null>(() => {
    if (!isFullToolCallDisplay) return null;
    return {
      id: liveChat.workspaceId ?? bot.id,
      container_ref: bot.homePath ?? null,
      session: {
        id: liveChat.conversationId ?? undefined,
        agent_id: liveChat.agentId ?? bot.defaultAgentId ?? undefined,
      },
    } as WorkspaceWithSession;
  }, [
    bot.defaultAgentId,
    bot.homePath,
    bot.id,
    isFullToolCallDisplay,
    liveChat.agentId,
    liveChat.conversationId,
    liveChat.workspaceId,
  ]);

  const fullTurnDelegations = useMemo<ConversationDelegationView[]>(() => {
    if (!isFullToolCallDisplay) return [];
    return liveChat.effectiveSideRows.flatMap((row) =>
      row.row.kind === 'delegation' ? [row.row.delegation] : []
    );
  }, [isFullToolCallDisplay, liveChat.effectiveSideRows]);

  const fullTurnQuestions = useMemo<TimelineQuestion[]>(() => {
    if (!isFullToolCallDisplay) return [];
    return liveChat.effectiveSideRows.flatMap((row) =>
      row.row.kind === 'question_request'
        ? [
            {
              request: row.row.request,
              response: row.row.response ?? null,
            },
          ]
        : []
    );
  }, [isFullToolCallDisplay, liveChat.effectiveSideRows]);

  const showWorkingBubble =
    isWorking &&
    (isFullToolCallDisplay
      ? !(lastMessage?.role === 'coordinator' && lastMessage.streaming)
      : Boolean(liveChat.activeToolName) ||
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
  const activeTurnError = useLiveChat ? liveChat.turnError : null;
  const lastUserMessage = useMemo(() => {
    for (let i = resolvedMessages.length - 1; i >= 0; i -= 1) {
      if (resolvedMessages[i].role === 'user') {
        return resolvedMessages[i];
      }
    }
    return null;
  }, [resolvedMessages]);

  const mentionContextValue = useMemo(
    () =>
      buildMemberMentionContextValue(
        [
          { nickname: bot.name, avatar },
          { nickname: bot.slug, avatar },
        ],
        true
      ),
    [avatar, bot.name, bot.slug]
  );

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

  const handleUserScrollIntent = useCallback((event?: { deltaY?: number }) => {
    if (pinRafRef.current !== null && typeof window !== 'undefined') {
      window.cancelAnimationFrame(pinRafRef.current);
      pinRafRef.current = null;
    }
    pinningRef.current = false;
    smoothPinningRef.current = false;
    if (typeof event?.deltaY === 'number' && event.deltaY < 0) {
      stickToBottomRef.current = false;
    }
  }, []);

  const handleLogScroll = useCallback(() => {
    if (pinningRef.current) return;
    const syncScrollState = () => {
      const el = logRef.current;
      if (!el || el.clientHeight === 0) return;
      if (pinningRef.current) return;
      const prevTop = lastLogScrollTopRef.current;
      const nextTop = el.scrollTop;
      lastLogScrollTopRef.current = nextTop;
      const isNearBottom = isCollabThreadLogAtBottom(el);
      if (smoothPinningRef.current) {
        if (isNearBottom) {
          smoothPinningRef.current = false;
          stickToBottomRef.current = true;
          setAtBottom(true);
        }
        return;
      }
      if (nextTop < prevTop - 1) {
        stickToBottomRef.current = false;
        setAtBottom(isNearBottom);
        return;
      }
      stickToBottomRef.current = isNearBottom;
      setAtBottom(isNearBottom);
    };
    if (
      typeof window === 'undefined' ||
      typeof window.requestAnimationFrame !== 'function'
    ) {
      syncScrollState();
      return;
    }
    if (scrollRafRef.current !== null) return;
    scrollRafRef.current = window.requestAnimationFrame(() => {
      scrollRafRef.current = null;
      syncScrollState();
    });
  }, []);

  const handleJumpToBottom = useCallback(() => {
    if (scrollRafRef.current !== null && typeof window !== 'undefined') {
      window.cancelAnimationFrame(scrollRafRef.current);
      scrollRafRef.current = null;
    }
    stickToBottomRef.current = true;
    setAtBottom(true);
    pinLogToBottom('smooth');
  }, [pinLogToBottom]);

  const handleSelectNavIndex = useCallback(
    (messageIndex: number) => {
      pinningRef.current = false;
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

  const lastMessageId = lastMessage?.id ?? null;
  const lastMessageLength = lastMessage?.content.length ?? 0;
  const hasMessages = resolvedMessages.length > 0;

  useLayoutEffect(() => {
    if (!isVisible || !stickToBottomRef.current) return;
    pinLogToBottom('auto');
  }, [
    bot.id,
    isVisible,
    liveChat.conversationId,
    resolvedMessages.length,
    lastMessageId,
    lastMessageLength,
    showWorkingBubble,
    activeTurnError?.message,
    pinLogToBottom,
  ]);

  useLayoutEffect(() => {
    if (!isVisible) return;
    const logEl = logRef.current;
    if (!logEl || typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(() => {
      if (!stickToBottomRef.current || smoothPinningRef.current) return;
      if (!logRef.current || logRef.current.clientHeight === 0) return;
      pinLogToBottom('auto');
    });
    observer.observe(logEl);
    if (contentRef.current) {
      observer.observe(contentRef.current);
    }
    return () => observer.disconnect();
  }, [bot.id, hasMessages, isVisible, liveChat.conversationId, pinLogToBottom]);

  const itemsQuery = useBotItemsQuery(items ? null : bot.id);
  const activeItems = useMemo(
    () =>
      (items ?? itemsQuery.data ?? []).filter(
        ({ item }) => item.status !== 'dismissed'
      ),
    [items, itemsQuery.data]
  );

  const needsYouItems = useMemo(
    () =>
      activeItems.filter(
        ({ item }) => item.status === 'needs_you' && !item.groupId
      ),
    [activeItems]
  );

  const [wakeFailures, setWakeFailures] = useState<BotWakeFailureNotice[]>([]);

  useEffect(() => {
    setWakeFailures([]);
  }, [bot.id]);

  useBotHostEvents({
    botId: bot.id,
    enabled: Boolean(bot.id),
    onEvent: (event) => {
      if (
        event.kind === 'internal_wake_failed' &&
        event.botId === bot.id &&
        !event.groupId
      ) {
        setWakeFailures((prev) => [
          ...prev.filter((item) => item.eventKind !== event.eventKind),
          {
            id: `${event.eventKind}:${Date.now()}`,
            eventKind: event.eventKind,
            reason: event.reason,
            retryable: event.retryable,
          },
        ]);
      }
    },
  });

  const persistedOffersQuery = useQuery({
    queryKey: ['bot_v2', 'connector_offers', bot.id] as const,
    enabled: Boolean(bot.id),
    staleTime: 15_000,
    retry: false,
    queryFn: () => listConnectorOffers(transport, bot.id),
  });

  const googleSetupQuery = useQuery({
    queryKey: ['bot_v2', 'google_setup', bot.id] as const,
    enabled: Boolean(bot.id) && !renderCoordinatorTimeline,
    staleTime: 10_000,
    retry: false,
    queryFn: () => getGoogleSetup(transport, bot.id),
  });

  const googleSetupSnapshot = useMemo<GoogleSetupSnapshot | null>(() => {
    const raw = googleSetupQuery.data;
    if (
      raw &&
      typeof raw === 'object' &&
      !Array.isArray(raw) &&
      'botId' in raw
    ) {
      return raw;
    }
    return null;
  }, [googleSetupQuery.data]);

  const googleSetupCards = useMemo<GoogleSetupCardEntry[]>(
    () => googleSetupSnapshot?.run?.cards ?? [],
    [googleSetupSnapshot]
  );

  const latestGoogleCardIdByKey = useMemo(() => {
    const map = new Map<string, string>();
    for (const card of googleSetupCards) {
      const key = card.step ? `${card.kind}:${card.step}` : card.kind;
      map.set(key, card.cardId);
    }
    return map;
  }, [googleSetupCards]);

  const handleGoogleSnapshotChange = useCallback(
    (next: GoogleSetupSnapshot) => {
      queryClient.setQueryData(['bot_v2', 'google_setup', bot.id], next);
      void queryClient.invalidateQueries({
        queryKey: ['bot_v2', 'connector_offers', bot.id],
      });
      void queryClient.invalidateQueries({
        queryKey: botV2Keys.connectorBindings('bot', bot.id),
      });
    },
    [bot.id, queryClient]
  );

  const handleStartGoogleFromOffer = useCallback(
    async (offerId: string) => {
      setStartingGoogleOfferId(offerId);
      setGoogleStartError(null);
      try {
        const next = await startGoogleSetup(transport, {
          botId: bot.id,
          offerId,
        });
        handleGoogleSnapshotChange(next);
        stickToBottomRef.current = true;
        setAtBottom(true);
      } catch (err) {
        setGoogleStartError(
          err instanceof Error
            ? err.message
            : t('chat.connectorOffer.error', {
                defaultValue: 'Failed to start connector setup',
              })
        );
      } finally {
        setStartingGoogleOfferId(null);
      }
    },
    [bot.id, handleGoogleSnapshotChange, t, transport]
  );

  const visibleOffers = useMemo<NormalizedConnectorOffer[]>(() => {
    const byId = new Map<string, NormalizedConnectorOffer>();
    for (const raw of persistedOffersQuery.data ?? []) {
      if (raw.botId && raw.botId !== bot.id) continue;
      if (isGroupOriginOffer(raw)) continue;
      const normalized = normalizePersistedOffer(raw);
      byId.set(normalized.offer.offerId, normalized);
    }
    const nowMs = Date.now();
    for (const offer of pendingOffers) {
      if (isGroupOriginOffer(offer)) continue;
      const existing = byId.get(offer.offerId);
      let createdAtMs = existing?.createdAtMs ?? null;
      if (createdAtMs === null) {
        const cached = firstSeenOfferAtRef.current.get(offer.offerId);
        if (cached !== undefined) {
          createdAtMs = cached;
        } else {
          firstSeenOfferAtRef.current.set(offer.offerId, nowMs);
          createdAtMs = nowMs;
        }
      }
      byId.set(offer.offerId, {
        offer,
        suggestedConfig: existing?.suggestedConfig ?? null,
        createdAtMs,
      });
    }
    const nonDismissed = Array.from(byId.values()).filter(
      (entry) => !dismissedOffers.has(entry.offer.offerId)
    );
    // Keep only the latest guided wizard card per built-in provider so re-offering
    // Google/Slack/Linear/GitHub replaces any stale in-memory pending offer cleanly.
    const latestGuidedOfferIdByProvider = new Map<
      GuidedConnectorProviderId,
      string
    >();
    for (const entry of nonDismissed) {
      const guidedProvider = resolveGuidedOfferProvider(
        entry.offer.connectorKind,
        entry.offer.provider,
        entry.suggestedConfig
      );
      if (guidedProvider) {
        latestGuidedOfferIdByProvider.set(guidedProvider, entry.offer.offerId);
      }
    }
    return nonDismissed.filter((entry) => {
      const guidedProvider = resolveGuidedOfferProvider(
        entry.offer.connectorKind,
        entry.offer.provider,
        entry.suggestedConfig
      );
      if (!guidedProvider) return true;
      return (
        latestGuidedOfferIdByProvider.get(guidedProvider) ===
        entry.offer.offerId
      );
    });
  }, [bot.id, dismissedOffers, pendingOffers, persistedOffersQuery.data]);

  const timelineEntries = useMemo<
    Array<
      | { kind: 'message'; message: BotChatMessage; messageIndex: number }
      | { kind: 'offer'; entry: NormalizedConnectorOffer }
      | {
          kind: 'google_setup_card';
          card: GoogleSetupCardEntry;
          isLatestCopy: boolean;
        }
    >
  >(() => {
    type NonMessageItem =
      | {
          kind: 'offer';
          entry: NormalizedConnectorOffer;
          sortMs: number | null;
          order: number;
        }
      | {
          kind: 'google_setup_card';
          card: GoogleSetupCardEntry;
          isLatestCopy: boolean;
          sortMs: number | null;
          order: number;
        };

    const itemsByInsertIndex = new Map<number, NonMessageItem[]>();
    const messageTimes = resolvedMessages.map((msg) =>
      parseIsoTimeMs(msg.createdAt)
    );

    const pushAt = (insertAt: number, item: NonMessageItem) => {
      const bucket = itemsByInsertIndex.get(insertAt);
      if (bucket) {
        bucket.push(item);
      } else {
        itemsByInsertIndex.set(insertAt, [item]);
      }
    };

    let orderCounter = 0;

    for (const entry of visibleOffers) {
      const explicitAnchor = offerAnchorById[entry.offer.offerId];
      let insertAt = resolvedMessages.length;
      if (explicitAnchor !== undefined) {
        insertAt = Math.max(
          0,
          Math.min(explicitAnchor, resolvedMessages.length)
        );
      } else if (entry.createdAtMs !== null) {
        const firstNewerIdx = messageTimes.findIndex(
          (msgMs) => msgMs !== null && msgMs > entry.createdAtMs!
        );
        if (firstNewerIdx !== -1) {
          insertAt = firstNewerIdx;
        }
      }
      pushAt(insertAt, {
        kind: 'offer',
        entry,
        sortMs: entry.createdAtMs,
        order: orderCounter++,
      });
    }

    for (const card of googleSetupCards) {
      const cardMs = parseIsoTimeMs(card.createdAt);
      let insertAt = resolvedMessages.length;
      if (cardMs !== null) {
        const firstNewerIdx = messageTimes.findIndex(
          (msgMs) => msgMs !== null && msgMs > cardMs
        );
        if (firstNewerIdx !== -1) {
          insertAt = firstNewerIdx;
        }
      }
      const key = card.step ? `${card.kind}:${card.step}` : card.kind;
      pushAt(insertAt, {
        kind: 'google_setup_card',
        card,
        isLatestCopy: latestGoogleCardIdByKey.get(key) === card.cardId,
        sortMs: cardMs,
        order: orderCounter++,
      });
    }

    const flushBucket = (
      bucket: NonMessageItem[] | undefined,
      out: Array<
        | { kind: 'message'; message: BotChatMessage; messageIndex: number }
        | { kind: 'offer'; entry: NormalizedConnectorOffer }
        | {
            kind: 'google_setup_card';
            card: GoogleSetupCardEntry;
            isLatestCopy: boolean;
          }
      >
    ) => {
      if (!bucket) return;
      bucket.sort((a, b) => {
        if (a.sortMs !== null && b.sortMs !== null && a.sortMs !== b.sortMs) {
          return a.sortMs - b.sortMs;
        }
        return a.order - b.order;
      });
      for (const item of bucket) {
        if (item.kind === 'offer') {
          out.push({ kind: 'offer', entry: item.entry });
        } else {
          out.push({
            kind: 'google_setup_card',
            card: item.card,
            isLatestCopy: item.isLatestCopy,
          });
        }
      }
    };

    const items: Array<
      | { kind: 'message'; message: BotChatMessage; messageIndex: number }
      | { kind: 'offer'; entry: NormalizedConnectorOffer }
      | {
          kind: 'google_setup_card';
          card: GoogleSetupCardEntry;
          isLatestCopy: boolean;
        }
    > = [];
    for (let i = 0; i < resolvedMessages.length; i += 1) {
      flushBucket(itemsByInsertIndex.get(i), items);
      items.push({
        kind: 'message',
        message: resolvedMessages[i],
        messageIndex: i,
      });
    }
    flushBucket(itemsByInsertIndex.get(resolvedMessages.length), items);
    return items;
  }, [
    googleSetupCards,
    latestGoogleCardIdByKey,
    offerAnchorById,
    resolvedMessages,
    visibleOffers,
  ]);

  useLayoutEffect(() => {
    if (
      !isVisible ||
      (visibleOffers.length === 0 &&
        googleSetupCards.length === 0 &&
        needsYouItems.length === 0 &&
        wakeFailures.length === 0) ||
      !stickToBottomRef.current
    ) {
      return;
    }
    pinLogToBottom('auto');
  }, [
    googleSetupCards.length,
    isVisible,
    needsYouItems.length,
    pinLogToBottom,
    visibleOffers.length,
    wakeFailures.length,
  ]);

  useEffect(() => {
    setSessionPopoverOpen(false);
    setSessionActionError(null);
    setResumeError(null);
    setOfferAnchorById({});
    setExpandedGuidedOffers(new Set());
    setStartingGoogleOfferId(null);
    setGoogleStartError(null);
  }, [bot.id]);

  useEffect(() => {
    if (!sessionPopoverOpen) return;
    const handlePointerDown = (event: globalThis.MouseEvent) => {
      if (
        sessionSwitcherRef.current &&
        !sessionSwitcherRef.current.contains(event.target as Node)
      ) {
        setSessionPopoverOpen(false);
      }
    };
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        setSessionPopoverOpen(false);
      }
    };
    document.addEventListener('mousedown', handlePointerDown);
    document.addEventListener('keydown', handleKeyDown);
    return () => {
      document.removeEventListener('mousedown', handlePointerDown);
      document.removeEventListener('keydown', handleKeyDown);
    };
  }, [sessionPopoverOpen]);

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
      void liveChat.respondPermission(permissionId, response).finally(() => {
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

  const hasPendingPluginConfirms = useConversationPluginConfirms(
    useLiveChat ? liveChat.conversationId : null
  );

  const composerOverlay =
    permissionStackItems.length > 0 ||
    pendingQuestions.length > 0 ||
    hasPendingPluginConfirms ? (
      <div className="mb-1.5 flex flex-col gap-1.5">
        <PluginConfirmStack
          conversationId={useLiveChat ? liveChat.conversationId : null}
          skipRegister
        />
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
    const next = current.trim()
      ? `${current}\n\n${quoted}\n\n`
      : `${quoted}\n\n`;
    replaceDraftRef.current?.(next);
  }, []);

  const openMessageContextMenu = useCallback(
    (event: MouseEvent<HTMLElement>, messageId: string, content: string) => {
      event.preventDefault();
      event.stopPropagation();
      const items = buildMessageBubbleMenuItems({
        onReply: () => setReplyingTo({ id: messageId, text: content }),
        onCopy: () => void copyText(content),
        onForward: () => setForwardingMessage({ id: messageId, content }),
      });
      setBubbleMenu({ x: event.clientX, y: event.clientY, items });
    },
    []
  );

  const isArchived = bot.status === 'archived';
  const isPausedOrArchived =
    bot.status === 'paused' || bot.status === 'archived';

  const handleSend = async (
    content: string,
    attachments?: ComposerSendAttachments
  ) => {
    if (!effectiveSend || sending || isArchived) return;
    stickToBottomRef.current = true;
    setAtBottom(true);
    setSending(true);
    setSendError(null);
    if (useLiveChat) {
      liveChat.clearTurnError();
    }
    try {
      if (attachments) {
        await effectiveSend(content, attachments);
      } else {
        await effectiveSend(content);
      }
    } catch (error) {
      const msg = error instanceof Error ? error.message : t('chat.sendError');
      setSendError(msg);
      throw error;
    } finally {
      setSending(false);
    }
  };

  const handleRetryLastTurn = useCallback(async () => {
    if (!effectiveSend || sending || isArchived) return;
    stickToBottomRef.current = true;
    setAtBottom(true);
    setSending(true);
    setSendError(null);
    try {
      if (useLiveChat && !onSendMessage) {
        await liveChat.retryLastMessage();
      } else if (lastUserMessage) {
        await effectiveSend(lastUserMessage.content);
      }
    } catch (error) {
      const msg = error instanceof Error ? error.message : t('chat.sendError');
      setSendError(msg);
    } finally {
      setSending(false);
    }
  }, [
    effectiveSend,
    isArchived,
    lastUserMessage,
    liveChat,
    onSendMessage,
    sending,
    t,
    useLiveChat,
  ]);

  const handleDismissOffer = useCallback(
    (offerId: string) => {
      setDismissedOffers((prev) => new Set(prev).add(offerId));
      onOfferDismissed?.(offerId);
      void decideConnectorOffer(transport, {
        botId: bot.id,
        offerId,
        decision: 'dismiss',
      })
        .catch(() => undefined)
        .finally(() => {
          void queryClient.invalidateQueries({
            queryKey: ['bot_v2', 'connector_offers', bot.id],
          });
        });
    },
    [bot.id, onOfferDismissed, queryClient, transport]
  );

  const handleOfferAcceptedInternal = useCallback(
    (offer: BotConnectorOffer, binding: BotConnectorBindingRecord) => {
      void queryClient.invalidateQueries({
        queryKey: ['bot_v2', 'connector_offers', bot.id],
      });
      onOfferAccepted?.(offer, binding);
    },
    [bot.id, onOfferAccepted, queryClient]
  );

  const activeItemsRef = useRef(activeItems);
  activeItemsRef.current = activeItems;

  const handleOpenWorkerTimeline = useCallback(
    (
      conversationId: string,
      targetEnvironmentId: string | null,
      targetProjectId?: string | null
    ) => {
      if (!onOpenWorkerTimeline) return;
      if (targetProjectId !== undefined) {
        onOpenWorkerTimeline(
          conversationId,
          targetEnvironmentId,
          targetProjectId
        );
        return;
      }
      for (const entry of activeItemsRef.current) {
        const matched = entry.workers.find(
          (worker) => worker.conversationId === conversationId
        );
        if (matched?.targetProjectId) {
          onOpenWorkerTimeline(
            conversationId,
            targetEnvironmentId,
            matched.targetProjectId
          );
          return;
        }
      }
      onOpenWorkerTimeline(conversationId, targetEnvironmentId);
    },
    [onOpenWorkerTimeline]
  );

  const handleResumeBot = useCallback(async () => {
    if (updateBotMutation.isPending) return;
    setResumeError(null);
    try {
      await updateBotMutation.mutateAsync({
        botId: bot.id,
        request: {
          name: null,
          status: 'active',
        },
      });
    } catch (error) {
      setResumeError(
        error instanceof Error ? error.message : t('shell.updateError')
      );
    }
  }, [bot.id, t, updateBotMutation]);

  const isSessionActionPending =
    newSessionMutation.isPending ||
    switchSessionMutation.isPending ||
    deleteSessionMutation.isPending;

  const handleQuickNewSession = useCallback(async () => {
    if (isSessionActionPending) return;
    setSessionActionError(null);
    try {
      await newSessionMutation.mutateAsync(bot.id);
      setSessionPopoverOpen(false);
    } catch (error) {
      setSessionActionError(
        error instanceof Error
          ? error.message
          : t('capsule.detailsSessionError')
      );
    }
  }, [bot.id, isSessionActionPending, newSessionMutation, t]);

  const handleQuickSwitchSession = useCallback(
    async (conversationId: string) => {
      if (isSessionActionPending) return;
      setSessionActionError(null);
      try {
        await switchSessionMutation.mutateAsync({
          botId: bot.id,
          conversationId,
        });
        setSessionPopoverOpen(false);
      } catch (error) {
        setSessionActionError(
          error instanceof Error
            ? error.message
            : t('capsule.detailsSessionError')
        );
      }
    },
    [bot.id, isSessionActionPending, switchSessionMutation, t]
  );

  const handleQuickDeleteSession = useCallback(
    async (conversationId: string) => {
      if (isSessionActionPending) return;
      setSessionActionError(null);
      try {
        await deleteSessionMutation.mutateAsync({
          botId: bot.id,
          conversationId,
        });
      } catch (error) {
        setSessionActionError(
          error instanceof Error
            ? error.message
            : t('capsule.detailsSessionError')
        );
      }
    },
    [bot.id, deleteSessionMutation, isSessionActionPending, t]
  );

  const handleDraftChange = useCallback((next: string) => {
    draftRef.current = next;
  }, []);

  const handleDismissReply = useCallback(() => {
    setReplyingTo(null);
  }, []);

  const composerDisabled = sending || !effectiveSend || isArchived;
  const botSessionControls = useBotV2SessionControls({
    bot,
    conversationId: liveChat.conversationId,
    disabled: composerDisabled,
  });
  const liveCommands = useConversationAvailableCommands(
    liveChat.conversationId ?? undefined
  );
  const composerExecutorProfile = useMemo<ExecutorProfileId | null>(() => {
    const agentId = botSessionControls.effectiveAgentId?.trim();
    if (!agentId) return null;
    return {
      executor: agentId as ExecutorProfileId['executor'],
    };
  }, [botSessionControls.effectiveAgentId]);

  const onboardingSummary = bot.isSupervisor
    ? t('chat.onboarding.supervisorSummary', {
        defaultValue:
          'Coordinates work across your workspace, dispatches workers, and keeps decisions moving.',
      })
    : t('chat.onboarding.botSummary', {
        defaultValue:
          'Dedicated assistant with its own memory, files, and task execution.',
      });

  const onboardingStarterPrompts = [
    t('chat.onboarding.starterIntroduce', {
      defaultValue: 'Introduce your role and what you can help with',
    }),
    t('chat.onboarding.starterPlanTask', {
      defaultValue: 'Help me break down a task into actionable steps',
    }),
    t('chat.onboarding.starterReviewSetup', {
      defaultValue:
        'Review your instructions and suggest how we should work together',
    }),
  ];

  const showTopBanners = !renderCoordinatorTimeline && isPausedOrArchived;
  const chatSessions = chatSessionsQuery.data ?? [];

  return (
    <BotChatTabView
      activeItems={activeItems}
      activeNavIndex={activeNavIndex}
      activeTurnError={activeTurnError}
      atBottom={atBottom}
      avatar={avatar}
      bot={bot}
      botContextUsage={botContextUsage}
      botSessionControls={botSessionControls}
      bubbleMenu={bubbleMenu}
      chatSessions={chatSessions}
      chatSessionsQuery={chatSessionsQuery}
      composerDisabled={composerDisabled}
      composerExecutorProfile={composerExecutorProfile}
      composerOverlay={composerOverlay}
      contentRef={contentRef}
      displayedError={displayedError}
      effectiveSend={effectiveSend}
      expandedGuidedOffers={expandedGuidedOffers}
      forwardScopeKey={forwardScopeKey}
      forwardingMessage={forwardingMessage}
      forwardsByMessageId={forwardsByMessageId}
      fullTurnAttempt={fullTurnAttempt}
      fullTurnDelegations={fullTurnDelegations}
      fullTurnQuestions={fullTurnQuestions}
      isFullToolCallDisplay={isFullToolCallDisplay}
      googleSetupCards={googleSetupCards}
      googleSetupSnapshot={googleSetupSnapshot}
      googleStartError={googleStartError}
      handleDismissOffer={handleDismissOffer}
      handleDismissReply={handleDismissReply}
      handleDraftChange={handleDraftChange}
      handleGoogleSnapshotChange={handleGoogleSnapshotChange}
      handleJumpToBottom={handleJumpToBottom}
      handleLogScroll={handleLogScroll}
      handleOfferAcceptedInternal={handleOfferAcceptedInternal}
      handleOpenWorkerTimeline={handleOpenWorkerTimeline}
      handleQuickDeleteSession={handleQuickDeleteSession}
      handleQuickNewSession={handleQuickNewSession}
      handleQuickSwitchSession={handleQuickSwitchSession}
      handleQuoteSelection={handleQuoteSelection}
      handleResumeBot={handleResumeBot}
      handleRetryLastTurn={handleRetryLastTurn}
      handleSelectNavIndex={handleSelectNavIndex}
      handleSend={handleSend}
      handleStartGoogleFromOffer={handleStartGoogleFromOffer}
      handleUserScrollIntent={handleUserScrollIntent}
      inCanvasHeader={inCanvasHeader}
      isArchived={isArchived}
      isPausedOrArchived={isPausedOrArchived}
      isSessionActionPending={isSessionActionPending}
      isVisible={isVisible}
      isWorking={isWorking}
      items={items}
      lastUserMessage={lastUserMessage}
      liveChat={liveChat}
      liveCommands={liveCommands}
      logRef={logRef}
      mentionContextValue={mentionContextValue}
      messageClusters={messageClusters}
      messages={messages}
      navEntries={navEntries}
      needsYouItems={needsYouItems}
      onOpenConnectors={onOpenConnectors}
      onOpenWorkerTimeline={onOpenWorkerTimeline}
      onSelectItem={onSelectItem}
      onboardingStarterPrompts={onboardingStarterPrompts}
      onboardingSummary={onboardingSummary}
      openMessageContextMenu={openMessageContextMenu}
      promptContextMessages={promptContextMessages}
      renderCoordinatorTimeline={renderCoordinatorTimeline}
      replaceDraftRef={replaceDraftRef}
      replyingTo={replyingTo}
      resolvedMessages={resolvedMessages}
      resumeError={resumeError}
      sending={sending}
      sessionActionError={sessionActionError}
      sessionPopoverOpen={sessionPopoverOpen}
      sessionSwitcherRef={sessionSwitcherRef}
      setBubbleMenu={setBubbleMenu}
      setExpandedGuidedOffers={setExpandedGuidedOffers}
      setForwardingMessage={setForwardingMessage}
      setOfferAnchorById={setOfferAnchorById}
      setSendError={setSendError}
      setSessionPopoverOpen={setSessionPopoverOpen}
      setWakeFailures={setWakeFailures}
      showTopBanners={showTopBanners}
      showWorkingBubble={showWorkingBubble}
      startingGoogleOfferId={startingGoogleOfferId}
      t={t}
      timelineEntries={timelineEntries}
      updateBotMutation={updateBotMutation}
      useLiveChat={useLiveChat}
      visibleOffers={visibleOffers}
      wakeFailures={wakeFailures}
      workingStatusLabel={workingStatusLabel}
    />
  );
}
