import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent,
  type ReactNode,
} from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import {
  AlertCircle,
  AlertTriangle,
  Archive,
  Check,
  ChevronDown,
  ExternalLink,
  History,
  MessageSquare,
  MessageSquarePlus,
  PauseCircle,
  Play,
  Plug,
  RotateCcw,
  Trash2,
  X,
} from 'lucide-react';
import type {
  AgentElicitationResponse,
  AgentPermissionResponse,
  BotConnectorBindingRecord,
  BotConnectorOffer,
  BotRecord,
  ConnectorBindingKind,
  ConversationPermissionView,
  ConversationQuestionRequest,
  DbConversationDetail,
  ExecutorProfileId,
} from 'shared/types';
import { AgentIcon } from '@/components/agents/AgentIcon';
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
import { useComposerContextUsage } from '@/components/tasks/follow-up/composerContextUsage';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { useOptionalPanelActionsContext } from '@/contexts/PanelActionsContext';
import { CollaborationStatusDot } from '@/features/collaboration/CollaborationStatusDot';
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
import { useConversationAvailableCommands } from '@/features/conversation/useConversationAvailableCommands';
import type { PromptEnhancementContextMessage } from '@/lib/api/config';
import { sessionsApi } from '@/lib/api/sessions';
import { useBackendTransport } from '@/lib/transport';
import { cn } from '@/lib/utils';
import {
  botV2Keys,
  formatCompactRelativeTime,
  translateConnectorKind,
  useBotChatSessionsQuery,
  useBotItemsQuery,
  useBotV2Api,
  useDeleteBotChatSessionMutation,
  useNewBotChatSessionMutation,
  useResolveNeedsYouMutation,
  useSwitchBotChatSessionMutation,
  useUpdateBotMutation,
  type BotItemWithWorkers,
} from '../api';
import {
  toggleBotMessageReaction,
  useBotAvatar,
  useBotMessageReactions,
} from '../api/botAvatarStore';
import {
  decideConnectorOffer,
  listConnectorOffers,
  type AcceptConnectorOfferInput,
  type PersistedConnectorOffer,
} from '../api/botV2Api';
import { copyText, sessionStatusTone } from '../lib/botUiUtils';
import {
  BotChatMessageRow,
  parseDimoConversationLinks,
  type ParsedMessageSegment,
} from './BotChatMessageRow';
import { BotTaskPlanCard } from './BotTaskPlanCard';
import {
  BotV2SessionSettings,
  useBotV2SessionControls,
} from './BotV2SessionSettings';
import { CollaborationComposerContextFooter } from './CollaborationComposerContextFooter';
import {
  CollaborationV2Composer,
  type ComposerSendAttachments,
} from './CollaborationV2Composer';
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
    targetEnvironmentId: string | null,
    targetProjectId?: string | null
  ) => void;
  onOpenBotSession?: (session: {
    conversationId: string;
    workspaceId: string | null;
    title: string;
    agentId: string | null;
  }) => void;
  onSelectItem?: (itemId: string) => void;
  onSendMessage?: (
    text: string,
    attachments?: ComposerSendAttachments
  ) => void | Promise<void>;
  onOfferAccepted?: (
    offer: BotConnectorOffer,
    binding: BotConnectorBindingRecord
  ) => void;
  onOfferDismissed?: (offerId: string) => void;
  /** Optional callback to open the bot's Connectors section from inline offers. */
  onOpenConnectors?: () => void;
  /** Optional slot for embedding Dimo's unified Coordinator ConversationTimeline. */
  renderCoordinatorTimeline?: (bot: BotRecord) => ReactNode;
  /** Whether this tab is currently visible in the host layout (defaults to true). */
  isVisible?: boolean;
}

interface NormalizedConnectorOffer {
  offer: BotConnectorOffer;
  suggestedConfig: Record<string, unknown> | null;
}

const VALID_CONNECTOR_KINDS: ReadonlySet<string> = new Set<ConnectorBindingKind>([
  'im_channel',
  'mcp_server',
  'pulse_source',
]);

function slugifyBindingId(value: string): string {
  return value
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9_-]+/g, '-')
    .replace(/^-+|-+$/g, '');
}

function normalizePersistedOffer(
  raw: PersistedConnectorOffer
): NormalizedConnectorOffer {
  const suggestedConfig =
    raw.suggestedConfig &&
    typeof raw.suggestedConfig === 'object' &&
    !Array.isArray(raw.suggestedConfig)
      ? raw.suggestedConfig
      : null;
  const connectorKind: ConnectorBindingKind = VALID_CONNECTOR_KINDS.has(
    raw.connectorKind
  )
    ? (raw.connectorKind as ConnectorBindingKind)
    : 'mcp_server';
  const provider =
    (typeof raw.provider === 'string' && raw.provider.trim()) ||
    (typeof suggestedConfig?.provider === 'string' &&
      suggestedConfig.provider.trim()) ||
    (typeof raw.name === 'string' && raw.name.trim()) ||
    raw.connectorKind;
  const suggestedBindingId =
    (typeof raw.suggestedBindingId === 'string' &&
      raw.suggestedBindingId.trim()) ||
    (typeof suggestedConfig?.suggestedBindingId === 'string' &&
      suggestedConfig.suggestedBindingId.trim()) ||
    slugifyBindingId(raw.name) ||
    raw.offerId;
  const suggestedAccountId =
    (typeof raw.suggestedAccountId === 'string' &&
      raw.suggestedAccountId.trim()) ||
    (typeof suggestedConfig?.suggestedAccountId === 'string' &&
      suggestedConfig.suggestedAccountId.trim()) ||
    null;
  const topLevelAllowedTools = Array.isArray(raw.suggestedAllowedTools)
    ? raw.suggestedAllowedTools
        .filter((entry): entry is string => typeof entry === 'string')
        .map((entry) => entry.trim())
        .filter((entry) => entry.length > 0)
    : [];
  const configAllowedTools = Array.isArray(
    suggestedConfig?.suggestedAllowedTools
  )
    ? suggestedConfig.suggestedAllowedTools
        .filter((entry): entry is string => typeof entry === 'string')
        .map((entry) => entry.trim())
        .filter((entry) => entry.length > 0)
    : [];
  const suggestedAllowedTools =
    topLevelAllowedTools.length > 0 ? topLevelAllowedTools : configAllowedTools;
  const inheritableByWorkers =
    typeof raw.inheritableByWorkers === 'boolean'
      ? raw.inheritableByWorkers
      : typeof suggestedConfig?.inheritableByWorkers === 'boolean'
        ? suggestedConfig.inheritableByWorkers
        : false;
  const reason =
    (typeof raw.reason === 'string' && raw.reason.trim()) || raw.summary;

  return {
    offer: {
      offerId: raw.offerId,
      botId: raw.botId,
      provider,
      connectorKind,
      suggestedBindingId,
      reason,
      suggestedAccountId,
      suggestedAllowedTools,
      inheritableByWorkers,
    },
    suggestedConfig,
  };
}

function hasMcpEndpointOrCommand(
  config: Record<string, unknown> | null | undefined
): boolean {
  if (!config) return false;
  for (const key of [
    'endpoint',
    'endpointUrl',
    'endpoint_url',
    'url',
    'command',
  ] as const) {
    const value = config[key];
    if (typeof value === 'string' && value.trim().length > 0) {
      return true;
    }
  }
  return false;
}

function needsSafeMcpConfig(entry: NormalizedConnectorOffer): boolean {
  return (
    entry.offer.connectorKind === 'mcp_server' &&
    !hasMcpEndpointOrCommand(entry.suggestedConfig)
  );
}

function tokenizeCommandLine(input: string): string[] {
  const tokens: string[] = [];
  let current = '';
  let quote: '"' | "'" | null = null;
  let escaping = false;

  for (let i = 0; i < input.length; i += 1) {
    const ch = input[i];
    if (escaping) {
      current += ch;
      escaping = false;
      continue;
    }
    if (quote === "'") {
      if (ch === "'") {
        quote = null;
      } else {
        current += ch;
      }
      continue;
    }
    if (quote === '"') {
      if (
        ch === '\\' &&
        i + 1 < input.length &&
        (input[i + 1] === '"' || input[i + 1] === '\\')
      ) {
        escaping = true;
      } else if (ch === '"') {
        quote = null;
      } else {
        current += ch;
      }
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
      continue;
    }
    if (/\s/.test(ch)) {
      if (current.length > 0) {
        tokens.push(current);
        current = '';
      }
      continue;
    }
    current += ch;
  }

  if (current.length > 0) {
    tokens.push(current);
  }
  return tokens;
}

interface SafeMcpOfferCardProps {
  offer: BotConnectorOffer;
  suggestedConfig: Record<string, unknown> | null;
  onAccepted?: (binding: BotConnectorBindingRecord) => void;
  onDismiss?: (offerId: string) => void;
  onOpenConnectors?: () => void;
}

function SafeMcpOfferCard({
  offer,
  suggestedConfig,
  onAccepted,
  onDismiss,
  onOpenConnectors,
}: SafeMcpOfferCardProps) {
  const { t } = useTranslation('bots');
  const api = useBotV2Api();
  const queryClient = useQueryClient();
  const acceptMutation = useMutation({
    mutationFn: (input: AcceptConnectorOfferInput) =>
      api.acceptConnectorOffer(input),
    onSuccess: (binding) => {
      void queryClient.invalidateQueries({
        queryKey: botV2Keys.connectorBindings(
          binding.ownerKind,
          binding.ownerId
        ),
      });
      void queryClient.invalidateQueries({
        queryKey: ['bot_v2', 'connector_offers', offer.botId],
      });
    },
  });
  const [endpointInput, setEndpointInput] = useState('');
  const [accepted, setAccepted] = useState(false);
  const [errorText, setErrorText] = useState<string | null>(null);

  const trimmedEndpoint = endpointInput.trim();
  const isPending = acceptMutation.isPending;

  const handleAccept = async () => {
    if (!trimmedEndpoint || isPending) return;
    setErrorText(null);
    const isHttpEndpoint = /^https?:\/\//i.test(trimmedEndpoint);
    let payload: AcceptConnectorOfferInput;
    if (isHttpEndpoint) {
      payload = {
        offerId: offer.offerId,
        botId: offer.botId,
        bindingId: offer.suggestedBindingId,
        connectorKind: offer.connectorKind,
        accountId: offer.suggestedAccountId,
        endpointUrl: trimmedEndpoint,
        configJson: {
          ...(suggestedConfig ?? {}),
          endpoint: trimmedEndpoint,
        },
        allowedTools: offer.suggestedAllowedTools,
        inheritableByWorkers: offer.inheritableByWorkers,
      };
    } else {
      const [command, ...args] = tokenizeCommandLine(trimmedEndpoint);
      if (!command) {
        setErrorText(t('chat.offer.acceptError'));
        return;
      }
      payload = {
        offerId: offer.offerId,
        botId: offer.botId,
        bindingId: offer.suggestedBindingId,
        connectorKind: offer.connectorKind,
        accountId: offer.suggestedAccountId,
        configJson: {
          ...(suggestedConfig ?? {}),
          transport: 'stdio',
          type: 'stdio',
          command,
          args,
        },
        allowedTools: offer.suggestedAllowedTools,
        inheritableByWorkers: offer.inheritableByWorkers,
      };
    }

    try {
      const acceptedBinding = await acceptMutation.mutateAsync(payload);
      setAccepted(true);
      onAccepted?.(acceptedBinding);
    } catch (error) {
      setErrorText(
        error instanceof Error ? error.message : t('chat.offer.acceptError')
      );
    }
  };

  return (
    <div
      className="rounded-lg border border-border bg-card p-3.5 text-sm shadow-sm space-y-2.5"
      data-testid={`connector-offer-card-${offer.offerId}`}
    >
      <div className="flex items-start justify-between gap-2">
        <div className="flex items-center gap-2 min-w-0">
          <Plug
            className="h-4 w-4 shrink-0 text-[var(--status-info-text)]"
            aria-hidden="true"
          />
          <div className="min-w-0">
            <div className="font-medium text-foreground truncate">
              {t('chat.offer.title', { provider: offer.provider })}
            </div>
            <div className="text-xs text-muted-foreground">
              {translateConnectorKind(t, offer.connectorKind)} ·{' '}
              <code>{offer.suggestedBindingId}</code>
            </div>
          </div>
        </div>
        {accepted && (
          <span className="inline-flex items-center gap-1 rounded-full bg-[var(--status-success-bg)] px-2 py-0.5 text-xs font-medium text-[var(--status-success-text)]">
            <Check className="h-3 w-3" aria-hidden="true" />
            {t('chat.offer.bound')}
          </span>
        )}
      </div>

      <p className="text-xs text-muted-foreground">{offer.reason}</p>

      {!accepted && (
        <div className="space-y-2">
          <label
            htmlFor={`mcp-offer-endpoint-${offer.offerId}`}
            className="block text-xs font-medium text-foreground"
          >
            {t('chat.offer.mcpEndpointLabel', {
              defaultValue: 'MCP endpoint URL or command',
            })}
          </label>
          <Input
            id={`mcp-offer-endpoint-${offer.offerId}`}
            data-testid={`connector-offer-mcp-endpoint-${offer.offerId}`}
            value={endpointInput}
            onChange={(event) => setEndpointInput(event.target.value)}
            placeholder={t('chat.offer.mcpEndpointPlaceholder', {
              defaultValue: 'https://mcp.example.com/sse or npx @org/mcp-server',
            })}
            className="h-8 text-xs"
            disabled={isPending}
          />
        </div>
      )}

      {errorText && (
        <div
          role="alert"
          className="text-xs text-[var(--status-danger-text)]"
        >
          {errorText}
        </div>
      )}

      {!accepted && (
        <div className="flex flex-wrap items-center gap-2 pt-0.5">
          <Button
            type="button"
            size="sm"
            data-testid={`connector-offer-accept-${offer.offerId}`}
            disabled={!trimmedEndpoint || isPending}
            onClick={() => void handleAccept()}
          >
            <Check className="h-3.5 w-3.5 mr-1" aria-hidden="true" />
            {isPending ? t('chat.offer.accepting') : t('chat.offer.accept')}
          </Button>
          {onOpenConnectors ? (
            <Button
              type="button"
              size="sm"
              variant="secondary"
              data-testid={`connector-offer-configure-${offer.offerId}`}
              disabled={isPending}
              onClick={onOpenConnectors}
            >
              <ExternalLink className="h-3.5 w-3.5 mr-1" aria-hidden="true" />
              {t('chat.offer.configureInConnectors', {
                defaultValue: 'Configure in Connectors',
              })}
            </Button>
          ) : null}
          {onDismiss && (
            <Button
              type="button"
              size="sm"
              variant="ghost"
              data-testid={`connector-offer-dismiss-${offer.offerId}`}
              disabled={isPending}
              onClick={() => onDismiss(offer.offerId)}
            >
              <X className="h-3.5 w-3.5 mr-1" aria-hidden="true" />
              {t('chat.offer.dismiss')}
            </Button>
          )}
        </div>
      )}
    </div>
  );
}

export function BotChatTab({
  bot,
  messages,
  items,
  pendingOffers = [],
  onOpenWorkerTimeline,
  onOpenBotSession,
  onSelectItem,
  onSendMessage,
  onOfferAccepted,
  onOfferDismissed,
  onOpenConnectors,
  renderCoordinatorTimeline,
  isVisible = true,
}: BotChatTabProps) {
  const { t } = useTranslation(['bots', 'panels']);
  const transport = useBackendTransport();
  const queryClient = useQueryClient();
  const panelActions = useOptionalPanelActionsContext();
  const avatar = useBotAvatar(bot.id, bot.name);
  const resolveNeedsYouMutation = useResolveNeedsYouMutation(bot.id);
  const updateBotMutation = useUpdateBotMutation();
  const newSessionMutation = useNewBotChatSessionMutation();
  const switchSessionMutation = useSwitchBotChatSessionMutation();
  const deleteSessionMutation = useDeleteBotChatSessionMutation();
  const reactionScopeKey = `bot:${bot.id}`;
  const reactionsByMessageId = useBotMessageReactions(reactionScopeKey);

  const [sending, setSending] = useState(false);
  const [sendError, setSendError] = useState<string | null>(null);
  const [dismissedOffers, setDismissedOffers] = useState<Set<string>>(
    () => new Set()
  );
  const [resolvingItemId, setResolvingItemId] = useState<string | null>(null);
  const [needsYouError, setNeedsYouError] = useState<string | null>(null);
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
  const stickToBottomRef = useRef(true);
  const pinningRef = useRef(false);
  const pinRafRef = useRef<number | null>(null);
  const scrollRafRef = useRef<number | null>(null);
  const draftRef = useRef('');
  const replaceDraftRef = useRef<((next: string) => void) | null>(null);

  const chatSessionsQuery = useBotChatSessionsQuery(
    sessionPopoverOpen && !renderCoordinatorTimeline ? bot.id : null
  );

  const useLiveChat = !onSendMessage && !messages && !renderCoordinatorTimeline;
  const liveChat = useBotChat({
    botId: bot.id,
    enabled: useLiveChat,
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
    pinningRef.current = behavior === 'auto';
    scrollCollabThreadLogToBottom(el, behavior);
    if (behavior === 'auto' && typeof window !== 'undefined') {
      pinRafRef.current = window.requestAnimationFrame(() => {
        pinRafRef.current = null;
        if (stickToBottomRef.current && logRef.current) {
          scrollCollabThreadLogToBottom(logRef.current, 'auto');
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

  const handleUserScrollIntent = useCallback(() => {
    if (pinRafRef.current !== null && typeof window !== 'undefined') {
      window.cancelAnimationFrame(pinRafRef.current);
      pinRafRef.current = null;
    }
    pinningRef.current = false;
  }, []);

  const handleLogScroll = useCallback(() => {
    if (pinningRef.current) return;
    const syncScrollState = () => {
      const el = logRef.current;
      if (!el || el.clientHeight === 0) return;
      if (pinningRef.current) return;
      const isNearBottom = isCollabThreadLogAtBottom(el);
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
      if (!stickToBottomRef.current) return;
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
    () => activeItems.filter(({ item }) => item.status === 'needs_you'),
    [activeItems]
  );

  const persistedOffersQuery = useQuery({
    queryKey: ['bot_v2', 'connector_offers', bot.id] as const,
    enabled: Boolean(bot.id),
    staleTime: 15_000,
    retry: false,
    queryFn: () => listConnectorOffers(transport, bot.id),
  });

  const visibleOffers = useMemo<NormalizedConnectorOffer[]>(() => {
    const byId = new Map<string, NormalizedConnectorOffer>();
    for (const raw of persistedOffersQuery.data ?? []) {
      if (raw.botId && raw.botId !== bot.id) continue;
      const normalized = normalizePersistedOffer(raw);
      byId.set(normalized.offer.offerId, normalized);
    }
    for (const offer of pendingOffers) {
      const existing = byId.get(offer.offerId);
      byId.set(offer.offerId, {
        offer,
        suggestedConfig: existing?.suggestedConfig ?? null,
      });
    }
    return Array.from(byId.values()).filter(
      (entry) => !dismissedOffers.has(entry.offer.offerId)
    );
  }, [bot.id, dismissedOffers, pendingOffers, persistedOffersQuery.data]);

  useEffect(() => {
    setSessionPopoverOpen(false);
    setSessionActionError(null);
    setNeedsYouError(null);
    setResumeError(null);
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
    (event: MouseEvent<HTMLElement>, messageId: string, content: string) => {
      event.preventDefault();
      event.stopPropagation();
      const items = buildMessageBubbleMenuItems({
        canCopyRequestId: Boolean(messageId),
        onReact: (emoji) =>
          toggleBotMessageReaction(reactionScopeKey, messageId, emoji),
        onReply: () => setReplyingTo({ id: messageId, text: content }),
        onCopy: () => void copyText(content),
        onCopyRequestId: () => void copyText(messageId),
      });
      setBubbleMenu({ x: event.clientX, y: event.clientY, items });
    },
    [reactionScopeKey]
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
      const msg =
        error instanceof Error ? error.message : t('chat.sendError');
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
      const msg =
        error instanceof Error ? error.message : t('chat.sendError');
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

  const handleResolveNeedsYou = useCallback(
    async (
      itemId: string,
      expectedVersion: number,
      decision: 'approve' | 'reject'
    ) => {
      if (resolvingItemId) return;
      setResolvingItemId(itemId);
      setNeedsYouError(null);
      try {
        await resolveNeedsYouMutation.mutateAsync({
          itemId,
          expectedVersion,
          decision,
          note: null,
          responsePayload: null,
        });
      } catch (error) {
        setNeedsYouError(
          error instanceof Error ? error.message : t('items.needsYou.error')
        );
      } finally {
        setResolvingItemId((prev) => (prev === itemId ? null : prev));
      }
    },
    [resolveNeedsYouMutation, resolvingItemId, t]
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
        error instanceof Error ? error.message : t('capsule.detailsSessionError')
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

  const openingSessionRef = useRef(false);
  const botAvatarAriaLabel = t('panels:ui.collabPage.previewNameSession', {
    name: bot.name,
  });

  const handleOpenBotSession = useCallback(async () => {
    if (openingSessionRef.current) return;
    openingSessionRef.current = true;
    try {
      let conversationId = liveChat.conversationId;
      if (!conversationId) {
        try {
          const ensured = (await transport.call('bot_v2.chat_ensure', {
            botId: bot.id,
          })) as {
            conversationId?: string | null;
            sessionId?: string | null;
          } | null;
          conversationId =
            ensured?.conversationId ?? ensured?.sessionId ?? null;
        } catch {
          conversationId = null;
        }
      }
      if (!conversationId) return;

      let workspaceId = liveChat.workspaceId;
      let agentId = liveChat.agentId ?? bot.defaultAgentId ?? null;

      if (!workspaceId) {
        try {
          const detail = (await transport.call('conversation_detail', {
            conversationId,
          })) as DbConversationDetail | null;
          workspaceId = detail?.summary?.workspace_id ?? null;
          agentId = detail?.summary?.agent_id ?? agentId;
        } catch {
          // Fallback to get_session below
        }
      }

      if (!workspaceId) {
        try {
          const session = (await transport.call('get_session', {
            sessionId: conversationId,
          })) as {
            workspace_id?: string | null;
            agent_id?: string | null;
            executor?: string | null;
          } | null;
          workspaceId = session?.workspace_id ?? null;
          agentId = session?.agent_id ?? session?.executor ?? agentId;
        } catch {
          // Fallback to onOpenWorkerTimeline below
        }
      }

      if (onOpenBotSession) {
        onOpenBotSession({
          conversationId,
          workspaceId,
          title: bot.name,
          agentId,
        });
        return;
      }

      if (panelActions && workspaceId) {
        panelActions.openSessionTab({
          sessionId: conversationId,
          workspaceId,
          title: bot.name,
          agentId,
          activate: true,
        });
        return;
      }

      handleOpenWorkerTimeline(conversationId, null);
    } finally {
      openingSessionRef.current = false;
    }
  }, [
    bot.defaultAgentId,
    bot.id,
    bot.name,
    handleOpenWorkerTimeline,
    liveChat.agentId,
    liveChat.conversationId,
    liveChat.workspaceId,
    onOpenBotSession,
    panelActions,
    transport,
  ]);

  const handleAvatarClick = useCallback(() => {
    void handleOpenBotSession();
  }, [handleOpenBotSession]);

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
      defaultValue: 'Review your instructions and suggest how we should work together',
    }),
  ];

  const showTopBanners =
    !renderCoordinatorTimeline &&
    (isPausedOrArchived || needsYouItems.length > 0);
  const chatSessions = chatSessionsQuery.data ?? [];

  return (
    <CollaborationMemberMentionContext.Provider value={mentionContextValue}>
      <section
        className="collaboration-thread flex h-full min-h-0 flex-1 flex-col"
        data-floating-capsule="true"
        aria-label={t('chat.conversationAria')}
      >
        <div className="collaboration-thread-body relative">
          {!renderCoordinatorTimeline ? (
            <div
              ref={sessionSwitcherRef}
              className="pointer-events-none absolute inset-x-0 top-3.5 z-20 flex items-center justify-end gap-1 px-3"
              data-testid="bot-chat-session-controls"
            >
              <button
                type="button"
                data-testid="bot-chat-new-session-btn"
                disabled={isSessionActionPending}
                onClick={() => void handleQuickNewSession()}
                aria-label={t('chat.sessionSwitcher.newChat', {
                  defaultValue: 'New chat',
                })}
                title={t('chat.sessionSwitcher.newChat', {
                  defaultValue: 'New chat',
                })}
                className="pointer-events-auto raised-control inline-flex h-7 w-7 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-[var(--surface-raised-control-hover)] hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)] disabled:pointer-events-none disabled:opacity-50"
              >
                <MessageSquarePlus className="h-3.5 w-3.5" aria-hidden="true" />
              </button>
              <button
                type="button"
                data-testid="bot-chat-session-switcher-btn"
                aria-expanded={sessionPopoverOpen}
                aria-haspopup="menu"
                aria-label={t('chat.sessionSwitcher.switchSessionAria', {
                  defaultValue: 'Switch chat session',
                })}
                title={t('chat.sessionSwitcher.switchSessionAria', {
                  defaultValue: 'Switch chat session',
                })}
                onClick={() => setSessionPopoverOpen((prev) => !prev)}
                className={cn(
                  'pointer-events-auto raised-control inline-flex h-7 w-7 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-[var(--surface-raised-control-hover)] hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)]',
                  sessionPopoverOpen &&
                    'bg-[var(--surface-raised-control-hover)] text-foreground'
                )}
              >
                <History className="h-3.5 w-3.5" aria-hidden="true" />
              </button>
              {sessionPopoverOpen ? (
                <div
                  role="menu"
                  data-testid="bot-chat-session-switcher-popover"
                  aria-label={t('chat.sessionSwitcher.listAria', {
                    defaultValue: 'Chat sessions',
                  })}
                  className="pointer-events-auto dialog-surface absolute right-3 top-full mt-1.5 w-64 max-w-[calc(100%-1.5rem)] overflow-hidden rounded-lg p-1.5"
                >
                    <div className="flex items-center justify-between px-2 py-1">
                      <span className="text-2xs font-semibold uppercase tracking-wide text-muted-foreground">
                        {t('chat.sessionSwitcher.heading', {
                          defaultValue: 'Chat sessions',
                        })}
                      </span>
                      <button
                        type="button"
                        disabled={isSessionActionPending}
                        onClick={() => void handleQuickNewSession()}
                        className="text-2xs font-medium text-foreground underline-offset-2 hover:underline disabled:opacity-50"
                      >
                        +{' '}
                        {t('chat.sessionSwitcher.newChat', {
                          defaultValue: 'New chat',
                        })}
                      </button>
                    </div>
                    {sessionActionError ? (
                      <p
                        role="alert"
                        className="px-2 py-1 text-2xs text-[var(--status-danger-text)]"
                      >
                        {sessionActionError}
                      </p>
                    ) : null}
                    <div
                      className="bot-chat-session-history-list pt-1"
                      data-testid="bot-chat-session-history-list"
                    >
                      {chatSessionsQuery.isLoading ? (
                        <p className="px-2 py-2 text-xs text-muted-foreground">
                          {t('common.loading', { defaultValue: 'Loading…' })}
                        </p>
                      ) : chatSessions.length === 0 ? (
                        <p className="px-2 py-2 text-xs text-muted-foreground">
                          {t('capsule.detailsNoSession')}
                        </p>
                      ) : (
                        chatSessions.map((session) => {
                          const isCurrent =
                            session.isActive ||
                            (Boolean(liveChat.conversationId) &&
                              session.conversationId ===
                                liveChat.conversationId);
                          const sessionLabel =
                            session.name?.trim() ||
                            t('capsule.detailsSessionFallbackName');
                          const sessionAge = formatCompactRelativeTime(
                            session.updatedAt || session.createdAt,
                            t
                          );
                          const resolvedAgentId =
                            session.agentId?.trim() ||
                            bot.defaultAgentId?.trim() ||
                            null;
                          const sessionTone = sessionStatusTone(session.status);
                          const sessionStatusTitle = t(
                            `sidebar.sessionStatus.${sessionTone}`
                          );
                          return (
                            <div
                              key={session.conversationId}
                              className={cn(
                                'workspace-session-row group/session relative min-w-0',
                                isCurrent && 'is-selected'
                              )}
                            >
                              <button
                                type="button"
                                role="menuitem"
                                data-testid={`bot-chat-session-option-${session.conversationId}`}
                                aria-current={isCurrent ? 'true' : undefined}
                                disabled={isSessionActionPending || isCurrent}
                                onClick={() =>
                                  void handleQuickSwitchSession(
                                    session.conversationId
                                  )
                                }
                                className="workspace-session-row-main flex w-full min-w-0 items-center gap-1.5 rounded-md px-2 py-1 text-left text-xs text-muted-foreground transition-colors hover:text-foreground"
                              >
                                <span
                                  className="collaboration-nested-session-icon"
                                  title={sessionStatusTitle}
                                >
                                  {resolvedAgentId ? (
                                    <AgentIcon
                                      agent={resolvedAgentId}
                                      className="h-3.5 w-3.5 shrink-0 opacity-80"
                                    />
                                  ) : (
                                    <MessageSquare
                                      className="h-3 w-3 shrink-0 opacity-60"
                                      aria-hidden="true"
                                    />
                                  )}
                                  <CollaborationStatusDot
                                    tone={sessionTone}
                                    title={sessionStatusTitle}
                                    data-testid={`bot-chat-session-status-${session.conversationId}`}
                                  />
                                </span>
                                <span className="workspace-session-title min-w-0 flex-1 truncate text-xs">
                                  {sessionLabel}
                                </span>
                                {sessionAge ? (
                                  <span
                                    className={cn(
                                      'workspace-session-age shrink-0 text-2xs text-muted-foreground transition-opacity',
                                      !session.isPrimary &&
                                        'group-hover/session:opacity-0 group-focus-within/session:opacity-0'
                                    )}
                                  >
                                    {sessionAge}
                                  </span>
                                ) : null}
                              </button>
                              {!session.isPrimary ? (
                                <button
                                  type="button"
                                  disabled={isSessionActionPending}
                                  data-testid={`bot-chat-session-delete-${session.conversationId}`}
                                  aria-label={t('sidebar.deleteSession')}
                                  title={t('sidebar.deleteSession')}
                                  onClick={(event) => {
                                    event.stopPropagation();
                                    void handleQuickDeleteSession(
                                      session.conversationId
                                    );
                                  }}
                                  className="absolute right-1.5 top-1/2 flex h-5 w-5 -translate-y-1/2 items-center justify-center rounded text-muted-foreground opacity-0 transition-opacity hover:bg-[hsl(var(--destructive)/0.12)] hover:text-[hsl(var(--destructive))] focus-visible:opacity-100 focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-[var(--focus-ring)] disabled:pointer-events-none disabled:opacity-40 group-hover/session:opacity-100"
                                >
                                  <Trash2
                                    className="h-3 w-3"
                                    aria-hidden="true"
                                  />
                                </button>
                              ) : null}
                            </div>
                          );
                        })
                      )}
                    </div>
                  </div>
                ) : null}
            </div>
          ) : null}

          {showTopBanners ? (
            <div
              className="mx-auto flex w-full max-w-2xl shrink-0 flex-col gap-2 px-4 pb-1 pt-16"
              data-testid="bot-chat-top-banners"
            >
              {isPausedOrArchived ? (
                <div
                  role="status"
                  data-testid="bot-chat-status-banner"
                  className="settings-surface flex flex-wrap items-center justify-between gap-2.5 rounded-lg border border-[var(--border-subtle)] px-3.5 py-2.5 text-xs"
                >
                  <div className="flex min-w-0 items-center gap-2">
                    {isArchived ? (
                      <Archive
                        className="h-4 w-4 shrink-0 text-muted-foreground"
                        aria-hidden="true"
                      />
                    ) : (
                      <PauseCircle
                        className="h-4 w-4 shrink-0 text-[var(--status-warning-text)]"
                        aria-hidden="true"
                      />
                    )}
                    <div className="min-w-0">
                      <p className="font-medium text-foreground">
                        {isArchived
                          ? t('chat.statusBanner.archivedTitle', {
                              defaultValue: 'This bot is archived',
                            })
                          : t('chat.statusBanner.pausedTitle', {
                              defaultValue: 'This bot is paused',
                            })}
                      </p>
                      <p className="text-muted-foreground">
                        {isArchived
                          ? t('chat.statusBanner.archivedDescription', {
                              defaultValue:
                                'Sending messages is disabled while archived. Resume to continue chatting.',
                            })
                          : t('chat.statusBanner.pausedDescription', {
                              defaultValue:
                                'Automations are paused. Resume to re-activate scheduled work.',
                            })}
                      </p>
                      {resumeError ? (
                        <p
                          role="alert"
                          className="mt-1 text-[var(--status-danger-text)]"
                        >
                          {resumeError}
                        </p>
                      ) : null}
                    </div>
                  </div>
                  <Button
                    type="button"
                    size="xs"
                    variant="secondary"
                    data-testid="bot-chat-resume-btn"
                    disabled={updateBotMutation.isPending}
                    onClick={() => void handleResumeBot()}
                  >
                    <Play className="mr-1 h-3 w-3" aria-hidden="true" />
                    {t('chat.statusBanner.resume', {
                      defaultValue: 'Resume',
                    })}
                  </Button>
                </div>
              ) : null}

              {needsYouItems.length > 0 ? (
                <div
                  role="region"
                  data-testid="bot-chat-needs-you-banner"
                  aria-label={t('chat.needsYouBanner.ariaLabel', {
                    defaultValue: 'Tasks needing your input',
                  })}
                  className="settings-surface flex flex-col gap-2 rounded-lg border border-[var(--border-subtle)] px-3.5 py-2.5 text-xs"
                >
                  <div className="flex items-center gap-1.5 font-medium text-[var(--status-warning-text)]">
                    <AlertTriangle
                      className="h-3.5 w-3.5 shrink-0"
                      aria-hidden="true"
                    />
                    <span>
                      {t('chat.needsYouBanner.heading', {
                        count: needsYouItems.length,
                        defaultValue:
                          needsYouItems.length === 1
                            ? '1 task needs your decision'
                            : '{{count}} tasks need your decision',
                      })}
                    </span>
                  </div>
                  {needsYouError ? (
                    <p
                      role="alert"
                      className="text-xs text-[var(--status-danger-text)]"
                    >
                      {needsYouError}
                    </p>
                  ) : null}
                  <div className="divide-y divide-[var(--border-subtle)]">
                    {needsYouItems.map(({ item }) => {
                      const isResolving = resolvingItemId === item.id;
                      return (
                        <div
                          key={item.id}
                          data-testid={`bot-chat-needs-you-item-${item.id}`}
                          className="flex flex-wrap items-center justify-between gap-2 py-1.5 first:pt-0 last:pb-0"
                        >
                          <div className="min-w-0 flex-1">
                            <p className="truncate font-medium text-foreground">
                              {item.title}
                            </p>
                            {item.needsYouReason || item.summary ? (
                              <p className="line-clamp-2 text-muted-foreground">
                                {item.needsYouReason || item.summary}
                              </p>
                            ) : null}
                          </div>
                          <div className="flex shrink-0 flex-wrap items-center gap-1.5">
                            <Button
                              type="button"
                              size="xs"
                              data-testid={`bot-chat-needs-you-approve-${item.id}`}
                              disabled={Boolean(resolvingItemId)}
                              onClick={() =>
                                void handleResolveNeedsYou(
                                  item.id,
                                  item.version,
                                  'approve'
                                )
                              }
                            >
                              <Check
                                className="mr-1 h-3 w-3"
                                aria-hidden="true"
                              />
                              {isResolving
                                ? t('items.needsYou.submitting')
                                : t('items.needsYou.approve')}
                            </Button>
                            <Button
                              type="button"
                              size="xs"
                              variant="outline"
                              data-testid={`bot-chat-needs-you-reject-${item.id}`}
                              disabled={Boolean(resolvingItemId)}
                              onClick={() =>
                                void handleResolveNeedsYou(
                                  item.id,
                                  item.version,
                                  'reject'
                                )
                              }
                            >
                              <X className="mr-1 h-3 w-3" aria-hidden="true" />
                              {t('items.needsYou.reject')}
                            </Button>
                            {onSelectItem ? (
                              <Button
                                type="button"
                                size="xs"
                                variant="ghost"
                                data-testid={`bot-chat-needs-you-open-${item.id}`}
                                onClick={() => onSelectItem(item.id)}
                              >
                                {t('chat.needsYouBanner.openInTasks', {
                                  defaultValue: 'Open in Tasks',
                                })}
                              </Button>
                            ) : null}
                          </div>
                        </div>
                      );
                    })}
                  </div>
                </div>
              ) : null}
            </div>
          ) : null}

          <div
            ref={logRef}
            className={cn('collaboration-thread-log', showTopBanners && '!pt-2')}
            onScroll={handleLogScroll}
            onWheel={handleUserScrollIntent}
            onPointerDown={handleUserScrollIntent}
            onTouchStart={handleUserScrollIntent}
          >
            {renderCoordinatorTimeline ? (
              <div ref={contentRef} className="collaboration-thread-content">
                {renderCoordinatorTimeline(bot)}
              </div>
            ) : resolvedMessages.length === 0 &&
              !showWorkingBubble &&
              !activeTurnError &&
              activeItems.length === 0 &&
              visibleOffers.length === 0 ? (
              <div
                className="collaboration-default-space-empty"
                data-testid="bot-chat-empty-onboarding"
              >
                <div className="flex w-full max-w-md flex-col items-center gap-5 px-4 py-6 text-center">
                  <div
                    className="shrink-0"
                    data-testid="bot-chat-empty-avatar"
                  >
                    <MemberBotAvatar
                      config={avatar}
                      animated={isVisible}
                      className="h-14 w-14"
                    />
                  </div>

                  <div className="flex flex-col items-center gap-2">
                    <h2 className="text-base font-semibold tracking-tight text-foreground">
                      {bot.name}
                    </h2>
                    <p
                      className="max-w-sm text-xs leading-relaxed text-muted-foreground"
                      data-testid="bot-chat-empty-summary"
                    >
                      {onboardingSummary}
                    </p>
                  </div>

                  <div
                    className="flex w-full flex-col gap-2"
                    data-testid="bot-chat-starter-prompts"
                  >
                    {onboardingStarterPrompts.map((prompt, index) => (
                      <button
                        key={index}
                        type="button"
                        disabled={composerDisabled}
                        data-testid={`bot-chat-starter-chip-${index}`}
                        onClick={() => {
                          void handleSend(prompt).catch(() => undefined);
                        }}
                        className="raised-control w-full rounded-md px-3.5 py-2 text-left text-xs text-foreground transition-colors hover:bg-[var(--surface-raised-control-hover)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)] disabled:pointer-events-none disabled:opacity-50"
                      >
                        {prompt}
                      </button>
                    ))}
                  </div>
                </div>
              </div>
            ) : (
              <div ref={contentRef} className="collaboration-thread-content">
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
                    avatarAnimated={isVisible && Boolean(message.streaming)}
                    deliveryStatus={
                      message.role === 'user'
                        ? (message.deliveryStatus ?? 'delivered')
                        : null
                    }
                    reactions={reactionsByMessageId[message.id] ?? null}
                    avatarAriaLabel={botAvatarAriaLabel}
                    onAvatarClick={handleAvatarClick}
                    onBubbleContextMenu={openMessageContextMenu}
                    onOpenWorkerTimeline={
                      onOpenWorkerTimeline ? handleOpenWorkerTimeline : undefined
                    }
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
                        <button
                          type="button"
                          className="collaboration-message-avatar"
                          aria-label={botAvatarAriaLabel}
                          title={botAvatarAriaLabel}
                          data-testid="bot-chat-working-avatar-btn"
                          onClick={handleAvatarClick}
                        >
                          <MemberBotAvatar
                            config={avatar}
                            animated={isVisible}
                            sessionActive={isVisible}
                            className="h-10 w-10"
                          />
                        </button>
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

                {activeTurnError ? (
                  <div
                    role="alert"
                    data-testid="bot-chat-turn-error"
                    className="mx-auto my-2 flex w-full max-w-2xl items-start justify-between gap-3 rounded-lg border border-[hsl(var(--destructive)/0.28)] bg-[hsl(var(--destructive)/0.06)] px-3.5 py-2.5 text-xs"
                  >
                    <div className="flex min-w-0 items-start gap-2.5">
                      <AlertCircle
                        className="mt-0.5 h-4 w-4 shrink-0 text-[var(--status-danger-text)]"
                        aria-hidden="true"
                      />
                      <div className="min-w-0 space-y-0.5">
                        <p className="font-medium text-foreground">
                          {t('chat.turnFailed', {
                            defaultValue: 'Response failed',
                          })}
                        </p>
                        <p className="break-words text-muted-foreground">
                          {activeTurnError.message}
                        </p>
                      </div>
                    </div>
                    {lastUserMessage && effectiveSend ? (
                      <button
                        type="button"
                        disabled={sending || isArchived}
                        data-testid="bot-chat-turn-error-retry"
                        onClick={() => {
                          if (isArchived) return;
                          void handleRetryLastTurn();
                        }}
                        className="raised-control inline-flex shrink-0 items-center gap-1.5 rounded-md px-2.5 py-1 text-xs font-medium text-foreground transition-colors hover:bg-[var(--surface-raised-control-hover)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)] disabled:cursor-not-allowed disabled:opacity-50"
                      >
                        <RotateCcw
                          className="h-3.5 w-3.5"
                          aria-hidden="true"
                        />
                        <span>
                          {t('common.retry', { defaultValue: 'Retry' })}
                        </span>
                      </button>
                    ) : null}
                  </div>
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
                        onOpenWorkerTimeline={
                          onOpenWorkerTimeline
                            ? handleOpenWorkerTimeline
                            : undefined
                        }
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
                    {visibleOffers.map((entry) =>
                      needsSafeMcpConfig(entry) ? (
                        <SafeMcpOfferCard
                          key={entry.offer.offerId}
                          offer={entry.offer}
                          suggestedConfig={entry.suggestedConfig}
                          onAccepted={(binding) =>
                            handleOfferAcceptedInternal(entry.offer, binding)
                          }
                          onDismiss={handleDismissOffer}
                          onOpenConnectors={onOpenConnectors}
                        />
                      ) : (
                        <ConnectorOfferCard
                          key={entry.offer.offerId}
                          offer={entry.offer}
                          onAccepted={(binding) =>
                            handleOfferAcceptedInternal(entry.offer, binding)
                          }
                          onDismiss={handleDismissOffer}
                        />
                      )
                    )}
                  </div>
                )}
              </div>
            )}
          </div>

          {navEntries.length > 1 ? (
            <div className="conv-message-nav-anchor">
              <ConversationMessageNav
                entries={navEntries}
                activeIndex={
                  activeNavIndex ??
                  navEntries[navEntries.length - 1]?.index ??
                  null
                }
                onSelect={handleSelectNavIndex}
              />
            </div>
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

        {!atBottom && resolvedMessages.length > 0 ? (
          <div className="collaboration-back-to-bottom">
            <button
              type="button"
              className="tahoe-popover collaboration-back-to-bottom-btn"
              data-testid="collaboration-jump-bottom"
              aria-label={t('chat.jumpToBottom')}
              title={t('chat.jumpToBottom')}
              onClick={handleJumpToBottom}
            >
              <ChevronDown className="h-4 w-4" aria-hidden="true" />
            </button>
          </div>
        ) : null}

        {!renderCoordinatorTimeline && (
          <CollaborationV2Composer
            scopeKey={bot.id}
            sessionId={liveChat.conversationId ?? `bot-v2-chat-${bot.id}`}
            workspacePath={bot.homePath}
            executorProfile={composerExecutorProfile}
            availableCommands={liveCommands.commands}
            commandsLoading={liveCommands.loading}
            includeWorkspaceSkillsInSlash
            placeholder={t('chat.composerPlaceholder', { name: bot.name })}
            sendLabel={t('chat.send')}
            stopLabel={t('chat.stop')}
            disabled={composerDisabled}
            sending={sending}
            isWorking={isWorking}
            error={displayedError}
            onErrorChange={setSendError}
            contextMessages={promptContextMessages}
            externalReplaceDraftRef={replaceDraftRef}
            onDraftChange={handleDraftChange}
            replyingTo={replyingTo}
            onDismissReply={handleDismissReply}
            overlay={composerOverlay}
            sessionSettingsSlot={
              <BotV2SessionSettings
                bot={bot}
                conversationId={liveChat.conversationId}
                disabled={composerDisabled}
                controls={botSessionControls}
              />
            }
            footer={
              <CollaborationComposerContextFooter
                directoryName={bot.name}
                homePath={bot.homePath}
                contextUsage={botContextUsage}
                showPermission
                sessionControls={botSessionControls}
                disabled={composerDisabled}
                testId="bot-chat-context-footer"
              />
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
