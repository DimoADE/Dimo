import { AtSign, Paperclip, Sparkles, X } from 'lucide-react';
import { PermissionRequestStack } from '@/components/NormalizedConversation/conversation/PermissionRequestCard';
import { Button } from '@/components/ui/button';
import { Slot } from '@/components/plugins/Slot';
import { ActionBarUtilityButtons } from '@/components/tasks/follow-up/ActionBarUtilityButtons';
import { AgentQuestionCard } from '@/components/tasks/follow-up/AgentQuestionCard';
import { ComposerPrimaryActionButton } from '@/components/tasks/follow-up/ComposerPrimaryActionButton';
import { ConversationStatusDock } from '@/components/tasks/follow-up/ConversationStatusDock';
import { SessionComposerFrame } from '@/components/tasks/follow-up/SessionComposerFrame';
import {
  SessionComposerAttachmentDrawer,
  SessionComposerInput,
} from '@/components/tasks/follow-up/SessionComposerInput';
import { insertPreviewElementToken } from '@/components/tasks/follow-up/sessionComposerStructuredTokens';
import i18n from '@/i18n';
import { backendListen } from '@/lib/backendTransport';
import type { PulseRuleSpec } from '@/lib/api/pulse';
import {
  type ComposerDraftTargetHandle,
  type ComposerDraftToken,
  getActiveComposerDraftTargetId,
  registerComposerDraftTarget,
} from '@/lib/composerDraftTargets';
import { displayName, type SpaceMember } from '../spaceModel';
import { CollaborationReplyCapsule } from '../CollaborationReplyCapsule';
import {
  isAutomateSlashCommand,
  parseAutomateSlashIntent,
} from '../collaborationComposerSend';
import {
  COLLABORATION_PULSE_PROPOSAL_EVENT,
  buildBotPulseProposalSpec,
  buildGroupPulseProposalSpec,
  type CollaborationPulseProposalDetail,
} from '../collaborationPulseEvents';
import { PulseRuleProposalCard } from '../PulseRuleProposalCard';

import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { BotSpaceSessionSettings } from './BotSpaceSessionSettings';
import { useCollaborationSpacePick } from './SpaceContext';
import { useSpaceMemberNotices } from './useSpaceMemberNotices';
import { CollaborationQueueDock } from './CollaborationQueueDock';
import { CollaborationSendModeControl } from './CollaborationSendModeControl';
import {
  readCollaborationSendMode,
  writeCollaborationSendMode,
  type CollaborationSendMode,
} from './collaborationComposerQueue';
import { surfaceErrorCopy } from '../spaceModel';

const COMPOSER_DOCK_PICK_KEYS = [
  'activeBotConversationId',
  'activeBotTimeline',
  'activeDirectThreadId',
  'attachedImages',
  'composerContainerRef',
  'composerFileInputRef',
  'draft',
  'getMemberAvatar',
  'handleAttachFiles',
  'handleComposerFileSelect',
  'handleDelaySpaceQueuedMessage',
  'handleDeleteSpaceQueuedMessage',
  'handleEditSpaceQueuedMessage',
  'handleEnhancePrompt',
  'handleRemoveAttachedImage',
  'handleTriggerAtMember',
  'isBotSessionLoading',
  'isEnhancingPrompt',
  'isPrivateChatActive',
  'pendingApprovalCardIds',
  'promptEnhancementEnabled',
  'replaceDraftRef',
  'replyingTo',
  'repoIds',
  'selectMemberForPreview',
  'selected',
  'send',
  'sending',
  'setDraft',
  'setReplyingTo',
  'spaceMemberRefs',
  'spaceQueuedMessages',
  'spaceQueueTargets',
  'spaceQueueBusy',
  'spaceQueueError',
  'spaceDelayedInputs',
  'editingSpaceMessageId',
  'cancelSpaceQueueEdit',
  'handleMoveSpaceQueuedMessage',
  't',
  'userDelayedSpaceMessages',
  'visibleRoster',
  'workspace',
  'workspacePath',
] as const;

export const ComposerDock = memo(function ComposerDock() {
  const {
    activeBotConversationId,
    activeBotTimeline,
    activeDirectThreadId,
    attachedImages,
    composerContainerRef,
    composerFileInputRef,
    draft,
    getMemberAvatar,
    handleAttachFiles,
    handleComposerFileSelect,
    handleDelaySpaceQueuedMessage,
    handleDeleteSpaceQueuedMessage,
    handleEditSpaceQueuedMessage,
    handleEnhancePrompt,
    handleRemoveAttachedImage,
    handleTriggerAtMember,
    isBotSessionLoading,
    isEnhancingPrompt,
    isPrivateChatActive,
    pendingApprovalCardIds,
    promptEnhancementEnabled,
    replaceDraftRef,
    replyingTo,
    repoIds,
    selectMemberForPreview,
    selected,
    send,
    sending,
    setDraft,
    setReplyingTo,
    spaceMemberRefs,
    spaceQueuedMessages,
    spaceQueueTargets,
    spaceQueueBusy,
    spaceQueueError,
    spaceDelayedInputs,
    editingSpaceMessageId,
    cancelSpaceQueueEdit,
    handleMoveSpaceQueuedMessage,
    t,
    userDelayedSpaceMessages,
    visibleRoster,
    workspace,
    workspacePath,
  } = useCollaborationSpacePick(COMPOSER_DOCK_PICK_KEYS);

  const showBotSessionLoadingNotice = Boolean(
    isPrivateChatActive && isBotSessionLoading
  );
  const composerDisabled =
    sending || Boolean(spaceQueueBusy) || showBotSessionLoadingNotice;
  const isEditable = Boolean(selected) && !composerDisabled;
  const [sendPreference, setSendPreference] = useState(() => ({
    workspace,
    mode: readCollaborationSendMode(workspace),
  }));
  const sendMode =
    sendPreference.workspace === workspace
      ? sendPreference.mode
      : readCollaborationSendMode(workspace);
  const changeSendMode = (mode: CollaborationSendMode) => {
    writeCollaborationSendMode(workspace, mode);
    setSendPreference({ workspace, mode });
  };
  const submitInFlightRef = useRef(false);
  const submit = (value: string) => {
    if (composerDisabled || submitInFlightRef.current) return false;
    if (!editingSpaceMessageId && trySubmitAutomateSlash(value)) return true;
    if (!value.trim() && attachedImages.length === 0) return false;
    submitInFlightRef.current = true;
    void Promise.resolve(send(value, sendMode)).finally(() => {
      submitInFlightRef.current = false;
    });
    return true;
  };

  const handleOpenMemberSession = useCallback(
    (member: SpaceMember) => {
      if (!selected?.space_id) return;
      selectMemberForPreview(selected.space_id, member);
    },
    [selectMemberForPreview, selected?.space_id]
  );

  const {
    priorityNotices,
    tabNotices,
    pendingPermissions,
    pendingQuestions,
    dismissQuestion,
  } = useSpaceMemberNotices({
    spaceId: selected?.space_id ?? null,
    members: visibleRoster,
    isPrivateChatActive,
    activeBotConversationId,
    activeBotTimelineTurns: activeBotTimeline?.timeline ?? null,
    activeBotSideRows: activeBotTimeline?.sideRows ?? null,
    isBotSessionLoading,
    getMemberAvatar,
    onOpenMemberSession: handleOpenMemberSession,
    excludePermissionIds: pendingApprovalCardIds,
  });

  const draftRef = useRef(draft);
  draftRef.current = draft;
  const setDraftRef = useRef(setDraft);
  setDraftRef.current = setDraft;
  const isEditableRef = useRef(isEditable);
  isEditableRef.current = isEditable;
  const draftTargetHandleRef = useRef<ComposerDraftTargetHandle | null>(null);

  const applyDraftInsertion = useCallback(
    (nextValue: string) => {
      draftRef.current = nextValue;
      if (replaceDraftRef.current) {
        replaceDraftRef.current(nextValue);
      } else {
        setDraftRef.current(nextValue);
      }
    },
    [replaceDraftRef]
  );

  const insertDraftToken = useCallback(
    (token: ComposerDraftToken) => {
      const currentMessage = draftRef.current;
      const plainText = token.text?.trim() ?? '';
      if (plainText && !token.label?.trim()) {
        const needsSpace =
          currentMessage.length > 0 &&
          !/[\s\u3000-\u303f\uff00-\uffef]$/.test(currentMessage) &&
          !/^[\s\u3000-\u303f\uff00-\uffef]/.test(plainText);
        const nextValue = `${currentMessage}${needsSpace ? ' ' : ''}${plainText}`;
        applyDraftInsertion(nextValue);
        return;
      }
      const next = insertPreviewElementToken({
        value: currentMessage,
        selectionStart: currentMessage.length,
        selectionEnd: currentMessage.length,
        componentName: token.label,
        filePath: '',
        fullMarkdown: token.markdown,
      });
      applyDraftInsertion(next.value);
    },
    [applyDraftInsertion]
  );

  useEffect(() => {
    if (!isEditable) return undefined;
    const handle = registerComposerDraftTarget({
      isEditable: () => isEditableRef.current,
      insert: insertDraftToken,
    });
    draftTargetHandleRef.current = handle;
    return () => {
      handle.dispose();
      if (draftTargetHandleRef.current === handle) {
        draftTargetHandleRef.current = null;
      }
    };
  }, [isEditable, insertDraftToken]);

  useEffect(() => {
    if (!isEditable) return undefined;
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void backendListen(
      'plugin-conversation-draft-insert',
      (payload: {
        text?: string;
        token?: { label?: string; markdown?: string; text?: string };
      }) => {
        const label = payload.token?.label?.trim() ?? '';
        const markdown = payload.token?.markdown?.trim() ?? '';
        const text = payload.token?.text?.trim() ?? payload.text?.trim() ?? '';
        if ((!label || !markdown) && !text) return;
        const handle = draftTargetHandleRef.current;
        if (!handle || getActiveComposerDraftTargetId() !== handle.id) return;
        insertDraftToken({
          label,
          markdown,
          ...(text ? { text } : {}),
        });
      }
    ).then((dispose) => {
      if (disposed) dispose();
      else unlisten = dispose;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [isEditable, insertDraftToken]);

  const markDraftTargetFocused = useCallback(() => {
    draftTargetHandleRef.current?.markFocused();
  }, []);

  const rosterOptions = useMemo(
    () =>
      visibleRoster.map((member) => {
        const nickname = displayName(member);
        const memberId =
          member.member_id?.trim() ||
          member.conversation_id?.trim() ||
          nickname;
        return { memberId, nickname };
      }),
    [visibleRoster]
  );

  const [activePulseProposal, setActivePulseProposal] = useState<{
    key: number;
    spec: PulseRuleSpec;
    contextLabel: string;
  } | null>(null);

  useEffect(() => {
    const handleProposalRequest = (event: Event) => {
      const detail = (event as CustomEvent<CollaborationPulseProposalDetail>)
        .detail;
      if (!detail) return;

      if (detail.kind === 'spec') {
        setActivePulseProposal({
          key: Date.now(),
          spec: detail.spec,
          contextLabel: detail.contextLabel ?? selected?.name ?? 'Pulse',
        });
        return;
      }

      if (detail.kind === 'bot') {
        setActivePulseProposal({
          key: Date.now(),
          spec: buildBotPulseProposalSpec({
            memberId: detail.memberId,
            botName: detail.botName,
            sourceKind:
              detail.mode === 'schedule' ? 'time_cron' : 'webhook_standard',
            workspaceId: detail.workspaceId ?? (workspace || null),
            projectId: detail.projectId ?? null,
          }),
          contextLabel: detail.botName,
        });
        return;
      }

      if (detail.kind === 'group-seat') {
        const resolvedSpaceId = detail.spaceId || selected?.space_id || '';
        const resolvedSpaceName = detail.spaceName || selected?.name || 'Group';
        const matchedSeat = rosterOptions.find(
          (item) =>
            (detail.memberId && item.memberId === detail.memberId) ||
            item.nickname === detail.nickname
        );
        const resolvedMemberId =
          detail.memberId || matchedSeat?.memberId || detail.nickname;
        if (!resolvedSpaceId) return;
        setActivePulseProposal({
          key: Date.now(),
          spec: buildGroupPulseProposalSpec({
            spaceId: resolvedSpaceId,
            spaceName: resolvedSpaceName,
            dispatchMode: {
              type: 'specific_seat',
              memberId: resolvedMemberId,
            },
            workspaceId: detail.workspaceId ?? (workspace || null),
            projectId: detail.projectId ?? null,
          }),
          contextLabel: `${resolvedSpaceName} → @${detail.nickname}`,
        });
      }
    };

    window.addEventListener(
      COLLABORATION_PULSE_PROPOSAL_EVENT,
      handleProposalRequest
    );
    return () => {
      window.removeEventListener(
        COLLABORATION_PULSE_PROPOSAL_EVENT,
        handleProposalRequest
      );
    };
  }, [rosterOptions, selected?.name, selected?.space_id, workspace]);

  const trySubmitAutomateSlash = useCallback(
    (rawValue: string): boolean => {
      if (!selected || !isAutomateSlashCommand(rawValue)) {
        return false;
      }
      const isBotThread = Boolean(activeDirectThreadId);
      const botMemberId =
        rosterOptions[0]?.memberId ||
        (activeDirectThreadId
          ? activeDirectThreadId.replace(/^direct:/, '')
          : selected.space_id);

      const parsed = parseAutomateSlashIntent(
        rawValue,
        rosterOptions,
        isBotThread
          ? {
              kind: 'bot',
              memberId: botMemberId,
              botName: selected.name,
              workspaceId: workspace || null,
            }
          : {
              kind: 'group',
              spaceId: selected.space_id,
              spaceName: selected.name,
              leadMemberId: selected.lead_member_id ?? null,
              workspaceId: workspace || null,
            }
      );

      if (!parsed) return false;
      applyDraftInsertion('');
      setActivePulseProposal({
        key: Date.now(),
        spec: parsed.spec,
        contextLabel: isBotThread
          ? `Bot: ${selected.name}`
          : `Group: ${selected.name}`,
      });
      return true;
    },
    [
      activeDirectThreadId,
      applyDraftInsertion,
      rosterOptions,
      selected,
      workspace,
    ]
  );

  const isAutomateDraft =
    !editingSpaceMessageId && isAutomateSlashCommand(draft);

  return (
    <>
      {selected ? (
        <div
          ref={composerContainerRef}
          data-testid="collaboration-composer"
          data-space-name={selected.name}
          className="collaboration-composer-wrap"
        >
          {activePulseProposal ? (
            <div
              className="pointer-events-auto mb-2"
              data-testid="composer-pulse-proposal-drawer"
            >
              <PulseRuleProposalCard
                key={activePulseProposal.key}
                initialSpec={activePulseProposal.spec}
                contextLabel={activePulseProposal.contextLabel}
                roster={rosterOptions}
                onSaved={() => setActivePulseProposal(null)}
                onCancel={() => setActivePulseProposal(null)}
              />
            </div>
          ) : null}
          {spaceQueueError ? (
            <p role="alert" className="px-3 py-1 text-xs text-destructive">
              {surfaceErrorCopy(spaceQueueError)}
            </p>
          ) : null}
          {editingSpaceMessageId ? (
            <div className="flex min-w-0 items-center gap-2 px-3 py-1 text-xs text-muted-foreground">
              <span className="min-w-0 flex-1 truncate">
                {i18n.t('panels:collaborationSpace.sendMode.editing', {
                  defaultValue: 'Editing queued message',
                })}
              </span>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                className="h-7 w-7 p-0"
                disabled={composerDisabled}
                onClick={cancelSpaceQueueEdit}
                title={i18n.t('panels:collaborationSpace.sendMode.cancelEdit', {
                  defaultValue: 'Cancel editing',
                })}
                aria-label={i18n.t(
                  'panels:collaborationSpace.sendMode.cancelEdit',
                  { defaultValue: 'Cancel editing' }
                )}
              >
                <X className="h-3.5 w-3.5" aria-hidden="true" />
              </Button>
            </div>
          ) : null}
          <SessionComposerFrame
            onFocus={markDraftTargetFocused}
            tabs={
              <CollaborationQueueDock
                isPrivateChat={isPrivateChatActive}
                targets={spaceQueueTargets}
                dismissalScope={
                  activeDirectThreadId ?? selected.space_id ?? null
                }
                queuedMessages={spaceQueuedMessages}
                delayedMessages={[
                  ...(spaceDelayedInputs ?? []),
                  ...userDelayedSpaceMessages,
                ]}
                notices={tabNotices}
                onEditQueuedMessage={
                  spaceQueueBusy ? undefined : handleEditSpaceQueuedMessage
                }
                onMoveQueuedMessage={
                  spaceQueueBusy ? undefined : handleMoveSpaceQueuedMessage
                }
                onDeleteQueuedMessage={
                  spaceQueueBusy
                    ? undefined
                    : (message) => {
                        void handleDeleteSpaceQueuedMessage(message);
                      }
                }
                onDelayQueuedMessage={
                  // delaySeconds is not supported for private chats.
                  activeDirectThreadId || spaceQueueBusy
                    ? undefined
                    : (message, delaySeconds) => {
                        void handleDelaySpaceQueuedMessage(
                          message,
                          delaySeconds
                        );
                      }
                }
              />
            }
            status={
              <ConversationStatusDock
                dismissalScope={
                  activeDirectThreadId ?? selected.space_id ?? null
                }
                notices={priorityNotices}
                maxVisibleCount={2}
              />
            }
            overlay={
              pendingPermissions.length > 0 || pendingQuestions.length > 0 ? (
                <div
                  className="mb-2 space-y-2"
                  data-testid="space-composer-overlay"
                >
                  <PermissionRequestStack items={pendingPermissions} />
                  {pendingQuestions.map((question) => (
                    <AgentQuestionCard
                      key={question.dismissKey}
                      request={question.request}
                      actor={question.actor}
                      responding={question.responding}
                      onRespond={question.onRespond}
                      onDismiss={() => dismissQuestion(question.dismissKey)}
                    />
                  ))}
                </div>
              ) : null
            }
            drawer={
              <SessionComposerAttachmentDrawer
                images={attachedImages}
                disabled={sending}
                taskAttemptId={workspace || undefined}
                onRemoveImage={handleRemoveAttachedImage}
              />
            }
          >
            {replyingTo ? (
              <CollaborationReplyCapsule
                text={replyingTo.text}
                onDismiss={() => setReplyingTo(null)}
              />
            ) : null}

            <SessionComposerInput
              value={draft}
              disabled={sending || Boolean(spaceQueueBusy)}
              placeholder={
                replyingTo ? i18n.t('panels:collabCopy.replyPlaceholder') : ''
              }
              replaceValueRef={replaceDraftRef}
              context={{
                sessionId: 'collaboration-space-composer',
                workspaceId: workspace || undefined,
                workspacePath,
                repoId: repoIds[0],
                repoIds,
                spaceMembers: spaceMemberRefs,
              }}
              onChange={setDraft}
              onSubmit={submit}
              onAttachImages={(files) => {
                void handleAttachFiles(files);
              }}
            />
            <div className="flex flex-wrap items-center gap-1.5 pt-0.5">
              <input
                ref={composerFileInputRef}
                type="file"
                multiple
                disabled={sending}
                className="hidden"
                onChange={handleComposerFileSelect}
              />
              <Button
                type="button"
                onClick={() => composerFileInputRef.current?.click()}
                disabled={sending}
                size="sm"
                variant="ghost"
                className="collaboration-icon-btn h-7 w-7 p-0"
                title={i18n.t('panels:ui.collabPage.chooseFile')}
                aria-label={i18n.t('panels:ui.collabPage.chooseFile')}
              >
                <Paperclip className="h-3.5 w-3.5" aria-hidden="true" />
              </Button>
              <ActionBarUtilityButtons
                compactContextEnabled={false}
                canCompactContext={false}
                isCompactingContext={false}
                promptEnhancementEnabled={promptEnhancementEnabled}
                isEnhancingPrompt={isEnhancingPrompt}
                canEnhancePrompt={Boolean(draft.trim()) && !sending}
                onCompactContext={() => {}}
                onEnhancePrompt={() => {
                  void handleEnhancePrompt();
                }}
              />
              <Button
                type="button"
                onClick={handleTriggerAtMember}
                disabled={sending}
                size="sm"
                variant="ghost"
                className="collaboration-icon-btn h-7 w-7 p-0"
                title={i18n.t('panels:ui.collabPage.bot')}
                aria-label={i18n.t('panels:ui.collabPage.bot')}
              >
                <AtSign className="h-3.5 w-3.5" aria-hidden="true" />
              </Button>
              {isAutomateDraft ? (
                <span
                  className="inline-flex items-center gap-1 rounded bg-primary/15 px-1.5 py-0.5 text-[10px] font-medium text-primary"
                  data-testid="composer-automate-intent-pill"
                >
                  <Sparkles className="h-2.5 w-2.5" />
                  Pulse /automate
                </span>
              ) : null}
              <div className="flex-1" />
              {isPrivateChatActive ? (
                <BotSpaceSessionSettings disabled={composerDisabled} />
              ) : null}
              <Slot
                name="composer.toolbar"
                slotProps={{
                  isEditable: !composerDisabled,
                  isAttemptRunning: sending,
                }}
              />
              {!editingSpaceMessageId ? (
                <CollaborationSendModeControl
                  value={sendMode}
                  onChange={changeSendMode}
                  disabled={composerDisabled}
                />
              ) : null}
              <ComposerPrimaryActionButton
                action="send"
                label={
                  editingSpaceMessageId
                    ? i18n.t('panels:collaborationSpace.sendMode.saveEdit', {
                        defaultValue: 'Save queued message',
                      })
                    : t('collaborationSpace.send', '发送')
                }
                pending={sending}
                disabled={
                  (!draft.trim() && attachedImages.length === 0) ||
                  composerDisabled
                }
                onClick={() => {
                  submit(draft);
                }}
              />
            </div>
          </SessionComposerFrame>
        </div>
      ) : null}
    </>
  );
});
