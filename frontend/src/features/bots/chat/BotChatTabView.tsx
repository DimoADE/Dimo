import { type ReactNode } from 'react';
import {
  AlertCircle,
  Archive,
  ChevronDown,
  History,
  MessageSquare,
  MessageSquarePlus,
  PauseCircle,
  Play,
  RotateCcw,
  Trash2,
} from 'lucide-react';
import type {
  BotConnectorBindingRecord,
  BotConnectorOffer,
  BotRecord,
  ConnectorBindingKind,
  MessageTurn,
} from 'shared/types';
import { AgentIcon } from '@/components/agents/AgentIcon';
import { ProductContextMenu } from '@/components/context-menu/ProductContextMenu';
import { ConversationSelectionToolbar } from '@/components/NormalizedConversation/ConversationSelectionToolbar';
import type { MessageTurnPhase } from '@/components/NormalizedConversation/MessageTurnView';
import { ConversationMessageNav } from '@/components/NormalizedConversation/thread/ConversationMessageNav';
import { SubagentLifecycleProvider } from '@/components/NormalizedConversation/tools/SubagentLifecycleContext';
import { Button } from '@/components/ui/button';
import { CollaborationStatusDot } from '@/features/collaboration/CollaborationStatusDot';
import { MemberBotAvatar } from '@/features/collaboration/MemberBotAvatar';
import { CollaborationMemberMentionContext } from '@/features/collaboration/MemberMentionChip';
import type { MessageDeliveryTickStatus } from '@/features/collaboration/SpaceMessageBody';
import '@/features/collaboration/collaboration.css';
import { cn } from '@/lib/utils';
import { formatCompactRelativeTime, type BotItemWithWorkers } from '../api';
import { type PersistedConnectorOffer } from '../api/botV2Api';
import { sessionStatusTone } from '../lib/botUiUtils';
import { BotChatMessageRow } from './BotChatMessageRow';
import { ForwardMessageDialog } from './ForwardMessageDialog';
import { BotInlineNeedsYouCards } from './BotInlineNeedsYouCards';
import { BotWorkersComposerDock } from './BotWorkersComposerDock';
import { BotV2SessionSettings } from './BotV2SessionSettings';
import { CollaborationComposerContextFooter } from './CollaborationComposerContextFooter';
import {
  CollaborationV2Composer,
  type ComposerSendAttachments,
} from './CollaborationV2Composer';
import { ConnectorOfferCard } from './ConnectorOfferCard';
import { ConnectorServiceOfferCard } from './ConnectorServiceOfferCard';
import { GoogleSetupSingleCard } from './GoogleSetupFlowCards';
import { GuidedConnectorSetupCard } from './GuidedConnectorSetupCard';
import {
  SafeMcpOfferCard,
  needsSafeMcpConfig,
  resolveGuidedOfferProvider,
} from './SafeMcpOfferCard';

export interface BotChatMessage {
  id: string;
  role: 'user' | 'coordinator';
  content: string;
  createdAt?: string;
  streaming?: boolean;
  model?: string | null;
  deliveryStatus?: MessageDeliveryTickStatus;
  turn?: MessageTurn;
  turnPhase?: MessageTurnPhase;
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

export interface NormalizedConnectorOffer {
  offer: BotConnectorOffer;
  suggestedConfig: Record<string, unknown> | null;
  createdAtMs: number | null;
}

export function parseIsoTimeMs(
  value: string | null | undefined
): number | null {
  if (!value || typeof value !== 'string') return null;
  const parsed = Date.parse(value);
  return Number.isFinite(parsed) ? parsed : null;
}

export const VALID_CONNECTOR_KINDS: ReadonlySet<string> =
  new Set<ConnectorBindingKind>(['im_channel', 'mcp_server', 'pulse_source']);

export function slugifyBindingId(value: string): string {
  return value
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9_-]+/g, '-')
    .replace(/^-+|-+$/g, '');
}

export function normalizePersistedOffer(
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
      origin: raw.origin ?? null,
    },
    suggestedConfig,
    createdAtMs: parseIsoTimeMs(raw.createdAt),
  };
}

import type { BotChatTabViewProps } from './BotChatTab';

export function BotChatTabView(props: BotChatTabViewProps) {
  const {
    activeItems,
    activeNavIndex,
    activeTurnError,
    atBottom,
    avatar,
    bot,
    botContextUsage,
    botSessionControls,
    bubbleMenu,
    chatSessions,
    chatSessionsQuery,
    composerDisabled,
    composerExecutorProfile,
    composerOverlay,
    contentRef,
    displayedError,
    effectiveSend,
    expandedGuidedOffers,
    forwardScopeKey,
    forwardingMessage,
    forwardsByMessageId,
    fullTurnAttempt,
    fullTurnDelegations,
    fullTurnQuestions,
    isFullToolCallDisplay,
    googleSetupCards,
    googleSetupSnapshot,
    googleStartError,
    handleDismissOffer,
    handleDismissReply,
    handleDraftChange,
    handleGoogleSnapshotChange,
    handleJumpToBottom,
    handleLogScroll,
    handleOfferAcceptedInternal,
    handleOpenWorkerTimeline,
    handleQuickDeleteSession,
    handleQuickNewSession,
    handleQuickSwitchSession,
    handleQuoteSelection,
    handleResumeBot,
    handleRetryLastTurn,
    handleSelectNavIndex,
    handleSend,
    handleStartGoogleFromOffer,
    handleUserScrollIntent,
    inCanvasHeader,
    isArchived,
    isPausedOrArchived,
    isSessionActionPending,
    isVisible,
    isWorking,
    lastUserMessage,
    liveChat,
    liveCommands,
    logRef,
    mentionContextValue,
    messageClusters,
    navEntries,
    needsYouItems,
    onOpenConnectors,
    onOpenWorkerTimeline,
    onSelectItem,
    onboardingStarterPrompts,
    onboardingSummary,
    openMessageContextMenu,
    promptContextMessages,
    renderCoordinatorTimeline,
    replaceDraftRef,
    replyingTo,
    resolvedMessages,
    resumeError,
    sending,
    sessionActionError,
    sessionPopoverOpen,
    sessionSwitcherRef,
    setBubbleMenu,
    setExpandedGuidedOffers,
    setForwardingMessage,
    setOfferAnchorById,
    setSendError,
    setSessionPopoverOpen,
    setWakeFailures,
    showTopBanners,
    showWorkingBubble,
    startingGoogleOfferId,
    t,
    timelineEntries,
    updateBotMutation,
    useLiveChat,
    visibleOffers,
    wakeFailures,
    workingStatusLabel,
  } = props;

  return (
    <CollaborationMemberMentionContext.Provider value={mentionContextValue}>
      <section
        className="collaboration-thread flex h-full min-h-0 flex-1 flex-col"
        data-floating-capsule={inCanvasHeader ? undefined : 'true'}
        data-header-member-bar={inCanvasHeader ? 'external' : undefined}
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
                            session.conversationId === liveChat.conversationId);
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
              className={cn(
                'mx-auto flex w-full max-w-2xl shrink-0 flex-col gap-2 px-4 pb-1',
                inCanvasHeader ? 'pt-4' : 'pt-16'
              )}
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
            </div>
          ) : null}

          <div
            ref={logRef}
            className={cn(
              'collaboration-thread-log',
              showTopBanners && '!pt-2'
            )}
            onScroll={handleLogScroll}
            onWheel={handleUserScrollIntent}
            onPointerDown={() => handleUserScrollIntent()}
            onTouchStart={() => handleUserScrollIntent()}
          >
            {renderCoordinatorTimeline ? (
              <div ref={contentRef} className="collaboration-thread-content">
                {renderCoordinatorTimeline(bot)}
              </div>
            ) : resolvedMessages.length === 0 &&
              !showWorkingBubble &&
              !activeTurnError &&
              needsYouItems.length === 0 &&
              wakeFailures.length === 0 &&
              visibleOffers.length === 0 &&
              googleSetupCards.length === 0 ? (
              <div
                className="collaboration-default-space-empty"
                data-testid="bot-chat-empty-onboarding"
              >
                <div className="flex w-full max-w-md flex-col items-center gap-5 px-4 py-6 text-center">
                  <div className="shrink-0" data-testid="bot-chat-empty-avatar">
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
              <SubagentLifecycleProvider
                turns={isFullToolCallDisplay ? liveChat.timelineTurns : []}
              >
                <div ref={contentRef} className="collaboration-thread-content">
                  {timelineEntries.map((item) => {
                    if (item.kind === 'message') {
                      const { message, messageIndex } = item;
                      return (
                        <BotChatMessageRow
                          key={message.id}
                          id={message.id}
                          fromYou={message.role === 'user'}
                          content={message.content}
                          cluster={messageClusters[messageIndex] ?? null}
                          authorName={bot.name}
                          avatar={avatar}
                          agentId={bot.defaultAgentId}
                          modelLabel={message.model ?? bot.defaultModel}
                          workspaceId={liveChat.workspaceId}
                          workspacePath={bot.homePath}
                          streaming={Boolean(message.streaming)}
                          avatarAnimated={
                            isVisible && Boolean(message.streaming)
                          }
                          showIdentity={false}
                          deliveryStatus={
                            message.role === 'user'
                              ? (message.deliveryStatus ?? 'delivered')
                              : null
                          }
                          forwardedTo={forwardsByMessageId[message.id] ?? null}
                          onBubbleContextMenu={openMessageContextMenu}
                          onOpenWorkerTimeline={
                            onOpenWorkerTimeline
                              ? handleOpenWorkerTimeline
                              : undefined
                          }
                          turn={isFullToolCallDisplay ? message.turn : null}
                          turnPhase={message.turnPhase}
                          fullTurnAttempt={fullTurnAttempt}
                          delegations={fullTurnDelegations}
                          questions={fullTurnQuestions}
                          onOpenChild={
                            onOpenWorkerTimeline
                              ? (childId) =>
                                  handleOpenWorkerTimeline(childId, null)
                              : undefined
                          }
                        />
                      );
                    }

                    if (item.kind === 'google_setup_card') {
                      if (!googleSetupSnapshot) return null;
                      return (
                        <div
                          key={`google-setup-${item.card.cardId}`}
                          className="py-1.5"
                        >
                          <GoogleSetupSingleCard
                            snapshot={googleSetupSnapshot}
                            card={item.card}
                            botName={bot.name}
                            isLatestCopy={item.isLatestCopy}
                            onSnapshotChange={handleGoogleSnapshotChange}
                          />
                        </div>
                      );
                    }

                    const { entry } = item;
                    const guidedProviderId = resolveGuidedOfferProvider(
                      entry.offer.connectorKind,
                      entry.offer.provider,
                      entry.suggestedConfig
                    );
                    const isGoogleOffer = guidedProviderId === 'google';
                    const activeGoogleRun =
                      googleSetupSnapshot?.run &&
                      googleSetupSnapshot.run.state !== 'cancelled'
                        ? googleSetupSnapshot.run
                        : null;
                    const isGoogleOfferStarted = Boolean(
                      activeGoogleRun &&
                        (!activeGoogleRun.offerId ||
                          activeGoogleRun.offerId === entry.offer.offerId)
                    );
                    const isOtherGuidedExpanded =
                      guidedProviderId !== null &&
                      !isGoogleOffer &&
                      (expandedGuidedOffers.has(entry.offer.offerId) ||
                        (entry.suggestedConfig?.guidedWizard === true &&
                          entry.suggestedConfig?.stageZero !== true));

                    return (
                      <div
                        key={`offer-${entry.offer.offerId}`}
                        className="space-y-2 py-2"
                        aria-label={t('chat.connectorOffersAria')}
                      >
                        {isGoogleOffer ? (
                          <>
                            <ConnectorServiceOfferCard
                              offer={entry.offer}
                              providerId="google"
                              connectedLabel={
                                googleSetupSnapshot?.botConnectedEmail ?? null
                              }
                              started={isGoogleOfferStarted}
                              busy={
                                startingGoogleOfferId === entry.offer.offerId
                              }
                              onConnect={() => {
                                void handleStartGoogleFromOffer(
                                  entry.offer.offerId
                                );
                              }}
                              onDismiss={handleDismissOffer}
                            />
                            {googleStartError ? (
                              <p
                                role="alert"
                                className="text-xs text-[var(--status-danger-text)]"
                              >
                                {googleStartError}
                              </p>
                            ) : null}
                          </>
                        ) : guidedProviderId && !isOtherGuidedExpanded ? (
                          <ConnectorServiceOfferCard
                            offer={entry.offer}
                            providerId={guidedProviderId}
                            onConnect={() => {
                              const anchorIndex = resolvedMessages.length;
                              setOfferAnchorById((prev) =>
                                prev[entry.offer.offerId] !== undefined
                                  ? prev
                                  : {
                                      ...prev,
                                      [entry.offer.offerId]: anchorIndex,
                                    }
                              );
                              setExpandedGuidedOffers((prev) => {
                                const next = new Set(prev);
                                next.add(entry.offer.offerId);
                                return next;
                              });
                            }}
                            onDismiss={handleDismissOffer}
                          />
                        ) : guidedProviderId ? (
                          <GuidedConnectorSetupCard
                            offer={entry.offer}
                            providerId={guidedProviderId}
                            botName={bot.name}
                            suggestedConfig={entry.suggestedConfig}
                            onConnected={(binding) =>
                              handleOfferAcceptedInternal(entry.offer, binding)
                            }
                            onDismiss={handleDismissOffer}
                          />
                        ) : needsSafeMcpConfig(
                            entry.offer.connectorKind,
                            entry.suggestedConfig
                          ) ? (
                          <SafeMcpOfferCard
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
                            offer={entry.offer}
                            onAccepted={(binding) =>
                              handleOfferAcceptedInternal(entry.offer, binding)
                            }
                            onDismiss={handleDismissOffer}
                          />
                        )}
                      </div>
                    );
                  })}

                  <BotInlineNeedsYouCards
                    botName={bot.name}
                    items={needsYouItems.map(({ item }) => item)}
                    wakeFailures={wakeFailures}
                    onDismissWakeFailure={(id) =>
                      setWakeFailures((prev) =>
                        prev.filter((item) => item.id !== id)
                      )
                    }
                    onRetryWakeFailure={(failure) => {
                      setWakeFailures((prev) =>
                        prev.filter((item) => item.id !== failure.id)
                      );
                      void handleSend(
                        t('chat.internalWakeRetryPrompt', {
                          defaultValue:
                            'Please continue from the latest update.',
                        })
                      ).catch(() => undefined);
                    }}
                  />

                  {showWorkingBubble ? (
                    <article
                      className="collaboration-message"
                      data-testid="bot-chat-working-indicator"
                      aria-live="polite"
                    >
                      <div className="collaboration-message-row">
                        <div className="collaboration-message-main">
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
                </div>
              </SubagentLifecycleProvider>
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

          <ForwardMessageDialog
            open={forwardingMessage !== null}
            onOpenChange={(nextOpen) => {
              if (!nextOpen) setForwardingMessage(null);
            }}
            scopeKey={forwardScopeKey}
            messageId={forwardingMessage?.id ?? ''}
            content={forwardingMessage?.content ?? ''}
            sourceLabel={bot.name}
            excludeBotId={bot.id}
          />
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
            workspaceId={liveChat.workspaceId}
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
            tabs={
              activeItems.length > 0 ? (
                <BotWorkersComposerDock
                  scopeKey={bot.id}
                  items={activeItems}
                  onOpenWorkerTimeline={
                    onOpenWorkerTimeline ? handleOpenWorkerTimeline : undefined
                  }
                  onSelectItem={onSelectItem}
                />
              ) : null
            }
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
