import { useCallback, useEffect, useRef, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import type {
  AgentSessionConfigOverride,
  ConversationInputPayload,
  ExecutorProfileId,
} from 'shared/types';
import {
  getSessionComposerFileRefs,
  type SessionComposerPluginActionInvocation,
} from './sessionComposerStructuredTokens';
import {
  getQueueIndicatorState,
  getQueueStatusQueryKey,
  reconcileEditingQueueMessage,
  waitingQueueMessages,
  type QueuedMessage,
  type QueueStatus,
} from './sessionComposerQueue';
import { conversationApi } from '@/features/conversation/conversationApi';
import { listenToConversationEvents } from '@/features/conversation/events';
import { configuredBackendTransport } from '@/lib/backendTransport';

const COLLABORATION_SPACE_CHANGED_EVENT = 'dimo://collaboration-space-changed';

const EMPTY_QUEUE_STATUS: QueueStatus = { status: 'empty', messages: [] };
const EDIT_LOCK_HEARTBEAT_MS = 30_000;

export function useSessionComposerQueue({
  sessionId,
  workspaceId,
  isAttemptRunning,
  processCount = 0,
  modeOverride = null,
  configOverrides = [],
  excludeOperationId = null,
  continuationPolicy,
  providerInstanceId = null,
}: {
  sessionId: string | undefined;
  workspaceId?: string | null;
  isAttemptRunning: boolean;
  processCount?: number;
  modeOverride?: string | null;
  configOverrides?: AgentSessionConfigOverride[];
  excludeOperationId?: string | null;
  continuationPolicy?: 'portable' | 'fresh';
  providerInstanceId?: string | null;
}) {
  const queryClient = useQueryClient();
  const editingInputRef = useRef<QueuedMessage | null>(null);
  const heldEditLockRef = useRef<{
    conversationId: string;
    inputId: string;
  } | null>(null);
  const editRequestSeqRef = useRef(0);
  const activeSessionIdRef = useRef(sessionId);
  activeSessionIdRef.current = sessionId;
  const mountedRef = useRef(true);
  const [editingInput, setEditingInput] = useState<QueuedMessage | null>(null);
  const operationIdRef = useRef<string | null>(null);
  const [pendingOperationId, setPendingOperationId] = useState<string | null>(
    null
  );
  const prevAttemptRunningRef = useRef(isAttemptRunning);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      editRequestSeqRef.current += 1;
    };
  }, []);
  const queryKey = getQueueStatusQueryKey(sessionId);
  const {
    data: queueStatus = EMPTY_QUEUE_STATUS,
    refetch,
    isPending,
  } = useQuery<QueueStatus>({
    queryKey,
    queryFn: async () => {
      if (!sessionId) return EMPTY_QUEUE_STATUS;
      const inputs = await conversationApi.listInputs(sessionId);
      const messages = waitingQueueMessages(inputs);
      return messages.length === 0
        ? EMPTY_QUEUE_STATUS
        : { status: 'queued', messages };
    },
    enabled: Boolean(sessionId),
    // Process transitions are a cheap signal that a claim/dispatch may have
    // changed. Durable events remain the authority; this only refreshes the view.
    // A second window can enqueue while this one is idle. Event publication is
    // the fast path; bounded polling guarantees eventual convergence if a host
    // event is missed during suspension or reconnect.
    refetchIntervalInBackground: false,
    refetchInterval: (query) => {
      const hasScheduled = query.state.data?.messages.some(
        (m) => m.status === 'scheduled'
      );
      if (hasScheduled) return 2_000;
      const hasQueued = (query.state.data?.messages.length ?? 0) > 0;
      if (isAttemptRunning || hasQueued) return 5_000;
      return 60_000;
    },
  });

  const refreshQueueStatus = useCallback(async () => {
    if (!sessionId) return { data: EMPTY_QUEUE_STATUS } as const;
    return refetch();
  }, [refetch, sessionId]);

  useEffect(() => {
    if (sessionId) void refetch();
  }, [processCount, refetch, sessionId]);

  useEffect(() => {
    const wasRunning = prevAttemptRunningRef.current;
    prevAttemptRunningRef.current = isAttemptRunning;
    if (wasRunning && !isAttemptRunning && sessionId) {
      void refetch();
    }
  }, [isAttemptRunning, refetch, sessionId]);

  useEffect(() => {
    const nextEditing = reconcileEditingQueueMessage(
      editingInputRef.current,
      sessionId,
      queueStatus
    );
    if (
      !nextEditing &&
      heldEditLockRef.current &&
      heldEditLockRef.current.conversationId === sessionId
    ) {
      heldEditLockRef.current = null;
    }
    editingInputRef.current = nextEditing;
    setEditingInput((prev) => {
      const reconciled = reconcileEditingQueueMessage(
        prev,
        sessionId,
        queueStatus
      );
      if (
        prev === reconciled ||
        (prev &&
          reconciled &&
          prev.id === reconciled.id &&
          prev.revision === reconciled.revision &&
          prev.status === reconciled.status &&
          prev.isEditing === reconciled.isEditing &&
          prev.blockedByEdit === reconciled.blockedByEdit)
      ) {
        return prev;
      }
      return reconciled;
    });
  }, [queueStatus, sessionId]);

  useEffect(() => {
    return () => {
      editRequestSeqRef.current += 1;
      const held = heldEditLockRef.current;
      if (!held) return;
      heldEditLockRef.current = null;
      if (typeof conversationApi.setInputEditing === 'function') {
        void conversationApi
          .setInputEditing({
            conversationId: held.conversationId,
            inputId: held.inputId,
            editing: false,
          })
          .catch(() => {});
      }
    };
  }, [sessionId]);

  useEffect(() => {
    if (!sessionId) return;
    let active = true;
    let unlisten: (() => void) | undefined;
    listenToConversationEvents((batch) => {
      if (!active || batch.conversation_id !== sessionId) return;
      const ops = Array.isArray(batch.ops) ? batch.ops : [];
      if (ops.length > 0 && ops.every((op) => op.op === 'append_text')) {
        return;
      }
      void refetch();
    }, sessionId)
      .then((unsubscribe) => {
        if (!active) {
          unsubscribe();
          return;
        }
        unlisten = unsubscribe;
      })
      .catch(() => {});
    return () => {
      active = false;
      unlisten?.();
    };
  }, [refetch, sessionId]);

  useEffect(() => {
    if (!sessionId || !configuredBackendTransport.listen) return;
    let active = true;
    let unlisten: (() => void) | undefined;
    configuredBackendTransport
      .listen<{ spaceId?: string; memberId?: string } | undefined>(
        COLLABORATION_SPACE_CHANGED_EVENT,
        (payload) => {
          if (!active) return;
          if (
            !payload ||
            !payload.spaceId ||
            payload.spaceId === `session:${sessionId}` ||
            payload.memberId === sessionId
          ) {
            void refetch();
          }
        }
      )
      .then((unsubscribe) => {
        if (!active) {
          unsubscribe();
          return;
        }
        unlisten = unsubscribe;
      })
      .catch(() => {});
    return () => {
      active = false;
      unlisten?.();
    };
  }, [refetch, sessionId]);

  const refresh = useCallback(async () => {
    await queryClient.invalidateQueries({ queryKey });
  }, [queryClient, queryKey]);

  const queueMutation = useMutation({
    mutationFn: async ({
      sessionId,
      message,
      agentMessage,
      images,
      executorProfileId,
      pluginActions,
    }: {
      sessionId: string;
      message: string;
      agentMessage?: string;
      images: string[];
      executorProfileId: ExecutorProfileId;
      pluginActions: SessionComposerPluginActionInvocation[];
    }) => {
      const payload: ConversationInputPayload = {
        continuationPolicy,
        agentId: executorProfileId.executor,
        workspaceId: workspaceId ?? '',
        executorProfileId:
          executorProfileId as unknown as ConversationInputPayload['executorProfileId'],
        text: agentMessage ?? message,
        displayText: message,
        images,
        workflowRefs: pluginActions.map((action) => ({
          pluginId: action.pluginId,
          workflowId: action.actionId,
        })),
        modeOverride,
        configOverrides,
        // File-tree @ tokens live in the composer/display string. The agent
        // text is already serialized to a bare path and would lose the refs.
        fileRefs: getSessionComposerFileRefs(message),
        ...(providerInstanceId ? { providerInstanceId } : {}),
      };
      const latestStatus =
        queryClient.getQueryData<QueueStatus>(
          getQueueStatusQueryKey(sessionId)
        ) ?? queueStatus;
      const editing = reconcileEditingQueueMessage(
        editingInputRef.current,
        sessionId,
        latestStatus
      );
      editingInputRef.current = editing;
      if (
        editing?.session_id === sessionId &&
        (editing.status === 'queued' || editing.status === 'scheduled')
      ) {
        const updated = await conversationApi.updateInput({
          conversationId: sessionId,
          inputId: editing.id,
          expectedRevision: Number(editing.revision),
          payload,
        });
        if (heldEditLockRef.current?.inputId === editing.id) {
          heldEditLockRef.current = null;
        }
        editRequestSeqRef.current += 1;
        editingInputRef.current = null;
        setEditingInput(null);
        operationIdRef.current = null;
        return updated;
      }
      operationIdRef.current ??= crypto.randomUUID();
      setPendingOperationId(operationIdRef.current);
      try {
        const submitted = await conversationApi.submitInput(
          sessionId,
          payload,
          operationIdRef.current
        );
        operationIdRef.current = null;
        return submitted.input;
      } finally {
        setPendingOperationId(null);
      }
    },
    onSuccess: refresh,
  });

  const cancelMutation = useMutation({
    mutationFn: (message: QueuedMessage) =>
      conversationApi.cancelInput({
        conversationId: message.session_id,
        inputId: message.id,
        expectedRevision: Number(message.revision),
      }),
    onSuccess: refresh,
  });

  const reorderMutation = useMutation({
    mutationFn: ({
      message,
      sortKey,
    }: {
      message: QueuedMessage;
      sortKey: bigint;
    }) =>
      conversationApi.reorderInput({
        conversationId: message.session_id,
        inputId: message.id,
        expectedRevision: Number(message.revision),
        sortKey: Number(sortKey),
      }),
    onSuccess: refresh,
  });

  const delayMutation = useMutation({
    mutationFn: ({
      message,
      delaySeconds,
    }: {
      message: QueuedMessage;
      delaySeconds: number;
    }) => {
      const payload: ConversationInputPayload = message.payload ?? {
        agentId: message.executorProfileId.executor,
        workspaceId: workspaceId ?? '',
        executorProfileId:
          message.executorProfileId as unknown as ConversationInputPayload['executorProfileId'],
        text: message.data.agentMessage ?? message.data.message,
        displayText: message.data.message,
        images: message.data.images,
        workflowRefs: message.data.pluginActions.map((action) => ({
          pluginId: action.pluginId,
          workflowId: action.actionId,
        })),
        modeOverride,
        configOverrides,
        fileRefs: getSessionComposerFileRefs(message.data.message),
        ...(providerInstanceId ? { providerInstanceId } : {}),
      };
      return conversationApi.updateInput({
        conversationId: message.session_id,
        inputId: message.id,
        expectedRevision: Number(message.revision),
        payload,
        delaySeconds,
      });
    },
    onSuccess: refresh,
  });

  const queueMessage = useCallback(
    async (
      message: string,
      executorProfileId: ExecutorProfileId,
      images: string[] = [],
      pluginActions: SessionComposerPluginActionInvocation[] = [],
      agentMessage?: string
    ) => {
      if (!sessionId || !workspaceId) return;
      await queueMutation.mutateAsync({
        sessionId,
        message,
        agentMessage,
        images,
        executorProfileId,
        pluginActions,
      });
    },
    [queueMutation, sessionId, workspaceId]
  );

  const cancelQueue = useCallback(
    async (message?: QueuedMessage) => {
      const target = message ?? queueStatus.messages.at(-1);
      if (
        !target ||
        (target.status !== 'queued' && target.status !== 'scheduled')
      ) {
        return;
      }
      if (editingInputRef.current?.id === target.id) {
        editRequestSeqRef.current += 1;
        editingInputRef.current = null;
        setEditingInput(null);
      }
      if (heldEditLockRef.current?.inputId === target.id) {
        heldEditLockRef.current = null;
      }
      await cancelMutation.mutateAsync(target);
    },
    [cancelMutation, queueStatus.messages]
  );

  const activeEditingInput = reconcileEditingQueueMessage(
    editingInput,
    sessionId,
    queueStatus
  );

  const activeEditingId = activeEditingInput?.id;
  const activeEditingSessionId = activeEditingInput?.session_id;

  useEffect(() => {
    if (
      !activeEditingId ||
      !activeEditingSessionId ||
      typeof conversationApi.setInputEditing !== 'function'
    ) {
      return;
    }
    const timer = window.setInterval(() => {
      void conversationApi
        .setInputEditing({
          conversationId: activeEditingSessionId,
          inputId: activeEditingId,
          editing: true,
        })
        .catch(() => {
          void refetch();
        });
    }, EDIT_LOCK_HEARTBEAT_MS);
    return () => window.clearInterval(timer);
  }, [activeEditingId, activeEditingSessionId, refetch]);

  const beginEditQueue = useCallback(
    async (message: QueuedMessage): Promise<boolean> => {
      if (message.status !== 'queued' && message.status !== 'scheduled') {
        return false;
      }
      const originSessionId = message.session_id;
      if (
        !originSessionId ||
        !mountedRef.current ||
        activeSessionIdRef.current !== originSessionId
      ) {
        return false;
      }
      const reqSeq = ++editRequestSeqRef.current;
      const previousLock = heldEditLockRef.current;
      if (typeof conversationApi.setInputEditing === 'function') {
        try {
          await conversationApi.setInputEditing({
            conversationId: originSessionId,
            inputId: message.id,
            editing: true,
          });
        } catch {
          if (
            mountedRef.current &&
            activeSessionIdRef.current === originSessionId
          ) {
            void refetch();
          }
          return false;
        }
        if (
          !mountedRef.current ||
          activeSessionIdRef.current !== originSessionId ||
          editRequestSeqRef.current !== reqSeq
        ) {
          void conversationApi
            .setInputEditing({
              conversationId: originSessionId,
              inputId: message.id,
              editing: false,
            })
            .catch(() => {});
          return false;
        }
      } else if (
        !mountedRef.current ||
        activeSessionIdRef.current !== originSessionId ||
        editRequestSeqRef.current !== reqSeq
      ) {
        return false;
      }
      heldEditLockRef.current = {
        conversationId: originSessionId,
        inputId: message.id,
      };
      if (
        previousLock &&
        (previousLock.conversationId !== originSessionId ||
          previousLock.inputId !== message.id) &&
        typeof conversationApi.setInputEditing === 'function'
      ) {
        void conversationApi
          .setInputEditing({
            conversationId: previousLock.conversationId,
            inputId: previousLock.inputId,
            editing: false,
          })
          .catch(() => {});
      }
      editingInputRef.current = message;
      setEditingInput(message);
      void refetch();
      return true;
    },
    [refetch]
  );

  const cancelEditQueue = useCallback(async () => {
    editRequestSeqRef.current += 1;
    const held =
      heldEditLockRef.current ??
      (editingInputRef.current
        ? {
            conversationId: editingInputRef.current.session_id,
            inputId: editingInputRef.current.id,
          }
        : null);
    heldEditLockRef.current = null;
    editingInputRef.current = null;
    setEditingInput(null);
    if (held && typeof conversationApi.setInputEditing === 'function') {
      try {
        await conversationApi.setInputEditing({
          conversationId: held.conversationId,
          inputId: held.inputId,
          editing: false,
        });
      } catch {
        // Ignore unlock error if item was already cancelled/dispatched.
      }
      await refresh();
    }
  }, [refresh]);

  const delayQueue = useCallback(
    async (message: QueuedMessage, delaySeconds: number) => {
      if (
        (message.status !== 'queued' && message.status !== 'scheduled') ||
        delaySeconds <= 0
      ) {
        return;
      }
      await delayMutation.mutateAsync({ message, delaySeconds });
    },
    [delayMutation]
  );

  const moveQueue = useCallback(
    async (message: QueuedMessage, direction: -1 | 1) => {
      const normalMessages = queueStatus.messages.filter(
        (candidate) => candidate.status === 'queued'
      );
      const index = normalMessages.findIndex(
        (candidate) => candidate.id === message.id
      );
      const neighbor = normalMessages[index + direction];
      if (!neighbor || message.status !== 'queued') return;
      const outerNeighbor = normalMessages[index + direction * 2];
      const sortKey = outerNeighbor
        ? (neighbor.sortKey + outerNeighbor.sortKey) / 2n
        : neighbor.sortKey + BigInt(direction) * 1024n;
      await reorderMutation.mutateAsync({ message, sortKey });
    },
    [queueStatus.messages, reorderMutation]
  );

  const queueIndicatorState = getQueueIndicatorState(queueStatus, {
    excludeOperationId: pendingOperationId ?? excludeOperationId,
  });
  const queuedMessages = queueIndicatorState.queuedMessages;
  const delayedMessages = queueIndicatorState.delayedMessages;
  const isQueued = queueIndicatorState.isQueued;
  const isDelayedQueued = queueIndicatorState.isDelayedQueued;

  return {
    queueStatus,
    queuedMessages,
    delayedMessages,
    refreshQueueStatus,
    queueMutation,
    cancelMutation,
    reorderMutation,
    delayMutation,
    queueMessage,
    cancelQueue,
    beginEditQueue,
    cancelEditQueue,
    editingInput: activeEditingInput,
    moveQueue,
    delayQueue,
    isQueueLoading:
      queueMutation.isPending ||
      cancelMutation.isPending ||
      reorderMutation.isPending ||
      delayMutation.isPending,
    isQueueStatusPending: Boolean(sessionId) && isPending,
    isQueued,
    isDelayedQueued,
    queueIndicatorState,
  };
}
