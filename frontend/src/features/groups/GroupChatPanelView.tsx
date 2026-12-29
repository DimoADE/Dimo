import { Fragment } from 'react';
import {
  Archive,
  ChevronDown,
  Forward,
  History,
  Image as ImageIcon,
  Loader2,
  MessageSquare,
  MessageSquarePlus,
  PauseCircle,
  Play,
  Sparkles,
  Trash2,
  UserPlus,
} from 'lucide-react';
import { ChatMessage, ChatMessageBubble } from '@astryxdesign/core/Chat';
import { ProductContextMenu } from '@/components/context-menu/ProductContextMenu';
import { ConversationSelectionToolbar } from '@/components/NormalizedConversation/ConversationSelectionToolbar';
import { Button } from '@/components/ui/button';
import { getBotAvatar } from '@/features/bots/api/botAvatarStore';
import { formatCompactRelativeTime } from '@/features/bots/api/botFormatters';
import { CollaborationComposerContextFooter } from '@/features/bots/chat/CollaborationComposerContextFooter';
import { CollaborationV2Composer } from '@/features/bots/chat/CollaborationV2Composer';
import { ForwardMessageDialog } from '@/features/bots/chat/ForwardMessageDialog';
import { formatForwardedTargetsLabel } from '@/features/bots/chat/forwardedMessage';
import { sessionStatusTone } from '@/features/bots/lib/botUiUtils';
import { CollaborationStatusDot } from '@/features/collaboration/CollaborationStatusDot';
import { GroupAvatar } from '@/features/collaboration/GroupAvatar';
import { MemberBotAvatar } from '@/features/collaboration/MemberBotAvatar';
import { CollaborationMemberMentionContext } from '@/features/collaboration/MemberMentionChip';
import { SpaceMessageBody } from '@/features/collaboration/SpaceMessageBody';
import '@/features/collaboration/collaboration.css';
import { cn } from '@/lib/utils';
import { GroupInlineInteractiveCards } from './GroupInlineInteractiveCards';

import {
  GroupMemberTurnReply,
  GroupUserDeliveryTicks,
  GroupUserMessageAttachments,
  canRetryGroupEntry,
  hasEntryAttachments,
} from './GroupChatPanelParts';

import type { GroupChatPanelViewProps } from './GroupChatPanel';

export function GroupChatPanelView(props: GroupChatPanelViewProps) {
  const {
    activeMemberConversationIds,
    atBottom,
    avatarVersion,
    botsById,
    bubbleMenu,
    contentRef,
    effectiveGroupHomePath,
    entries,
    forwardScopeKey,
    forwardingMessage,
    forwardsByMessageId,
    governanceOption,
    groupId,
    groupName,
    groupSessions,
    groupSessionsQuery,
    handleDismissReply,
    handleDismissWakeFailure,
    handleDraftChange,
    handleJumpToBottom,
    handleLogScroll,
    handleOpenMembers,
    handleQuickDeleteSession,
    handleQuickNewSession,
    handleQuickSwitchSession,
    handleQuoteSelection,
    handleResumeGroup,
    handleRetryEntry,
    handleSend,
    handleStarterPrompt,
    handleStopActiveTurns,
    handleTurnStatusChange,
    handleUserScrollIntent,
    hasInteractiveCards,
    hasMembers,
    historyQuery,
    inCanvasHeader,
    interactiveCardsQuery,
    isArchived,
    isInactiveGroup,
    isSessionActionPending,
    latestTurnEntryIndexByConversation,
    logRef,
    memberAvatars,
    memberBots,
    memberWorkspacePaths,
    mentionContextValue,
    onNavigateToBot,
    openEntryContextMenu,
    openMemberAvatarContextMenu,
    openMemberReplyContextMenu,
    promptContextMessages,
    replaceDraftRef,
    replyingTo,
    resumeError,
    sendError,
    sendGroupChat,
    sessionActionError,
    sessionPopoverOpen,
    sessionSwitcherRef,
    setBubbleMenu,
    setForwardingMessage,
    setSendError,
    setSessionPopoverOpen,
    spaceMemberRefs,
    starterPrompts,
    t,
    tagHue,
    trackedLiveTurns,
    updateGroup,
    wakeFailures,
  } = props;

  return (
    <CollaborationMemberMentionContext.Provider value={mentionContextValue}>
      <section
        aria-label={t('groups.chat.title')}
        className="collaboration-thread flex h-full min-h-0 flex-1 flex-col"
        data-floating-capsule={inCanvasHeader ? undefined : 'true'}
        data-header-member-bar={inCanvasHeader ? 'external' : undefined}
        data-testid="group-chat-panel"
      >
        <div className="collaboration-thread-body relative">
          <div
            ref={sessionSwitcherRef}
            className="pointer-events-none absolute inset-x-0 top-3.5 z-20 flex items-center justify-end gap-1 px-3"
            data-testid="group-chat-session-controls"
          >
            <button
              type="button"
              data-testid="group-chat-new-session-btn"
              disabled={isSessionActionPending || isInactiveGroup}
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
              data-testid="group-chat-session-switcher-btn"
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
                data-testid="group-chat-session-switcher-popover"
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
                    disabled={isSessionActionPending || isInactiveGroup}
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
                  data-testid="group-chat-session-history-list"
                >
                  {groupSessionsQuery.isLoading ? (
                    <p className="px-2 py-2 text-xs text-muted-foreground">
                      {t('common.loading', { defaultValue: 'Loading…' })}
                    </p>
                  ) : groupSessions.length === 0 ? (
                    <p className="px-2 py-2 text-xs text-muted-foreground">
                      {t('capsule.detailsNoSession')}
                    </p>
                  ) : (
                    groupSessions.map((session) => {
                      const isCurrent = session.isActive;
                      const sessionLabel =
                        session.name?.trim() ||
                        (session.isPrimary
                          ? groupName
                          : t('capsule.detailsSessionFallbackName'));
                      const sessionAge = formatCompactRelativeTime(
                        session.updatedAt || session.createdAt,
                        t
                      );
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
                            data-testid={`group-chat-session-option-${session.conversationId}`}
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
                              <MessageSquare
                                className="h-3 w-3 shrink-0 opacity-60"
                                aria-hidden="true"
                              />
                              <CollaborationStatusDot
                                tone={sessionTone}
                                title={sessionStatusTitle}
                                data-testid={`group-chat-session-status-${session.conversationId}`}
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
                              data-testid={`group-chat-session-delete-${session.conversationId}`}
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
                              <Trash2 className="h-3 w-3" aria-hidden="true" />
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

          <div
            ref={logRef}
            className="collaboration-thread-log"
            onScroll={handleLogScroll}
            onWheel={handleUserScrollIntent}
            onPointerDown={() => handleUserScrollIntent()}
            onTouchStart={() => handleUserScrollIntent()}
          >
            {historyQuery.isLoading && entries.length === 0 ? (
              <div className="collaboration-default-space-empty">
                <Loader2
                  className="h-5 w-5 animate-spin text-muted-foreground"
                  aria-hidden="true"
                />
                <p className="text-xs text-muted-foreground">
                  {t('groups.chat.loadingHistory')}
                </p>
              </div>
            ) : !hasMembers && entries.length === 0 ? (
              <div
                className="collaboration-default-space-empty"
                data-testid="group-chat-no-members-empty"
              >
                <div className="flex w-full max-w-md flex-col items-center gap-4 px-4 py-6 text-center">
                  <GroupAvatar
                    avatars={memberAvatars}
                    tagHue={tagHue}
                    size={52}
                  />
                  <div className="space-y-1.5">
                    <h2 className="text-base font-semibold tracking-tight text-foreground">
                      {groupName}
                    </h2>
                    <p className="text-xs font-medium text-foreground">
                      {t('groups.chat.noMembersTitle', {
                        defaultValue:
                          'Add member Bots to start collaborating in this group',
                      })}
                    </p>
                    <p className="max-w-sm text-xs leading-relaxed text-muted-foreground">
                      {t('groups.chat.noMembersHint', {
                        defaultValue:
                          'Assign at least one bot in Customize so messages can be routed and answered.',
                      })}
                    </p>
                  </div>
                  <Button
                    type="button"
                    variant="primary"
                    size="sm"
                    data-testid="group-chat-add-members-cta"
                    onClick={handleOpenMembers}
                  >
                    <UserPlus className="h-3.5 w-3.5" aria-hidden="true" />
                    <span>
                      {t('groups.chat.addMembersCta', {
                        defaultValue: 'Add member bots',
                      })}
                    </span>
                  </Button>
                </div>
              </div>
            ) : entries.length === 0 ? (
              <div className="collaboration-default-space-empty">
                <div
                  className="flex w-full max-w-md flex-col items-center gap-5 px-4 py-6 text-center"
                  data-testid="group-chat-welcome-card"
                >
                  <div className="flex flex-col items-center gap-2">
                    <GroupAvatar
                      avatars={memberAvatars}
                      tagHue={tagHue}
                      size={52}
                    />
                    <h2 className="text-base font-semibold tracking-tight text-foreground">
                      {groupName}
                    </h2>
                    <div
                      className="flex flex-col items-center gap-1"
                      data-testid="group-welcome-governance"
                    >
                      <span className="inline-flex items-center rounded-full bg-[var(--surface-control)] px-2.5 py-0.5 text-[11px] font-medium text-foreground">
                        {t(governanceOption.labelKey as never)}
                      </span>
                      <p className="max-w-sm text-xs leading-relaxed text-muted-foreground">
                        {t(governanceOption.descriptionKey as never)}
                      </p>
                    </div>
                  </div>

                  {memberBots.length > 0 ? (
                    <div
                      className="flex flex-wrap items-center justify-center gap-1.5"
                      data-testid="group-welcome-members"
                    >
                      {memberBots.map(({ bot, membership }) => {
                        const isPrimary =
                          membership.role === 'lead' ||
                          membership.role === 'supervisor';
                        const roleLabel =
                          membership.role === 'supervisor'
                            ? t('groups.members.role.supervisor')
                            : t('groups.members.role.lead');
                        return (
                          <span
                            key={bot.id}
                            className="inline-flex items-center gap-1.5 rounded-full border border-[var(--border-subtle)] bg-[var(--surface-content)] px-2 py-1 text-xs text-foreground"
                            data-testid={`group-welcome-member-${bot.id}`}
                            data-message-context-menu="true"
                            onContextMenu={(event) =>
                              openMemberAvatarContextMenu(
                                event,
                                bot.id,
                                bot.name
                              )
                            }
                          >
                            <MemberBotAvatar
                              config={getBotAvatar(bot.id, bot.name)}
                              animated={false}
                              className="h-4 w-4 shrink-0"
                            />
                            <span className="font-medium">{bot.name}</span>
                            {isPrimary ? (
                              <span
                                className="inline-flex items-center rounded-full bg-[hsl(var(--primary))] px-1.5 py-0.5 text-[10px] font-medium leading-none text-[hsl(var(--primary-foreground))]"
                                data-testid={`group-welcome-role-badge-${bot.id}`}
                              >
                                {roleLabel}
                              </span>
                            ) : null}
                          </span>
                        );
                      })}
                    </div>
                  ) : null}

                  <div
                    className="flex w-full flex-col gap-2"
                    data-testid="group-welcome-starter-prompts"
                  >
                    {starterPrompts.map((prompt, idx) => (
                      <button
                        key={idx}
                        type="button"
                        disabled={sendGroupChat.isPending || isInactiveGroup}
                        data-testid={`group-welcome-starter-${idx}`}
                        onClick={() => void handleStarterPrompt(prompt)}
                        className="raised-control flex w-full items-center gap-2 rounded-md px-3.5 py-2 text-left text-xs text-foreground transition-colors hover:bg-[var(--surface-raised-control-hover)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)] disabled:pointer-events-none disabled:opacity-50"
                      >
                        <Sparkles
                          className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
                          aria-hidden="true"
                        />
                        <span>{prompt}</span>
                      </button>
                    ))}
                  </div>
                  {hasInteractiveCards ? (
                    <div className="w-full text-left">
                      <GroupInlineInteractiveCards
                        groupId={groupId}
                        snapshot={interactiveCardsQuery.data}
                        botsById={botsById}
                        avatarVersion={avatarVersion}
                        wakeFailures={wakeFailures}
                        onDismissWakeFailure={handleDismissWakeFailure}
                        onRetryWakeFailure={(failure) => {
                          const targetBot = botsById.get(failure.botId);
                          const handle =
                            targetBot?.slug || targetBot?.name || failure.botId;
                          handleDismissWakeFailure(failure.id);
                          void handleSend(
                            t('chat.internalWakeRetryGroupPrompt', {
                              handle,
                              defaultValue: `@${handle} please continue from the latest update.`,
                            })
                          ).catch(() => undefined);
                        }}
                      />
                    </div>
                  ) : null}
                </div>
              </div>
            ) : (
              <div ref={contentRef} className="collaboration-thread-content">
                {entries.map((entry, entryIndex) => {
                  const totalTurns = entry.dispatchedTurns.length;
                  if (entry.isInternalEvent && totalTurns === 0) {
                    return null;
                  }
                  const isRecent = entryIndex >= entries.length - 2;
                  const hasText = entry.content.trim().length > 0;
                  const entryHasAttachments = hasEntryAttachments(
                    entry.attachments
                  );
                  const entryCanRetry = canRetryGroupEntry(entry);
                  const entryForwards = forwardsByMessageId[entry.id] ?? null;
                  const entryForwardedLabel =
                    entryForwards && entryForwards.length > 0
                      ? formatForwardedTargetsLabel(entryForwards, t)
                      : '';

                  return (
                    <Fragment key={entry.id}>
                      {!entry.isInternalEvent ? (
                        <article
                          className="collaboration-message"
                          data-testid={`group-chat-msg-${entry.id}`}
                          data-message-id={entry.id}
                          data-message-context-menu="true"
                          onContextMenu={(event) =>
                            openEntryContextMenu(event, entry)
                          }
                        >
                          {hasText ? (
                            <>
                              {entryHasAttachments && entry.attachments ? (
                                <div className="mb-1.5">
                                  <GroupUserMessageAttachments
                                    entryId={entry.id}
                                    attachments={entry.attachments}
                                    workspacePaths={memberWorkspacePaths}
                                  />
                                </div>
                              ) : null}
                              <SpaceMessageBody
                                fromYou
                                text={entry.content}
                                deliveryStatus={entry.deliveryStatus}
                                deliveryTickTestId={`group-chat-ticks-${entry.id}`}
                              />
                            </>
                          ) : entryHasAttachments && entry.attachments ? (
                            <div className="conv-entry-item conv-user-msg flex flex-col items-end gap-1.5">
                              <GroupUserMessageAttachments
                                entryId={entry.id}
                                attachments={entry.attachments}
                                workspacePaths={memberWorkspacePaths}
                              />
                              <div className="px-4">
                                <GroupUserDeliveryTicks
                                  status={entry.deliveryStatus}
                                  testId={`group-chat-ticks-${entry.id}`}
                                />
                              </div>
                            </div>
                          ) : (
                            <div className="conv-entry-item conv-user-msg">
                              <ChatMessage
                                sender="user"
                                density="compact"
                                className="dimo-user-message"
                              >
                                <ChatMessageBubble className="conv-user-bubble">
                                  <span
                                    className="inline-flex items-center gap-1.5 text-xs italic opacity-85"
                                    data-testid={`group-chat-msg-placeholder-${entry.id}`}
                                  >
                                    <ImageIcon
                                      className="h-3.5 w-3.5 shrink-0"
                                      aria-hidden="true"
                                    />
                                    <span>
                                      {t(
                                        'groups.chat.imageAttachmentPlaceholder',
                                        {
                                          defaultValue: 'Image attachment',
                                        }
                                      )}
                                    </span>
                                  </span>
                                </ChatMessageBubble>
                                <GroupUserDeliveryTicks
                                  status={entry.deliveryStatus}
                                  testId={`group-chat-ticks-${entry.id}`}
                                />
                              </ChatMessage>
                            </div>
                          )}

                          {entryForwardedLabel ? (
                            <div
                              data-testid={`message-forwarded-to-badge-${entry.id}`}
                              className="mt-1 flex items-center justify-end gap-1 px-1 text-[11px] text-muted-foreground"
                            >
                              <Forward
                                className="h-3 w-3 shrink-0"
                                aria-hidden="true"
                              />
                              <span>{entryForwardedLabel}</span>
                            </div>
                          ) : null}
                        </article>
                      ) : null}

                      {entry.dispatchedTurns.map((turn) => (
                        <GroupMemberTurnReply
                          key={`${turn.botId}-${turn.turnId}`}
                          turn={turn}
                          bot={botsById.get(turn.botId)}
                          avatarVersion={avatarVersion}
                          isRecent={isRecent}
                          keepLive={trackedLiveTurns.has(
                            `${turn.botId}:${turn.turnId}`
                          )}
                          isLatestForConversation={
                            entryIndex ===
                            latestTurnEntryIndexByConversation.get(
                              turn.conversationId
                            )
                          }
                          onNavigateToBot={onNavigateToBot}
                          entry={entry}
                          onRetryEntry={handleRetryEntry}
                          retryDisabled={
                            sendGroupChat.isPending ||
                            isInactiveGroup ||
                            !entryCanRetry
                          }
                          retryTitle={
                            !entryCanRetry
                              ? t('groups.chat.retryUnavailableHint', {
                                  defaultValue:
                                    'Re-attach the image to send again',
                                })
                              : undefined
                          }
                          onStatusChange={handleTurnStatusChange}
                          forwardedTo={
                            forwardsByMessageId[
                              `${turn.botId}:${turn.turnId}`
                            ] ?? null
                          }
                          onReplyContextMenu={openMemberReplyContextMenu}
                          onAvatarContextMenu={openMemberAvatarContextMenu}
                        />
                      ))}
                    </Fragment>
                  );
                })}
                <GroupInlineInteractiveCards
                  groupId={groupId}
                  snapshot={interactiveCardsQuery.data}
                  botsById={botsById}
                  avatarVersion={avatarVersion}
                  wakeFailures={wakeFailures}
                  onDismissWakeFailure={handleDismissWakeFailure}
                  onRetryWakeFailure={(failure) => {
                    const targetBot = botsById.get(failure.botId);
                    const handle =
                      targetBot?.slug || targetBot?.name || failure.botId;
                    handleDismissWakeFailure(failure.id);
                    void handleSend(
                      t('chat.internalWakeRetryGroupPrompt', {
                        handle,
                        defaultValue: `@${handle} please continue from the latest update.`,
                      })
                    ).catch(() => undefined);
                  }}
                />
              </div>
            )}
          </div>

          <ConversationSelectionToolbar
            rootRef={logRef}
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
            sourceLabel={forwardingMessage?.sourceLabel ?? groupName}
          />
        </div>

        {!atBottom && entries.length > 0 ? (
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

        {isInactiveGroup ? (
          <div className="mx-auto w-full max-w-3xl shrink-0 px-4 pb-2">
            <div
              role="status"
              data-testid="group-chat-status-banner"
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
                      ? t('groups.chat.statusBanner.archivedTitle', {
                          defaultValue: 'This group is archived',
                        })
                      : t('groups.chat.statusBanner.pausedTitle', {
                          defaultValue: 'This group is paused',
                        })}
                  </p>
                  <p className="text-muted-foreground">
                    {isArchived
                      ? t('groups.chat.statusBanner.archivedDescription', {
                          defaultValue:
                            'Sending messages is disabled while archived. Resume to continue collaborating.',
                        })
                      : t('groups.chat.statusBanner.pausedDescription', {
                          defaultValue:
                            'Sending messages is disabled while paused. Resume to continue collaborating.',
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
                data-testid="group-chat-resume-btn"
                disabled={updateGroup.isPending}
                onClick={() => void handleResumeGroup()}
              >
                <Play className="mr-1 h-3 w-3" aria-hidden="true" />
                {t('groups.chat.statusBanner.resume', {
                  defaultValue: 'Resume',
                })}
              </Button>
            </div>
          </div>
        ) : null}

        {hasMembers ? (
          <CollaborationV2Composer
            scopeKey={`group:${groupId}`}
            sessionId={`group-v2-chat-${groupId}`}
            placeholder={t('groups.chat.composerPlaceholder', {
              name: groupName,
            })}
            sendLabel={t('groups.chat.send')}
            stopLabel={t('chat.stop')}
            disabled={sendGroupChat.isPending || isInactiveGroup}
            sending={sendGroupChat.isPending}
            isWorking={activeMemberConversationIds.length > 0}
            onStop={handleStopActiveTurns}
            error={sendError}
            onErrorChange={setSendError}
            spaceMembers={spaceMemberRefs}
            contextMessages={promptContextMessages}
            externalReplaceDraftRef={replaceDraftRef}
            onDraftChange={handleDraftChange}
            replyingTo={replyingTo}
            onDismissReply={handleDismissReply}
            footer={
              <CollaborationComposerContextFooter
                directoryName={groupName}
                homePath={effectiveGroupHomePath}
                showPermission={false}
                testId="group-chat-context-footer"
              />
            }
            onSend={handleSend}
            testId="group-chat-composer"
          />
        ) : entries.length > 0 ? (
          <div
            className="flex items-center justify-between gap-3 border-t border-[var(--border-subtle)] bg-[var(--surface-content)] px-4 py-3"
            data-testid="group-chat-no-members-composer-bar"
          >
            <p className="text-xs text-muted-foreground">
              {t('groups.chat.noMembersTitle', {
                defaultValue:
                  'Add member Bots to start collaborating in this group',
              })}
            </p>
            <Button
              type="button"
              variant="primary"
              size="sm"
              data-testid="group-chat-add-members-cta"
              onClick={handleOpenMembers}
            >
              <UserPlus className="h-3.5 w-3.5" aria-hidden="true" />
              <span>
                {t('groups.chat.addMembersCta', {
                  defaultValue: 'Add member bots',
                })}
              </span>
            </Button>
          </div>
        ) : null}
      </section>
    </CollaborationMemberMentionContext.Provider>
  );
}
