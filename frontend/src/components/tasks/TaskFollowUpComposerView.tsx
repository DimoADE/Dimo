import { TooltipProvider } from '@/components/ui/tooltip';
import { cn } from '@/lib/utils';
import { FollowUpConflictSection } from '@/components/tasks/follow-up/FollowUpConflictSection';
import { ReviewCommentsPreview } from './follow-up/ReviewCommentsPreview';
import { ComposerTabDock } from './follow-up/ComposerTabDock';
import { ComposerContextFooter } from './follow-up/ComposerContextFooter';
import { ActionBar } from './follow-up/ActionBar';
import { ConversationStatusDock } from './follow-up/ConversationStatusDock';
import { AgentQuestionCard } from './follow-up/AgentQuestionCard';
import { PermissionRequestStack } from '@/components/NormalizedConversation/conversation/PermissionRequestCard';
import {
  PluginConfirmStack,
  useConversationPluginConfirms,
} from '@/components/NormalizedConversation/conversation/PluginConfirmCard';
import { RateLimitRecoveryBanner } from '@/components/NormalizedConversation/RateLimitRecoveryBanner';
import { SessionMcpTray } from './follow-up/SessionMcpTray';
import {
  SessionComposerAttachmentDrawer,
  SessionComposerInput,
} from './follow-up/SessionComposerInput';
import { SessionComposerFrame } from './follow-up/SessionComposerFrame';
import { AgentMentionProvider } from './follow-up/AgentMention';
import { LiveFeedbackNotes } from './follow-up/LiveFeedbackBar';
import { requestConversationScrollToGoal } from '@/lib/conversationScroll';
import { configuredBackendTransport } from '@/lib/backendTransport';

export function TaskFollowUpComposerView(props: any) {
  const {
    isRetryActive,
    composerMaxWidthClass,
    reviewMarkdown,
    branchStatus,
    workspaceId,
    attemptBranch,
    conflictActionState,
    conflictResolutionInstructions,
    activeRateLimit,
    priorityNotices,
    followUpError,
    setFollowUpError,
    session,
    queueIndicatorState,
    editingInput,
    isComposerExecutionRunning,
    queueSteerChannel,
    isSteering,
    handleSteerQueuedMessage,
    handleEditQueuedMessage,
    handleCancelEditQueuedMessage,
    cancelQueue,
    moveQueue,
    delayQueue,
    childrenDock,
    storedAsyncTasks,
    sessionBindReady,
    sessionId,
    handleStopAsyncTask,
    storedSessionGoal,
    codexGoalState,
    handleGoalControl,
    tabNotices,
    pendingPermissions,
    visibleAgentQuestion,
    composerWorkspacePath,
    allProjects,
    composerWorkspace,
    handleLinkAndAllowPermission,
    handleDismissQuestion,
    attachedImages,
    isEditable,
    taskId,
    handleRemoveImage,
    isWorktreeWorkspace,
    liveAdditionalDirectoriesSupported,
    composerProjectName,
    composerBranchName,
    composerWorkspaceSwitcher,
    displaySessionModes,
    selectedMode,
    handleSelectMode,
    displaySessionConfigOptions,
    selectedConfigValues,
    handleSelectConfigOption,
    composerContextUsage,
    markDraftTargetFocused,
    handleComposerFocus,
    handleComposerBlur,
    liveFeedbackNotes,
    handleResendLiveFeedback,
    localMessage,
    handleEditorChange,
    composerReplaceValueRef,
    canTypeFollowUp,
    storedPromptSuggestion,
    handleDismissPromptSuggestion,
    userMessageHistory,
    composerInputContext,
    handleComposerSubmit,
    handleAttachImages,
    profiles,
    effectiveExecutorProfile,
    engineHandoff,
    providerInstanceConfig,
    catalogQuery,
    isChangingAgent,
    isChangingInstance,
    handoffPending,
    config,
    canCompactContext,
    isCompactingContext,
    isStopping,
    isSendingFollowUp,
    canSendFollowUp,
    isAwaitingNewSessionConfirmation,
    isEnhancingPrompt,
    canEnhancePrompt,
    comments,
    handleCompactContext,
    stopExecution,
    handleStableSendFollowUp,
    handleEnhancePrompt,
    clearComments,
    workspaceIdValue,
    hasDraft,
    getLatestDraftValue,
    attachedImagePaths,
    handleStashDraft,
    handleRestoreDraft,
    mcpTrayOpen,
    onCloseMcpTray,
  } = props;

  const hasPendingPluginConfirms = useConversationPluginConfirms(sessionId);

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

            <SessionMcpTray
              open={Boolean(mcpTrayOpen)}
              sessionId={sessionId}
              onClose={onCloseMcpTray ?? (() => undefined)}
            />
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
            pendingPermissions.length > 0 ||
            visibleAgentQuestion ||
            hasPendingPluginConfirms ? (
              <div className="mb-2 space-y-2">
                <PluginConfirmStack
                  conversationId={sessionId}
                  skipRegister
                />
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
