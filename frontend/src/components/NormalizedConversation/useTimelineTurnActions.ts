import { useCallback, useRef, type MouseEvent as ReactMouseEvent } from 'react';
import type { QueryClient } from '@tanstack/react-query';
import type { TFunction } from 'i18next';
import {
  buildConversationResourceMenuItems,
  type ConversationResourceTarget,
} from '@/components/NormalizedConversation/conversationResourceContextMenu';
import type { ProductContextMenuItem } from '@/components/context-menu/contextMenuTypes';
import { desktopApi } from '@/lib/api/misc';
import { openInSystemBrowser } from '@/hooks/useOpenLink';
import { writeClipboardViaBridge } from '@/vscode/bridge';
import type {
  AgentKind,
  AgentSessionConfigOption,
  ConversationFileChange,
  ExecutorProfileId,
  MessageTurn,
} from 'shared/types';
import type { WorkspaceWithSession } from '@/types/attempt';
import { agentsApi } from '@/features/agents/api';
import { conversationApi } from '@/features/conversation/conversationApi';
import {
  beginPendingForkHandoff,
  endPendingForkHandoff,
} from '@/features/conversation/pendingForkStore';
import { sendAgentRuntimeTurn } from '@/features/agents/sendAgentRuntimeTurn';
import {
  ConfirmDialog,
  ResendCheckpointDialog,
  shouldConfirmResendCheckpoint,
  type RollbackSafetyReport,
} from '@/components/dialogs';
import { loadResendCheckpointPreview } from '@/components/logs/resendCheckpointPreview';
import { getErrorMessage } from '@/lib/modals';
import { toast } from '@/components/ui/toast';
import type {
  ConversationSessionModesState,
  ConversationTimelineTurn,
} from '@/features/conversation/conversationStore';
import { resolveResendExecutorProfile } from '@/contexts/ActiveExecutorProfileContext';
import {
  buildResendTurnPayload,
  dimoTurnIdFromTimelineRowId,
} from './timelineMemoHelpers';

export interface UseTimelineTurnActionsParams {
  attempt: WorkspaceWithSession;
  sessionId: string | null;
  timeline: readonly ConversationTimelineTurn[];
  userOrdinalByTurnId: Map<string, number>;
  conversationSessionModes: ConversationSessionModesState;
  conversationSessionConfigOptions: AgentSessionConfigOption[];
  conversationResetAndReload: () => Promise<void>;
  getActiveExecutorProfile: () => ExecutorProfileId | null;
  open: (menu: {
    x: number;
    y: number;
    items: ProductContextMenuItem[];
  }) => void;
  panelActions: {
    openWebPreview: (href: string) => void;
    openDirectoryExplorer: (path: string, opts?: { title?: string }) => void;
    openFilePreview: (
      path: string,
      opts?: { displayPath?: string; title?: string }
    ) => void;
    openSessionTab: (opts: {
      sessionId: string;
      workspaceId: string;
      agentId: string;
      activate?: boolean;
    }) => void;
  } | null;
  kanbanSessions: {
    placeForkedChild: (
      child: { sessionId: string; workspaceId: string },
      parentSessionId: string
    ) => void;
  } | null;
  queryClient: QueryClient | null | undefined;
  t: TFunction;
}

export function useTimelineTurnActions({
  attempt,
  sessionId,
  timeline,
  userOrdinalByTurnId,
  conversationSessionModes,
  conversationSessionConfigOptions,
  conversationResetAndReload,
  getActiveExecutorProfile,
  open,
  panelActions,
  kanbanSessions,
  queryClient,
  t,
}: UseTimelineTurnActionsParams) {
  const openResourceContextMenu = useCallback(
    (event: ReactMouseEvent, resource: ConversationResourceTarget) => {
      event.preventDefault();
      event.stopPropagation();
      open({
        x: event.clientX,
        y: event.clientY,
        items: buildConversationResourceMenuItems(
          resource,
          {
            copyRelativePath: t('common:contextMenu.copyRelativePath'),
            copyAbsolutePath: t('common:contextMenu.copyAbsolutePath'),
            openInNewTab: t('common:contextMenu.openInNewTab'),
            openInFolder: t('common:contextMenu.openInFolder'),
            openInDefaultBrowser: t('common:contextMenu.openInDefaultBrowser'),
          },
          {
            onCopy: (text) => {
              void writeClipboardViaBridge(text);
            },
            onOpenInNewTab: (target) => {
              if (target.kind === 'web') {
                if (panelActions) {
                  panelActions.openWebPreview(target.href);
                } else {
                  void openInSystemBrowser(target.href);
                }
                return;
              }
              if (target.kind === 'folder') {
                panelActions?.openDirectoryExplorer(target.absolutePath, {
                  title: target.relativePath,
                });
                return;
              }
              panelActions?.openFilePreview(target.absolutePath, {
                displayPath: target.relativePath,
                title: target.relativePath,
              });
            },
            onOpenInFolder: (target) => {
              void desktopApi
                .revealInFileManager(target.absolutePath)
                .catch((error) => {
                  console.error(
                    'Failed to reveal path in file manager:',
                    error
                  );
                });
            },
            onOpenInDefaultBrowser: (target) => {
              void openInSystemBrowser(target.href);
            },
          }
        ),
      });
    },
    [open, panelActions, t]
  );

  const timelineRef = useRef(timeline);
  timelineRef.current = timeline;

  const handleForkFromTurn = useCallback(
    async (turnId?: string, targetAgentId?: string) => {
      if (!sessionId) return;
      const currentTimeline = timelineRef.current;
      const fromAgent =
        attempt.session?.agent_id ??
        attempt.session?.executor ??
        targetAgentId ??
        'claude_code';
      const toAgent = targetAgentId ?? fromAgent;
      const turnModel = turnId
        ? currentTimeline.find(
            (r) =>
              r.turn.role === 'assistant' &&
              dimoTurnIdFromTimelineRowId(r.turn.id) === turnId
          )?.turn.model
        : null;
      const fallbackModel = currentTimeline.reduce<string | null>(
        (acc, r) =>
          r.turn.role === 'assistant' && r.turn.model ? r.turn.model : acc,
        null
      );
      const pendingId = beginPendingForkHandoff({
        sessionId,
        afterTurnId: turnId ?? null,
        fromAgent,
        toAgent,
        fromModelLabel: turnModel ?? fallbackModel,
      });
      try {
        const result = await conversationApi.fork(
          sessionId,
          turnId,
          targetAgentId
        );
        if (result.continuity === 'history_only') {
          toast.warning(
            t('tasks:hubListItem.forkHistoryOnly', {
              reason: result.continuityNote,
            })
          );
        }
        void queryClient?.invalidateQueries({
          queryKey: ['workspaceSessions', attempt.id],
        });
        kanbanSessions?.placeForkedChild(
          { sessionId: result.conversationId, workspaceId: attempt.id },
          sessionId
        );
        panelActions?.openSessionTab({
          sessionId: result.conversationId,
          workspaceId: attempt.id,
          agentId: toAgent,
          activate: true,
        });
      } catch (error) {
        toast.error(
          t('tasks:hubListItem.forkFailed', { error: getErrorMessage(error) })
        );
      } finally {
        endPendingForkHandoff(pendingId);
      }
    },
    [
      attempt.id,
      attempt.session?.agent_id,
      attempt.session?.executor,
      kanbanSessions,
      panelActions,
      queryClient,
      sessionId,
      t,
    ]
  );

  const userOrdinalByTurnIdRef = useRef(userOrdinalByTurnId);
  userOrdinalByTurnIdRef.current = userOrdinalByTurnId;

  const handleUndoTurnChanges = useCallback(
    async (turnId: string) => {
      const session = attempt.session;
      const ordinal = userOrdinalByTurnIdRef.current.get(turnId);
      if (!session || ordinal === undefined) return;

      let previewFiles: ConversationFileChange[] = [];
      try {
        const preview = await loadResendCheckpointPreview(() =>
          conversationApi.previewCheckpointFileChanges({
            conversationId: session.id,
            ordinal,
          })
        );
        previewFiles = preview.files;
      } catch {
        // Fall back to standard confirmation dialog when preview is unavailable.
      }

      let safetyReport: RollbackSafetyReport | undefined;
      if (typeof conversationApi.checkRollbackSafety === 'function') {
        try {
          safetyReport = await conversationApi.checkRollbackSafety({
            conversationId: session.id,
            ordinal,
          });
        } catch (error) {
          console.warn('rollback safety check unavailable', error);
        }
      }

      const distinctRepoIds = new Set(
        previewFiles.map((file) => file.repo_id).filter(Boolean)
      );
      let selectedRepoIds: string[] | undefined;

      if (distinctRepoIds.size > 1 || safetyReport?.status === 'unsafe') {
        const choice = await ResendCheckpointDialog.show({
          title: t('timeline.undoTurnTitle'),
          files: previewFiles,
          safetyReport,
          mode: 'undo',
          onRestoreRepoIds: (repoIds) => {
            if (repoIds.length < distinctRepoIds.size) {
              selectedRepoIds = repoIds;
            }
          },
        });
        if (choice !== 'restore') return;
      } else {
        const choice = await ConfirmDialog.show({
          title: t('conversation:turnFileChanges.undoConfirmTitle'),
          message: t('conversation:turnFileChanges.undoConfirmMessage'),
          confirmText: t('conversation:turnFileChanges.undoConfirm'),
          cancelText: t('common:cancel'),
          variant: 'destructive',
        });
        if (choice !== 'confirmed') return;
      }

      try {
        if (selectedRepoIds) {
          await agentsApi.resetToCheckpoint(
            session.id,
            ordinal,
            true,
            true,
            selectedRepoIds
          );
        } else {
          await agentsApi.resetToCheckpoint(session.id, ordinal, true, true);
        }
      } catch (error) {
        toast.error(getErrorMessage(error));
      }
    },
    [attempt.session, t]
  );

  const handleRetry = useCallback(
    async (
      turn: MessageTurn,
      ordinal: number,
      replacementText?: string
    ): Promise<boolean> => {
      const session = attempt.session;
      if (!session?.executor) return false;
      const resendPayload = buildResendTurnPayload({
        turn,
        replacementText,
        sessionModes: conversationSessionModes,
        sessionConfigOptions: conversationSessionConfigOptions,
      });
      if (!resendPayload) return false;

      let rollbackFiles: ConversationFileChange[] = [];
      let previewUnavailable = false;
      try {
        const preview = await loadResendCheckpointPreview(() =>
          conversationApi.previewCheckpointFileChanges({
            conversationId: session.id,
            ordinal,
          })
        );
        rollbackFiles = preview.files;
        previewUnavailable = preview.previewUnavailable;
      } catch (error) {
        previewUnavailable = true;
        console.warn('checkpoint preview unavailable', error);
      }

      let safetyReport: RollbackSafetyReport | undefined;
      if (typeof conversationApi.checkRollbackSafety === 'function') {
        try {
          safetyReport = await conversationApi.checkRollbackSafety({
            conversationId: session.id,
            ordinal,
          });
        } catch (error) {
          console.warn('rollback safety check unavailable', error);
        }
      }

      let restoreFiles = false;
      let selectedRepoIds: string[] | undefined;
      if (
        shouldConfirmResendCheckpoint({
          files: rollbackFiles,
          previewUnavailable,
          safetyReport,
        })
      ) {
        const distinctRepoIds = new Set(
          rollbackFiles.map((file) => file.repo_id).filter(Boolean)
        );
        const choice = await ResendCheckpointDialog.show({
          title: t('timeline.resendMessageTitle'),
          files: rollbackFiles,
          previewUnavailable,
          safetyReport,
          onRestoreRepoIds: (repoIds) => {
            if (
              distinctRepoIds.size > 1 &&
              repoIds.length < distinctRepoIds.size
            ) {
              selectedRepoIds = repoIds;
            }
          },
        });
        if (choice === 'dismissed') return false;
        restoreFiles = choice === 'restore';
      }

      try {
        if (restoreFiles) {
          if (selectedRepoIds) {
            await agentsApi.resetToCheckpoint(
              session.id,
              ordinal,
              true,
              true,
              selectedRepoIds
            );
          } else {
            await agentsApi.resetToCheckpoint(session.id, ordinal, true, true);
          }
        }

        await conversationApi.truncateToTurn({
          conversationId: session.id,
          ordinal,
        });
        await conversationResetAndReload();

        await sendAgentRuntimeTurn({
          workspaceId: attempt.id,
          sessionId: session.id,
          executorProfileId: resolveResendExecutorProfile(
            getActiveExecutorProfile(),
            session.executor as AgentKind
          ),
          ...(ordinal > 0 ? { continuationPolicy: 'portable' as const } : {}),
          ...resendPayload,
        });
        return true;
      } catch (error) {
        toast.error(getErrorMessage(error));
        return false;
      }
    },
    [
      attempt.id,
      attempt.session,
      conversationResetAndReload,
      conversationSessionConfigOptions,
      conversationSessionModes,
      getActiveExecutorProfile,
      t,
    ]
  );

  return {
    openResourceContextMenu,
    handleForkFromTurn,
    handleUndoTurnChanges,
    handleRetry,
  };
}
