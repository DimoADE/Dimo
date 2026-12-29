import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type {
  BotRecord,
  ContentBlock,
  DbConversationDetail,
  MessageTurn,
  TimelineRow,
} from 'shared/types';
import { planTurnBlocks } from '@/components/NormalizedConversation/messageTurnBlocks';
import type { MessageTurnPhase } from '@/components/NormalizedConversation/MessageTurnView';
import {
  dimoTurnIdFromTimelineRowId,
  isTimelineTurnInFlight,
} from '@/components/NormalizedConversation/timelineMemoHelpers';
import { splitDisplayContentImages } from '@/components/NormalizedConversation/userMessageImages';
import type { ConversationTimelineTurn } from '@/features/conversation/conversationStore';
import {
  getConversationSessionFacts,
  getConversationWorkspaceId,
} from '@/features/conversation/conversationTimelineRegistry';
import {
  conversationRuntimeStatus,
  isRequestTerminal,
} from '@/features/conversation/runtimeStatus';
import { useConversationTimeline } from '@/features/conversation/useConversationTimeline';
import {
  useBotToolCallDisplayMode,
  type BotToolCallDisplayMode,
} from '@/lib/botToolCallDisplay';
import { useBackendTransport } from '@/lib/transport';

import { botV2Keys, sendBotChat, useBotChatEnsureQuery } from '../api';
import type { BotChatMessage } from './BotChatTab';
import type { ComposerSendAttachments } from './CollaborationV2Composer';

interface OptimisticBotChatMessage extends BotChatMessage {
  baseMatchCount: number;
}

export interface BotChatTurnError {
  turnId: string | null;
  message: string;
  code?: string | null;
  kind?: string | null;
}

interface RawTurnErrorEntry extends BotChatTurnError {
  key: string;
}

const PRIVATE_BOOTSTRAP_PREFIX = '<dimo-private-bootstrap>';
const INTERNAL_EVENT_PREFIX = '<dimo-internal-event>';
const LEGACY_GOOGLE_SETUP_WAKE_PREFIX = '[Google Setup]';
const LEGACY_NEEDS_YOU_RESOLVED_PREFIX = '[NeedsYou Resolved]';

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

function isHiddenInternalUserPrompt(text: string): boolean {
  const trimmed = text.trimStart();
  return (
    trimmed.startsWith(PRIVATE_BOOTSTRAP_PREFIX) ||
    trimmed.startsWith(INTERNAL_EVENT_PREFIX) ||
    trimmed.startsWith(LEGACY_GOOGLE_SETUP_WAKE_PREFIX) ||
    trimmed.startsWith(LEGACY_NEEDS_YOU_RESOLVED_PREFIX)
  );
}

const TERMINAL_TOOL_STATUSES = new Set([
  'completed',
  'done',
  'failed',
  'error',
  'cancelled',
  'canceled',
]);

function extractUserBlocksText(blocks: readonly ContentBlock[]): string {
  const parts: string[] = [];
  for (const block of blocks) {
    if (block.type === 'text' && block.text.trim()) {
      parts.push(block.text.trim());
    } else if (block.type === 'image') {
      const src = block.uri?.trim();
      if (src) {
        parts.push(`![image](${src})`);
      }
    }
  }
  return parts.join('\n').trim();
}

export function formatBotUserDisplayContent(
  text: string,
  attachments?: ComposerSendAttachments
): string {
  const parts: string[] = [];
  const trimmed = text.trim();
  if (trimmed) {
    parts.push(trimmed);
  }
  if (attachments?.images?.length) {
    for (const rawPath of attachments.images) {
      const src = rawPath.trim();
      if (src) {
        parts.push(`![image](${src})`);
      }
    }
  }
  return parts.join('\n').trim();
}

function extractTurnErrorView(errorView: unknown): BotChatTurnError | null {
  if (!errorView || typeof errorView !== 'object') return null;
  const view = errorView as Record<string, unknown>;
  const turnId =
    typeof view.turn_id === 'string' && view.turn_id.trim()
      ? view.turn_id.trim()
      : null;
  const nested =
    view.error && typeof view.error === 'object'
      ? (view.error as Record<string, unknown>)
      : null;
  const rawMessage =
    (typeof nested?.message === 'string' ? nested.message : null) ??
    (typeof view.message === 'string' ? view.message : null) ??
    '';
  const message = rawMessage.trim();
  if (!message) return null;
  const code =
    typeof nested?.code === 'string'
      ? nested.code
      : typeof view.code === 'string'
        ? view.code
        : null;
  const kind =
    typeof nested?.kind === 'string'
      ? nested.kind
      : typeof view.kind === 'string'
        ? view.kind
        : null;
  return { turnId, message, code, kind };
}

function formatBotPreviewSnippet(raw: string): string | null {
  const collapsed = raw.replace(/\s+/g, ' ').trim();
  if (!collapsed) return null;
  return collapsed.length > 140 ? `${collapsed.slice(0, 140)}…` : collapsed;
}

function extractAssistantTextSegments(
  blocks: readonly ContentBlock[]
): Array<{ text: string; blockIndex: number }> {
  const segments: Array<{ text: string; blockIndex: number }> = [];
  for (let i = 0; i < blocks.length; i += 1) {
    const block = blocks[i];
    if (block.type !== 'text') continue;
    const trimmed = block.text.trim();
    if (!trimmed) continue;
    segments.push({ text: trimmed, blockIndex: i });
  }
  return segments;
}

function hasTrailingToolAfter(
  blocks: readonly ContentBlock[],
  blockIndex: number
): boolean {
  for (let i = blockIndex + 1; i < blocks.length; i += 1) {
    const type = blocks[i].type;
    if (type === 'tool_use' || type === 'tool_result') {
      return true;
    }
  }
  return false;
}

function normalizeMessageTurnPhase(phase: string): MessageTurnPhase {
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

function extractTurnMessages(
  turn: MessageTurn,
  phase: string,
  fullToolCalls = false
): BotChatMessage[] {
  if (turn.role === 'system') return [];
  if (turn.role === 'user') {
    const text = extractUserBlocksText(turn.blocks);
    if (!text || isHiddenInternalUserPrompt(text)) return [];
    return [
      {
        id: turn.id,
        role: 'user',
        content: text,
        createdAt: turn.timestamp,
        streaming: phase === 'streaming',
        model: turn.model ?? null,
        deliveryStatus: 'delivered',
      },
    ];
  }

  const segments = extractAssistantTextSegments(turn.blocks);
  if (fullToolCalls) {
    const planned = planTurnBlocks(turn.blocks);
    if (planned.length === 0 && segments.length === 0) return [];
    return [
      {
        id: turn.id,
        role: 'coordinator',
        content: segments.map((segment) => segment.text).join('\n\n'),
        createdAt: turn.timestamp,
        streaming: phase === 'streaming',
        model: turn.model ?? null,
        deliveryStatus: null,
        turn,
        turnPhase: normalizeMessageTurnPhase(phase),
      },
    ];
  }

  if (segments.length === 0) return [];

  return segments.map((segment, segIdx) => {
    const isLastSegment = segIdx === segments.length - 1;
    const isStreamingSegment =
      phase === 'streaming' &&
      isLastSegment &&
      !hasTrailingToolAfter(turn.blocks, segment.blockIndex);
    return {
      id: segIdx === 0 ? turn.id : `${turn.id}#seg-${segIdx}`,
      role: 'coordinator',
      content: segment.text,
      createdAt: turn.timestamp,
      streaming: isStreamingSegment,
      model: turn.model ?? null,
      deliveryStatus: null,
    };
  });
}

function extractActiveToolName(blocks: readonly ContentBlock[]): string | null {
  const completedToolIds = new Set<string>();
  for (const block of blocks) {
    if (block.type === 'tool_result' && block.tool_use_id) {
      completedToolIds.add(block.tool_use_id);
    }
  }
  for (let i = blocks.length - 1; i >= 0; i -= 1) {
    const block = blocks[i];
    if (block.type !== 'tool_use') continue;
    const status = (block.status ?? '').trim().toLowerCase();
    if (status && TERMINAL_TOOL_STATUSES.has(status)) continue;
    if (block.tool_use_id && completedToolIds.has(block.tool_use_id)) continue;
    const name = block.tool_name.trim();
    if (name) return name;
  }
  return null;
}

function extractMessagesFromConversationDetail(
  detail: DbConversationDetail | null | undefined,
  fullToolCalls = false
): BotChatMessage[] {
  if (!detail) return [];
  const rows = detail.timeline?.rows ?? [];
  const extracted: BotChatMessage[] = [];
  for (const entry of rows) {
    const row = entry.row;
    if (row.kind !== 'message_turn') continue;
    extracted.push(...extractTurnMessages(row.turn, row.phase, fullToolCalls));
  }
  return extracted;
}

export { extractMessagesFromConversationDetail };

export function extractMessagesFromTimeline(
  timeline: readonly ConversationTimelineTurn[],
  fullToolCalls = false
): BotChatMessage[] {
  const extracted: BotChatMessage[] = [];
  for (const entry of timeline) {
    extracted.push(
      ...extractTurnMessages(entry.turn, entry.phase, fullToolCalls)
    );
  }
  return extracted;
}

export interface UseBotChatOptions {
  botId: string | null | undefined;
  enabled?: boolean;
  toolCallDisplayMode?: BotToolCallDisplayMode;
}

export function useBotChat({
  botId,
  enabled = true,
  toolCallDisplayMode: toolCallDisplayModeProp,
}: UseBotChatOptions) {
  const preferredToolCallDisplayMode = useBotToolCallDisplayMode();
  const fullToolCalls =
    (toolCallDisplayModeProp ?? preferredToolCallDisplayMode) === 'full';
  const transport = useBackendTransport();
  const queryClient = useQueryClient();
  const [optimisticMessages, setOptimisticMessages] = useState<
    OptimisticBotChatMessage[]
  >([]);
  const [sentConversationId, setSentConversationId] = useState<string | null>(
    null
  );
  const [dismissedTurnErrorKey, setDismissedTurnErrorKey] = useState<
    string | null
  >(null);

  const [pendingSentTurn, setPendingSentTurn] = useState<{
    conversationId: string;
    turnId: string;
  } | null>(null);

  const lastSentPayloadRef = useRef<{
    content: string;
    attachments?: ComposerSendAttachments;
  } | null>(null);

  const ensureQuery = useBotChatEnsureQuery(enabled ? botId : null);
  const ensuredConversationId = ensureQuery.data?.conversationId ?? null;

  useEffect(() => {
    setOptimisticMessages([]);
    setSentConversationId(null);
    setPendingSentTurn(null);
    setDismissedTurnErrorKey(null);
    lastSentPayloadRef.current = null;
  }, [botId, ensuredConversationId]);

  const conversationId = ensuredConversationId ?? sentConversationId ?? null;

  const liveTimeline = useConversationTimeline(
    enabled ? conversationId : null,
    { active: enabled }
  );

  // Fallback detail query keeps isolated mock-transport tests working when global registry has no data.
  const detailQuery = useQuery({
    queryKey: ['bot_v2', 'chat_timeline', conversationId],
    enabled: Boolean(
      enabled && conversationId && liveTimeline.timeline.length === 0
    ),
    staleTime: 10_000,
    retry: false,
    queryFn: async () => {
      const result = await transport.call('conversation_detail', {
        conversationId,
      });
      return (result ?? null) as DbConversationDetail | null;
    },
  });

  const sendMutation = useMutation({
    mutationFn: ({
      botId: targetBotId,
      content,
      attachments,
    }: {
      botId: string;
      content: string;
      attachments?: ComposerSendAttachments;
    }) => sendBotChat(transport, targetBotId, content, attachments),
    onSuccess: (result, variables) => {
      const preview = formatBotPreviewSnippet(variables.content);
      if (preview) {
        const timestamp = new Date().toISOString();
        queryClient.setQueriesData<BotRecord[]>(
          { queryKey: ['bot_v2', 'bots'] },
          (existing) =>
            existing?.map((bot) =>
              bot.id === result.botId
                ? {
                    ...bot,
                    lastMessagePreview: preview,
                    lastMessageAt: timestamp,
                  }
                : bot
            )
        );
        queryClient.setQueryData<BotRecord | undefined>(
          botV2Keys.bot(result.botId),
          (existing) =>
            existing
              ? {
                  ...existing,
                  lastMessagePreview: preview,
                  lastMessageAt: timestamp,
                }
              : existing
        );
      }
      void queryClient.invalidateQueries({
        queryKey: botV2Keys.itemsRoot(result.botId),
      });
      void queryClient.invalidateQueries({
        queryKey: botV2Keys.chatSessions(result.botId),
      });
      void queryClient.invalidateQueries({
        queryKey: ['bot_v2', 'bots'],
      });
    },
  });

  const liveMessages = useMemo(
    () => extractMessagesFromTimeline(liveTimeline.timeline, fullToolCalls),
    [fullToolCalls, liveTimeline.timeline]
  );

  const fallbackMessages = useMemo(
    () =>
      extractMessagesFromConversationDetail(detailQuery.data, fullToolCalls),
    [detailQuery.data, fullToolCalls]
  );

  const timelineTurns = useMemo<MessageTurn[]>(() => {
    if (liveTimeline.timeline.length > 0) {
      return liveTimeline.timeline.map((entry) => entry.turn);
    }
    const rows = detailQuery.data?.timeline?.rows ?? [];
    const turns: MessageTurn[] = [];
    for (const entry of rows) {
      if (entry.row.kind === 'message_turn') {
        turns.push(entry.row.turn);
      }
    }
    return turns;
  }, [detailQuery.data?.timeline?.rows, liveTimeline.timeline]);

  const effectiveSideRows = useMemo<readonly TimelineRow[]>(() => {
    if (liveTimeline.sideRows.length > 0) {
      return liveTimeline.sideRows;
    }
    return detailQuery.data?.timeline?.rows ?? [];
  }, [detailQuery.data?.timeline?.rows, liveTimeline.sideRows]);

  const historyMessages =
    liveMessages.length > 0 ? liveMessages : fallbackMessages;

  const historyMessagesRef = useRef(historyMessages);
  historyMessagesRef.current = historyMessages;

  const messages = useMemo<BotChatMessage[]>(() => {
    if (optimisticMessages.length === 0) return historyMessages;
    const seenIds = new Set(historyMessages.map((m) => m.id));
    const userContentCounts = new Map<string, number>();
    for (const msg of historyMessages) {
      if (msg.role === 'user') {
        userContentCounts.set(
          msg.content,
          (userContentCounts.get(msg.content) ?? 0) + 1
        );
      }
    }
    const pending = optimisticMessages.filter((msg) => {
      if (seenIds.has(msg.id) || seenIds.has(`${msg.id}:user`)) {
        return false;
      }
      const currentCount = userContentCounts.get(msg.content) ?? 0;
      return currentCount <= msg.baseMatchCount;
    });
    return [...historyMessages, ...pending];
  }, [historyMessages, optimisticMessages]);

  const messagesRef = useRef(messages);
  messagesRef.current = messages;

  const lastSettledRef = useRef<{
    conversationId: string | null;
    signature: string | null;
  }>({ conversationId: null, signature: null });

  useEffect(() => {
    if (!enabled || !conversationId) return;
    const latest = historyMessages[historyMessages.length - 1] ?? null;
    if (!latest || latest.streaming) return;
    const signature = `${latest.id}:${latest.content.length}`;
    if (lastSettledRef.current.conversationId !== conversationId) {
      lastSettledRef.current = { conversationId, signature };
      return;
    }
    if (lastSettledRef.current.signature !== signature) {
      lastSettledRef.current = { conversationId, signature };
      void queryClient.invalidateQueries({
        queryKey: ['bot_v2', 'bots'],
      });
    }
  }, [conversationId, enabled, historyMessages, queryClient]);

  const runtimeStatus = useMemo(
    () => conversationRuntimeStatus(liveTimeline.sideRows),
    [liveTimeline.sideRows]
  );

  const settledTurnIds = useMemo(() => {
    const settled = new Set<string>();
    for (const entry of liveTimeline.timeline) {
      if (entry.turn.role !== 'user' && isTerminalTurnPhase(entry.phase)) {
        settled.add(dimoTurnIdFromTimelineRowId(entry.turn.id));
      }
    }
    if (
      runtimeStatus.request &&
      isRequestTerminal(runtimeStatus.request.activity.phase)
    ) {
      settled.add(runtimeStatus.request.turn_id);
    }
    for (const row of liveTimeline.sideRows) {
      if (row.row.kind === 'turn_error' && row.row.error.turn_id) {
        settled.add(row.row.error.turn_id);
      }
    }
    for (const row of detailQuery.data?.timeline?.rows ?? []) {
      if (
        row.row.kind === 'message_turn' &&
        row.row.turn.role !== 'user' &&
        isTerminalTurnPhase(row.row.phase)
      ) {
        settled.add(dimoTurnIdFromTimelineRowId(row.row.turn.id));
      } else if (row.row.kind === 'turn_error' && row.row.error.turn_id) {
        settled.add(row.row.error.turn_id);
      }
    }
    return settled;
  }, [
    detailQuery.data?.timeline?.rows,
    liveTimeline.sideRows,
    liveTimeline.timeline,
    runtimeStatus.request,
  ]);

  const latestRawTurnError = useMemo<RawTurnErrorEntry | null>(() => {
    let count = 0;
    let latest: BotChatTurnError | null = null;
    const sourceRows =
      liveTimeline.sideRows.length > 0
        ? liveTimeline.sideRows
        : (detailQuery.data?.timeline?.rows ?? []);
    for (const entry of sourceRows) {
      if (entry.row.kind !== 'turn_error') continue;
      const parsed = extractTurnErrorView(entry.row.error);
      if (!parsed) continue;
      count += 1;
      latest = parsed;
    }
    if (!latest) return null;
    return {
      ...latest,
      key: `${count}:${latest.turnId ?? ''}:${latest.message}`,
    };
  }, [detailQuery.data?.timeline?.rows, liveTimeline.sideRows]);

  const latestRawTurnErrorKeyRef = useRef<string | null>(null);
  latestRawTurnErrorKeyRef.current = latestRawTurnError?.key ?? null;

  const isLatestTurnErrorSuperseded = useMemo(() => {
    if (!latestRawTurnError?.turnId) return false;
    const failedTurnId = latestRawTurnError.turnId;
    const turns =
      liveTimeline.timeline.length > 0
        ? liveTimeline.timeline.map((entry) => entry.turn)
        : (detailQuery.data?.timeline?.rows ?? [])
            .filter((entry) => entry.row.kind === 'message_turn')
            .map((entry) =>
              entry.row.kind === 'message_turn' ? entry.row.turn : null
            )
            .filter((turn): turn is NonNullable<typeof turn> => turn !== null);

    let failedTurnIndex = -1;
    for (let i = 0; i < turns.length; i += 1) {
      if (dimoTurnIdFromTimelineRowId(turns[i].id) === failedTurnId) {
        failedTurnIndex = i;
      }
    }
    if (failedTurnIndex === -1) return false;
    for (let i = failedTurnIndex + 1; i < turns.length; i += 1) {
      if (dimoTurnIdFromTimelineRowId(turns[i].id) !== failedTurnId) {
        return true;
      }
    }
    return false;
  }, [
    detailQuery.data?.timeline?.rows,
    latestRawTurnError?.turnId,
    liveTimeline.timeline,
  ]);

  const activeAssistantTurn = useMemo(() => {
    for (let i = liveTimeline.timeline.length - 1; i >= 0; i -= 1) {
      const entry = liveTimeline.timeline[i];
      if (
        entry.turn.role === 'user' ||
        entry.turn.role === 'system' ||
        entry.phase !== 'streaming'
      ) {
        continue;
      }
      const baseId = dimoTurnIdFromTimelineRowId(entry.turn.id);
      if (settledTurnIds.has(baseId)) {
        continue;
      }
      const pairedUser = liveTimeline.timeline.find(
        (candidate) =>
          candidate.turn.role === 'user' &&
          (candidate.turn.id === `${baseId}:user` ||
            dimoTurnIdFromTimelineRowId(candidate.turn.id) === baseId)
      );
      if (pairedUser && isTerminalTurnPhase(pairedUser.phase)) {
        continue;
      }
      return entry;
    }
    return null;
  }, [liveTimeline.timeline, settledTurnIds]);

  const timelineInFlight = useMemo(() => {
    if (!isTimelineTurnInFlight(liveTimeline.timeline)) return false;
    return liveTimeline.timeline.some((entry) => {
      if (entry.phase !== 'streaming' && entry.phase !== 'optimistic') {
        return false;
      }
      const baseId = dimoTurnIdFromTimelineRowId(entry.turn.id);
      if (settledTurnIds.has(baseId)) {
        return false;
      }
      if (entry.turn.role !== 'assistant') {
        return true;
      }
      const userId = baseId !== entry.turn.id ? `${baseId}:user` : null;
      if (!userId) return true;
      const user = liveTimeline.timeline.find(
        (candidate) =>
          candidate.turn.role === 'user' && candidate.turn.id === userId
      );
      return !user || user.phase === 'streaming' || user.phase === 'optimistic';
    });
  }, [liveTimeline.timeline, settledTurnIds]);

  const isRequestActive = useMemo(() => {
    const req = runtimeStatus.request;
    if (!req) return false;
    if (isRequestTerminal(req.activity.phase)) return false;
    return !settledTurnIds.has(req.turn_id);
  }, [runtimeStatus.request, settledTurnIds]);

  const pendingTurnObservedOrSettled = useMemo(() => {
    if (!pendingSentTurn) return false;
    if (pendingSentTurn.conversationId !== conversationId) return true;
    if (liveTimeline.error) return true;
    if (settledTurnIds.has(pendingSentTurn.turnId)) return true;
    if (runtimeStatus.request?.turn_id === pendingSentTurn.turnId) return true;
    return liveTimeline.timeline.some(
      (entry) =>
        dimoTurnIdFromTimelineRowId(entry.turn.id) === pendingSentTurn.turnId
    );
  }, [
    conversationId,
    liveTimeline.error,
    liveTimeline.timeline,
    pendingSentTurn,
    runtimeStatus.request,
    settledTurnIds,
  ]);

  useEffect(() => {
    if (pendingSentTurn && pendingTurnObservedOrSettled) {
      setPendingSentTurn(null);
    }
  }, [pendingSentTurn, pendingTurnObservedOrSettled]);

  const awaitingPendingTurn = Boolean(
    pendingSentTurn &&
      pendingSentTurn.conversationId === conversationId &&
      !pendingTurnObservedOrSettled
  );

  const isWorking = Boolean(
    sendMutation.isPending ||
      awaitingPendingTurn ||
      timelineInFlight ||
      activeAssistantTurn ||
      isRequestActive
  );

  const turnError = useMemo<BotChatTurnError | null>(() => {
    if (!latestRawTurnError) return null;
    if (dismissedTurnErrorKey === latestRawTurnError.key) return null;
    if (isLatestTurnErrorSuperseded) return null;
    if (sendMutation.isPending || awaitingPendingTurn) return null;
    return {
      turnId: latestRawTurnError.turnId,
      message: latestRawTurnError.message,
      code: latestRawTurnError.code ?? null,
      kind: latestRawTurnError.kind ?? null,
    };
  }, [
    awaitingPendingTurn,
    dismissedTurnErrorKey,
    isLatestTurnErrorSuperseded,
    latestRawTurnError,
    sendMutation.isPending,
  ]);

  const activeToolName = useMemo(
    () =>
      activeAssistantTurn
        ? extractActiveToolName(activeAssistantTurn.turn.blocks)
        : null,
    [activeAssistantTurn]
  );

  const clearTurnError = useCallback(() => {
    if (latestRawTurnErrorKeyRef.current) {
      setDismissedTurnErrorKey(latestRawTurnErrorKeyRef.current);
    }
  }, []);

  const sendMessage = useCallback(
    async (text: string, attachments?: ComposerSendAttachments) => {
      if (!botId) return;
      if (latestRawTurnErrorKeyRef.current) {
        setDismissedTurnErrorKey(latestRawTurnErrorKeyRef.current);
      }
      lastSentPayloadRef.current = { content: text, attachments };

      const displayContent = formatBotUserDisplayContent(text, attachments);
      const tempId = `local-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
      const baseMatchCount = historyMessagesRef.current.filter(
        (m) => m.role === 'user' && m.content === displayContent
      ).length;
      const optimistic: OptimisticBotChatMessage = {
        id: tempId,
        role: 'user',
        content: displayContent,
        createdAt: new Date().toISOString(),
        deliveryStatus: 'sent',
        baseMatchCount,
      };
      setOptimisticMessages((prev) => [...prev, optimistic]);
      try {
        const result = await sendMutation.mutateAsync({
          botId,
          content: text,
          attachments,
        });
        if (result.conversationId) {
          setSentConversationId((prev) => prev ?? result.conversationId);
        }
        if (result.conversationId && result.turnId) {
          setPendingSentTurn({
            conversationId: result.conversationId,
            turnId: result.turnId,
          });
        }
        setOptimisticMessages((prev) =>
          prev.map((msg) =>
            msg.id === tempId
              ? { ...msg, id: result.turnId, deliveryStatus: 'delivered' }
              : msg
          )
        );
        void queryClient.invalidateQueries({
          queryKey: ['bot_v2', 'chat_timeline', result.conversationId],
        });
      } catch (error) {
        setPendingSentTurn(null);
        setOptimisticMessages((prev) =>
          prev.filter((msg) => msg.id !== tempId)
        );
        throw error;
      }
    },
    [botId, queryClient, sendMutation]
  );

  const retryLastMessage = useCallback(async () => {
    clearTurnError();
    let lastUserContent: string | null = null;
    const currentMessages = messagesRef.current;
    for (let i = currentMessages.length - 1; i >= 0; i -= 1) {
      if (currentMessages[i].role === 'user') {
        lastUserContent = currentMessages[i].content;
        break;
      }
    }
    const lastSent = lastSentPayloadRef.current;
    const lastSentDisplay = lastSent
      ? formatBotUserDisplayContent(lastSent.content, lastSent.attachments)
      : null;
    if (
      lastSent &&
      (lastUserContent === null ||
        lastUserContent === lastSent.content ||
        lastUserContent === lastSentDisplay)
    ) {
      await sendMessage(lastSent.content, lastSent.attachments);
      return;
    }
    if (lastUserContent === null) return;
    const parsed = splitDisplayContentImages(lastUserContent);
    const extractedImages = [...parsed.images, ...parsed.files].map(
      (item) => item.path
    );
    const attachmentsToRetry =
      extractedImages.length > 0 ? { images: extractedImages } : undefined;
    await sendMessage(parsed.text, attachmentsToRetry);
  }, [clearTurnError, sendMessage]);

  const cancelTurn = useCallback(async () => {
    setPendingSentTurn(null);
    await liveTimeline.cancel();
  }, [liveTimeline]);

  const workspaceId =
    getConversationWorkspaceId(conversationId) ??
    detailQuery.data?.summary?.workspace_id ??
    null;
  const agentId =
    getConversationSessionFacts(conversationId).agentId ??
    detailQuery.data?.summary?.agent_id ??
    null;

  return {
    conversationId,
    workspaceId,
    agentId,
    messages,
    timelineTurns,
    effectiveSideRows,
    sideRows: liveTimeline.sideRows,
    respondPermission: liveTimeline.respondPermission,
    respondQuestion: liveTimeline.respondQuestion,
    sendMessage,
    retryLastMessage,
    clearTurnError,
    cancelTurn,
    isInitializing: ensureQuery.isLoading,
    isSending: sendMutation.isPending,
    isWorking,
    isConnecting: liveTimeline.connecting,
    activeToolName,
    turnError,
    timelineError: liveTimeline.error,
  };
}

export type UseBotChatResult = ReturnType<typeof useBotChat>;
