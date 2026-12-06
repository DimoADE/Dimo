import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useQueries, useQueryClient } from '@tanstack/react-query';
import { useSessionComposerQueue } from '@/components/tasks/follow-up/useSessionComposerQueue';
import {
  getQueueStatusQueryKey,
  waitingQueueMessages,
  type QueuedMessage,
  type QueueStatus,
} from '@/components/tasks/follow-up/sessionComposerQueue';
import { conversationApi } from '@/features/conversation/conversationApi';
import i18n from '@/i18n';
import { listenToConversationEvents } from '@/features/conversation/events';
import { listenCollaborationSpaceChanged } from '../collaborationApi';
import { displayName, type SpaceMember } from '../spaceModel';
import {
  editedCollaborationPayload,
  queueMoveSortKey,
} from './collaborationComposerQueue';

export function useCollaborationComposerQueue({
  spaceId,
  members,
  isPrivateChat,
  conversationId,
  workspaceId,
  isRunning = false,
}: {
  spaceId: string;
  members: readonly SpaceMember[];
  isPrivateChat: boolean;
  conversationId?: string;
  workspaceId: string;
  isRunning?: boolean;
}) {
  const client = useQueryClient();
  const direct = useSessionComposerQueue({
    sessionId: isPrivateChat ? conversationId || undefined : undefined,
    workspaceId,
    isAttemptRunning: isRunning,
  });
  const targets = useMemo(() => {
    const unique = new Map<string, string>();
    for (const member of members) {
      const id = member.conversation_id?.trim();
      if (id && !unique.has(id)) unique.set(id, displayName(member));
    }
    return [...unique].map(([conversationId, label]) => ({
      conversationId,
      label,
    }));
  }, [members]);
  const queryTargets = isPrivateChat
    ? conversationId
      ? [{ conversationId, label: '' }]
      : []
    : targets;
  const queries = useQueries({
    queries: queryTargets.map((target) => ({
      queryKey: getQueueStatusQueryKey(target.conversationId),
      enabled: !isPrivateChat && Boolean(spaceId),
      queryFn: async (): Promise<QueueStatus> => {
        const messages = waitingQueueMessages(
          await conversationApi.listInputs(target.conversationId)
        );
        return messages.length
          ? { status: 'queued', messages }
          : { status: 'empty', messages: [] };
      },
      refetchInterval: (query: { state: { data: QueueStatus | undefined } }) =>
        isRunning || (query.state.data?.messages.length ?? 0) > 0
          ? 5_000
          : 60_000,
      refetchIntervalInBackground: false,
    })),
  });
  const messages = (
    isPrivateChat
      ? direct.queueStatus.messages
      : queries.flatMap((query) => query.data?.messages ?? [])
  ).filter((message) => {
    if (isPrivateChat) return true;
    const origin = message.payload?.collaborationOrigin;
    return origin?.spaceId === spaceId && origin.senderKind === 'user';
  });
  const refresh = useCallback(async () => {
    const ids = isPrivateChat
      ? [conversationId].filter((id): id is string => Boolean(id))
      : targets.map((t) => t.conversationId);
    await Promise.all(
      ids.map((id) =>
        client.invalidateQueries({ queryKey: getQueueStatusQueryKey(id) })
      )
    );
  }, [client, conversationId, isPrivateChat, targets]);
  const refreshRef = useRef(refresh);
  refreshRef.current = refresh;
  const targetIdsKey = targets.map((target) => target.conversationId).join(',');
  useEffect(() => {
    if (!spaceId || isPrivateChat) return;
    const ids = new Set(targetIdsKey.split(','));
    let disposed = false;
    const unsubscribers: (() => void)[] = [];
    const listen = (promise: Promise<() => void>) => {
      void promise
        .then((unsubscribe) => {
          if (disposed) unsubscribe();
          else unsubscribers.push(unsubscribe);
        })
        .catch(() => {});
    };
    for (const id of ids)
      listen(
        listenToConversationEvents((batch) => {
          if (
            ids.has(batch.conversation_id) &&
            !(
              batch.ops?.length &&
              batch.ops.every((op) => op.op === 'append_text')
            )
          )
            void refreshRef.current();
        }, id)
      );
    listen(
      listenCollaborationSpaceChanged(() => {
        void refreshRef.current();
      })
    );
    return () => {
      disposed = true;
      unsubscribers.forEach((unsubscribe) => unsubscribe());
    };
  }, [isPrivateChat, spaceId, targetIdsKey]);

  const scope = `${workspaceId}:${spaceId}:${conversationId ?? ''}`;
  const [editing, setEditing] = useState<{
    scope: string;
    input: QueuedMessage;
  } | null>(null);
  const editingInput = editing?.scope === scope ? editing.input : null;
  useEffect(() => {
    setEditing((current) => (current?.scope === scope ? current : null));
  }, [scope]);
  const editingRef = useRef(editingInput);
  editingRef.current = editingInput;
  const busyRef = useRef(false);
  const [busy, setBusy] = useState(false);
  const mutate = async (action: () => Promise<unknown>) => {
    if (busyRef.current)
      throw new Error(i18n.t('panels:collaborationSpace.sendMode.queueBusy'));
    busyRef.current = true;
    setBusy(true);
    try {
      await action();
    } finally {
      busyRef.current = false;
      setBusy(false);
      void refresh();
    }
  };
  const beginEdit = (message: QueuedMessage) => {
    if (message.status === 'claimed' || !message.payload || busyRef.current)
      return false;
    setEditing({ scope, input: message });
    editingRef.current = message;
    return true;
  };
  const cancelEdit = () => {
    setEditing(null);
    editingRef.current = null;
  };
  const saveEdit = async (content: string) => {
    const message = editingRef.current;
    if (!message)
      throw new Error(
        i18n.t('panels:collaborationSpace.sendMode.editUnavailable')
      );
    const payload = editedCollaborationPayload(message, content);
    await mutate(async () => {
      await conversationApi.updateInput({
        conversationId: message.session_id,
        inputId: message.id,
        expectedRevision: Number(message.revision),
        payload,
      });
      setEditing((current) => (current?.input === message ? null : current));
      if (editingRef.current === message) editingRef.current = null;
    });
  };
  const cancel = async (message: QueuedMessage) => {
    await mutate(async () => {
      await conversationApi.cancelInput({
        conversationId: message.session_id,
        inputId: message.id,
        expectedRevision: Number(message.revision),
      });
      if (editingRef.current?.id === message.id) cancelEdit();
    });
  };
  const move = async (message: QueuedMessage, direction: -1 | 1) => {
    const sortKey = queueMoveSortKey(messages, message, direction);
    if (sortKey == null) return;
    await mutate(() =>
      conversationApi.reorderInput({
        conversationId: message.session_id,
        inputId: message.id,
        expectedRevision: Number(message.revision),
        sortKey: Number(sortKey),
      })
    );
  };
  const delay = async (message: QueuedMessage, delaySeconds: number) => {
    if (!message.payload || delaySeconds <= 0) return;
    await mutate(() =>
      conversationApi.updateInput({
        conversationId: message.session_id,
        inputId: message.id,
        expectedRevision: Number(message.revision),
        payload: message.payload!,
        delaySeconds,
      })
    );
  };
  return {
    targets,
    queuedMessages: messages.filter((m) => m.status !== 'scheduled'),
    delayedMessages: messages.filter((m) => m.status === 'scheduled'),
    editingInput,
    beginEdit,
    cancelEdit,
    saveEdit,
    cancel,
    move,
    delay,
    refresh,
    busy,
    error: queries.find((query) => query.error)?.error ?? null,
  };
}
