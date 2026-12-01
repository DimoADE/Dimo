import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import type { ContentBlock, DbConversationDetail } from 'shared/types';
import type { ConversationTimelineTurn } from '@/features/conversation/conversationStore';
import { useConversationTimeline } from '@/features/conversation/useConversationTimeline';
import { useBackendTransport } from '@/lib/transport';

import { useBotChatEnsureQuery, useSendBotChatMutation } from '../api';
import type { BotChatMessage } from './BotChatTab';

interface OptimisticBotChatMessage extends BotChatMessage {
  baseMatchCount: number;
}

const TERMINAL_TOOL_STATUSES = new Set([
  'completed',
  'done',
  'failed',
  'error',
  'cancelled',
  'canceled',
]);

function extractBlocksText(blocks: readonly ContentBlock[]): string {
  const parts: string[] = [];
  for (const block of blocks) {
    if (block.type === 'text' && block.text.trim()) {
      parts.push(block.text);
    }
  }
  return parts.join('\n').trim();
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
  detail: DbConversationDetail | null | undefined
): BotChatMessage[] {
  if (!detail) return [];
  const rows = detail.timeline?.rows ?? [];
  const extracted: BotChatMessage[] = [];
  for (const entry of rows) {
    const row = entry.row;
    if (row.kind !== 'message_turn') continue;
    if (row.turn.role === 'system') continue;
    const text = extractBlocksText(row.turn.blocks);
    if (!text) continue;
    const isUser = row.turn.role === 'user';
    extracted.push({
      id: row.turn.id,
      role: isUser ? 'user' : 'coordinator',
      content: text,
      createdAt: row.turn.timestamp,
      streaming: row.phase === 'streaming',
      model: row.turn.model ?? null,
      deliveryStatus: isUser ? 'delivered' : null,
    });
  }
  return extracted;
}

export { extractMessagesFromConversationDetail };

export function extractMessagesFromTimeline(
  timeline: readonly ConversationTimelineTurn[]
): BotChatMessage[] {
  const extracted: BotChatMessage[] = [];
  for (const entry of timeline) {
    if (entry.turn.role === 'system') continue;
    const text = extractBlocksText(entry.turn.blocks);
    if (!text) continue;
    const isUser = entry.turn.role === 'user';
    extracted.push({
      id: entry.turn.id,
      role: isUser ? 'user' : 'coordinator',
      content: text,
      createdAt: entry.turn.timestamp,
      streaming: entry.phase === 'streaming',
      model: entry.turn.model ?? null,
      deliveryStatus: isUser ? 'delivered' : null,
    });
  }
  return extracted;
}

export interface UseBotChatOptions {
  botId: string | null | undefined;
  enabled?: boolean;
}

export function useBotChat({ botId, enabled = true }: UseBotChatOptions) {
  const transport = useBackendTransport();
  const queryClient = useQueryClient();
  const [optimisticMessages, setOptimisticMessages] = useState<
    OptimisticBotChatMessage[]
  >([]);
  const [sentConversationId, setSentConversationId] = useState<string | null>(
    null
  );

  const ensureQuery = useBotChatEnsureQuery(enabled ? botId : null);
  const ensuredConversationId = ensureQuery.data?.conversationId ?? null;

  useEffect(() => {
    setOptimisticMessages([]);
    setSentConversationId(null);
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

  const sendMutation = useSendBotChatMutation();

  const liveMessages = useMemo(
    () => extractMessagesFromTimeline(liveTimeline.timeline),
    [liveTimeline.timeline]
  );

  const fallbackMessages = useMemo(
    () => extractMessagesFromConversationDetail(detailQuery.data),
    [detailQuery.data]
  );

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

  const activeAssistantTurn = useMemo(() => {
    for (let i = liveTimeline.timeline.length - 1; i >= 0; i -= 1) {
      const entry = liveTimeline.timeline[i];
      if (entry.turn.role !== 'user' && entry.phase === 'streaming') {
        return entry;
      }
    }
    return null;
  }, [liveTimeline.timeline]);

  const isWorking = Boolean(
    liveTimeline.currentTurnId || liveTimeline.connecting || activeAssistantTurn
  );

  const activeToolName = useMemo(
    () =>
      activeAssistantTurn
        ? extractActiveToolName(activeAssistantTurn.turn.blocks)
        : null,
    [activeAssistantTurn]
  );

  const sendMessage = useCallback(
    async (text: string) => {
      if (!botId) return;
      const tempId = `local-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
      const baseMatchCount = historyMessagesRef.current.filter(
        (m) => m.role === 'user' && m.content === text
      ).length;
      const optimistic: OptimisticBotChatMessage = {
        id: tempId,
        role: 'user',
        content: text,
        createdAt: new Date().toISOString(),
        deliveryStatus: 'sent',
        baseMatchCount,
      };
      setOptimisticMessages((prev) => [...prev, optimistic]);
      try {
        const result = await sendMutation.mutateAsync({
          botId,
          content: text,
        });
        if (result.conversationId) {
          setSentConversationId((prev) => prev ?? result.conversationId);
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
        setOptimisticMessages((prev) => prev.filter((msg) => msg.id !== tempId));
        throw error;
      }
    },
    [botId, queryClient, sendMutation]
  );

  const cancelTurn = useCallback(async () => {
    await liveTimeline.cancel();
  }, [liveTimeline]);

  return {
    conversationId,
    messages,
    sideRows: liveTimeline.sideRows,
    respondPermission: liveTimeline.respondPermission,
    respondQuestion: liveTimeline.respondQuestion,
    sendMessage,
    cancelTurn,
    isInitializing: ensureQuery.isLoading,
    isSending: sendMutation.isPending,
    isWorking,
    isConnecting: liveTimeline.connecting,
    activeToolName,
    timelineError: liveTimeline.error,
  };
}

export type UseBotChatResult = ReturnType<typeof useBotChat>;
