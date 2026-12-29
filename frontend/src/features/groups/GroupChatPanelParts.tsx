import {
  memo,
  useCallback,
  useEffect,
  useMemo,
  useState,
  type MouseEvent,
} from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import {
  AlertCircle,
  ArrowUpRight,
  Check,
  FileText,
  Forward,
  Image as ImageIcon,
  Loader2,
  RotateCcw,
} from 'lucide-react';
import type {
  AgentElicitationResponse,
  AgentPermissionResponse,
  BotRecord,
  BotStatus,
  ContentBlock,
  ConversationDelegationView,
  ConversationPermissionView,
  ConversationQuestionRequest,
  DbConversationDetail,
  GroupGovernanceMode,
  GroupMembershipV2Record,
  MessageTurn,
  TimelineRow,
} from 'shared/types';

import { AgentIcon, getAgentName } from '@/components/agents/AgentIcon';
import {
  PermissionRequestStack,
  type PermissionStackItem,
} from '@/components/NormalizedConversation/conversation/PermissionRequestCard';
import { planTurnBlocks } from '@/components/NormalizedConversation/messageTurnBlocks';
import {
  MessageTurnView,
  type MessageTurnPhase,
} from '@/components/NormalizedConversation/MessageTurnView';
import { SubagentLifecycleProvider } from '@/components/NormalizedConversation/tools/SubagentLifecycleContext';
import type { TimelineQuestion } from '@/components/NormalizedConversation/TurnActivity';
import { AgentQuestionCard } from '@/components/tasks/follow-up/AgentQuestionCard';
import { Button } from '@/components/ui/button';
import { useBotToolCallDisplayMode } from '@/lib/botToolCallDisplay';
import type { WorkspaceWithSession } from '@/types/attempt';
import { getBotAvatar } from '@/features/bots/api/botAvatarStore';
import {
  formatForwardedTargetsLabel,
  type ForwardedTargetRecord,
} from '@/features/bots/chat/forwardedMessage';
import { MemberBotAvatar } from '@/features/collaboration/MemberBotAvatar';
import {
  SpaceMessageBody,
  type MessageDeliveryTickStatus,
} from '@/features/collaboration/SpaceMessageBody';
import '@/features/collaboration/collaboration.css';
import {
  dimoTurnIdFromTimelineRowId,
  isTimelineTurnInFlight,
} from '@/components/NormalizedConversation/timelineMemoHelpers';
import {
  loadUserMessageImageSrc,
  resolveWorkspaceVibeImagePath,
} from '@/components/NormalizedConversation/userMessageImages';
import { createConversationApi } from '@/features/conversation/conversationApi';
import type { ConversationTimelineTurn } from '@/features/conversation/conversationStore';
import {
  conversationRuntimeStatus,
  isRequestTerminal,
} from '@/features/conversation/runtimeStatus';
import { useConversationTimeline } from '@/features/conversation/useConversationTimeline';
import {
  hostFileSrc,
  isDirectBrowserDisplayUrl,
  releaseHostFileSrc,
} from '@/lib/hostAsset';
import { useBackendTransport } from '@/lib/transport';

import {
  type GroupChatFileRefInput,
  type GroupChatSendAttachments,
  type GroupDispatchedTurn,
} from './useGlobalGroups';

export interface GroupChatEntry {
  id: string;
  content: string;
  createdAt: string;
  deliveryStatus: MessageDeliveryTickStatus;
  routedBotIds: string[];
  dispatchedTurns: GroupDispatchedTurn[];
  attachments?: GroupChatSendAttachments;
  isInternalEvent?: boolean;
}

export function normalizeGroupSendAttachments(
  attachments?: GroupChatSendAttachments
): GroupChatSendAttachments | undefined {
  const images =
    attachments?.images?.map((item) => item.trim()).filter(Boolean) ?? [];
  const fileRefs =
    attachments?.fileRefs?.filter((ref) => Boolean(ref.path?.trim())) ?? [];
  if (images.length === 0 && fileRefs.length === 0) return undefined;
  return {
    ...(images.length > 0 ? { images } : {}),
    ...(fileRefs.length > 0 ? { fileRefs } : {}),
  };
}

export function hasEntryAttachments(
  attachments?: GroupChatSendAttachments
): boolean {
  return Boolean(
    (attachments?.images && attachments.images.length > 0) ||
      (attachments?.fileRefs && attachments.fileRefs.length > 0)
  );
}

export function canRetryGroupEntry(entry: GroupChatEntry): boolean {
  return (
    entry.content.trim().length > 0 || hasEntryAttachments(entry.attachments)
  );
}

function attachmentFileName(path: string): string {
  const normalized = path.replaceAll('\\', '/').trim();
  const idx = normalized.lastIndexOf('/');
  return idx >= 0 ? normalized.slice(idx + 1) || normalized : normalized;
}

function formatFileRefLabel(ref: GroupChatFileRefInput): string {
  const base = attachmentFileName(ref.path);
  if (ref.startLine && ref.endLine && ref.endLine !== ref.startLine) {
    return `${base}:${ref.startLine}-${ref.endLine}`;
  }
  if (ref.startLine) {
    return `${base}:${ref.startLine}`;
  }
  return base;
}

function isInlineImageUrl(value: string): boolean {
  return (
    isDirectBrowserDisplayUrl(value) ||
    value.startsWith('data:image/') ||
    value.startsWith('blob:')
  );
}

function GroupUserImageAttachment({
  entryId,
  idx,
  imagePath,
  label,
  workspacePaths,
}: {
  entryId: string;
  idx: number;
  imagePath: string;
  label: string;
  workspacePaths: readonly string[];
}) {
  const inlineUrl = isInlineImageUrl(imagePath) ? imagePath : null;
  const [resolvedUrl, setResolvedUrl] = useState<string | null>(inlineUrl);
  const [failed, setFailed] = useState(false);

  const candidatePaths = useMemo(() => {
    if (inlineUrl) return [];
    const seen = new Set<string>();
    const paths: string[] = [];
    for (const workspacePath of workspacePaths) {
      const candidate = resolveWorkspaceVibeImagePath(workspacePath, imagePath);
      if (candidate && !seen.has(candidate)) {
        seen.add(candidate);
        paths.push(candidate);
      }
    }
    return paths;
  }, [imagePath, inlineUrl, workspacePaths]);

  useEffect(() => {
    setFailed(false);
    if (inlineUrl) {
      setResolvedUrl(inlineUrl);
      return;
    }
    if (candidatePaths.length === 0) {
      setResolvedUrl(null);
      return;
    }

    let cancelled = false;
    let acquiredPath: string | null = null;
    void loadUserMessageImageSrc(candidatePaths, hostFileSrc).then((loaded) => {
      if (cancelled) {
        if (loaded) releaseHostFileSrc(loaded.path);
        return;
      }
      if (!loaded) {
        setResolvedUrl(null);
        return;
      }
      acquiredPath = loaded.path;
      setResolvedUrl(loaded.url);
    });

    return () => {
      cancelled = true;
      if (acquiredPath) {
        releaseHostFileSrc(acquiredPath);
      }
    };
  }, [candidatePaths, inlineUrl]);

  const thumbUrl = !failed ? (inlineUrl ?? resolvedUrl) : null;

  return (
    <div
      data-testid={`group-chat-msg-image-${entryId}-${idx}`}
      title={imagePath}
      className="inline-flex max-w-[240px] items-center gap-2 rounded-lg border border-[var(--border-subtle)] bg-[var(--surface-control)] px-2.5 py-1.5 text-xs text-foreground"
    >
      {thumbUrl ? (
        <img
          src={thumbUrl}
          alt={label}
          onError={() => setFailed(true)}
          className="h-10 w-10 shrink-0 rounded object-cover"
        />
      ) : (
        <ImageIcon
          className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
          aria-hidden="true"
        />
      )}
      <span className="truncate font-medium">{label}</span>
    </div>
  );
}

export function GroupUserMessageAttachments({
  entryId,
  attachments,
  workspacePaths = [],
}: {
  entryId: string;
  attachments: GroupChatSendAttachments;
  workspacePaths?: readonly string[];
}) {
  const { t } = useTranslation('bots');
  const images = attachments.images ?? [];
  const fileRefs = attachments.fileRefs ?? [];
  if (images.length === 0 && fileRefs.length === 0) return null;

  return (
    <div
      className="flex flex-wrap justify-end gap-1.5 px-4"
      data-testid={`group-chat-msg-attachments-${entryId}`}
    >
      {images.map((imagePath, idx) => {
        const label =
          attachmentFileName(imagePath) ||
          t('groups.chat.imageAttachmentPlaceholder', {
            defaultValue: 'Image attachment',
          });
        return (
          <GroupUserImageAttachment
            key={`img-${idx}-${imagePath}`}
            entryId={entryId}
            idx={idx}
            imagePath={imagePath}
            label={label}
            workspacePaths={workspacePaths}
          />
        );
      })}
      {fileRefs.map((ref, idx) => {
        const label = formatFileRefLabel(ref);
        return (
          <span
            key={`file-${idx}-${ref.path}`}
            data-testid={`group-chat-msg-fileref-${entryId}-${idx}`}
            title={ref.path}
            className="inline-flex max-w-[240px] items-center gap-1.5 rounded-lg border border-[var(--border-subtle)] bg-[var(--surface-control)] px-2.5 py-1.5 text-xs text-foreground"
          >
            <FileText
              className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
              aria-hidden="true"
            />
            <span className="truncate font-medium">{label}</span>
          </span>
        );
      })}
    </div>
  );
}

export function GroupUserDeliveryTicks({
  status,
  testId,
}: {
  status: MessageDeliveryTickStatus;
  testId: string;
}) {
  if (!status) return null;
  const isClaimed = status === 'delivered';
  return (
    <span
      className="collaboration-message-ticks"
      data-status={isClaimed ? 'claimed' : 'sent'}
      data-testid={testId}
      aria-hidden="true"
    >
      <Check className="collaboration-message-tick" />
      {isClaimed ? (
        <Check className="collaboration-message-tick collaboration-message-tick--second" />
      ) : null}
    </span>
  );
}

export type MemberReplyPhase = 'waiting' | 'replying' | 'completed';

const TERMINAL_TURN_PHASES = new Set([
  'settled',
  'completed',
  'failed',
  'cancelled',
  'canceled',
  'interrupted',
  'error',
]);

function isTerminalTurnPhase(phase: string | null | undefined): boolean {
  if (!phase) return false;
  return TERMINAL_TURN_PHASES.has(phase.trim().toLowerCase());
}

const ACTIVE_RUNTIME_STATUSES = new Set([
  'running',
  'queued',
  'pending',
  'starting',
  'streaming',
  'waiting',
  'working',
  'in_progress',
  'inprogress',
  'blocked',
]);

function isActiveRuntimeStatus(status: string | null | undefined): boolean {
  if (!status) return false;
  return ACTIVE_RUNTIME_STATUSES.has(status.trim().toLowerCase());
}

interface ExtractedMemberReply {
  text: string;
  streaming: boolean;
  terminal: boolean;
  timestamp?: string;
  turn?: MessageTurn;
  turnPhase?: MessageTurnPhase;
}

function normalizeMemberTurnPhase(phase: string): MessageTurnPhase {
  switch (phase) {
    case 'persisted':
    case 'optimistic':
    case 'streaming':
    case 'settled':
    case 'failed':
    case 'cancelled':
    case 'interrupted':
      return phase;
    default:
      return 'persisted';
  }
}

export interface GroupChatPanelProps {
  groupId: string;
  groupName: string;
  groupHomePath?: string | null;
  groupStatus?: BotStatus;
  memberships: GroupMembershipV2Record[];
  availableBots: BotRecord[];
  governanceMode?: GroupGovernanceMode;
  onNavigateToBot?: (botId: string) => void;
  onOpenMembers?: () => void;
  onOpenCustomize?: () => void;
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

function extractTurnErrorText(errorObj: unknown): string {
  if (!errorObj || typeof errorObj !== 'object') return '';
  const record = errorObj as Record<string, unknown>;
  if (record.error && typeof record.error === 'object') {
    const nested = record.error as Record<string, unknown>;
    if (typeof nested.message === 'string' && nested.message.trim()) {
      return nested.message.trim();
    }
  }
  if (typeof record.message === 'string' && record.message.trim()) {
    return record.message.trim();
  }
  return '';
}

function findTurnErrorInRows(
  rows: readonly TimelineRow[] | undefined,
  targetTurnId: string
): { found: boolean; message: string } {
  if (!rows) return { found: false, message: '' };
  for (let i = rows.length - 1; i >= 0; i -= 1) {
    const entry = rows[i];
    if (entry.row.kind !== 'turn_error') continue;
    if (entry.row.error.turn_id !== targetTurnId) continue;
    return {
      found: true,
      message: extractTurnErrorText(entry.row.error),
    };
  }
  return { found: false, message: '' };
}

function findAssistantReplyInTurns(
  turns: ReadonlyArray<{
    turn: MessageTurn;
    phase: string;
  }>,
  targetTurnId: string
): ExtractedMemberReply | null {
  let matchedUserIndex = -1;
  for (let i = 0; i < turns.length; i += 1) {
    const { turn: item, phase } = turns[i];
    const baseId = dimoTurnIdFromTimelineRowId(item.id);
    if (
      item.role !== 'user' &&
      item.role !== 'system' &&
      (item.id === targetTurnId ||
        item.id === `${targetTurnId}:assistant` ||
        baseId === targetTurnId)
    ) {
      const text = extractTextFromBlocks(item.blocks);
      const hasBlocks = planTurnBlocks(item.blocks).length > 0;
      const streaming = phase === 'streaming';
      const terminal = isTerminalTurnPhase(phase);
      if (text || hasBlocks || streaming || terminal) {
        return {
          text,
          streaming,
          terminal,
          timestamp: item.timestamp,
          turn: item,
          turnPhase: normalizeMemberTurnPhase(phase),
        };
      }
    }
    if (
      item.role === 'user' &&
      (item.id === targetTurnId ||
        item.id === `${targetTurnId}:user` ||
        baseId === targetTurnId)
    ) {
      matchedUserIndex = i;
    }
  }

  if (matchedUserIndex >= 0) {
    for (let i = matchedUserIndex + 1; i < turns.length; i += 1) {
      const { turn: next, phase } = turns[i];
      if (next.role === 'user') break;
      if (next.role === 'system') continue;
      const text = extractTextFromBlocks(next.blocks);
      const hasBlocks = planTurnBlocks(next.blocks).length > 0;
      const streaming = phase === 'streaming';
      const terminal = isTerminalTurnPhase(phase);
      if (text || hasBlocks || streaming || terminal) {
        return {
          text,
          streaming,
          terminal,
          timestamp: next.timestamp,
          turn: next,
          turnPhase: normalizeMemberTurnPhase(phase),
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
      turn: entry.turn,
      phase: entry.phase,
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
    turn: MessageTurn;
    phase: string;
  }> = [];
  for (const entry of rows) {
    if (entry.row.kind !== 'message_turn') continue;
    mapped.push({
      turn: entry.row.turn,
      phase: entry.row.phase,
    });
  }
  return findAssistantReplyInTurns(mapped, targetTurnId);
}

interface GroupMemberTurnReplyProps {
  turn: GroupDispatchedTurn;
  bot: BotRecord | undefined;
  avatarVersion: number;
  isRecent?: boolean;
  keepLive?: boolean;
  isLatestForConversation?: boolean;
  onNavigateToBot?: (botId: string) => void;
  entry?: GroupChatEntry;
  onRetry?: () => void;
  onRetryEntry?: (entry: GroupChatEntry) => void | Promise<void>;
  retryDisabled?: boolean;
  retryTitle?: string;
  onStatusChange?: (
    turnKey: string,
    phase: MemberReplyPhase,
    wasLive: boolean
  ) => void;
  forwardedTo?: readonly ForwardedTargetRecord[] | null;
  onReplyContextMenu?: (
    event: MouseEvent<HTMLElement>,
    messageId: string,
    content: string,
    sourceLabel: string
  ) => void;
  onAvatarContextMenu?: (
    event: MouseEvent<HTMLElement>,
    botId: string,
    botLabel: string
  ) => void;
}

export const GroupMemberTurnReply = memo(function GroupMemberTurnReply({
  turn,
  bot,
  avatarVersion,
  isRecent = true,
  keepLive = false,
  isLatestForConversation = isRecent,
  onNavigateToBot,
  entry,
  onRetry,
  onRetryEntry,
  retryDisabled = false,
  retryTitle,
  onStatusChange,
  forwardedTo = null,
  onReplyContextMenu,
  onAvatarContextMenu,
}: GroupMemberTurnReplyProps) {
  const { t } = useTranslation('bots');
  const transport = useBackendTransport();
  const queryClient = useQueryClient();
  const isFullToolCallDisplay = useBotToolCallDisplayMode() === 'full';
  const [promotedLive, setPromotedLive] = useState(false);
  const staticFallbackText =
    typeof turn.fallbackContent === 'string' ? turn.fallbackContent : null;
  const hasStaticFallback = staticFallbackText !== null;
  const liveActive =
    !hasStaticFallback && (isRecent || keepLive || promotedLive);
  const liveTimeline = useConversationTimeline(
    hasStaticFallback ? null : turn.conversationId,
    {
      active: liveActive,
    }
  );

  const [respondingPermissionId, setRespondingPermissionId] = useState<
    string | null
  >(null);
  const [resolvedPermissionIds, setResolvedPermissionIds] = useState<
    Set<string>
  >(() => new Set());
  const [respondingQuestionId, setRespondingQuestionId] = useState<
    string | null
  >(null);
  const [resolvedQuestionIds, setResolvedQuestionIds] = useState<Set<string>>(
    () => new Set()
  );
  const [dismissedQuestionIds, setDismissedQuestionIds] = useState<Set<string>>(
    () => new Set()
  );

  const liveReply = useMemo(
    () =>
      hasStaticFallback
        ? null
        : extractReplyFromTimeline(liveTimeline.timeline, turn.turnId),
    [hasStaticFallback, liveTimeline.timeline, turn.turnId]
  );

  const detailQuery = useQuery({
    queryKey: ['group_v2', 'member_turn_detail', turn.conversationId],
    enabled: Boolean(!hasStaticFallback && turn.conversationId && !liveReply),
    staleTime: 10_000,
    retry: false,
    queryFn: async () => {
      const result = await transport.call('conversation_detail', {
        conversationId: turn.conversationId,
      });
      return (result ?? null) as DbConversationDetail | null;
    },
  });

  const reply = useMemo<ExtractedMemberReply | null>(() => {
    if (staticFallbackText !== null) {
      return {
        text: staticFallbackText,
        streaming: false,
        terminal: true,
      };
    }
    if (liveReply) return liveReply;
    return extractReplyFromDetail(detailQuery.data, turn.turnId);
  }, [detailQuery.data, liveReply, staticFallbackText, turn.turnId]);

  const effectiveSideRows = useMemo<readonly TimelineRow[]>(() => {
    if (hasStaticFallback) return [];
    if (liveTimeline.sideRows.length > 0) {
      return liveTimeline.sideRows;
    }
    return detailQuery.data?.timeline?.rows ?? [];
  }, [
    detailQuery.data?.timeline?.rows,
    hasStaticFallback,
    liveTimeline.sideRows,
  ]);

  const turnErrorMessage = useMemo<string | null>(() => {
    if (hasStaticFallback) return null;
    const fromLive = findTurnErrorInRows(liveTimeline.sideRows, turn.turnId);
    if (fromLive.found) {
      return (
        fromLive.message ||
        t('chat.turnFailed', { defaultValue: 'Response failed' })
      );
    }
    const fromDetail = findTurnErrorInRows(
      detailQuery.data?.timeline?.rows,
      turn.turnId
    );
    if (fromDetail.found) {
      return (
        fromDetail.message ||
        t('chat.turnFailed', { defaultValue: 'Response failed' })
      );
    }
    return null;
  }, [
    detailQuery.data?.timeline?.rows,
    hasStaticFallback,
    liveTimeline.sideRows,
    t,
    turn.turnId,
  ]);

  const pendingPermissions = useMemo<ConversationPermissionView[]>(() => {
    if (!isLatestForConversation) return [];
    const pending: ConversationPermissionView[] = [];
    for (const entry of effectiveSideRows) {
      if (
        entry.row.kind === 'permission_request' &&
        entry.row.request.status === 'pending' &&
        !resolvedPermissionIds.has(entry.row.request.permission_id)
      ) {
        pending.push(entry.row.request);
      }
    }
    return pending;
  }, [effectiveSideRows, isLatestForConversation, resolvedPermissionIds]);

  const pendingQuestions = useMemo<ConversationQuestionRequest[]>(() => {
    if (!isLatestForConversation) return [];
    const pending: ConversationQuestionRequest[] = [];
    for (const entry of effectiveSideRows) {
      if (
        entry.row.kind === 'question_request' &&
        !entry.row.response &&
        !resolvedQuestionIds.has(entry.row.request.question_id) &&
        !dismissedQuestionIds.has(entry.row.request.question_id)
      ) {
        pending.push(entry.row.request);
      }
    }
    return pending;
  }, [
    dismissedQuestionIds,
    effectiveSideRows,
    isLatestForConversation,
    resolvedQuestionIds,
  ]);

  const handleRespondPermission = useCallback(
    (permissionId: string, response: AgentPermissionResponse) => {
      if (!turn.conversationId) return;
      setRespondingPermissionId(permissionId);
      const api = createConversationApi(transport);
      void api
        .respondPermission({
          conversationId: turn.conversationId,
          permissionId,
          response,
        })
        .then(() => {
          setResolvedPermissionIds((prev) => new Set(prev).add(permissionId));
          void queryClient.invalidateQueries({
            queryKey: ['group_v2', 'member_turn_detail', turn.conversationId],
          });
        })
        .catch(() => undefined)
        .finally(() => {
          setRespondingPermissionId((prev) =>
            prev === permissionId ? null : prev
          );
        });
    },
    [queryClient, transport, turn.conversationId]
  );

  const handleRespondQuestion = useCallback(
    async (questionId: string, response: AgentElicitationResponse) => {
      if (!turn.conversationId) return;
      setRespondingQuestionId(questionId);
      const api = createConversationApi(transport);
      try {
        await api.respondQuestion({
          conversationId: turn.conversationId,
          questionId,
          response,
        });
        setResolvedQuestionIds((prev) => new Set(prev).add(questionId));
        void queryClient.invalidateQueries({
          queryKey: ['group_v2', 'member_turn_detail', turn.conversationId],
        });
      } finally {
        setRespondingQuestionId((prev) => (prev === questionId ? null : prev));
      }
    },
    [queryClient, transport, turn.conversationId]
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

  const isTerminalFromSideRows = useMemo(() => {
    const { request } = conversationRuntimeStatus(effectiveSideRows);
    if (
      request &&
      request.turn_id === turn.turnId &&
      isRequestTerminal(request.activity.phase)
    ) {
      return true;
    }
    return turnErrorMessage !== null;
  }, [effectiveSideRows, turn.turnId, turnErrorMessage]);

  const hasPendingInteraction =
    permissionStackItems.length > 0 || pendingQuestions.length > 0;

  const isTurnSettled = Boolean(
    turnErrorMessage !== null ||
      (!hasPendingInteraction &&
        (reply?.terminal ||
          (reply?.text && !reply.streaming) ||
          isTerminalFromSideRows))
  );

  const isActiveTurn =
    !isTurnSettled &&
    (hasPendingInteraction ||
      Boolean(reply?.streaming) ||
      (isTimelineTurnInFlight(liveTimeline.timeline) &&
        (liveTimeline.currentTurnId === turn.turnId ||
          (!liveTimeline.currentTurnId && isLatestForConversation))));

  const phase: MemberReplyPhase = isTurnSettled
    ? 'completed'
    : isActiveTurn
      ? 'replying'
      : 'waiting';

  const detailSummary = detailQuery.data?.summary;
  const detailRuntimeStatus =
    detailSummary &&
    'runtime_status' in detailSummary &&
    typeof detailSummary.runtime_status === 'string'
      ? detailSummary.runtime_status
      : detailSummary?.status;
  const detailIndicatesInFlight = Boolean(
    !isTurnSettled &&
      (reply?.streaming ||
        hasPendingInteraction ||
        isActiveRuntimeStatus(detailRuntimeStatus))
  );

  useEffect(() => {
    if (detailIndicatesInFlight && !promotedLive) {
      setPromotedLive(true);
    } else if (isTurnSettled && promotedLive) {
      setPromotedLive(false);
    }
  }, [detailIndicatesInFlight, isTurnSettled, promotedLive]);

  const turnKey = `${turn.botId}:${turn.turnId}`;
  useEffect(() => {
    onStatusChange?.(turnKey, phase, liveActive);
  }, [liveActive, onStatusChange, phase, turnKey]);

  const botLabel = bot?.name ?? (turn.fallbackSenderName?.trim() || turn.botId);
  const avatar = useMemo(() => {
    void avatarVersion;
    return getBotAvatar(turn.botId, botLabel);
  }, [avatarVersion, botLabel, turn.botId]);
  const agentId = bot?.defaultAgentId ?? null;
  const resolvedModelText =
    bot?.defaultModel || (agentId ? getAgentName(agentId) : '');
  const replyMessageId = `${turn.botId}:${turn.turnId}`;
  const forwardedLabel = useMemo(
    () =>
      forwardedTo && forwardedTo.length > 0
        ? formatForwardedTargetsLabel(forwardedTo, t)
        : '',
    [forwardedTo, t]
  );

  const allConversationTurns = useMemo<MessageTurn[]>(() => {
    if (!isFullToolCallDisplay || hasStaticFallback) return [];
    if (liveTimeline.timeline.length > 0) {
      return liveTimeline.timeline.map((item) => item.turn);
    }
    const rows = detailQuery.data?.timeline?.rows ?? [];
    const turns: MessageTurn[] = [];
    for (const rowEntry of rows) {
      if (rowEntry.row.kind === 'message_turn') {
        turns.push(rowEntry.row.turn);
      }
    }
    return turns;
  }, [
    detailQuery.data?.timeline?.rows,
    hasStaticFallback,
    isFullToolCallDisplay,
    liveTimeline.timeline,
  ]);

  const fullTurnAttempt = useMemo<WorkspaceWithSession | null>(() => {
    if (!isFullToolCallDisplay || hasStaticFallback) return null;
    return {
      id: detailQuery.data?.summary?.workspace_id ?? bot?.id ?? turn.botId,
      container_ref: bot?.homePath ?? null,
      session: {
        id: turn.conversationId ?? undefined,
        agent_id: agentId ?? undefined,
      },
    } as WorkspaceWithSession;
  }, [
    agentId,
    bot?.homePath,
    bot?.id,
    detailQuery.data?.summary?.workspace_id,
    hasStaticFallback,
    isFullToolCallDisplay,
    turn.botId,
    turn.conversationId,
  ]);

  const fullTurnDelegations = useMemo<ConversationDelegationView[]>(() => {
    if (!isFullToolCallDisplay || hasStaticFallback) return [];
    return effectiveSideRows.flatMap((row) =>
      row.row.kind === 'delegation' ? [row.row.delegation] : []
    );
  }, [effectiveSideRows, hasStaticFallback, isFullToolCallDisplay]);

  const fullTurnQuestions = useMemo<TimelineQuestion[]>(() => {
    if (!isFullToolCallDisplay || hasStaticFallback) return [];
    return effectiveSideRows.flatMap((row) =>
      row.row.kind === 'question_request'
        ? [
            {
              request: row.row.request,
              response: row.row.response ?? null,
            },
          ]
        : []
    );
  }, [effectiveSideRows, hasStaticFallback, isFullToolCallDisplay]);

  const renderFullTurn = Boolean(
    isFullToolCallDisplay &&
      !hasStaticFallback &&
      reply?.turn &&
      fullTurnAttempt &&
      planTurnBlocks(reply.turn.blocks).length > 0
  );

  return (
    <article
      className={
        renderFullTurn
          ? 'collaboration-message collaboration-message--full-turn'
          : 'collaboration-message'
      }
      data-testid={`group-member-reply-${turn.botId}-${turn.turnId}`}
      data-reply-phase={phase}
      data-live-active={liveActive ? 'true' : 'false'}
    >
      <div className="collaboration-message-row">
        <div className="collaboration-message-avatar-slot">
          <span
            className="collaboration-message-avatar"
            data-testid={`group-member-avatar-${turn.botId}-${turn.turnId}`}
            data-message-context-menu={onAvatarContextMenu ? 'true' : undefined}
            onContextMenu={
              onAvatarContextMenu
                ? (event) => onAvatarContextMenu(event, turn.botId, botLabel)
                : undefined
            }
          >
            <MemberBotAvatar
              config={avatar}
              animated={phase === 'replying'}
              sessionActive={phase === 'replying'}
              className="h-10 w-10"
            />
          </span>
        </div>

        <div
          className="collaboration-message-main"
          data-message-context-menu={
            reply?.text && onReplyContextMenu ? 'true' : undefined
          }
          onContextMenu={
            reply?.text && onReplyContextMenu
              ? (event) =>
                  onReplyContextMenu(
                    event,
                    replyMessageId,
                    reply.text,
                    botLabel
                  )
              : undefined
          }
        >
          <div className="group/header collaboration-message-header">
            <p
              className="collaboration-message-name"
              style={{ color: avatar.color }}
            >
              {botLabel}
            </p>
            {agentId || resolvedModelText ? (
              <span className="collaboration-message-agent-meta">
                {agentId ? (
                  <AgentIcon
                    agent={agentId}
                    className="collaboration-message-agent-icon h-3.5 w-3.5 shrink-0"
                  />
                ) : null}
                {resolvedModelText ? (
                  <span className="collaboration-message-model-label">
                    {resolvedModelText}
                  </span>
                ) : null}
              </span>
            ) : null}
            {turnErrorMessage !== null ? (
              <span className="inline-flex items-center gap-1 rounded-full bg-[hsl(var(--destructive)/0.1)] px-1.5 py-0.5 text-2xs font-medium text-[var(--status-danger-text)]">
                <AlertCircle className="h-2.5 w-2.5" aria-hidden="true" />
                <span>
                  {t('chat.turnFailed', { defaultValue: 'Response failed' })}
                </span>
              </span>
            ) : null}
            {onNavigateToBot && (!hasStaticFallback || Boolean(bot)) ? (
              <button
                type="button"
                aria-label={t('groups.chat.openBot', { name: botLabel })}
                title={t('groups.chat.openBot', { name: botLabel })}
                onClick={() => onNavigateToBot(turn.botId)}
                className="inline-flex shrink-0 items-center gap-0.5 rounded-md px-1 py-0.5 text-2xs text-muted-foreground opacity-0 transition-opacity hover:bg-[var(--surface-control-hover)] hover:text-foreground focus-visible:opacity-100 group-hover/header:opacity-100"
              >
                <ArrowUpRight className="h-3 w-3" aria-hidden="true" />
              </button>
            ) : null}
          </div>

          {renderFullTurn && reply?.turn && fullTurnAttempt ? (
            <SubagentLifecycleProvider turns={allConversationTurns}>
              <MessageTurnView
                turn={reply.turn}
                phase={
                  reply.turnPhase ??
                  (reply.streaming ? 'streaming' : 'persisted')
                }
                attempt={fullTurnAttempt}
                task={null}
                workspacePath={bot?.homePath}
                collapseProcess={false}
                delegations={fullTurnDelegations}
                questions={fullTurnQuestions}
                suppressStreamingStatus
              />
            </SubagentLifecycleProvider>
          ) : reply?.text ? (
            <SpaceMessageBody
              fromYou={false}
              text={reply.text}
              streaming={reply.streaming}
            />
          ) : turnErrorMessage === null && phase !== 'completed' ? (
            <div className="conv-entry-item conv-assistant-msg collaboration-member-msg px-4 py-1.5 text-sm">
              <div className="collaboration-bubble-outer-row collaboration-bubble-outer-row--member">
                <div className="collaboration-bubble-shell">
                  <div className="conv-assistant-body collaboration-member-bubble text-muted-foreground animate-pulse">
                    <span
                      className="inline-flex items-center gap-1.5 whitespace-nowrap"
                      data-testid={`group-member-reply-status-${turn.botId}-${turn.turnId}`}
                    >
                      {phase === 'replying' ? (
                        <Loader2
                          className="h-3.5 w-3.5 shrink-0 animate-spin"
                          aria-hidden="true"
                        />
                      ) : null}
                      <span>
                        {phase === 'replying'
                          ? t('groups.chat.memberReplying')
                          : t('groups.chat.memberWaiting')}
                      </span>
                    </span>
                  </div>
                </div>
              </div>
            </div>
          ) : null}

          {forwardedLabel ? (
            <div
              data-testid={`message-forwarded-to-badge-${replyMessageId}`}
              className="mt-1 inline-flex items-center gap-1 px-1 text-[11px] text-muted-foreground"
            >
              <Forward className="h-3 w-3 shrink-0" aria-hidden="true" />
              <span>{forwardedLabel}</span>
            </div>
          ) : null}

          {turnErrorMessage !== null ? (
            <div
              role="alert"
              data-testid={`group-member-turn-error-${turn.botId}-${turn.turnId}`}
              className="mt-1 flex items-start justify-between gap-2 rounded-md border border-[hsl(var(--destructive)/0.25)] bg-[hsl(var(--destructive)/0.1)] px-2.5 py-2 text-xs text-[var(--status-danger-text)]"
            >
              <div className="flex min-w-0 items-start gap-1.5">
                <AlertCircle
                  className="mt-0.5 h-3.5 w-3.5 shrink-0"
                  aria-hidden="true"
                />
                <span className="break-words">{turnErrorMessage}</span>
              </div>
              {onRetry || (onRetryEntry && entry) ? (
                <Button
                  type="button"
                  variant="secondary"
                  size="xs"
                  disabled={retryDisabled}
                  title={retryTitle}
                  data-testid={`group-member-retry-${turn.botId}-${turn.turnId}`}
                  onClick={() => {
                    if (onRetry) {
                      onRetry();
                    } else if (onRetryEntry && entry) {
                      void onRetryEntry(entry);
                    }
                  }}
                  className="shrink-0"
                >
                  <RotateCcw className="h-3 w-3" aria-hidden="true" />
                  <span>{t('common.retry', { defaultValue: 'Retry' })}</span>
                </Button>
              ) : null}
            </div>
          ) : null}

          {hasPendingInteraction ? (
            <div
              className="mt-1 flex flex-col gap-1.5"
              data-testid={`group-member-interactions-${turn.botId}-${turn.turnId}`}
            >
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
          ) : null}
        </div>
      </div>
    </article>
  );
});

export async function copyText(value: string): Promise<void> {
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
