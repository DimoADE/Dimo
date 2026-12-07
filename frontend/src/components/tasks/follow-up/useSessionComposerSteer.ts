import { useCallback, useRef, useState } from 'react';
import type { TFunction } from 'i18next';
import type {
  AgentSessionConfigOverride,
  ExecutorProfileId,
} from 'shared/types';
import { toast } from '@/components/ui/toast';
import { conversationApi } from '@/features/conversation/conversationApi';
import type { QueuedMessage } from './sessionComposerQueue';
import {
  executeComposerSteer,
  getQueueSteerChannel,
  resolveQueuePromoteSteeringTarget,
  type ComposerSteeringTarget,
} from './sessionComposerSteering';
import { getSessionComposerFileRefs } from './sessionComposerStructuredTokens';
import { buildQueuedFollowUp } from './sessionComposerSubmit';

export function useSessionComposerSteer({
  sessionId,
  conversationTurnInFlight,
  isComposerExecutionRunning,
  steeringTarget,
  conversationDeliveryChannel,
  liveFeedbackOn,
  conflictResolutionInstructions,
  reviewMarkdown,
  attachedImagePaths,
  effectiveExecutorProfile,
  selectedMode,
  pendingConfigOverrides,
  clearStopping,
  cancelDebouncedSave,
  saveToScratch,
  queueMessage,
  cancelQueue,
  refreshQueueStatus,
  onAfterCleanup,
  onSubmitFollowUp,
  onRestoreDraft,
  setFollowUpError,
  t,
}: {
  sessionId: string | undefined;
  conversationTurnInFlight: boolean;
  isComposerExecutionRunning: boolean;
  steeringTarget: ComposerSteeringTarget | null;
  conversationDeliveryChannel: 'native' | 'pull' | 'none' | null | undefined;
  liveFeedbackOn: boolean;
  conflictResolutionInstructions: string | null | undefined;
  reviewMarkdown: string | null | undefined;
  attachedImagePaths: string[];
  effectiveExecutorProfile: ExecutorProfileId | null;
  selectedMode: string | null;
  pendingConfigOverrides: AgentSessionConfigOverride[];
  clearStopping: () => void;
  cancelDebouncedSave: () => void;
  saveToScratch: (
    message: string,
    executorProfileId: ExecutorProfileId | null,
    images?: string[]
  ) => Promise<void> | void;
  queueMessage: (
    message: string,
    executorProfileId: ExecutorProfileId,
    images?: string[],
    pluginActions?: { pluginId: string; actionId: string }[],
    agentMessage?: string
  ) => Promise<void> | void;
  cancelQueue: (message?: QueuedMessage) => Promise<void>;
  refreshQueueStatus: () => Promise<unknown>;
  onAfterCleanup: () => void | Promise<void>;
  onSubmitFollowUp: (message: string) => void;
  onRestoreDraft: (draftMessage: string, imagePaths: string[]) => void;
  setFollowUpError: (error: string | null) => void;
  t: TFunction;
}) {
  const [isSteering, setIsSteering] = useState(false);
  const isSteeringRef = useRef(false);

  const queueSteerChannel = getQueueSteerChannel({
    isTurnInFlight: conversationTurnInFlight,
    steeringSupported: steeringTarget?.mode === 'native',
    currentTurnId: steeringTarget?.turnId ?? null,
    deliveryChannel: conversationDeliveryChannel,
    sessionEnhanceFeedbackOn: Boolean(liveFeedbackOn),
  });

  const handleSteerQueuedMessage = useCallback(
    async (queuedMessage: QueuedMessage) => {
      if (
        isSteeringRef.current ||
        !sessionId ||
        queuedMessage.status !== 'queued'
      ) {
        return;
      }
      const { agentMessage, message: displayMsg } = queuedMessage.data;
      const followUp = {
        message: agentMessage ?? displayMsg,
        ...(agentMessage !== undefined && agentMessage !== displayMsg
          ? { displayText: displayMsg }
          : {}),
        images: queuedMessage.data.images,
        pluginActions: queuedMessage.data.pluginActions,
        fileRefs: queuedMessage.data.fileRefs,
        modeOverride: queuedMessage.data.modeOverride,
        configOverrides: queuedMessage.data.configOverrides,
      };
      const promoteTarget = resolveQueuePromoteSteeringTarget({
        queueSteerChannel,
        steeringTarget,
        followUp,
      });
      isSteeringRef.current = true;
      setIsSteering(true);
      try {
        await executeComposerSteer({
          sessionId,
          previousDraft: queuedMessage.data.message,
          followUp,
          steeringTarget: promoteTarget,
          promotedInputId: queuedMessage.id,
          expectedRevision: Number(queuedMessage.revision),
          allowInterruptRestart: promoteTarget?.mode === 'interrupt_restart',
          steer: (args) => conversationApi.steer(args),
          submitFeedback: (args) => conversationApi.submitFeedback(args),
          onAfterSuccess: async (meta) => {
            if (meta?.consumedPromotedInputAtomically) {
              await refreshQueueStatus();
            } else {
              await cancelQueue(queuedMessage);
            }
          },
          onRestoreDraft: () => undefined,
          onError: setFollowUpError,
          onToastError: (message) => toast.error(message),
          messages: {
            pluginBlocked: t('tasks:composer.steerPluginBlocked'),
            imagesBlocked: t('tasks:composer.steerImagesBlocked'),
            turnEnded: t('tasks:composer.steerTurnEnded'),
            unknown: t('tasks:composer.steerUnknown'),
            rejected: t('tasks:composer.steerRejected'),
          },
        });
      } finally {
        isSteeringRef.current = false;
        setIsSteering(false);
      }
    },
    [
      cancelQueue,
      queueSteerChannel,
      refreshQueueStatus,
      sessionId,
      setFollowUpError,
      steeringTarget,
      t,
    ]
  );

  const handleSteerComposerSubmit = useCallback(
    async (submittedMessage: string) => {
      if (isSteeringRef.current) return;
      const capturedImages = [...attachedImagePaths];
      const queuedFollowUp = buildQueuedFollowUp({
        message: submittedMessage,
        conflictMarkdown: conflictResolutionInstructions,
        reviewMarkdown,
        images: capturedImages,
        executorProfile: effectiveExecutorProfile,
      });
      if (!queuedFollowUp) return;

      const followUp = {
        message: queuedFollowUp.message,
        ...(queuedFollowUp.displayMessage !== queuedFollowUp.message
          ? { displayText: queuedFollowUp.displayMessage }
          : {}),
        images: queuedFollowUp.images,
        pluginActions: queuedFollowUp.pluginActions,
        fileRefs: getSessionComposerFileRefs(queuedFollowUp.displayMessage),
        modeOverride: selectedMode,
        configOverrides: pendingConfigOverrides,
      };
      const directTarget = resolveQueuePromoteSteeringTarget({
        queueSteerChannel,
        steeringTarget,
        followUp,
      });

      if (!sessionId || (!directTarget && queueSteerChannel !== 'pull')) {
        if (!isComposerExecutionRunning) {
          onSubmitFollowUp(submittedMessage);
          return;
        }
        isSteeringRef.current = true;
        setIsSteering(true);
        clearStopping();
        cancelDebouncedSave();
        setFollowUpError(null);
        try {
          await queueMessage(
            queuedFollowUp.displayMessage,
            queuedFollowUp.executorProfile,
            queuedFollowUp.images,
            queuedFollowUp.pluginActions,
            queuedFollowUp.message
          );
          try {
            await saveToScratch('', effectiveExecutorProfile, []);
          } catch {
            // Queue already accepted the message.
          }
          await onAfterCleanup();
        } catch (error) {
          onRestoreDraft(submittedMessage, capturedImages);
          setFollowUpError(
            error instanceof Error ? error.message : String(error)
          );
        } finally {
          isSteeringRef.current = false;
          setIsSteering(false);
        }
        return;
      }

      isSteeringRef.current = true;
      setIsSteering(true);
      clearStopping();
      cancelDebouncedSave();
      try {
        await executeComposerSteer({
          sessionId,
          previousDraft: submittedMessage,
          followUp,
          steeringTarget: directTarget,
          allowInterruptRestart: directTarget?.mode === 'interrupt_restart',
          steer: (args) => conversationApi.steer(args),
          submitFeedback: (args) => conversationApi.submitFeedback(args),
          onAfterSuccess: async () => {
            try {
              await saveToScratch('', effectiveExecutorProfile, []);
            } catch {
              // Steer already accepted the message.
            }
            await onAfterCleanup();
          },
          onTurnEnded: async () => {
            onSubmitFollowUp(submittedMessage);
          },
          onRestoreDraft: (draft) => onRestoreDraft(draft, capturedImages),
          onError: setFollowUpError,
          onToastError: (message) => toast.error(message),
          messages: {
            pluginBlocked: t('tasks:composer.steerPluginBlocked'),
            imagesBlocked: t('tasks:composer.steerImagesBlocked'),
            turnEnded: t('tasks:composer.steerTurnEnded'),
            unknown: t('tasks:composer.steerUnknown'),
            rejected: t('tasks:composer.steerRejected'),
          },
        });
      } finally {
        isSteeringRef.current = false;
        setIsSteering(false);
      }
    },
    [
      attachedImagePaths,
      cancelDebouncedSave,
      clearStopping,
      conflictResolutionInstructions,
      effectiveExecutorProfile,
      isComposerExecutionRunning,
      onAfterCleanup,
      onRestoreDraft,
      onSubmitFollowUp,
      pendingConfigOverrides,
      queueMessage,
      queueSteerChannel,
      reviewMarkdown,
      saveToScratch,
      selectedMode,
      sessionId,
      setFollowUpError,
      steeringTarget,
      t,
    ]
  );

  return {
    isSteering,
    queueSteerChannel,
    handleSteerQueuedMessage,
    handleSteerComposerSubmit,
  };
}
