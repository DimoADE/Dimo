import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent,
} from 'react';
import { useQuery } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import { ArrowUpRight, AtSign, ChevronDown, Loader2 } from 'lucide-react';
import type {
  BotRecord,
  ContentBlock,
  DbConversationDetail,
  GroupMembershipV2Record,
} from 'shared/types';

import { ProductContextMenu } from '@/components/context-menu/ProductContextMenu';
import type { ProductContextMenuItem } from '@/components/context-menu/contextMenuTypes';
import { ConversationSelectionToolbar } from '@/components/NormalizedConversation/ConversationSelectionToolbar';
import type { AtReferenceMember } from '@/components/tasks/follow-up/composerAtReferences';
import {
  deriveFallbackGroupAvatars,
  getBotAvatar,
  toggleBotMessageReaction,
  useBotAvatarVersion,
  useBotMessageReactions,
  useGroupTagHue,
} from '@/features/bots/api/botAvatarStore';
import { formatLocaleDateTime } from '@/features/bots/api/botFormatters';
import { CollaborationV2Composer } from '@/features/bots/chat/CollaborationV2Composer';
import {
  isCollabThreadLogAtBottom,
  scrollCollabThreadLogToBottom,
} from '@/features/collaboration/collaborationThreadLog';
import { GroupAvatar } from '@/features/collaboration/GroupAvatar';
import { MemberBotAvatar } from '@/features/collaboration/MemberBotAvatar';
import {
  buildMemberMentionContextValue,
  CollaborationMemberMentionContext,
} from '@/features/collaboration/MemberMentionChip';
import { buildMessageBubbleMenuItems } from '@/features/collaboration/messageBubbleMenu';
import {
  SpaceMessageBody,
  type MessageDeliveryTickStatus,
} from '@/features/collaboration/SpaceMessageBody';
import '@/features/collaboration/collaboration.css';
import type { ConversationTimelineTurn } from '@/features/conversation/conversationStore';
import { useConversationTimeline } from '@/features/conversation/useConversationTimeline';
import type { PromptEnhancementContextMessage } from '@/lib/api/config';
import { useBackendTransport } from '@/lib/transport';

import {
  useGroupChatMessages,
  useSendGroupChat,
  type GroupDispatchedTurn,
} from './useGlobalGroups';

interface GroupChatEntry {
  id: string;
  content: string;
  createdAt: string;
  deliveryStatus: MessageDeliveryTickStatus;
  routedBotIds: string[];
  dispatchedTurns: GroupDispatchedTurn[];
}

type MemberReplyPhase = 'waiting' | 'replying' | 'completed';

interface ExtractedMemberReply {
  text: string;
  streaming: boolean;
  timestamp?: string;
}

export interface GroupChatPanelProps {
  groupId: string;
  groupName: string;
  memberships: GroupMembershipV2Record[];
  availableBots: BotRecord[];
  onNavigateToBot?: (botId: string) => void;
}

function extractTextFromBlocks(blocks: readonly ContentBlock[]): string {
  const parts: string[] = [];
  for (const block of blocks) {
    if (block.type === 'text' && block.text.trim()) {
      parts.push(block.text);
    }
  }
  return parts.join('\n').trim();
}

function findAssistantReplyInTurns(
  turns: ReadonlyArray<{
    id: string;
    role: string;
    blocks: readonly ContentBlock[];
    timestamp?: string;
    streaming: boolean;
  }>,
  targetTurnId: string
): ExtractedMemberReply | null {
  let matchedUserIndex = -1;
  for (let i = 0; i < turns.length; i += 1) {
    const item = turns[i];
    if (
      item.role !== 'user' &&
      item.role !== 'system' &&
      (item.id === targetTurnId || item.id === `${targetTurnId}:assistant`)
    ) {
      const text = extractTextFromBlocks(item.blocks);
      if (text || item.streaming) {
        return {
          text,
          streaming: item.streaming,
          timestamp: item.timestamp,
        };
      }
    }
    if (
      item.role === 'user' &&
      (item.id === targetTurnId || item.id === `${targetTurnId}:user`)
    ) {
      matchedUserIndex = i;
    }
  }

  if (matchedUserIndex >= 0) {
    for (let i = matchedUserIndex + 1; i < turns.length; i += 1) {
      const next = turns[i];
      if (next.role === 'user') break;
      if (next.role === 'system') continue;
      const text = extractTextFromBlocks(next.blocks);
      if (text || next.streaming) {
        return {
          text,
          streaming: next.streaming,
          timestamp: next.timestamp,
        };
      }
    }
  }

  return null;
}

function extractReplyFromTimeline(
  timeline: readonly ConversationTimelineTurn[],
  targetTurnId: string
): ExtractedMemberReply | null {
  return findAssistantReplyInTurns(
    timeline.map((entry) => ({
      id: entry.turn.id,
      role: entry.turn.role,
      blocks: entry.turn.blocks,
      timestamp: entry.turn.timestamp,
      streaming: entry.phase === 'streaming',
    })),
    targetTurnId
  );
}

function extractReplyFromDetail(
  detail: DbConversationDetail | null | undefined,
  targetTurnId: string
): ExtractedMemberReply | null {
  const rows = detail?.timeline?.rows ?? [];
  const mapped: Array<{
    id: string;
    role: string;
    blocks: readonly ContentBlock[];
    timestamp?: string;
    streaming: boolean;
  }> = [];
  for (const entry of rows) {
    if (entry.row.kind !== 'message_turn') continue;
    mapped.push({
      id: entry.row.turn.id,
      role: entry.row.turn.role,
      blocks: entry.row.turn.blocks,
      timestamp: entry.row.turn.timestamp,
      streaming: entry.row.phase === 'streaming',
    });
  }
  return findAssistantReplyInTurns(mapped, targetTurnId);
}

interface GroupMemberTurnReplyProps {
  turn: GroupDispatchedTurn;
  bot: BotRecord | undefined;
  avatarVersion: number;
  onNavigateToBot?: (botId: string) => void;
  onStatusChange?: (turnKey: string, phase: MemberReplyPhase) => void;
}

function GroupMemberTurnReply({
  turn,
  bot,
  avatarVersion,
  onNavigateToBot,
  onStatusChange,
}: GroupMemberTurnReplyProps) {
  const { t } = useTranslation('bots');
  const transport = useBackendTransport();
  const liveTimeline = useConversationTimeline(turn.conversationId, {
    active: true,
  });

  const detailQuery = useQuery({
    queryKey: ['group_v2', 'member_turn_detail', turn.conversationId],
    enabled: Boolean(
      turn.conversationId && liveTimeline.timeline.length === 0
    ),
    staleTime: 10_000,
    retry: false,
    queryFn: async () => {
      const result = await transport.call('conversation_detail', {
        conversationId: turn.conversationId,
      });
      return (result ?? null) as DbConversationDetail | null;
    },
  });

  const reply = useMemo(() => {
    const fromLive = extractReplyFromTimeline(
      liveTimeline.timeline,
      turn.turnId
    );
    if (fromLive) return fromLive;
    return extractReplyFromDetail(detailQuery.data, turn.turnId);
  }, [detailQuery.data, liveTimeline.timeline, turn.turnId]);

  const isActiveTurn =
    liveTimeline.currentTurnId === turn.turnId ||
    Boolean(reply?.streaming) ||
    liveTimeline.connecting;

  const phase: MemberReplyPhase = reply?.text && !reply.streaming
    ? 'completed'
    : isActiveTurn
      ? 'replying'
      : 'waiting';

  const turnKey = `${turn.botId}:${turn.turnId}`;
  useEffect(() => {
    onStatusChange?.(turnKey, phase);
  }, [onStatusChange, phase, turnKey]);

  const botLabel = bot?.name ?? turn.botId;
  const avatar = useMemo(() => {
    void avatarVersion;
    return getBotAvatar(turn.botId, botLabel);
  }, [avatarVersion, botLabel, turn.botId]);

  return (
    <div
      className="mt-2 flex flex-col gap-1.5 rounded-lg border border-[var(--border-subtle)] bg-[var(--surface-content)] px-3 py-2"
      data-testid={`group-member-reply-${turn.botId}-${turn.turnId}`}
      data-reply-phase={phase}
    >
      <div className="flex items-center justify-between gap-2">
        <div className="flex min-w-0 items-center gap-1.5">
          <MemberBotAvatar
            config={avatar}
            animated={phase === 'replying'}
            className="h-5 w-5 shrink-0"
          />
          <span className="truncate text-xs font-medium text-foreground">
            {botLabel}
          </span>
          {phase !== 'completed' ? (
            <span className="inline-flex items-center gap-1 rounded-full bg-[var(--surface-control)] px-1.5 py-0.5 text-2xs text-muted-foreground">
              {phase === 'replying' ? (
                <Loader2 className="h-2.5 w-2.5 animate-spin" aria-hidden="true" />
              ) : null}
              <span>
                {phase === 'replying'
                  ? t('groups.chat.memberReplying')
                  : t('groups.chat.memberWaiting')}
              </span>
            </span>
          ) : null}
        </div>
        {onNavigateToBot ? (
          <button
            type="button"
            onClick={() => onNavigateToBot(turn.botId)}
            className="inline-flex shrink-0 items-center gap-1 rounded-md px-1.5 py-0.5 text-2xs text-muted-foreground transition-colors hover:bg-[var(--surface-control-hover)] hover:text-foreground"
          >
            <span>{t('groups.chat.openBot', { name: botLabel })}</span>
            <ArrowUpRight className="h-3 w-3" aria-hidden="true" />
          </button>
        ) : null}
      </div>

      {reply?.text ? (
        <SpaceMessageBody
          fromYou={false}
          text={reply.text}
          streaming={reply.streaming}
        />
      ) : null}
    </div>
  );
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

export function GroupChatPanel({
  groupId,
  groupName,
  memberships,
  availableBots,
  onNavigateToBot,
}: GroupChatPanelProps) {
  const { t, i18n } = useTranslation('bots');
  const historyQuery = useGroupChatMessages(groupId);
  const sendGroupChat = useSendGroupChat();
  const avatarVersion = useBotAvatarVersion();
  const tagHue = useGroupTagHue(groupId);
  const reactionScopeKey = `group:${groupId}`;
  const reactionsByMessageId = useBotMessageReactions(reactionScopeKey);

  const [pendingEntries, setPendingEntries] = useState<GroupChatEntry[]>([]);
  const [replyPhases, setReplyPhases] = useState<
    Record<string, MemberReplyPhase>
  >({});
  const [sendError, setSendError] = useState<string | null>(null);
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

  const draftRef = useRef('');
  const replaceDraftRef = useRef<((next: string) => void) | null>(null);
  const logRef = useRef<HTMLDivElement | null>(null);
  const stickToBottomRef = useRef(true);

  useEffect(() => {
    setPendingEntries([]);
    setReplyPhases({});
    setSendError(null);
    setReplyingTo(null);
    setBubbleMenu(null);
    setAtBottom(true);
    stickToBottomRef.current = true;
  }, [groupId]);

  const handleTurnStatusChange = useCallback(
    (turnKey: string, phase: MemberReplyPhase) => {
      setReplyPhases((prev) =>
        prev[turnKey] === phase ? prev : { ...prev, [turnKey]: phase }
      );
    },
    []
  );

  const entries = useMemo<GroupChatEntry[]>(() => {
    const persisted = (historyQuery.data ?? []).map<GroupChatEntry>((msg) => ({
      id: msg.id,
      content: msg.content,
      createdAt: msg.createdAt,
      deliveryStatus: 'delivered',
      routedBotIds: msg.routedBotIds ?? [],
      dispatchedTurns: msg.dispatchedTurns ?? [],
    }));
    if (pendingEntries.length === 0) {
      return persisted;
    }
    const persistedIds = new Set(persisted.map((item) => item.id));
    const remainingPending = pendingEntries.filter(
      (item) => !persistedIds.has(item.id)
    );
    return [...persisted, ...remainingPending];
  }, [historyQuery.data, pendingEntries]);

  useEffect(() => {
    const el = logRef.current;
    if (!el || !stickToBottomRef.current) return;
    scrollCollabThreadLogToBottom(el, 'auto');
  }, [entries.length]);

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
        .map((m) => ({
          membership: m,
          bot: botsById.get(m.botId),
        }))
        .filter(
          (entry): entry is { membership: GroupMembershipV2Record; bot: BotRecord } =>
            Boolean(entry.bot)
        ),
    [botsById, memberships]
  );

  const memberAvatars = useMemo(() => {
    void avatarVersion;
    const resolved = memberBots.map(({ bot }) => getBotAvatar(bot.id, bot.name));
    return resolved.length > 0
      ? resolved
      : deriveFallbackGroupAvatars(groupId, groupName);
  }, [avatarVersion, groupId, groupName, memberBots]);

  const mentionContextValue = useMemo(() => {
    void avatarVersion;
    const entriesList = memberBots.flatMap(({ bot }) => {
      const avatar = getBotAvatar(bot.id, bot.name);
      return [
        { nickname: bot.name, avatar },
        { nickname: bot.slug, avatar },
      ];
    });
    return buildMemberMentionContextValue(entriesList, true);
  }, [avatarVersion, memberBots]);

  const spaceMemberRefs = useMemo<AtReferenceMember[]>(() => {
    void avatarVersion;
    return memberBots.map(({ bot, membership }) => ({
      id: bot.id,
      nickname: bot.slug,
      detail: bot.name,
      avatar: getBotAvatar(bot.id, bot.name),
      isLead: membership.role === 'lead',
    }));
  }, [avatarVersion, memberBots]);

  const promptContextMessages = useMemo<PromptEnhancementContextMessage[]>(
    () =>
      entries.slice(-10).map((entry) => ({
        role: 'user',
        content: entry.content,
        timestamp: entry.createdAt ?? null,
      })),
    [entries]
  );

  const handleInsertMention = (slug: string) => {
    const current = draftRef.current;
    const token = `@${slug} `;
    const nextValue = !current
      ? token
      : current.endsWith(' ')
        ? `${current}${token}`
        : `${current} ${token}`;
    replaceDraftRef.current?.(nextValue);
  };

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

  const openEntryContextMenu = useCallback(
    (event: MouseEvent<HTMLElement>, entry: GroupChatEntry) => {
      event.preventDefault();
      event.stopPropagation();
      const items = buildMessageBubbleMenuItems({
        canCopyRequestId: Boolean(entry.id),
        onReact: (emoji) =>
          toggleBotMessageReaction(reactionScopeKey, entry.id, emoji),
        onReply: () => setReplyingTo({ id: entry.id, text: entry.content }),
        onCopy: () => void copyText(entry.content),
        onCopyRequestId: () => void copyText(entry.id),
      });
      setBubbleMenu({ x: event.clientX, y: event.clientY, items });
    },
    [reactionScopeKey]
  );

  const handleSend = async (content: string) => {
    if (sendGroupChat.isPending) return;
    stickToBottomRef.current = true;
    setAtBottom(true);
    setSendError(null);

    const entryId = `${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
    const createdAt = new Date().toISOString();
    setPendingEntries((prev) => [
      ...prev,
      {
        id: entryId,
        content,
        createdAt,
        deliveryStatus: 'sent',
        routedBotIds: [],
        dispatchedTurns: [],
      },
    ]);

    try {
      const result = await sendGroupChat.mutateAsync({
        groupId,
        content,
      });
      setPendingEntries((prev) =>
        prev.map((item) =>
          item.id === entryId
            ? {
                ...item,
                id: result.messageId ?? entryId,
                createdAt: result.createdAt ?? createdAt,
                deliveryStatus: 'delivered',
                routedBotIds: result.routedBotIds ?? [],
                dispatchedTurns: result.dispatchedTurns ?? [],
              }
            : item
        )
      );
    } catch (err) {
      setPendingEntries((prev) => prev.filter((item) => item.id !== entryId));
      setSendError(
        err instanceof Error ? err.message : t('groups.chat.sendError')
      );
      throw err;
    }
  };

  return (
    <CollaborationMemberMentionContext.Provider value={mentionContextValue}>
      <section
        aria-label={t('groups.chat.title')}
        className="collaboration-thread flex h-full min-h-0 flex-1 flex-col"
        data-floating-capsule="true"
        data-testid="group-chat-panel"
      >
        <div className="collaboration-thread-body relative">
          <div
            ref={logRef}
            className="collaboration-thread-log"
            onScroll={handleLogScroll}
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
            ) : entries.length === 0 ? (
              <div className="collaboration-default-space-empty">
                <GroupAvatar
                  avatars={memberAvatars}
                  tagHue={tagHue}
                  size={56}
                />
                <div className="flex flex-col items-center gap-2 text-center">
                  <p className="text-sm font-semibold text-foreground">
                    {groupName}
                  </p>
                  <span className="collaboration-empty-member-pill">
                    {t('groups.chat.subtitle')}
                  </span>
                </div>
              </div>
            ) : (
              <div className="collaboration-thread-content">
                {entries.map((entry) => {
                  const totalTurns = entry.dispatchedTurns.length;
                  const completedTurns = entry.dispatchedTurns.filter(
                    (turn) =>
                      replyPhases[`${turn.botId}:${turn.turnId}`] === 'completed'
                  ).length;

                  return (
                    <article
                      key={entry.id}
                      className="collaboration-message"
                      data-testid={`group-chat-msg-${entry.id}`}
                      data-message-id={entry.id}
                      onContextMenu={(event) => openEntryContextMenu(event, entry)}
                    >
                      <SpaceMessageBody
                        fromYou
                        text={entry.content}
                        deliveryStatus={entry.deliveryStatus}
                        deliveryTickTestId={`group-chat-ticks-${entry.id}`}
                        reactions={reactionsByMessageId[entry.id] ?? null}
                      />

                      {entry.deliveryStatus === 'delivered' ? (
                        <ul className="collaboration-receipts">
                          <li className="collaboration-receipt">
                            <span>
                              {entry.routedBotIds.length > 0
                                ? t('groups.chat.routedTo', {
                                    count: entry.routedBotIds.length,
                                  })
                                : t('groups.chat.noBotsRouted')}
                              {totalTurns > 0
                                ? ` · ${t('groups.chat.repliesProgress', {
                                    completed: completedTurns,
                                    total: totalTurns,
                                  })}`
                                : ''}
                              {' · '}
                              {formatLocaleDateTime(entry.createdAt, i18n.language)}
                            </span>
                          </li>
                        </ul>
                      ) : null}

                      {totalTurns > 0 ? (
                        <div className="flex flex-col gap-1 pt-1">
                          {entry.dispatchedTurns.map((turn) => (
                            <GroupMemberTurnReply
                              key={`${turn.botId}-${turn.turnId}`}
                              turn={turn}
                              bot={botsById.get(turn.botId)}
                              avatarVersion={avatarVersion}
                              onNavigateToBot={onNavigateToBot}
                              onStatusChange={handleTurnStatusChange}
                            />
                          ))}
                        </div>
                      ) : null}
                    </article>
                  );
                })}
              </div>
            )}
          </div>

          {!atBottom && entries.length > 0 ? (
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

        <CollaborationV2Composer
          scopeKey={`group:${groupId}`}
          sessionId={`group-v2-chat-${groupId}`}
          placeholder={t('groups.chat.composerPlaceholder', {
            name: groupName,
          })}
          sendLabel={t('groups.chat.send')}
          disabled={sendGroupChat.isPending}
          sending={sendGroupChat.isPending}
          error={sendError}
          onErrorChange={setSendError}
          spaceMembers={spaceMemberRefs}
          contextMessages={promptContextMessages}
          externalReplaceDraftRef={replaceDraftRef}
          onDraftChange={(next) => {
            draftRef.current = next;
          }}
          replyingTo={replyingTo}
          onDismissReply={() => setReplyingTo(null)}
          leadingExtra={
            memberBots.length > 0 ? (
              <div className="flex flex-wrap items-center gap-1">
                {memberBots.map(({ bot }) => (
                  <button
                    key={bot.id}
                    type="button"
                    onClick={() => handleInsertMention(bot.slug)}
                    aria-label={bot.slug}
                    className="inline-flex h-6 items-center gap-1 rounded-full bg-[var(--surface-control)] px-2 text-2xs text-foreground transition-colors hover:bg-[var(--surface-control-hover)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)]"
                  >
                    <MemberBotAvatar
                      config={getBotAvatar(bot.id, bot.name)}
                      animated={false}
                      className="h-3.5 w-3.5 shrink-0"
                    />
                    <AtSign className="h-2.5 w-2.5 text-muted-foreground" />
                    <span className="font-mono">{bot.slug}</span>
                  </button>
                ))}
              </div>
            ) : null
          }
          onSend={handleSend}
          testId="group-chat-composer"
        />
      </section>
    </CollaborationMemberMentionContext.Provider>
  );
}
