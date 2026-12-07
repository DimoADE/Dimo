import { TooltipProvider } from '@/components/ui/tooltip';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import type { AgentKind } from 'shared/types';
import { useBranchStatus } from '@/hooks';
import { useAttemptExecution } from '@/hooks/useAttemptExecution';
import { cn } from '@/lib/utils';
import {
  useReviewOptional,
  type ReviewComment,
} from '@/contexts/ReviewProvider';
import { useEntriesMeta } from '@/contexts/EntriesContext';
import { useConversationStatus } from '@/contexts/ConversationStatusContext';
import { useHotkeysContext } from 'react-hotkeys-hook';
import { useUserSystem } from '@/components/ConfigProvider';
import { FollowUpConflictSection } from '@/components/tasks/follow-up/FollowUpConflictSection';
import { useRetryUi } from '@/contexts/RetryUiContext';
import { useActiveExecutorProfile } from '@/contexts/ActiveExecutorProfileContext';
import { useFollowUpSend } from '@/hooks/useFollowUpSend';
import { toast } from '@/components/ui/toast';
import { conversationApi } from '@/features/conversation/conversationApi';
import {
  clearConversationPromptSuggestion,
  getConversationActiveBinding,
  getConversationAsyncTasks,
  getConversationControlsAgentId,
  getConversationHandoffPending,
  getConversationPersona,
  getConversationPromptSuggestion,
  getConversationSessionGoal,
} from '@/features/conversation/conversationTimelineRegistry';
import { useConversationTimelineSelector } from '@/features/conversation/useConversationTimeline';
import { normalizeAgentIdentity } from '@/features/conversation/conversationStore';
import { projectsApi, sessionsApi } from '@/lib/api';
import { listenToConversationEvents } from '@/features/conversation/events';

import type { Session, Workspace } from 'shared/types';
import { buildPromptEnhancementContext } from '@/lib/promptEnhancement';
import type { UseWorkspaceSessionsResult } from '@/hooks/useWorkspaceSessions';
import { useOptionalWorktree } from '@/contexts/WorktreeContext';
import { useParams } from 'react-router-dom';

import { ReviewCommentsPreview } from './follow-up/ReviewCommentsPreview';
import {
  ComposerTabDock,
  splitConversationStatusNotices,
} from './follow-up/ComposerTabDock';
import { ComposerContextFooter } from './follow-up/ComposerContextFooter';
import {
  resolveAdditionalDirectoriesSupported,
  SESSION_EXTRA_DIRECTORIES_QUERY_KEY,
} from './follow-up/SessionLinkedDirectoriesPopover';
import { useComposerWorkspaceContext } from './follow-up/useComposerWorkspaceContext';
import { useComposerWorkspaceSwitcher } from './follow-up/useComposerWorkspaceSwitcher';
import { ActionBar } from './follow-up/ActionBar';
import { useComposerContextUsage } from './follow-up/composerContextUsage';
import { useComposerEngineHandoff } from './follow-up/ComposerEngineHandoffControl';
import type { SessionProviderInstanceConfig } from './follow-up/SessionSettingsSummary';
import { useComposerProviderInstances } from './follow-up/useComposerProviderInstances';
import { useComposerSessionControlsQuery } from './follow-up/useComposerSessionControlsQuery';
import {
  LOCAL_PROVIDER_INSTANCE_ID,
  normalizeProviderInstanceIdForApi,
} from '@/lib/providerInstancesApi';
import { canonicalSessionAgentId } from '@/lib/sessionQueryCache';
import { useNewSessionDefaultExecutorProfile } from '@/lib/lastSessionAgent';
import { ConversationStatusDock } from './follow-up/ConversationStatusDock';
import { AgentQuestionCard } from './follow-up/AgentQuestionCard';
import {
  PermissionRequestStack,
  type PermissionLinkAndAllowParams,
} from '@/components/NormalizedConversation/conversation/PermissionRequestCard';
import { RateLimitRecoveryBanner } from '@/components/NormalizedConversation/RateLimitRecoveryBanner';
import { sanitizeDependentConfigValues } from './follow-up/SessionConfigOptionSelectors';
import {
  SessionComposerAttachmentDrawer,
  SessionComposerInput,
} from './follow-up/SessionComposerInput';
import { SessionComposerFrame } from './follow-up/SessionComposerFrame';
import { AgentMentionProvider } from './follow-up/AgentMention';
import { LiveFeedbackNotes } from './follow-up/LiveFeedbackBar';
import { getDefaultExecutorProfile } from './follow-up/sessionComposerDraft';
import {
  clearComposerImageAttachments,
  imageAttachmentFromPath,
  revokeComposerImagePreviewUrl,
  type SessionComposerImageAttachment,
} from './follow-up/sessionComposerImages';
import { getSummaryRepoId } from './follow-up/sessionComposerGitSummary';
import {
  buildComposerConflictInstructions,
  getConflictActionState,
  getComposerRepoWithConflicts,
} from './follow-up/sessionComposerConflicts';
import {
  getComposerSessionId,
  getComposerScratchTargetId,
  getComposerWorkspaceId,
} from './follow-up/sessionComposerSession';
import {
  canEditFollowUp as getCanEditFollowUp,
  canSendFollowUp as getCanSendFollowUp,
  canTypeFollowUp as getCanTypeFollowUp,
  getBeforeSendCleanup,
  isComposerExecutionActive,
  restoreComposerAttachmentsAfterSendFailure,
} from './follow-up/sessionComposerSubmit';
import { useSessionComposerSteer } from './follow-up/useSessionComposerSteer';
import { canEnhancePrompt as getCanEnhancePrompt } from './follow-up/sessionComposerPromptEnhancement';
import { useSessionComposerPromptEnhancement } from './follow-up/useSessionComposerPromptEnhancement';
import { useSessionComposerContextCompact } from './follow-up/useSessionComposerContextCompact';
import { useSessionComposerQueue } from './follow-up/useSessionComposerQueue';
import { useSessionComposerImageUpload } from './follow-up/useSessionComposerImageUpload';
import { useSessionComposerSessionCallbacks } from './follow-up/useSessionComposerSessionCallbacks';
import { useSessionComposerAttemptRefresh } from './follow-up/useSessionComposerAttemptRefresh';
import { useSessionComposerDraftScratch } from './follow-up/useSessionComposerDraftScratch';
import { useSessionComposerExecutorProfileHydration } from './follow-up/useSessionComposerExecutorProfileHydration';
import { useSessionComposerDraftHydration } from './follow-up/useSessionComposerDraftHydration';
import { useSessionComposerHotkeys } from './follow-up/useSessionComposerHotkeys';
import { useSessionComposerEditorChange } from './follow-up/useSessionComposerEditorChange';
import { useSessionComposerPreviewElementInsertion } from './follow-up/useSessionComposerPreviewElementInsertion';
import { useSessionComposerSubmitActions } from './follow-up/useSessionComposerSubmitActions';
import { useSessionComposerImageRemoval } from './follow-up/useSessionComposerImageRemoval';
import { useSessionComposerFocus } from './follow-up/useSessionComposerFocus';
import type { QueuedMessage } from './follow-up/sessionComposerQueue';
import {
  useSessionComposerControlSync,
  useSessionComposerLocalState,
  useSessionComposerPendingControls,
  useSessionComposerProfileSelection,
} from './follow-up/useSessionComposerLocalState';
import { codexGoalStateFromSessionGoal } from '@/lib/codexGoalState';
import { requestConversationScrollToGoal } from '@/lib/conversationScroll';
import { configuredBackendTransport } from '@/lib/backendTransport';
import { createPluginControlApi } from '@/lib/api/plugins';
import { useConversationAvailableCommands } from '@/features/conversation/useConversationAvailableCommands';
import { conversationThreadMaxWidthClass } from '@/components/NormalizedConversation/ConversationTimeline';
import { useLayoutStore } from '@/stores/useLayoutStore';

const EMPTY_REVIEW_COMMENTS: ReviewComment[] = [];

interface TaskFollowUpSectionProps {
  taskId?: string | null;
  session?: Session;
  workspace?: Workspace;
  workspaceId?: string;
  widthMode?: 'bounded' | 'workspace';
  onSessionCreated?: (session: {
    sessionId: string;
    workspaceId: string;
  }) => void;
  onSessionSelected?: (session: {
    sessionId: string;
    workspaceId: string;
  }) => void;
  sessionState: Pick<
    UseWorkspaceSessionsResult,
    'selectSession' | 'isNewSessionMode'
  >;
}

export function TaskFollowUpSection({
  taskId,
  session,
  workspace,
  workspaceId: workspaceIdProp,
  widthMode = 'bounded',
  onSessionCreated,
  onSessionSelected,
  sessionState,
}: TaskFollowUpSectionProps) {
  const { t } = useTranslation('app');
  const isEditorAreaVisible = useLayoutStore(
    (state) => state.isEditorAreaVisible
  );
  const composerMaxWidthClass = conversationThreadMaxWidthClass(
    widthMode,
    isEditorAreaVisible
  );
  const activeWorktreeId = useOptionalWorktree()?.activeWorktreeId ?? null;
  const { workspaceId: routeWorkspaceId } = useParams<{
    workspaceId?: string;
  }>();
  const { selectSession, isNewSessionMode } = sessionState;
  const workspaceId = getComposerWorkspaceId({
    activeWorktreeId,
    routeWorkspaceId,
    workspaceIdProp,
    sessionWorkspaceId: session?.workspace_id,
    preferSessionWorkspace: !isNewSessionMode,
  });
  const workspaceIdValue = workspaceId ?? undefined;
  const isAwaitingNewSessionConfirmation = false;
  const sessionId = getComposerSessionId({
    isNewSessionMode,
    sessionId: session?.id,
  });
  const activeSessionId = sessionId ?? null;
  const storedPersona = useConversationTimelineSelector(
    activeSessionId,
    getConversationPersona
  );
  const storedSessionGoal = useConversationTimelineSelector(
    activeSessionId,
    getConversationSessionGoal
  );
  const storedAsyncTasks = useConversationTimelineSelector(
    activeSessionId,
    getConversationAsyncTasks
  );
  const storedPromptSuggestion = useConversationTimelineSelector(
    activeSessionId,
    getConversationPromptSuggestion
  );
  const handoffPending = useConversationTimelineSelector(
    activeSessionId,
    getConversationHandoffPending
  );
  const timelineControlsAgentId = useConversationTimelineSelector(
    activeSessionId,
    getConversationControlsAgentId
  );
  const activeBinding = useConversationTimelineSelector(
    activeSessionId,
    getConversationActiveBinding
  );
  const previousSessionIdRef = useRef(sessionId);
  useEffect(() => {
    const previousSessionId = previousSessionIdRef.current;
    if (previousSessionId && previousSessionId !== sessionId) {
      clearConversationPromptSuggestion(previousSessionId);
    }
    previousSessionIdRef.current = sessionId;
  }, [sessionId]);
  const liveCommands = useConversationAvailableCommands(sessionId);
  const { profiles, config } = useUserSystem();

  const {
    sessionModes,
    sessionConfigOptions,
    conversationTurnInFlight,
    conversationSteeringTurnId,
    conversationSteeringTarget,
    conversationDeliveryChannel,
    userMessageHistory,
    hasPendingApproval,
    fallbackCodexGoalState,
    getEntries,
  } = useEntriesMeta();

  const {
    isAttemptRunning,
    stopExecution,
    clearStopping,
    isStopping,
    processes,
  } = useAttemptExecution(
    workspaceIdValue,
    taskId ?? undefined,
    sessionId,
    conversationTurnInFlight
  );

  const { data: branchStatus, refetch: refetchBranchStatus } =
    useBranchStatus(workspaceIdValue);
  const composerWorkspace = useComposerWorkspaceContext({
    workspace,
    workspaceId: workspaceIdValue,
  });
  const {
    repos,
    selectedRepoId,
    isWorktreeWorkspace,
    composerProjectName,
    composerWorkspacePath,
    attemptBranch,
    refetchAttemptBranch,
    composerBranchName,
  } = composerWorkspace;

  const repoWithConflicts = useMemo(
    () => getComposerRepoWithConflicts(branchStatus),
    [branchStatus]
  );
  const reviewContext = useReviewOptional();
  const comments = reviewContext?.comments ?? EMPTY_REVIEW_COMMENTS;
  const generateReviewMarkdownFn = reviewContext?.generateReviewMarkdown;
  const clearCommentsFn = reviewContext?.clearComments;
  const generateReviewMarkdown = useCallback(
    () => generateReviewMarkdownFn?.() ?? '',
    [generateReviewMarkdownFn]
  );
  const clearComments = useCallback(() => {
    clearCommentsFn?.();
  }, [clearCommentsFn]);

  const { enableScope, disableScope } = useHotkeysContext();

  const isComposerExecutionRunning = isComposerExecutionActive({
    isAttemptRunning,
    isConversationTurnInFlight: conversationTurnInFlight,
  });
  const composerWorkspaceSwitcher = useComposerWorkspaceSwitcher({
    isGitDirectory: composerWorkspace.isGitDirectory,
    projectId: composerWorkspace.effectiveProjectId,
    projectName: composerProjectName,
    session,
    sessionId,
    workspace: composerWorkspace.resolvedWorkspace,
    workspaceId: workspaceIdValue,
    primaryRepo: composerWorkspace.primaryRepo,
    primaryRepoBranches: composerWorkspace.primaryRepoBranches,
    workspaceRepoNames: composerWorkspace.workspaceRepoNames,
    mainDirectoryBranch: composerWorkspace.mainDirectoryBranch,
    currentBranchName: composerBranchName,
    disabled: isComposerExecutionRunning,
  });
  const steeringTarget = useMemo(
    () =>
      conversationSteeringTarget ??
      (conversationSteeringTurnId
        ? { turnId: conversationSteeringTurnId, mode: 'native' as const }
        : null),
    [conversationSteeringTarget, conversationSteeringTurnId]
  );
  const pluginApi = useMemo(
    () => createPluginControlApi(configuredBackendTransport),
    []
  );
  const { data: liveFeedbackOn } = useQuery({
    queryKey: ['official-product-mcp-feedback'],
    queryFn: async () => {
      const mcpState = await pluginApi.officialProductMcpState();
      return mcpState.feedback;
    },
    staleTime: 5_000,
  });
  const { data: liveFeedbackNotes = [], refetch: refetchLiveFeedback } =
    useQuery({
      queryKey: ['conversation-live-feedback', sessionId],
      queryFn: async () => {
        if (!sessionId) return [];
        return conversationApi.listFeedback(sessionId);
      },
      enabled: Boolean(sessionId && liveFeedbackOn),
      // Events are the fast path; this only converges after a missed host event.
      refetchInterval: liveFeedbackOn ? 15_000 : false,
    });
  useEffect(() => {
    if (!sessionId || !liveFeedbackOn) return;
    let active = true;
    let unlisten: (() => void) | undefined;
    let timer: ReturnType<typeof setTimeout> | undefined;
    listenToConversationEvents((batch) => {
      if (!active || batch.conversation_id !== sessionId) return;
      if (
        batch.ops.length > 0 &&
        batch.ops.every((op) => op.op === 'append_text')
      ) {
        return;
      }
      if (timer !== undefined) clearTimeout(timer);
      timer = setTimeout(() => {
        timer = undefined;
        if (active) void refetchLiveFeedback();
      }, 250);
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
      if (timer !== undefined) clearTimeout(timer);
      unlisten?.();
    };
  }, [liveFeedbackOn, refetchLiveFeedback, sessionId]);
  const summaryRepoId = useMemo(
    () => getSummaryRepoId(selectedRepoId, repos),
    [repos, selectedRepoId]
  );

  const reviewMarkdown = useMemo(
    () => generateReviewMarkdown(),
    [generateReviewMarkdown]
  );

  const conflictResolutionInstructions = useMemo(
    () =>
      buildComposerConflictInstructions({
        attemptBranch,
        repoWithConflicts,
      }),
    [attemptBranch, repoWithConflicts]
  );

  const scratchIdValue = getComposerScratchTargetId({
    isNewSessionMode,
    workspaceId,
    sessionId,
  });

  const { isTextareaFocused, handleComposerFocus, handleComposerBlur } =
    useSessionComposerFocus();
  const {
    localMessage,
    setLocalMessage,
    attachedImages,
    setAttachedImages,
    attachedImagePaths,
    executorProfileRef,
  } = useSessionComposerLocalState();
  const {
    createdSessionProfiles,
    handleSelectSession,
    handleSessionCreated: handleFollowUpSessionCreated,
  } = useSessionComposerSessionCallbacks({
    workspaceId,
    selectSession,
    onSessionSelected,
    onSessionCreated,
    executorProfileRef,
  });
  const draftControls = !sessionModes?.current && !userMessageHistory.length;
  const {
    scratchData,
    scratchExecutorProfile,
    deleteScratch,
    isScratchLoading,
    saveToScratch,
    setFollowUpMessage,
    cancelDebouncedSave,
    lastSavedRevision,
    scratchRevision,
  } = useSessionComposerDraftScratch({
    scratchId: scratchIdValue,
    workspaceId,
    attachedImagePaths,
    executorProfileRef,
    localMessage,
    preserveSessionControls: draftControls,
  });
  const resolvedSessionExecutor = (session?.agent_id ??
    session?.executor ??
    storedPersona?.agent_name) as AgentKind | null | undefined;
  const newSessionDefaultProfile = useNewSessionDefaultExecutorProfile({
    configExecutorProfile: config?.executor_profile,
    profiles,
    refreshKey: isNewSessionMode,
  });
  const defaultExecutorProfile = useMemo(() => {
    return getDefaultExecutorProfile({
      scratchExecutorProfile,
      latestProfileId: null,
      createdSessionProfiles,
      sessionId: session?.id,
      sessionExecutor: resolvedSessionExecutor,
      configExecutorProfile: newSessionDefaultProfile,
      profiles,
    });
  }, [
    scratchExecutorProfile,
    createdSessionProfiles,
    session?.id,
    resolvedSessionExecutor,
    newSessionDefaultProfile,
    profiles,
  ]);

  const {
    selectedExecutorProfile,
    setSelectedExecutorProfile,
    effectiveExecutorProfile,
  } = useSessionComposerProfileSelection(defaultExecutorProfile);
  const targetExecutor =
    effectiveExecutorProfile?.executor ?? resolvedSessionExecutor;
  const isChangingAgent = Boolean(
    resolvedSessionExecutor && targetExecutor !== resolvedSessionExecutor
  );
  const continuationPolicy = 'portable' as const;

  // Publish the composer's effective profile so the conversation's reset-to-here
  // retry re-sends with the SAME model/variant selection (keeping the create form,
  // input box, and every actual turn — including resend — sourced identically).
  const { setActiveExecutorProfile, setPendingAgentHandoff } =
    useActiveExecutorProfile();
  useEffect(() => {
    setActiveExecutorProfile(effectiveExecutorProfile);
  }, [effectiveExecutorProfile, setActiveExecutorProfile]);

  useSessionComposerExecutorProfileHydration({
    scratchId: scratchIdValue,
    scratchExecutorProfile,
    defaultExecutorProfile,
    selectedExecutorProfile,
    setSelectedExecutorProfile,
    effectiveExecutorProfile,
    executorProfileRef,
    isScratchLoading,
    localMessage,
    saveToScratch,
  });

  const [instanceSwitchedScope, setInstanceSwitchedScope] = useState<
    string | null
  >(null);
  const providerInstances = useComposerProviderInstances({
    sessionId,
    agentId: targetExecutor ?? null,
    persistedInstanceId: session?.provider_instance_id,
    isChangingAgent,
  });
  const selectedProviderInstanceId = providerInstances.scopedProviderInstanceId;

  const {
    selectedMode,
    setSelectedMode,
    selectedConfigValues,
    setSelectedConfigValues,
    markAutoCreatedSession,
  } = useSessionComposerPendingControls({
    sessionId,
    targetExecutor,
    resolvedSessionExecutor,
    providerInstanceId: selectedProviderInstanceId,
  });
  const [dismissedQuestionIds, setDismissedQuestionIds] = useState<Set<string>>(
    () => new Set()
  );
  useEffect(() => {
    setDismissedQuestionIds(new Set());
  }, [sessionId]);

  const { activeRetryProcessId } = useRetryUi();
  const isRetryActive = !!activeRetryProcessId;

  const [pendingSendOperationId, setPendingSendOperationId] = useState<
    string | null
  >(null);

  const {
    queueMessage,
    cancelQueue,
    refreshQueueStatus,
    beginEditQueue,
    cancelEditQueue,
    editingInput,
    moveQueue,
    delayQueue,
    isQueued,
    queueIndicatorState,
    isQueueStatusPending,
  } = useSessionComposerQueue({
    sessionId,
    workspaceId,
    isAttemptRunning: isComposerExecutionRunning,
    processCount: processes.length,
    continuationPolicy,
    providerInstanceId: selectedProviderInstanceId,
    modeOverride: selectedMode,
    configOverrides: Object.entries(selectedConfigValues).map(
      ([key, value]) => ({
        key,
        value,
      })
    ),
    excludeOperationId: pendingSendOperationId,
  });
  const queuedDraftTextKey = JSON.stringify(
    [
      ...queueIndicatorState.queuedMessages,
      ...queueIndicatorState.delayedMessages,
    ].map((message) => message.data.message)
  );
  const queuedDraftTexts = useMemo(
    () => JSON.parse(queuedDraftTextKey) as string[],
    [queuedDraftTextKey]
  );
  const { handleAfterSendCleanup } = useSessionComposerDraftHydration({
    scratchId: scratchIdValue,
    isScratchLoading: isScratchLoading || isQueueStatusPending,
    scratchData,
    localMessage,
    hasLocalImages: attachedImages.length > 0,
    setLocalMessage,
    setAttachedImages,
    setSelectedMode,
    setSelectedConfigValues,
    allowSessionControlsHydration: draftControls,
    cancelDebouncedSave,
    deleteScratch,
    savedRevision: lastSavedRevision,
    serverRevision: scratchRevision,
    queuedMessageTexts: queuedDraftTexts,
    isEditingQueued: Boolean(editingInput),
    onQueuedDraftSuppressed: () => {
      void saveToScratch('', effectiveExecutorProfile, []);
    },
  });
  const editDraftSessionIdRef = useRef(sessionId);
  editDraftSessionIdRef.current = sessionId;
  const editDraftSeqRef = useRef(0);
  useEffect(() => {
    editDraftSeqRef.current += 1;
  }, [sessionId]);
  const handleEditQueuedMessage = useCallback(
    (queuedMessage: QueuedMessage) => {
      const originSessionId = sessionId;
      const reqSeq = ++editDraftSeqRef.current;
      void beginEditQueue(queuedMessage).then((locked) => {
        if (
          !locked ||
          editDraftSessionIdRef.current !== originSessionId ||
          editDraftSeqRef.current !== reqSeq
        ) {
          return;
        }
        setLocalMessage(queuedMessage.data.message ?? '');
        setAttachedImages((prev) => {
          prev.forEach(revokeComposerImagePreviewUrl);
          return queuedMessage.data.images.map(imageAttachmentFromPath);
        });
      });
    },
    [beginEditQueue, sessionId, setAttachedImages, setLocalMessage]
  );
  const handleCancelEditQueuedMessage = useCallback(() => {
    editDraftSeqRef.current += 1;
    void cancelEditQueue();
    setLocalMessage('');
    setAttachedImages((prev) => {
      const cleanup = clearComposerImageAttachments(prev);
      cleanup.imagesToRevoke.forEach(revokeComposerImagePreviewUrl);
      return cleanup.attachments;
    });
  }, [cancelEditQueue, setAttachedImages, setLocalMessage]);

  const {
    notices: conversationStatusNotices,
    question: pendingAgentQuestion,
    permissions: pendingPermissions,
    childrenDock,
    rateLimit: activeRateLimit,
    sessionBindReady,
  } = useConversationStatus();
  const visibleAgentQuestion =
    pendingAgentQuestion &&
    !dismissedQuestionIds.has(pendingAgentQuestion.request.question_id)
      ? pendingAgentQuestion
      : null;
  const handleDismissQuestion = useCallback((questionId: string) => {
    setDismissedQuestionIds((prev) => {
      if (prev.has(questionId)) return prev;
      const next = new Set(prev);
      next.add(questionId);
      return next;
    });
  }, []);
  const canonicalTargetExecutor = targetExecutor
    ? canonicalSessionAgentId(targetExecutor)
    : '';
  const instanceScopeKey = `${sessionId ?? '__new__'}::${canonicalTargetExecutor}::${selectedProviderInstanceId ?? LOCAL_PROVIDER_INSTANCE_ID}`;
  const isChangingInstance = instanceSwitchedScope === instanceScopeKey;
  const controlsAgentMatchesTarget = Boolean(
    timelineControlsAgentId &&
      targetExecutor &&
      normalizeAgentIdentity(timelineControlsAgentId) ===
        normalizeAgentIdentity(targetExecutor)
  );
  useEffect(() => {
    setInstanceSwitchedScope(null);
  }, [sessionId]);
  useEffect(() => {
    if (!handoffPending && sessionBindReady && controlsAgentMatchesTarget) {
      setInstanceSwitchedScope(null);
    }
  }, [controlsAgentMatchesTarget, handoffPending, sessionBindReady]);
  const setSelectedInstanceOverride =
    providerInstances.setSelectedInstanceOverride;
  const handleApplyProviderInstanceId = useCallback(
    (instanceId: string | null, targetAgentId?: string | null) => {
      const effectiveAgent = targetAgentId ?? targetExecutor;
      setSelectedInstanceOverride(instanceId, effectiveAgent);
      if (effectiveAgent) {
        const canonicalAgent = canonicalSessionAgentId(effectiveAgent);
        const normalized =
          normalizeProviderInstanceIdForApi(instanceId) ??
          LOCAL_PROVIDER_INSTANCE_ID;
        setInstanceSwitchedScope(
          `${sessionId ?? '__new__'}::${canonicalAgent}::${normalized}`
        );
      }
    },
    [sessionId, setSelectedInstanceOverride, targetExecutor]
  );
  const engineHandoff = useComposerEngineHandoff({
    sessionId,
    currentExecutor:
      effectiveExecutorProfile?.executor ?? resolvedSessionExecutor ?? null,
    currentProviderInstanceId: selectedProviderInstanceId,
    onApplyExecutorProfile: setSelectedExecutorProfile,
    onApplyProviderInstanceId: handleApplyProviderInstanceId,
    resolveTargetInstanceIdForAgent:
      providerInstances.resolveTargetInstanceIdForAgent,
  });
  const handleSelectProviderInstance = useCallback(
    (nextInstanceId: string) => {
      if (targetExecutor) {
        const canonicalAgent = canonicalSessionAgentId(targetExecutor);
        const normalized =
          normalizeProviderInstanceIdForApi(nextInstanceId) ??
          LOCAL_PROVIDER_INSTANCE_ID;
        setInstanceSwitchedScope(
          `${sessionId ?? '__new__'}::${canonicalAgent}::${normalized}`
        );
      }
      engineHandoff.handleChangeProviderInstance(nextInstanceId);
    },
    [engineHandoff, sessionId, targetExecutor]
  );
  const autoCreatedNewSessionRef = useRef(false);
  useEffect(() => {
    if (!isNewSessionMode) {
      autoCreatedNewSessionRef.current = false;
      return;
    }
    const executorId = effectiveExecutorProfile?.executor;
    if (autoCreatedNewSessionRef.current || !workspaceId || !executorId) {
      return;
    }
    autoCreatedNewSessionRef.current = true;
    void sessionsApi
      .create({
        workspace_id: workspaceId,
        executor: executorId,
        ...(selectedProviderInstanceId
          ? { provider_instance_id: selectedProviderInstanceId }
          : {}),
      })
      .then((created) => {
        markAutoCreatedSession(created.id, executorId);
        handleSelectSession(created.id);
        handleFollowUpSessionCreated({
          sessionId: created.id,
          workspaceId: created.workspace_id,
        });
      })
      .catch((error: unknown) => {
        autoCreatedNewSessionRef.current = false;
        toast.error(error instanceof Error ? error.message : String(error));
      });
  }, [
    effectiveExecutorProfile?.executor,
    handleFollowUpSessionCreated,
    handleSelectSession,
    isNewSessionMode,
    markAutoCreatedSession,
    selectedProviderInstanceId,
    workspaceId,
  ]);
  const executor = targetExecutor ?? null;
  const {
    catalogQuery,
    displaySessionModes,
    liveModeId,
    displaySessionConfigOptions,
    fromModelLabel,
    toModelLabel,
  } = useComposerSessionControlsQuery({
    executor,
    workspaceId,
    selectedProviderInstanceId,
    sessionModes,
    sessionConfigOptions,
    selectedConfigValues,
    ignoreLiveControls: isChangingAgent || isChangingInstance || handoffPending,
  });
  const liveAdditionalDirectoriesSupported = useMemo(() => {
    const catalogSupported =
      catalogQuery.data?.capabilities?.additional_directories ?? null;
    if (isChangingAgent || handoffPending) {
      return resolveAdditionalDirectoriesSupported({
        agentId: executor,
        catalogSupported,
      });
    }
    return resolveAdditionalDirectoriesSupported({
      binding: activeBinding,
      agentId: executor,
      catalogSupported,
    });
  }, [
    activeBinding,
    catalogQuery.data?.capabilities?.additional_directories,
    executor,
    handoffPending,
    isChangingAgent,
  ]);
  useEffect(() => {
    if (
      !isNewSessionMode &&
      sessionId &&
      isChangingAgent &&
      resolvedSessionExecutor &&
      targetExecutor
    ) {
      setPendingAgentHandoff({
        sessionId,
        fromAgent: resolvedSessionExecutor,
        toAgent: targetExecutor,
        fromModelLabel,
        toModelLabel,
        continuationPolicy,
      });
      return;
    }
    setPendingAgentHandoff(null);
  }, [
    continuationPolicy,
    fromModelLabel,
    isChangingAgent,
    isNewSessionMode,
    resolvedSessionExecutor,
    sessionId,
    setPendingAgentHandoff,
    targetExecutor,
    toModelLabel,
  ]);
  useEffect(
    () => () => {
      setPendingAgentHandoff(null);
    },
    [setPendingAgentHandoff]
  );
  const { handleSelectMode, handleSelectConfigOption } =
    useSessionComposerControlSync({
      sessionId,
      isChangingAgent: isChangingAgent || isChangingInstance || handoffPending,
      liveModeId,
      displaySessionConfigOptions,
      selectedConfigValues,
      setSelectedMode,
      setSelectedConfigValues,
    });

  const pendingConfigOverrides = useMemo(
    () =>
      Object.entries(
        sanitizeDependentConfigValues(
          displaySessionConfigOptions,
          selectedConfigValues
        )
      ).map(([key, value]) => ({
        key,
        value,
      })),
    [displaySessionConfigOptions, selectedConfigValues]
  );

  // Pending mode/config stay until the live snapshot matches or the agent
  // rejects the pick. Clearing them on send races the ACP answer and makes
  // Codex/Grok selectors snap to a reverted current.
  const sentAttachmentsRef = useRef<SessionComposerImageAttachment[]>([]);
  useEffect(() => {
    return () => {
      sentAttachmentsRef.current.forEach(revokeComposerImagePreviewUrl);
      sentAttachmentsRef.current = [];
    };
  }, []);
  const handleAfterSendWithSessionControlCleanup = useCallback(async () => {
    sentAttachmentsRef.current.forEach(revokeComposerImagePreviewUrl);
    sentAttachmentsRef.current = [];
    await handleAfterSendCleanup();
  }, [handleAfterSendCleanup]);
  const handleBeforeSend = useCallback(() => {
    cancelDebouncedSave();
    clearStopping();
    setLocalMessage('');
    setAttachedImages((prev) => {
      const cleanup = getBeforeSendCleanup(prev);
      sentAttachmentsRef.current = cleanup.sentAttachments;
      return cleanup.attachments;
    });
  }, [cancelDebouncedSave, clearStopping, setAttachedImages, setLocalMessage]);
  const handleSendFailure = useCallback(
    (failedMessage: string) => {
      cancelDebouncedSave();
      setLocalMessage((current) => (current ? current : failedMessage));
      setAttachedImages((current) => {
        const restored = restoreComposerAttachmentsAfterSendFailure({
          currentAttachments: current,
          sentAttachments: sentAttachmentsRef.current,
        });
        sentAttachmentsRef.current = [];
        return restored;
      });
    },
    [cancelDebouncedSave, setAttachedImages, setLocalMessage]
  );
  const codexGoalState = useMemo(() => {
    const liveGoal = codexGoalStateFromSessionGoal(storedSessionGoal);
    if (liveGoal) {
      return liveGoal;
    }
    if (storedSessionGoal?.actions != null) {
      return null;
    }
    if (
      effectiveExecutorProfile?.executor !== 'codex' &&
      effectiveExecutorProfile?.executor !== 'claude_code'
    ) {
      return null;
    }

    return fallbackCodexGoalState;
  }, [
    effectiveExecutorProfile?.executor,
    fallbackCodexGoalState,
    storedSessionGoal,
  ]);
  const handleGoalControl = useCallback(
    (action: 'pause' | 'clear') => {
      if (!sessionId) {
        return Promise.resolve({
          action,
          method: '_session/goal',
          should_interrupt_turn: false,
        });
      }
      return conversationApi.goalControl(sessionId, action);
    },
    [sessionId]
  );
  const handleStopAsyncTask = useCallback(
    async (taskId: string) => {
      if (!sessionId) return false;
      const res = await conversationApi.stopAsyncTask(sessionId, taskId);
      return Boolean(res?.stopped);
    },
    [sessionId]
  );
  const promptEnhancementContext = useCallback(
    () => buildPromptEnhancementContext(getEntries()),
    [getEntries]
  );

  const {
    isSendingFollowUp,
    followUpError,
    setFollowUpError,
    onSendFollowUp,
    onSubmitFollowUp,
  } = useFollowUpSend({
    sessionId,
    continuationPolicy,
    sessionExecutor: resolvedSessionExecutor,
    workspaceId: workspaceIdValue,
    isNewSessionMode,
    newSessionName: '',
    onSelectSession: handleSelectSession,
    onSessionCreated: handleFollowUpSessionCreated,
    message: localMessage,
    images: attachedImagePaths,
    conflictMarkdown: conflictResolutionInstructions,
    reviewMarkdown,
    executorProfileId: effectiveExecutorProfile,
    providerInstanceId: selectedProviderInstanceId,
    modeOverride: selectedMode,
    configOverrides: pendingConfigOverrides,
    clearComments,
    onBeforeSend: handleBeforeSend,
    onSendFailure: handleSendFailure,
    onAfterSendCleanup: handleAfterSendWithSessionControlCleanup,
    onPendingOperationIdChange: setPendingSendOperationId,
  });
  const composerReplaceValueRef = useRef<((next: string) => void) | null>(null);
  const localMessageRef = useRef(localMessage);
  localMessageRef.current = localMessage;

  const handleClearQueueDraft = useCallback(() => {
    setLocalMessage('');
    setAttachedImages((prev) => {
      const cleanup = clearComposerImageAttachments(prev);
      cleanup.imagesToRevoke.forEach(revokeComposerImagePreviewUrl);
      return cleanup.attachments;
    });
  }, [setAttachedImages, setLocalMessage]);

  const handleRestoreFailedQueueDraft = useCallback(
    (draftMessage: string, imagePaths: string[]) => {
      if (!localMessageRef.current?.trim()) {
        composerReplaceValueRef.current?.(draftMessage);
        setLocalMessage(draftMessage);
      }
      if (imagePaths.length > 0) {
        setAttachedImages((current) =>
          current.length > 0 ? current : imagePaths.map(imageAttachmentFromPath)
        );
      }
    },
    [setAttachedImages, setLocalMessage]
  );

  const {
    isSteering,
    queueSteerChannel,
    handleSteerQueuedMessage,
    handleSteerComposerSubmit,
  } = useSessionComposerSteer({
    sessionId,
    conversationTurnInFlight,
    isComposerExecutionRunning,
    steeringTarget,
    conversationDeliveryChannel,
    liveFeedbackOn: Boolean(liveFeedbackOn),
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
    onAfterCleanup: handleClearQueueDraft,
    onSubmitFollowUp,
    onRestoreDraft: handleRestoreFailedQueueDraft,
    setFollowUpError,
    t,
  });

  const { isCompactingContext, canCompactContext, handleCompactContext } =
    useSessionComposerContextCompact({
      sessionId,
      workspaceId: workspaceIdValue,
      executorProfile: effectiveExecutorProfile,
      processes,
      setFollowUpError,
      clearStopping,
      hasWorkspaceForTyping: Boolean(workspaceId),
      isSendingFollowUp,
      isRetryActive,
      hasPendingApproval,
      isAttemptRunning: isComposerExecutionRunning,
      isAwaitingNewSessionConfirmation,
      isNewSessionMode,
    });

  const canTypeFollowUp = useMemo(
    () =>
      getCanTypeFollowUp({
        hasWorkspace: !!workspaceId,
        isSendingFollowUp,
        isRetryActive,
        hasPendingApproval,
        isCompactingContext,
      }),
    [
      workspaceId,
      isSendingFollowUp,
      isRetryActive,
      hasPendingApproval,
      isCompactingContext,
    ]
  );

  const canSendFollowUp = useMemo(
    () =>
      getCanSendFollowUp({
        canType: canTypeFollowUp,
        hasExecutor: !!effectiveExecutorProfile?.executor,
        isAwaitingNewSessionConfirmation,
        isNewSessionMode,
        message: localMessage,
        conflictMarkdown: conflictResolutionInstructions,
        reviewMarkdown,
        imageCount: attachedImages.length,
      }),
    [
      canTypeFollowUp,
      effectiveExecutorProfile?.executor,
      isAwaitingNewSessionConfirmation,
      isNewSessionMode,
      localMessage,
      conflictResolutionInstructions,
      reviewMarkdown,
      attachedImages.length,
    ]
  );
  const canEnhancePrompt = useMemo(
    () =>
      getCanEnhancePrompt({
        canTypeFollowUp,
        draftPrompt: localMessage,
      }),
    [canTypeFollowUp, localMessage]
  );
  const isEditable = getCanEditFollowUp({
    isRetryActive,
    hasPendingApproval,
  });
  const conflictActionState = getConflictActionState({
    canSendFollowUp,
    isAttemptRunning: isComposerExecutionRunning,
    isEditable,
  });

  const { handleComposerSubmit } = useSessionComposerSubmitActions({
    localMessage,
    conflictResolutionInstructions,
    reviewMarkdown,
    attachedImagePaths,
    effectiveExecutorProfile,
    isAttemptRunning: isComposerExecutionRunning,
    isQueued,
    isEditingQueued: Boolean(editingInput),
    messageSendMode: config?.message_send_mode ?? 'queue',
    canSendFollowUp,
    clearStopping,
    cancelDebouncedSave,
    saveToScratch,
    queueMessage,
    onAfterQueueCleanup: handleClearQueueDraft,
    onSubmitFollowUp,
    onSteerFollowUp: handleSteerComposerSubmit,
    onQueueError: setFollowUpError,
    onRestoreFailedQueueDraft: handleRestoreFailedQueueDraft,
  });

  const { handleEditorChange } = useSessionComposerEditorChange({
    sessionId,
    followUpError,
    setFollowUpError,
    setLocalMessage,
    setFollowUpMessage,
  });
  const applyEnhancedPrompt = useCallback(
    (prompt: string) => {
      const replaceValue = composerReplaceValueRef.current;
      if (replaceValue) {
        replaceValue(prompt);
        return;
      }
      handleEditorChange(prompt);
    },
    [handleEditorChange]
  );

  const getPreviewInsertionMessage = useCallback(
    () => localMessage,
    [localMessage]
  );

  const { markFocused: markDraftTargetFocused } =
    useSessionComposerPreviewElementInsertion({
      enabled: isEditable,
      getMessage: getPreviewInsertionMessage,
      onChange: handleEditorChange,
    });

  const { handleAttachImages } = useSessionComposerImageUpload({
    workspaceId,
    sessionId,
    draftMessage: localMessage,
    executorProfile: executorProfileRef.current,
    saveToScratch,
    setAttachedImages,
    onError: (error) =>
      setFollowUpError(
        t('followUpSend.imageUploadFailed', {
          error,
        })
      ),
  });

  const { handleRemoveImage } = useSessionComposerImageRemoval({
    draftMessage: localMessage,
    executorProfileRef,
    saveToScratch,
    setAttachedImages,
  });

  const { isEnhancingPrompt, handleEnhancePrompt } =
    useSessionComposerPromptEnhancement({
      draftPrompt: localMessage,
      sessionId,
      workspaceId,
      contextMessages: promptEnhancementContext,
      applyEnhancedPrompt,
      setFollowUpError,
    });

  useSessionComposerHotkeys({
    isEditable,
    isTextareaFocused,
    enableScope,
    disableScope,
  });

  useSessionComposerAttemptRefresh({
    isAttemptRunning: isComposerExecutionRunning,
    workspaceId,
    refetchBranchStatus,
    refetchAttemptBranch,
  });

  const onSendFollowUpRef = useRef(onSendFollowUp);
  onSendFollowUpRef.current = onSendFollowUp;
  const handleComposerSubmitRef = useRef(handleComposerSubmit);
  handleComposerSubmitRef.current = handleComposerSubmit;
  const shouldRouteSendToQueueRef = useRef(false);
  shouldRouteSendToQueueRef.current = Boolean(editingInput) || isQueued;

  const handleStableSendFollowUp = useCallback(() => {
    if (shouldRouteSendToQueueRef.current) {
      handleComposerSubmitRef.current(localMessageRef.current ?? '');
      return;
    }
    void onSendFollowUpRef.current();
  }, []);

  const getLatestDraftValue = useCallback(
    () => localMessageRef.current ?? '',
    []
  );

  const handleStashDraft = useCallback(() => {
    if (composerReplaceValueRef.current) {
      composerReplaceValueRef.current('');
    } else {
      handleEditorChange('');
    }
    setAttachedImages((prev) => {
      const cleanup = clearComposerImageAttachments(prev);
      cleanup.imagesToRevoke.forEach(revokeComposerImagePreviewUrl);
      return cleanup.attachments;
    });
  }, [handleEditorChange, setAttachedImages]);

  const handleRestoreDraft = useCallback(
    (restoredText: string, restoredImages?: string[]) => {
      if (composerReplaceValueRef.current) {
        composerReplaceValueRef.current(restoredText);
      } else {
        handleEditorChange(restoredText);
      }
      setAttachedImages((prev) => {
        const cleanup = clearComposerImageAttachments(prev);
        cleanup.imagesToRevoke.forEach(revokeComposerImagePreviewUrl);
        return (restoredImages ?? []).map(imageAttachmentFromPath);
      });
    },
    [handleEditorChange, setAttachedImages]
  );

  const handleDismissPromptSuggestion = useCallback(() => {
    if (sessionId) {
      clearConversationPromptSuggestion(sessionId);
    }
  }, [sessionId]);

  const handleResendLiveFeedback = useCallback(
    (text?: string) => {
      setLocalMessage(text ?? '');
    },
    [setLocalMessage]
  );

  const repoIds = useMemo(() => repos.map((repo) => repo.id), [repos]);

  const composerInputContext = useMemo(
    () => ({
      workspaceId: workspaceIdValue,
      workspacePath: composerWorkspacePath,
      repoId: summaryRepoId ?? undefined,
      repoIds,
      executorProfile: effectiveExecutorProfile,
      sessionId,
      availableCommands: liveCommands.commands,
      commandsLoading: liveCommands.loading,
      transport: configuredBackendTransport,
    }),
    [
      composerWorkspacePath,
      effectiveExecutorProfile,
      liveCommands.commands,
      liveCommands.loading,
      repoIds,
      sessionId,
      summaryRepoId,
      workspaceIdValue,
    ]
  );

  const providerInstanceConfig = useMemo<SessionProviderInstanceConfig | null>(
    () =>
      providerInstances.hasMultipleInstances
        ? {
            options: providerInstances.options,
            selectedInstanceId: providerInstances.selectedInstanceId,
            disabled: !isEditable,
            onSelectInstance: handleSelectProviderInstance,
          }
        : null,
    [
      handleSelectProviderInstance,
      isEditable,
      providerInstances.hasMultipleInstances,
      providerInstances.options,
      providerInstances.selectedInstanceId,
    ]
  );

  const hasDraft = Boolean(localMessage?.trim());
  const { priorityNotices, tabNotices } = useMemo(
    () => splitConversationStatusNotices(conversationStatusNotices),
    [conversationStatusNotices]
  );

  const composerContextUsage = useComposerContextUsage(activeSessionId, {
    hidden: isChangingAgent || isChangingInstance || handoffPending,
  });
  const queryClient = useQueryClient();
  const { data: allProjects = [] } = useQuery({
    queryKey: ['projects', 'all'],
    queryFn: () => projectsApi.getAll(),
    enabled: pendingPermissions.length > 0,
    staleTime: 30_000,
  });
  const handleLinkAndAllowPermission = useCallback(
    async ({ target, persistToProject }: PermissionLinkAndAllowParams) => {
      if (!sessionId) return;
      const updated = await sessionsApi.addExtraDirectory(sessionId, {
        targetProjectId: target.matchedProject?.id ?? null,
        path: target.matchedProject ? null : target.linkPath,
        persistToProject,
      });
      queryClient.setQueryData(
        [SESSION_EXTRA_DIRECTORIES_QUERY_KEY, sessionId],
        updated
      );
    },
    [queryClient, sessionId]
  );

  if (!workspaceId) return null;

  return (
    <TooltipProvider delayDuration={200}>
      <div
        className={cn(
          'flex shrink-0 flex-col overflow-visible',
          isRetryActive && 'opacity-50'
        )}
      >
        {/* Scrollable priority area (review comments, git conflicts, rate limit) */}
        <div className="min-h-0 overflow-y-auto px-3">
          <div
            className={cn(
              'pointer-events-auto mx-auto w-full space-y-2',
              composerMaxWidthClass
            )}
          >
            <ReviewCommentsPreview reviewMarkdown={reviewMarkdown} />

            {branchStatus && (
              <FollowUpConflictSection
                workspaceId={workspaceId}
                attemptBranch={attemptBranch}
                branchStatus={branchStatus}
                enableResolve={conflictActionState.enableResolve}
                enableAbort={conflictActionState.enableAbort}
                conflictResolutionInstructions={conflictResolutionInstructions}
              />
            )}

            {activeRateLimit ? (
              <RateLimitRecoveryBanner
                key={activeRateLimit.conversationId}
                conversationId={activeRateLimit.conversationId}
                rateLimit={activeRateLimit.state}
                onUpdateAutoResume={activeRateLimit.onUpdateAutoResume}
                onCancelWait={activeRateLimit.onCancelWait}
              />
            ) : null}
          </div>
        </div>

        <SessionComposerFrame
          widthClassName={composerMaxWidthClass}
          status={
            <ConversationStatusDock
              notices={priorityNotices}
              localError={followUpError}
              onDismissLocalError={() => setFollowUpError(null)}
              dismissalScope={session?.id ?? null}
            />
          }
          tabs={
            <ComposerTabDock
              dismissalScope={session?.id ?? null}
              isQueued={queueIndicatorState.isQueued}
              queuedMessages={queueIndicatorState.queuedMessages}
              delayedMessages={queueIndicatorState.delayedMessages}
              editingMessageId={editingInput?.id ?? null}
              isAttemptRunning={isComposerExecutionRunning}
              canSteerQueued={Boolean(queueSteerChannel)}
              steerChannel={queueSteerChannel}
              steeringQueued={isSteering}
              onSteerQueuedMessage={handleSteerQueuedMessage}
              onEditQueuedMessage={handleEditQueuedMessage}
              onCancelEditQueuedMessage={handleCancelEditQueuedMessage}
              onDeleteQueuedMessage={cancelQueue}
              onMoveQueuedMessage={moveQueue}
              onDelayQueuedMessage={delayQueue}
              childrenDock={childrenDock}
              asyncTasks={storedAsyncTasks}
              sessionBindReady={sessionBindReady}
              onStopAsyncTask={sessionId ? handleStopAsyncTask : undefined}
              sessionGoal={storedSessionGoal}
              fallbackGoal={codexGoalState}
              onGoalControl={sessionId ? handleGoalControl : undefined}
              onSelectGoal={
                sessionId
                  ? () => requestConversationScrollToGoal(sessionId)
                  : undefined
              }
              notices={tabNotices}
            />
          }
          overlay={
            pendingPermissions.length > 0 || visibleAgentQuestion ? (
              <div className="mb-2 space-y-2">
                <PermissionRequestStack
                  items={pendingPermissions}
                  workingDir={composerWorkspacePath}
                  projects={allProjects}
                  canLinkPermanently={Boolean(
                    composerWorkspace.effectiveProjectId
                  )}
                  onLinkAndAllow={
                    sessionId ? handleLinkAndAllowPermission : undefined
                  }
                />
                {visibleAgentQuestion ? (
                  <AgentQuestionCard
                    key={visibleAgentQuestion.request.question_id}
                    request={visibleAgentQuestion.request}
                    responding={visibleAgentQuestion.responding}
                    onRespond={visibleAgentQuestion.onRespond}
                    onDismiss={handleDismissQuestion}
                  />
                ) : null}
              </div>
            ) : null
          }
          drawer={
            <SessionComposerAttachmentDrawer
              images={attachedImages}
              disabled={!isEditable}
              taskAttemptId={workspaceId}
              taskId={taskId ?? undefined}
              onRemoveImage={handleRemoveImage}
            />
          }
          footer={
            <ComposerContextFooter
              useWorktree={isWorktreeWorkspace}
              workspaceId={workspaceId ?? null}
              sessionId={sessionId ?? null}
              projectId={composerWorkspace.effectiveProjectId ?? null}
              additionalDirectoriesSupported={
                liveAdditionalDirectoriesSupported ?? undefined
              }
              projectName={composerProjectName}
              workspacePath={composerWorkspacePath}
              branchName={composerBranchName}
              workspaceSwitcher={composerWorkspaceSwitcher}
              sessionModes={displaySessionModes}
              selectedMode={selectedMode}
              onSelectMode={handleSelectMode}
              sessionConfigOptions={displaySessionConfigOptions}
              selectedConfigValues={selectedConfigValues}
              onSelectConfigOption={handleSelectConfigOption}
              contextUsage={composerContextUsage}
              disabled={!isEditable}
            />
          }
          onFocus={() => {
            markDraftTargetFocused();
            handleComposerFocus();
          }}
          onBlur={handleComposerBlur}
        >
          <LiveFeedbackNotes
            notes={liveFeedbackNotes}
            conversationId={sessionId}
            onResend={handleResendLiveFeedback}
          />
          <AgentMentionProvider
            transport={configuredBackendTransport}
            conversationId={sessionId}
          >
            <SessionComposerInput
              value={localMessage ?? ''}
              onChange={handleEditorChange}
              replaceValueRef={composerReplaceValueRef}
              disabled={!isEditable}
              promptSuggestion={
                isEditable &&
                canTypeFollowUp &&
                !isComposerExecutionRunning &&
                !editingInput
                  ? storedPromptSuggestion
                  : null
              }
              onDismissPromptSuggestion={handleDismissPromptSuggestion}
              messageHistory={userMessageHistory}
              context={composerInputContext}
              onSubmit={handleComposerSubmit}
              onAttachImages={handleAttachImages}
            />
          </AgentMentionProvider>

          <ActionBar
            profiles={profiles}
            effectiveExecutorProfile={effectiveExecutorProfile}
            onChangeExecutorProfile={engineHandoff.handleChangeExecutorProfile}
            providerInstanceConfig={providerInstanceConfig}
            sessionModes={displaySessionModes}
            selectedMode={selectedMode}
            onSelectMode={handleSelectMode}
            sessionConfigOptions={displaySessionConfigOptions}
            selectedConfigValues={selectedConfigValues}
            onSelectConfigOption={handleSelectConfigOption}
            sessionControlsLoading={
              catalogQuery.isLoading ||
              ((isChangingAgent || isChangingInstance || handoffPending) &&
                displaySessionModes.modes.length === 0 &&
                displaySessionConfigOptions.length === 0)
            }
            isEditable={isEditable}
            isAttemptRunning={isComposerExecutionRunning}
            compactContextEnabled={config?.compact_context_enabled ?? false}
            canCompactContext={canCompactContext}
            isCompactingContext={isCompactingContext}
            isStopping={isStopping}
            isSendingFollowUp={isSendingFollowUp}
            canSendFollowUp={canSendFollowUp}
            isAwaitingNewSessionConfirmation={isAwaitingNewSessionConfirmation}
            promptEnhancementEnabled={
              config?.prompt_enhancement_enabled ?? false
            }
            isEnhancingPrompt={isEnhancingPrompt}
            canEnhancePrompt={canEnhancePrompt}
            conflictResolutionInstructions={conflictResolutionInstructions}
            hasComments={comments.length > 0}
            sendShortcut={config?.send_message_shortcut ?? 'Enter'}
            onCompactContext={handleCompactContext}
            onStopExecution={stopExecution}
            onSendFollowUp={handleStableSendFollowUp}
            onEnhancePrompt={handleEnhancePrompt}
            onClearComments={clearComments}
            onAttachImages={handleAttachImages}
            stashScopeId={workspaceIdValue ?? sessionId ?? 'global'}
            hasDraft={hasDraft}
            getDraftValue={getLatestDraftValue}
            attachmentCount={attachedImages.length}
            attachmentPaths={attachedImagePaths}
            onStashDraft={handleStashDraft}
            onRestoreDraft={handleRestoreDraft}
          />
        </SessionComposerFrame>
      </div>
    </TooltipProvider>
  );
}
