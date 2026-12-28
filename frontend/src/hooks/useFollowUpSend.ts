import { useCallback, useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useQueryClient } from '@tanstack/react-query';
import { sessionsApi } from '@/lib/api';
import type {
  AgentSessionConfigOverride,
  ContentBlock,
  ExecutorProfileId,
} from 'shared/types';
import { sendAgentRuntimeTurn } from '@/features/agents/sendAgentRuntimeTurn';
import { conversationApi } from '@/features/conversation/conversationApi';
import { publishOptimisticConversationTurn } from '@/features/conversation/optimisticTurnEvents';
import {
  buildAgentPrompt,
  isSessionScopedSlashCommand,
} from '@/utils/promptMessage';
import {
  getSessionComposerFileRefs,
  getSessionComposerPluginActionInvocations,
  serializeSessionComposerBackendMessage,
} from '@/components/tasks/follow-up/sessionComposerStructuredTokens';
import { fileExtension, mimeForMediaExtension } from '@/utils/mediaAttachments';
import { normalizeProviderInstanceIdForApi } from '@/lib/providerInstancesApi';
import { recordLastSessionAgent } from '@/lib/lastSessionAgent';

function formatOptimisticFileRefLabel(ref: {
  path: string;
  startLine?: number;
  endLine?: number;
}): string {
  if (ref.startLine == null) return ref.path;
  return ref.endLine != null
    ? `${ref.path}:${ref.startLine}-${ref.endLine}`
    : `${ref.path}:${ref.startLine}`;
}

export function buildOptimisticUserTurnBlocks({
  displayText,
  images,
  fileRefs = [],
}: {
  displayText: string;
  images: string[];
  fileRefs?: Array<{ path: string; startLine?: number; endLine?: number }>;
}): ContentBlock[] {
  const blocks: ContentBlock[] = [];
  if (displayText.trim()) {
    blocks.push({ type: 'text', text: displayText });
  }
  const inlineFilePaths = new Set(
    getSessionComposerFileRefs(displayText).map((ref) => ref.path)
  );
  for (const ref of fileRefs) {
    if (!ref.path || inlineFilePaths.has(ref.path)) continue;
    const label = formatOptimisticFileRefLabel(ref);
    blocks.push({
      type: 'resource',
      uri: label,
      title: ref.path.split(/[\\/]/).pop() || ref.path,
    });
  }
  for (const uri of images) {
    const mime = mimeForMediaExtension(fileExtension(uri));
    blocks.push({
      type: 'image',
      data: '',
      mime_type: mime.startsWith('image/') ? mime : 'image/png',
      uri,
    });
  }
  return blocks;
}

type Args = {
  sessionId?: string;
  sessionExecutor?: string | null;
  continuationPolicy?: 'portable' | 'fresh';
  workspaceId?: string;
  isNewSessionMode?: boolean;
  newSessionName?: string;
  onSelectSession?: (sessionId: string) => void;
  onSessionCreated?: (session: {
    sessionId: string;
    workspaceId: string;
  }) => void;
  message: string;
  images?: string[];
  conflictMarkdown: string | null;
  reviewMarkdown: string;
  executorProfileId: ExecutorProfileId | null;
  /** Composer-selected, agent-advertised session mode applied to this turn. */
  modeOverride?: string | null;
  /** Pending agent-advertised config overrides (model / permission …) for this turn. */
  configOverrides?: AgentSessionConfigOverride[];
  providerInstanceId?: string | null;
  clearComments: () => void;
  onBeforeSend?: () => void;
  onSendFailure?: (message: string) => void;
  onAfterSendCleanup: () => void | Promise<void>;
  onPendingOperationIdChange?: (operationId: string | null) => void;
};

let optimisticTurnSequence = 0;

export function useFollowUpSend({
  sessionId,
  workspaceId,
  continuationPolicy,
  isNewSessionMode,
  newSessionName,
  onSelectSession,
  onSessionCreated,
  message,
  images = [],
  conflictMarkdown,
  reviewMarkdown,
  executorProfileId,
  modeOverride,
  configOverrides,
  providerInstanceId,
  clearComments,
  onBeforeSend,
  onSendFailure,
  onAfterSendCleanup,
  onPendingOperationIdChange,
}: Args) {
  const { t } = useTranslation(['app', 'common']);
  const queryClient = useQueryClient();
  const [isSendingFollowUp, setIsSendingFollowUp] = useState(false);
  const [followUpError, setFollowUpError] = useState<string | null>(null);
  // React state does not close the acceptance boundary synchronously. Keep the
  // boundary in a ref so rapid clicks or re-entrant callbacks cannot create two
  // durable inputs while session creation or submission is still pending.
  const isSendingRef = useRef(false);
  const operationIdRef = useRef<string | null>(null);
  const lastSubmittedMessageRef = useRef<string | null>(null);
  const operationTargetSessionIdRef = useRef<string | undefined>(undefined);
  const activeSessionIdRef = useRef(sessionId);
  activeSessionIdRef.current = sessionId;

  useEffect(() => {
    if (
      operationTargetSessionIdRef.current !== undefined &&
      sessionId === operationTargetSessionIdRef.current
    ) {
      return;
    }
    operationIdRef.current = null;
    lastSubmittedMessageRef.current = null;
    operationTargetSessionIdRef.current = undefined;
    setFollowUpError(null);
  }, [sessionId]);

  const sendFollowUp = useCallback(
    async (submittedMessage?: string) => {
      if (isSendingRef.current) return;
      if (!executorProfileId) return;

      const acceptedMessage = submittedMessage ?? message;
      const displayMessage = acceptedMessage.trim();
      const backendMessage =
        serializeSessionComposerBackendMessage(acceptedMessage).trim();
      const pluginActions =
        getSessionComposerPluginActionInvocations(acceptedMessage);
      const fileRefs = getSessionComposerFileRefs(acceptedMessage);
      const { prompt, isSlashCommand } = buildAgentPrompt(backendMessage, [
        conflictMarkdown,
        reviewMarkdown?.trim(),
      ]);
      const { prompt: displayPrompt } = buildAgentPrompt(displayMessage, [
        conflictMarkdown,
        reviewMarkdown?.trim(),
      ]);

      if (!prompt && images.length === 0 && fileRefs.length === 0) return;

      isSendingRef.current = true;
      const initialSessionId = sessionId;
      const shouldCreateNewSession = isNewSessionMode || !initialSessionId;
      const abandonedOperationId =
        lastSubmittedMessageRef.current !== acceptedMessage
          ? operationIdRef.current
          : null;
      if (abandonedOperationId) {
        operationIdRef.current = null;
      }
      lastSubmittedMessageRef.current = acceptedMessage;
      operationIdRef.current ??= crypto.randomUUID();
      const operationId = operationIdRef.current;
      let targetSessionId = initialSessionId;
      let targetWorkspaceId = workspaceId;
      operationTargetSessionIdRef.current = targetSessionId;
      onPendingOperationIdChange?.(operationId);
      let turnAccepted = false;
      let publishedOptimisticTurnId: string | null = null;
      const clearOptimisticTurn = () => {
        if (!publishedOptimisticTurnId || !targetSessionId) return;
        const turnIdToRemove = publishedOptimisticTurnId;
        publishedOptimisticTurnId = null;
        publishOptimisticConversationTurn({
          type: 'remove',
          conversationId: targetSessionId,
          turnId: turnIdToRemove,
        });
      };
      const publishOptimisticTurn = (conversationId: string): string => {
        if (publishedOptimisticTurnId) return publishedOptimisticTurnId;
        const nextTurnId = `optimistic-${Date.now()}-${optimisticTurnSequence++}`;
        publishedOptimisticTurnId = nextTurnId;
        publishOptimisticConversationTurn({
          type: 'add',
          conversationId,
          turn: {
            id: nextTurnId,
            role: 'user',
            blocks: buildOptimisticUserTurnBlocks({
              displayText: displayPrompt,
              images,
              fileRefs,
            }),
            timestamp: new Date().toISOString(),
          },
        });
        return nextTurnId;
      };
      try {
        if (shouldCreateNewSession && isSessionScopedSlashCommand(prompt)) {
          throw new Error(t('followUpSend.sessionScopedSlashCommandError'));
        }
        if (!targetWorkspaceId) {
          throw new Error('No workspace available for ACP agent turn');
        }

        onBeforeSend?.();
        setIsSendingFollowUp(true);
        setFollowUpError(null);

        if (shouldCreateNewSession) {
          const normalizedInstanceId =
            normalizeProviderInstanceIdForApi(providerInstanceId);
          const session = await sessionsApi.create({
            workspace_id: targetWorkspaceId,
            executor: executorProfileId.executor,
            ...(normalizedInstanceId
              ? { provider_instance_id: normalizedInstanceId }
              : {}),
            name: newSessionName?.trim() ? newSessionName.trim() : null,
            initial_prompt: displayPrompt,
          });
          recordLastSessionAgent(
            executorProfileId.executor ?? session.executor
          );

          targetSessionId = session.id;
          targetWorkspaceId = session.workspace_id;
          operationTargetSessionIdRef.current = session.id;
          if (targetSessionId && targetWorkspaceId) {
            // Buffer the optimistic user turn before selecting/announcing the
            // newly created session so ConversationTimeline receives it before
            // load_start instead of flashing the empty loading skeleton.
            publishOptimisticTurn(targetSessionId);
          }
          if (activeSessionIdRef.current === initialSessionId) {
            activeSessionIdRef.current = session.id;
            onSelectSession?.(session.id);
          }
          onSessionCreated?.({
            sessionId: session.id,
            workspaceId: session.workspace_id,
          });

          queryClient.invalidateQueries({
            queryKey: ['workspaceSessions', workspaceId],
          });
        }

        if (!targetSessionId) {
          throw new Error('No target session available for follow-up');
        }
        if (!targetWorkspaceId) {
          throw new Error('No workspace available for ACP agent turn');
        }

        if (abandonedOperationId && !shouldCreateNewSession) {
          const leftoverInputs = await conversationApi
            .listInputs(targetSessionId)
            .catch(() => []);
          for (const input of leftoverInputs) {
            if (
              input.status === 'queued' &&
              input.operationId === abandonedOperationId
            ) {
              await conversationApi.cancelInput({
                conversationId: targetSessionId,
                inputId: input.id,
                expectedRevision: Number(input.revision),
              });
            }
          }
        }

        publishOptimisticTurn(targetSessionId);
        try {
          const submission = await sendAgentRuntimeTurn({
            workspaceId: targetWorkspaceId,
            sessionId: targetSessionId,
            executorProfileId,
            continuationPolicy,
            text: prompt,
            displayText: displayPrompt,
            images,
            modeOverride,
            configOverrides,
            providerInstanceId,
            workflowRefs: pluginActions.map((action) => ({
              pluginId: action.pluginId,
              workflowId: action.actionId,
            })),
            fileRefs,
            operationId,
          });
          if (
            submission &&
            typeof submission === 'object' &&
            ('turn' in submission || 'input' in submission) &&
            submission.turn == null
          ) {
            clearOptimisticTurn();
            void queryClient.invalidateQueries({
              queryKey: ['conversation-inputs', targetSessionId],
            });
          }
          turnAccepted = true;
          if (operationIdRef.current === operationId) {
            operationIdRef.current = null;
            lastSubmittedMessageRef.current = null;
            operationTargetSessionIdRef.current = undefined;
          }
        } catch (error) {
          clearOptimisticTurn();
          const acceptedInput = (
            await conversationApi.listInputs(targetSessionId).catch(() => [])
          ).find(
            (input) =>
              input.operationId === operationId &&
              ['queued', 'claimed', 'dispatched'].includes(input.status)
          );
          if (acceptedInput) {
            turnAccepted = true;
            if (operationIdRef.current === operationId) {
              operationIdRef.current = null;
              lastSubmittedMessageRef.current = null;
              operationTargetSessionIdRef.current = undefined;
            }
            if (activeSessionIdRef.current === targetSessionId) {
              if (!isSlashCommand) {
                clearComments();
              }
              await onAfterSendCleanup();
            }
            return;
          }
          throw error;
        }
        await queryClient.invalidateQueries({
          queryKey: ['workspaceSessions', targetWorkspaceId],
        });
        if (activeSessionIdRef.current === targetSessionId) {
          if (!isSlashCommand) {
            clearComments();
          }
          await onAfterSendCleanup();
        }
      } catch (error: unknown) {
        if (!turnAccepted) {
          clearOptimisticTurn();
        }
        if (activeSessionIdRef.current === targetSessionId) {
          if (!turnAccepted) onSendFailure?.(acceptedMessage);
          const err = error as { message?: string };
          setFollowUpError(
            t('followUpSend.startFailed', {
              error: err.message ?? t('followUpSend.unknownError'),
            })
          );
        }
      } finally {
        isSendingRef.current = false;
        setIsSendingFollowUp(false);
        onPendingOperationIdChange?.(null);
      }
    },
    [
      t,
      queryClient,
      sessionId,
      workspaceId,
      continuationPolicy,
      isNewSessionMode,
      newSessionName,
      onSelectSession,
      onSessionCreated,
      message,
      images,
      conflictMarkdown,
      reviewMarkdown,
      executorProfileId,
      modeOverride,
      configOverrides,
      providerInstanceId,
      clearComments,
      onBeforeSend,
      onSendFailure,
      onAfterSendCleanup,
      onPendingOperationIdChange,
    ]
  );

  const onSendFollowUp = useCallback(() => sendFollowUp(), [sendFollowUp]);
  const onSubmitFollowUp = useCallback(
    (submittedMessage: string) => sendFollowUp(submittedMessage),
    [sendFollowUp]
  );

  return {
    isSendingFollowUp,
    followUpError,
    setFollowUpError,
    onSendFollowUp,
    onSubmitFollowUp,
  } as const;
}
