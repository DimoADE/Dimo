import {
  Fragment,
  memo,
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
import { useCanvasPanelHeaderSlot } from '@/components/kanban/canvas/CanvasPanelHeaderSlotContext';
import {
  AlertCircle,
  Archive,
  ArrowUpRight,
  AtSign,
  Check,
  ChevronDown,
  FileText,
  Forward,
  History,
  Image as ImageIcon,
  Loader2,
  MessageSquare,
  MessageSquarePlus,
  PauseCircle,
  Play,
  RotateCcw,
  Sparkles,
  Trash2,
  UserPlus,
} from 'lucide-react';
import { ChatMessage, ChatMessageBubble } from '@astryxdesign/core/Chat';
import type {
  AgentElicitationResponse,
  AgentPermissionResponse,
  BotRecord,
  BotStatus,
  ContentBlock,
  ConversationPermissionView,
  ConversationQuestionRequest,
  DbConversationDetail,
  GroupGovernanceMode,
  GroupMembershipV2Record,
  TimelineRow,
} from 'shared/types';

import { AgentIcon, getAgentName } from '@/components/agents/AgentIcon';
import { ProductContextMenu } from '@/components/context-menu/ProductContextMenu';
import type { ProductContextMenuItem } from '@/components/context-menu/contextMenuTypes';
import {
  PermissionRequestStack,
  type PermissionStackItem,
} from '@/components/NormalizedConversation/conversation/PermissionRequestCard';
import { ConversationSelectionToolbar } from '@/components/NormalizedConversation/ConversationSelectionToolbar';
import { AgentQuestionCard } from '@/components/tasks/follow-up/AgentQuestionCard';
import type { AtReferenceMember } from '@/components/tasks/follow-up/composerAtReferences';
import { Button } from '@/components/ui/button';
import {
  deriveFallbackGroupAvatars,
  getBotAvatar,
  useBotAvatarVersion,
  useGroupTagHue,
} from '@/features/bots/api/botAvatarStore';
import { formatCompactRelativeTime } from '@/features/bots/api/botFormatters';
import { CollaborationComposerContextFooter } from '@/features/bots/chat/CollaborationComposerContextFooter';
import { CollaborationV2Composer } from '@/features/bots/chat/CollaborationV2Composer';
import { ForwardMessageDialog } from '@/features/bots/chat/ForwardMessageDialog';
import {
  formatForwardedTargetsLabel,
  useScopeMessageForwards,
  type ForwardedTargetRecord,
} from '@/features/bots/chat/forwardedMessage';
import { sessionStatusTone } from '@/features/bots/lib/botUiUtils';
import { CollaborationStatusDot } from '@/features/collaboration/CollaborationStatusDot';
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
import type { PromptEnhancementContextMessage } from '@/lib/api/config';
import {
  hostFileSrc,
  isDirectBrowserDisplayUrl,
  releaseHostFileSrc,
} from '@/lib/hostAsset';
import { useBackendTransport } from '@/lib/transport';
import { cn } from '@/lib/utils';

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
  type GroupChatFileRefInput,
  type GroupChatSendAttachments,
  type GroupDispatchedTurn,
} from './useGlobalGroups';
import {
  GroupInlineInteractiveCards,
  type GroupWakeFailureNotice,
} from './GroupInlineInteractiveCards';
import { useBotHostEvents } from '@/features/bots/api/useBotHostEvents';

interface GroupChatEntry {
  id: string;
  content: string;
  createdAt: string;
  deliveryStatus: MessageDeliveryTickStatus;
  routedBotIds: string[];
  dispatchedTurns: GroupDispatchedTurn[];
  attachments?: GroupChatSendAttachments;
  isInternalEvent?: boolean;
}

function normalizeGroupSendAttachments(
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

function hasEntryAttachments(
  attachments?: GroupChatSendAttachments
): boolean {
  return Boolean(
    (attachments?.images && attachments.images.length > 0) ||
      (attachments?.fileRefs && attachments.fileRefs.length > 0)
  );
}

function canRetryGroupEntry(entry: GroupChatEntry): boolean {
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

function GroupUserMessageAttachments({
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

function GroupUserDeliveryTicks({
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

type MemberReplyPhase = 'waiting' | 'replying' | 'completed';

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
    id: string;
    role: string;
    blocks: readonly ContentBlock[];
    timestamp?: string;
    phase: string;
  }>,
  targetTurnId: string
): ExtractedMemberReply | null {
  let matchedUserIndex = -1;
  for (let i = 0; i < turns.length; i += 1) {
    const item = turns[i];
    const baseId = dimoTurnIdFromTimelineRowId(item.id);
    if (
      item.role !== 'user' &&
      item.role !== 'system' &&
      (item.id === targetTurnId ||
        item.id === `${targetTurnId}:assistant` ||
        baseId === targetTurnId)
    ) {
      const text = extractTextFromBlocks(item.blocks);
      const streaming = item.phase === 'streaming';
      const terminal = isTerminalTurnPhase(item.phase);
      if (text || streaming || terminal) {
        return {
          text,
          streaming,
          terminal,
          timestamp: item.timestamp,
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
      const next = turns[i];
      if (next.role === 'user') break;
      if (next.role === 'system') continue;
      const text = extractTextFromBlocks(next.blocks);
      const streaming = next.phase === 'streaming';
      const terminal = isTerminalTurnPhase(next.phase);
      if (text || streaming || terminal) {
        return {
          text,
          streaming,
          terminal,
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
    id: string;
    role: string;
    blocks: readonly ContentBlock[];
    timestamp?: string;
    phase: string;
  }> = [];
  for (const entry of rows) {
    if (entry.row.kind !== 'message_turn') continue;
    mapped.push({
      id: entry.row.turn.id,
      role: entry.row.turn.role,
      blocks: entry.row.turn.blocks,
      timestamp: entry.row.turn.timestamp,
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

const GroupMemberTurnReply = memo(function GroupMemberTurnReply({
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
  const [promotedLive, setPromotedLive] = useState(false);
  const liveActive = isRecent || keepLive || promotedLive;
  const liveTimeline = useConversationTimeline(turn.conversationId, {
    active: liveActive,
  });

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
    () => extractReplyFromTimeline(liveTimeline.timeline, turn.turnId),
    [liveTimeline.timeline, turn.turnId]
  );

  const detailQuery = useQuery({
    queryKey: ['group_v2', 'member_turn_detail', turn.conversationId],
    enabled: Boolean(turn.conversationId && !liveReply),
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
    if (liveReply) return liveReply;
    return extractReplyFromDetail(detailQuery.data, turn.turnId);
  }, [detailQuery.data, liveReply, turn.turnId]);

  const effectiveSideRows = useMemo<readonly TimelineRow[]>(() => {
    if (liveTimeline.sideRows.length > 0) {
      return liveTimeline.sideRows;
    }
    return detailQuery.data?.timeline?.rows ?? [];
  }, [detailQuery.data?.timeline?.rows, liveTimeline.sideRows]);

  const turnErrorMessage = useMemo<string | null>(() => {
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
  }, [detailQuery.data?.timeline?.rows, liveTimeline.sideRows, t, turn.turnId]);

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

  const botLabel = bot?.name ?? turn.botId;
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

  return (
    <article
      className="collaboration-message"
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
                  onReplyContextMenu(event, replyMessageId, reply.text, botLabel)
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
            {onNavigateToBot ? (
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

          {reply?.text ? (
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
    groupHomePath?.trim() || groupDetailQuery.data?.group.homePath?.trim() || null;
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
  const pinRafRef = useRef<number | null>(null);
  const scrollRafRef = useRef<number | null>(null);

  const groupSessions = useMemo(
    () => groupSessionsQuery.data ?? [],
    [groupSessionsQuery.data]
  );
  const activeGroupSessionId = useMemo(
    () => groupSessions.find((session) => session.isActive)?.conversationId ?? null,
    [groupSessions]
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
        error instanceof Error ? error.message : t('capsule.detailsSessionError')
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
      if (!stickToBottomRef.current) return;
      if (!logRef.current || logRef.current.clientHeight === 0) return;
      pinLogToBottom('auto');
    });
    observer.observe(logEl);
    if (contentRef.current) {
      observer.observe(contentRef.current);
    }
    return () => observer.disconnect();
  }, [groupId, hasEntries, pinLogToBottom]);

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
      entries.slice(-10).map((entry) => ({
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
    const next = current.trim() ? `${current}\n\n${quoted}\n\n` : `${quoted}\n\n`;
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
        if (turn.conversationId) {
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

          <div
            ref={logRef}
            className="collaboration-thread-log"
            onScroll={handleLogScroll}
            onWheel={handleUserScrollIntent}
            onPointerDown={handleUserScrollIntent}
            onTouchStart={handleUserScrollIntent}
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
                            forwardsByMessageId[`${turn.botId}:${turn.turnId}`] ??
                            null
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
                    const handle = targetBot?.slug || targetBot?.name || failure.botId;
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
