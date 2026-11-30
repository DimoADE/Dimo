import { useCallback, useEffect, useMemo, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import type { ContentBlock, DbConversationDetail } from 'shared/types';
import { useBackendTransport } from '@/lib/transport';

import { useBotChatEnsureQuery, useSendBotChatMutation } from '../api';
import type { BotChatMessage } from './BotChatTab';

function extractBlocksText(blocks: readonly ContentBlock[]): string {
  const parts: string[] = [];
  for (const block of blocks) {
    if (block.type === 'text' && block.text.trim()) {
      parts.push(block.text);
    }
  }
  return parts.join('\n').trim();
}

export function extractMessagesFromConversationDetail(
  detail: DbConversationDetail | null | undefined
): BotChatMessage[] {
  if (!detail) return [];
  const rows = detail.timeline?.rows ?? [];
  const extracted: BotChatMessage[] = [];
  for (const entry of rows) {
    const row = entry.row;
    if (row.kind !== 'message_turn') continue;
    const text = extractBlocksText(row.turn.blocks);
    if (!text) continue;
    extracted.push({
      id: row.turn.id,
      role: row.turn.role === 'user' ? 'user' : 'coordinator',
      content: text,
      createdAt: row.turn.timestamp,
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
  const [optimisticMessages, setOptimisticMessages] = useState<BotChatMessage[]>(
    []
  );

  useEffect(() => {
    setOptimisticMessages([]);
  }, [botId]);

  const ensureQuery = useBotChatEnsureQuery(enabled ? botId : null);
  const conversationId = ensureQuery.data?.conversationId ?? null;

  const detailQuery = useQuery({
    queryKey: ['bot_v2', 'chat_timeline', conversationId],
    enabled: Boolean(enabled && conversationId),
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

  const historyMessages = useMemo(
    () => extractMessagesFromConversationDetail(detailQuery.data),
    [detailQuery.data]
  );

  const messages = useMemo(() => {
    if (optimisticMessages.length === 0) return historyMessages;
    const seenIds = new Set(historyMessages.map((m) => m.id));
    const historyUserContents = new Set(
      historyMessages.filter((m) => m.role === 'user').map((m) => m.content)
    );
    const pending = optimisticMessages.filter(
      (msg) => !seenIds.has(msg.id) && !historyUserContents.has(msg.content)
    );
    return [...historyMessages, ...pending];
  }, [historyMessages, optimisticMessages]);

  const sendMessage = useCallback(
    async (text: string) => {
      if (!botId) return;
      const tempId = `local-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
      const optimistic: BotChatMessage = {
        id: tempId,
        role: 'user',
        content: text,
        createdAt: new Date().toISOString(),
      };
      setOptimisticMessages((prev) => [...prev, optimistic]);
      try {
        const result = await sendMutation.mutateAsync({
          botId,
          content: text,
        });
        setOptimisticMessages((prev) =>
          prev.map((msg) =>
            msg.id === tempId ? { ...msg, id: result.turnId } : msg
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

  return {
    conversationId,
    messages,
    sendMessage,
    isInitializing: ensureQuery.isLoading,
    isSending: sendMutation.isPending,
  };
}

export type UseBotChatResult = ReturnType<typeof useBotChat>;
