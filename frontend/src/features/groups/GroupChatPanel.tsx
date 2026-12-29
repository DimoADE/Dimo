import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent,
} from 'react';
import { useTranslation } from 'react-i18next';
import { useCanvasPanelHeaderSlot } from '@/components/kanban/canvas/CanvasPanelHeaderSlotContext';
import { AtSign, MessageSquare } from 'lucide-react';
import type {
  BotRecord,
  BotStatus,
  GroupGovernanceMode,
  GroupMembershipV2Record,
} from 'shared/types';
import type { ProductContextMenuItem } from '@/components/context-menu/contextMenuTypes';
import type { AtReferenceMember } from '@/components/tasks/follow-up/composerAtReferences';
import {
  deriveFallbackGroupAvatars,
  getBotAvatar,
  useBotAvatarVersion,
  useGroupTagHue,
} from '@/features/bots/api/botAvatarStore';
import { useScopeMessageForwards } from '@/features/bots/chat/forwardedMessage';
import {
  isCollabThreadLogAtBottom,
  scrollCollabThreadLogToBottom,
} from '@/features/collaboration/collaborationThreadLog';
import { MemberBotAvatar } from '@/features/collaboration/MemberBotAvatar';
import { buildMemberMentionContextValue } from '@/features/collaboration/MemberMentionChip';
import { buildMessageBubbleMenuItems } from '@/features/collaboration/messageBubbleMenu';
import '@/features/collaboration/collaboration.css';
import type { PromptEnhancementContextMessage } from '@/lib/api/config';
import { useBackendTransport } from '@/lib/transport';

import {
  GOVERNANCE_MODE_OPTIONS,
  useDeleteGroupChatSession,
  useGlobalGroupDetail,
  useGroupChatMessages,
  useGroupChatSessions,
  useGroupInteractiveCards,
  useNewGroupChatSession,
  useSendGroupChat,
  useSwitchGroupChatSession,
  useUpdateGlobalGroup,
  type GroupChatSendAttachments,
} from './useGlobalGroups';
import { type GroupWakeFailureNotice } from './GroupInlineInteractiveCards';
import { useBotHostEvents } from '@/features/bots/api/useBotHostEvents';

import {
  canRetryGroupEntry,
  copyText,
  normalizeGroupSendAttachments,
  type GroupChatEntry,
  type GroupChatPanelProps,
  type MemberReplyPhase,
} from './GroupChatPanelParts';
import { GroupChatPanelView } from './GroupChatPanelView';

export type { GroupChatPanelProps };

export function GroupChatPanel({
  groupId,
  groupName,
  groupHomePath,
  groupStatus,
  memberships,
  availableBots,
  governanceMode,
  onNavigateToBot,
  onOpenMembers,
  onOpenCustomize,
}: GroupChatPanelProps) {
  const { t } = useTranslation('bots');
  const inCanvasHeader = useCanvasPanelHeaderSlot() !== null;
  const transport = useBackendTransport();
  const historyQuery = useGroupChatMessages(groupId);
  const groupSessionsQuery = useGroupChatSessions(groupId);
  const newGroupSessionMutation = useNewGroupChatSession();
  const switchGroupSessionMutation = useSwitchGroupChatSession();
  const deleteGroupSessionMutation = useDeleteGroupChatSession();
  const groupDetailQuery = useGlobalGroupDetail(
    governanceMode && groupStatus && groupHomePath ? null : groupId
  );
  const effectiveGroupHomePath =
    groupHomePath?.trim() ||
    groupDetailQuery.data?.group.homePath?.trim() ||
    null;
  const sendGroupChat = useSendGroupChat();
  const updateGroup = useUpdateGlobalGroup();
  const avatarVersion = useBotAvatarVersion();
  const tagHue = useGroupTagHue(groupId);
  const forwardScopeKey = `group:${groupId}`;
  const forwardsByMessageId = useScopeMessageForwards(forwardScopeKey);

  const [pendingEntries, setPendingEntries] = useState<GroupChatEntry[]>([]);
  const [attachmentsByMessageId, setAttachmentsByMessageId] = useState<
    Record<string, GroupChatSendAttachments>
  >({});
  const [replyPhases, setReplyPhases] = useState<
    Record<string, MemberReplyPhase>
  >({});
  const [trackedLiveTurns, setTrackedLiveTurns] = useState<Set<string>>(
    () => new Set()
  );
  const [sendError, setSendError] = useState<string | null>(null);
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
    sourceLabel: string;
  } | null>(null);
  const [atBottom, setAtBottom] = useState(true);

  const draftRef = useRef('');
  const replaceDraftRef = useRef<((next: string) => void) | null>(null);
  const logRef = useRef<HTMLDivElement | null>(null);
  const contentRef = useRef<HTMLDivElement | null>(null);
  const sessionSwitcherRef = useRef<HTMLDivElement | null>(null);
  const prevActiveSessionIdRef = useRef<string | null>(null);
  const stickToBottomRef = useRef(true);
  const pinningRef = useRef(false);
  const smoothPinningRef = useRef(false);
  const lastLogScrollTopRef = useRef(0);
  const pinRafRef = useRef<number | null>(null);
  const scrollRafRef = useRef<number | null>(null);

  const groupSessions = useMemo(
    () => groupSessionsQuery.data ?? [],
    [groupSessionsQuery.data]
  );
  const activeGroupSessionId = useMemo(
    () =>
      groupSessions.find((session) => session.isActive)?.conversationId ?? null,
    [groupSessions]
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

  const resetThreadLocalState = useCallback(() => {
    setPendingEntries([]);
    setReplyPhases({});
    setTrackedLiveTurns(new Set());
    setSendError(null);
    setResumeError(null);
    setReplyingTo(null);
    setBubbleMenu(null);
    setAtBottom(true);
    stickToBottomRef.current = true;
    pinLogToBottom('auto');
  }, [pinLogToBottom]);

  useLayoutEffect(() => {
    prevActiveSessionIdRef.current = null;
    setSessionPopoverOpen(false);
    setSessionActionError(null);
    resetThreadLocalState();
  }, [groupId, resetThreadLocalState]);

  useLayoutEffect(() => {
    if (!activeGroupSessionId) return;
    const prev = prevActiveSessionIdRef.current;
    prevActiveSessionIdRef.current = activeGroupSessionId;
    if (prev && prev !== activeGroupSessionId) {
      resetThreadLocalState();
    }
  }, [activeGroupSessionId, resetThreadLocalState]);

  useEffect(() => {
    if (!sessionPopoverOpen) return;
    const handlePointerDown = (event: PointerEvent) => {
      if (
        sessionSwitcherRef.current &&
        !sessionSwitcherRef.current.contains(event.target as Node | null)
      ) {
        setSessionPopoverOpen(false);
      }
    };
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        setSessionPopoverOpen(false);
      }
    };
    document.addEventListener('pointerdown', handlePointerDown);
    document.addEventListener('keydown', handleKeyDown);
    return () => {
      document.removeEventListener('pointerdown', handlePointerDown);
      document.removeEventListener('keydown', handleKeyDown);
    };
  }, [sessionPopoverOpen]);

  const isSessionActionPending =
    newGroupSessionMutation.isPending ||
    switchGroupSessionMutation.isPending ||
    deleteGroupSessionMutation.isPending;

  const handleQuickNewSession = useCallback(async () => {
    if (isSessionActionPending) return;
    setSessionActionError(null);
    try {
      await newGroupSessionMutation.mutateAsync(groupId);
      setSessionPopoverOpen(false);
      resetThreadLocalState();
    } catch (error) {
      setSessionActionError(
        error instanceof Error
          ? error.message
          : t('capsule.detailsSessionError')
      );
    }
  }, [
    groupId,
    isSessionActionPending,
    newGroupSessionMutation,
    resetThreadLocalState,
    t,
  ]);

  const handleQuickSwitchSession = useCallback(
    async (sessionId: string) => {
      if (isSessionActionPending) return;
      setSessionActionError(null);
      try {
        await switchGroupSessionMutation.mutateAsync({ groupId, sessionId });
        setSessionPopoverOpen(false);
        resetThreadLocalState();
      } catch (error) {
        setSessionActionError(
          error instanceof Error
            ? error.message
            : t('capsule.detailsSessionError')
        );
      }
    },
    [
      groupId,
      isSessionActionPending,
      resetThreadLocalState,
      switchGroupSessionMutation,
      t,
    ]
  );

  const handleQuickDeleteSession = useCallback(
    async (sessionId: string) => {
      if (isSessionActionPending) return;
      setSessionActionError(null);
      try {
        await deleteGroupSessionMutation.mutateAsync({ groupId, sessionId });
        if (sessionId === activeGroupSessionId) {
          resetThreadLocalState();
        }
      } catch (error) {
        setSessionActionError(
          error instanceof Error
            ? error.message
            : t('capsule.detailsSessionError')
        );
      }
    },
    [
      activeGroupSessionId,
      deleteGroupSessionMutation,
      groupId,
      isSessionActionPending,
      resetThreadLocalState,
      t,
    ]
  );

  const handleTurnStatusChange = useCallback(
    (turnKey: string, phase: MemberReplyPhase, wasLive: boolean) => {
      setReplyPhases((prev) =>
        prev[turnKey] === phase ? prev : { ...prev, [turnKey]: phase }
      );
      setTrackedLiveTurns((prev) => {
        if (phase === 'completed') {
          if (!prev.has(turnKey)) return prev;
          const next = new Set(prev);
          next.delete(turnKey);
          return next;
        }
        if (wasLive && !prev.has(turnKey)) {
          const next = new Set(prev);
          next.add(turnKey);
          return next;
        }
        return prev;
      });
    },
    []
  );

  const interactiveCardsQuery = useGroupInteractiveCards(groupId);
  const [wakeFailures, setWakeFailures] = useState<GroupWakeFailureNotice[]>(
    []
  );

  useEffect(() => {
    setWakeFailures([]);
  }, [groupId]);

  useBotHostEvents({
    enabled: Boolean(groupId),
    onEvent: (event) => {
      if (event.kind === 'internal_wake_failed' && event.groupId === groupId) {
        setWakeFailures((prev) => [
          ...prev.filter((item) => item.botId !== event.botId),
          {
            id: `${event.botId}:${event.eventKind}:${Date.now()}`,
            botId: event.botId,
            eventKind: event.eventKind,
            reason: event.reason,
            retryable: event.retryable,
          },
        ]);
      }
    },
  });

  const hasInteractiveCards = useMemo(() => {
    const data = interactiveCardsQuery.data;
    if (wakeFailures.length > 0) return true;
    if (!data) return false;
    return (
      data.offers.length > 0 ||
      data.googleSetupSnapshots.some(
        (snap) => snap.run && snap.run.state !== 'cancelled'
      ) ||
      data.needsYouItems.some((item) => item.status === 'needs_you')
    );
  }, [interactiveCardsQuery.data, wakeFailures.length]);

  const handleDismissWakeFailure = useCallback((id: string) => {
    setWakeFailures((prev) => prev.filter((item) => item.id !== id));
  }, []);

  const entries = useMemo<GroupChatEntry[]>(() => {
    const persisted = (historyQuery.data ?? []).map<GroupChatEntry>((msg) => ({
      id: msg.id,
      content: msg.content,
      createdAt: msg.createdAt,
      deliveryStatus: 'delivered',
      routedBotIds: msg.routedBotIds ?? [],
      dispatchedTurns: msg.dispatchedTurns ?? [],
      attachments: attachmentsByMessageId[`${groupId}:${msg.id}`],
      isInternalEvent: Boolean(msg.isInternalEvent),
    }));
    if (pendingEntries.length === 0) {
      return persisted;
    }
    const persistedIds = new Set(persisted.map((item) => item.id));
    const remainingPending = pendingEntries
      .filter((item) => !persistedIds.has(item.id))
      .map((item) => ({
        ...item,
        attachments:
          item.attachments ?? attachmentsByMessageId[`${groupId}:${item.id}`],
      }));
    return [...persisted, ...remainingPending];
  }, [attachmentsByMessageId, groupId, historyQuery.data, pendingEntries]);

  const hasEntries = entries.length > 0;
  const hasMembers = memberships.length > 0;

  const resolvedStatus: BotStatus =
    groupStatus ?? groupDetailQuery.data?.group.status ?? 'active';
  const isArchived = resolvedStatus === 'archived';
  const isPaused = resolvedStatus === 'paused';
  const isInactiveGroup = isArchived || isPaused;

  const resolvedGovernanceMode: GroupGovernanceMode =
    governanceMode ??
    groupDetailQuery.data?.group.governanceMode ??
    'lead_coordinated';

  const governanceOption = useMemo(
    () =>
      GOVERNANCE_MODE_OPTIONS.find(
        (opt) => opt.value === resolvedGovernanceMode
      ) ?? GOVERNANCE_MODE_OPTIONS[0],
    [resolvedGovernanceMode]
  );

  const handleOpenMembers = useCallback(() => {
    if (onOpenMembers) {
      onOpenMembers();
      return;
    }
    if (onOpenCustomize) {
      onOpenCustomize();
      return;
    }
    const customizeTab = document.querySelector<HTMLButtonElement>(
      '[data-testid="group-glass-capsule-tab-customize"]'
    );
    if (customizeTab) {
      customizeTab.click();
      return;
    }
    const capsuleTrigger = document.querySelector<HTMLButtonElement>(
      '[data-testid="group-glass-capsule-trigger"]'
    );
    if (capsuleTrigger) {
      capsuleTrigger.click();
      if (typeof window !== 'undefined') {
        window.requestAnimationFrame(() => {
          document
            .querySelector<HTMLButtonElement>(
              '[data-testid="group-glass-capsule-tab-customize"]'
            )
            ?.click();
        });
      }
    }
  }, [onOpenCustomize, onOpenMembers]);

  useLayoutEffect(() => {
    if (!stickToBottomRef.current) return;
    pinLogToBottom('auto');
  }, [
    groupId,
    entries.length,
    interactiveCardsQuery.data,
    wakeFailures.length,
    pinLogToBottom,
  ]);

  useLayoutEffect(() => {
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
  }, [groupId, hasEntries, pinLogToBottom]);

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
          (
            entry
          ): entry is { membership: GroupMembershipV2Record; bot: BotRecord } =>
            Boolean(entry.bot)
        ),
    [botsById, memberships]
  );

  const memberWorkspacePaths = useMemo(() => {
    const seen = new Set<string>();
    const paths: string[] = [];
    for (const { bot } of memberBots) {
      const home = bot.homePath?.trim();
      if (home && !seen.has(home)) {
        seen.add(home);
        paths.push(home);
      }
    }
    return paths;
  }, [memberBots]);

  const memberAvatars = useMemo(() => {
    void avatarVersion;
    const resolved = memberBots.map(({ bot }) =>
      getBotAvatar(bot.id, bot.name)
    );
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

  const duplicateMemberNames = useMemo(() => {
    const counts = new Map<string, number>();
    for (const { bot } of memberBots) {
      const normalized = bot.name.trim().toLowerCase();
      if (!normalized) continue;
      counts.set(normalized, (counts.get(normalized) ?? 0) + 1);
    }
    return new Set(
      Array.from(counts.entries())
        .filter(([, count]) => count > 1)
        .map(([name]) => name)
    );
  }, [memberBots]);

  const getBotMentionToken = useCallback(
    (bot: BotRecord): string => {
      const trimmed = bot.name.trim();
      if (!trimmed || duplicateMemberNames.has(trimmed.toLowerCase())) {
        return bot.slug;
      }
      return trimmed;
    },
    [duplicateMemberNames]
  );

  const spaceMemberRefs = useMemo<AtReferenceMember[]>(() => {
    void avatarVersion;
    return memberBots.map(({ bot, membership }) => {
      const mentionToken = getBotMentionToken(bot);
      const displayName = bot.name.trim() || bot.slug;
      return {
        id: bot.id,
        nickname: mentionToken,
        detail:
          mentionToken !== bot.slug
            ? `@${bot.slug}`
            : displayName !== mentionToken
              ? displayName
              : undefined,
        avatar: getBotAvatar(bot.id, bot.name),
        isLead: membership.role === 'lead' || membership.role === 'supervisor',
      };
    });
  }, [avatarVersion, getBotMentionToken, memberBots]);

  const promptContextMessages = useMemo<PromptEnhancementContextMessage[]>(
    () =>
      entries
        .filter(
          (entry) => !entry.isInternalEvent && entry.content.trim().length > 0
        )
        .slice(-10)
        .map((entry) => ({
          role: 'user',
          content: entry.content,
          timestamp: entry.createdAt ?? null,
        })),
    [entries]
  );

  const starterPrompts = useMemo(
    () => [
      t('groups.chat.starterIntroduce', {
        defaultValue:
          'Introduce your roles and confirm how we will collaborate in this group.',
      }),
      t('groups.chat.starterPlan', {
        defaultValue:
          'Review our current goals and propose a step-by-step action plan.',
      }),
      t('groups.chat.starterTriage', {
        defaultValue:
          'Triage open priorities, call out blockers, and suggest next owners.',
      }),
    ],
    [t]
  );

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

  const openEntryContextMenu = useCallback(
    (event: MouseEvent<HTMLElement>, entry: GroupChatEntry) => {
      if (entry.isInternalEvent) return;
      event.preventDefault();
      event.stopPropagation();
      const replyPreview =
        entry.content.trim() ||
        t('groups.chat.imageAttachmentPlaceholder', {
          defaultValue: 'Image attachment',
        });
      const items = buildMessageBubbleMenuItems({
        onReply: () => setReplyingTo({ id: entry.id, text: replyPreview }),
        onCopy: () => void copyText(entry.content),
        onForward: entry.content.trim()
          ? () =>
              setForwardingMessage({
                id: entry.id,
                content: entry.content,
                sourceLabel: groupName,
              })
          : undefined,
      });
      setBubbleMenu({ x: event.clientX, y: event.clientY, items });
    },
    [groupName, t]
  );

  const openMemberReplyContextMenu = useCallback(
    (
      event: MouseEvent<HTMLElement>,
      messageId: string,
      content: string,
      sourceLabel: string
    ) => {
      event.preventDefault();
      event.stopPropagation();
      const items = buildMessageBubbleMenuItems({
        onReply: () => setReplyingTo({ id: messageId, text: content }),
        onCopy: () => void copyText(content),
        onForward: content.trim()
          ? () =>
              setForwardingMessage({
                id: messageId,
                content,
                sourceLabel,
              })
          : undefined,
      });
      setBubbleMenu({ x: event.clientX, y: event.clientY, items });
    },
    []
  );

  const openMemberAvatarContextMenu = useCallback(
    (event: MouseEvent<HTMLElement>, botId: string, botLabel: string) => {
      event.preventDefault();
      event.stopPropagation();
      const targetBot = botsById.get(botId);
      const mentionToken = targetBot ? getBotMentionToken(targetBot) : botLabel;
      const targetAvatar = getBotAvatar(botId, botLabel);
      const items: ProductContextMenuItem[] = [
        {
          id: 'mention-member',
          label: t('groups.chat.mentionMember', {
            name: botLabel,
            defaultValue: `Mention ${botLabel}`,
          }),
          labelNode: (
            <span
              className="inline-flex min-w-0 items-center gap-1.5"
              data-testid={`group-avatar-menu-mention-${botId}`}
            >
              <MemberBotAvatar
                config={targetAvatar}
                animated={false}
                className="h-4 w-4 shrink-0"
              />
              <span
                className="truncate font-medium"
                style={{ color: targetAvatar.color }}
              >
                {botLabel}
              </span>
            </span>
          ),
          icon: AtSign,
          onSelect: () => {
            const mention = `@${mentionToken} `;
            const current = draftRef.current;
            const next = !current
              ? mention
              : /\s$/.test(current)
                ? `${current}${mention}`
                : `${current} ${mention}`;
            replaceDraftRef.current?.(next);
          },
        },
        {
          id: 'open-member-main-chat',
          label: t('groups.chat.openMemberMainChat', {
            defaultValue: 'Open main chat',
          }),
          icon: MessageSquare,
          disabled: !onNavigateToBot,
          onSelect: () => {
            onNavigateToBot?.(botId);
          },
        },
      ];
      setBubbleMenu({ x: event.clientX, y: event.clientY, items });
    },
    [botsById, getBotMentionToken, onNavigateToBot, t]
  );

  const handleSend = async (
    content: string,
    attachments?: GroupChatSendAttachments
  ) => {
    if (sendGroupChat.isPending || isInactiveGroup) return;
    const normalizedAttachments = normalizeGroupSendAttachments(attachments);
    if (!content.trim() && !normalizedAttachments) {
      setSendError(
        t('groups.chat.retryMissingAttachmentError', {
          defaultValue:
            'Cannot retry an attachment-only message after reload. Re-attach the image and send again.',
        })
      );
      return;
    }

    stickToBottomRef.current = true;
    setAtBottom(true);
    setSendError(null);

    const entryId = `${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
    const tempAttachmentKey = `${groupId}:${entryId}`;
    const createdAt = new Date().toISOString();
    if (normalizedAttachments) {
      setAttachmentsByMessageId((prev) => ({
        ...prev,
        [tempAttachmentKey]: normalizedAttachments,
      }));
    }
    setPendingEntries((prev) => [
      ...prev,
      {
        id: entryId,
        content,
        createdAt,
        deliveryStatus: 'sent',
        routedBotIds: [],
        dispatchedTurns: [],
        attachments: normalizedAttachments,
      },
    ]);

    try {
      const result = await sendGroupChat.mutateAsync({
        groupId,
        content,
        images: normalizedAttachments?.images,
        fileRefs: normalizedAttachments?.fileRefs,
      });
      const resolvedId = result.messageId ?? entryId;
      if (normalizedAttachments) {
        const resolvedAttachmentKey = `${groupId}:${resolvedId}`;
        setAttachmentsByMessageId((prev) => {
          const next = { ...prev };
          if (tempAttachmentKey !== resolvedAttachmentKey) {
            delete next[tempAttachmentKey];
          }
          next[resolvedAttachmentKey] = normalizedAttachments;
          return next;
        });
      }
      const dispatchedTurns = result.dispatchedTurns ?? [];
      if (dispatchedTurns.length > 0) {
        setTrackedLiveTurns((prev) => {
          const next = new Set(prev);
          for (const turn of dispatchedTurns) {
            next.add(`${turn.botId}:${turn.turnId}`);
          }
          return next;
        });
      }
      setPendingEntries((prev) =>
        prev.map((item) =>
          item.id === entryId
            ? {
                ...item,
                id: resolvedId,
                createdAt: result.createdAt ?? createdAt,
                deliveryStatus: 'delivered',
                routedBotIds: result.routedBotIds ?? [],
                dispatchedTurns,
                attachments: normalizedAttachments,
              }
            : item
        )
      );
    } catch (err) {
      setPendingEntries((prev) => prev.filter((item) => item.id !== entryId));
      if (normalizedAttachments) {
        setAttachmentsByMessageId((prev) => {
          if (!(tempAttachmentKey in prev)) return prev;
          const next = { ...prev };
          delete next[tempAttachmentKey];
          return next;
        });
      }
      setSendError(
        err instanceof Error ? err.message : t('groups.chat.sendError')
      );
      throw err;
    }
  };

  const handleStarterPrompt = async (prompt: string) => {
    if (sendGroupChat.isPending || isInactiveGroup) return;
    try {
      await handleSend(prompt);
    } catch (err) {
      setSendError(
        err instanceof Error ? err.message : t('groups.chat.sendError')
      );
    }
  };

  const handleSendRef = useRef(handleSend);
  handleSendRef.current = handleSend;
  const sendPendingRef = useRef(sendGroupChat.isPending);
  sendPendingRef.current = sendGroupChat.isPending;

  const handleRetryEntry = useCallback(
    async (entry: GroupChatEntry) => {
      if (sendPendingRef.current || isInactiveGroup) return;
      if (!canRetryGroupEntry(entry)) {
        setSendError(
          t('groups.chat.retryMissingAttachmentError', {
            defaultValue:
              'Cannot retry an attachment-only message after reload. Re-attach the image and send again.',
          })
        );
        return;
      }
      try {
        await handleSendRef.current(entry.content, entry.attachments);
      } catch (err) {
        setSendError(
          err instanceof Error ? err.message : t('groups.chat.sendError')
        );
      }
    },
    [isInactiveGroup, t]
  );

  const handleDraftChange = useCallback((next: string) => {
    draftRef.current = next;
  }, []);

  const handleDismissReply = useCallback(() => {
    setReplyingTo(null);
  }, []);

  const handleResumeGroup = async () => {
    setResumeError(null);
    try {
      await updateGroup.mutateAsync({ groupId, status: 'active' });
    } catch (err) {
      setResumeError(
        err instanceof Error ? err.message : t('groups.chat.sendError')
      );
    }
  };

  const latestTurnEntryIndexByConversation = useMemo(() => {
    const map = new Map<string, number>();
    entries.forEach((entry, idx) => {
      for (const turn of entry.dispatchedTurns) {
        if (turn.conversationId && typeof turn.fallbackContent !== 'string') {
          map.set(turn.conversationId, idx);
        }
      }
    });
    return map;
  }, [entries]);

  const activeMemberConversationIds = useMemo(() => {
    const ids = new Set<string>();
    for (const entry of entries) {
      for (const turn of entry.dispatchedTurns) {
        const phase = replyPhases[`${turn.botId}:${turn.turnId}`];
        if (phase === 'replying') {
          ids.add(turn.conversationId);
        }
      }
    }
    return Array.from(ids);
  }, [entries, replyPhases]);

  const handleStopActiveTurns = useCallback(async () => {
    if (activeMemberConversationIds.length === 0) return;
    await Promise.allSettled(
      activeMemberConversationIds.map((conversationId) =>
        transport.call('conversation_cancel_turn', {
          request: {
            conversation_id: conversationId,
            reason: 'user_cancelled',
          },
        })
      )
    );
  }, [activeMemberConversationIds, transport]);

  return (
    <GroupChatPanelView
      activeMemberConversationIds={activeMemberConversationIds}
      atBottom={atBottom}
      avatarVersion={avatarVersion}
      botsById={botsById}
      bubbleMenu={bubbleMenu}
      contentRef={contentRef}
      effectiveGroupHomePath={effectiveGroupHomePath}
      entries={entries}
      forwardScopeKey={forwardScopeKey}
      forwardingMessage={forwardingMessage}
      forwardsByMessageId={forwardsByMessageId}
      governanceOption={governanceOption}
      groupId={groupId}
      groupName={groupName}
      groupSessions={groupSessions}
      groupSessionsQuery={groupSessionsQuery}
      handleDismissReply={handleDismissReply}
      handleDismissWakeFailure={handleDismissWakeFailure}
      handleDraftChange={handleDraftChange}
      handleJumpToBottom={handleJumpToBottom}
      handleLogScroll={handleLogScroll}
      handleOpenMembers={handleOpenMembers}
      handleQuickDeleteSession={handleQuickDeleteSession}
      handleQuickNewSession={handleQuickNewSession}
      handleQuickSwitchSession={handleQuickSwitchSession}
      handleQuoteSelection={handleQuoteSelection}
      handleResumeGroup={handleResumeGroup}
      handleRetryEntry={handleRetryEntry}
      handleSend={handleSend}
      handleStarterPrompt={handleStarterPrompt}
      handleStopActiveTurns={handleStopActiveTurns}
      handleTurnStatusChange={handleTurnStatusChange}
      handleUserScrollIntent={handleUserScrollIntent}
      hasInteractiveCards={hasInteractiveCards}
      hasMembers={hasMembers}
      historyQuery={historyQuery}
      inCanvasHeader={inCanvasHeader}
      interactiveCardsQuery={interactiveCardsQuery}
      isArchived={isArchived}
      isInactiveGroup={isInactiveGroup}
      isSessionActionPending={isSessionActionPending}
      latestTurnEntryIndexByConversation={latestTurnEntryIndexByConversation}
      logRef={logRef}
      memberAvatars={memberAvatars}
      memberBots={memberBots}
      memberWorkspacePaths={memberWorkspacePaths}
      mentionContextValue={mentionContextValue}
      onNavigateToBot={onNavigateToBot}
      openEntryContextMenu={openEntryContextMenu}
      openMemberAvatarContextMenu={openMemberAvatarContextMenu}
      openMemberReplyContextMenu={openMemberReplyContextMenu}
      promptContextMessages={promptContextMessages}
      replaceDraftRef={replaceDraftRef}
      replyingTo={replyingTo}
      resumeError={resumeError}
      sendError={sendError}
      sendGroupChat={sendGroupChat}
      sessionActionError={sessionActionError}
      sessionPopoverOpen={sessionPopoverOpen}
      sessionSwitcherRef={sessionSwitcherRef}
      setBubbleMenu={setBubbleMenu}
      setForwardingMessage={setForwardingMessage}
      setSendError={setSendError}
      setSessionPopoverOpen={setSessionPopoverOpen}
      spaceMemberRefs={spaceMemberRefs}
      starterPrompts={starterPrompts}
      t={t}
      tagHue={tagHue}
      trackedLiveTurns={trackedLiveTurns}
      updateGroup={updateGroup}
      wakeFailures={wakeFailures}
    />
  );
}
