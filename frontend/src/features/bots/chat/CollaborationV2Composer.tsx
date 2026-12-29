import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type ChangeEvent,
  type ReactNode,
} from 'react';
import { useTranslation } from 'react-i18next';
import { AtSign, Paperclip } from 'lucide-react';
import { useOptionalUserSystem } from '@/components/ConfigProvider';
import { Slot } from '@/components/plugins/Slot';
import { ActionBarUtilityButtons } from '@/components/tasks/follow-up/ActionBarUtilityButtons';
import { ComposerPrimaryActionButton } from '@/components/tasks/follow-up/ComposerPrimaryActionButton';
import type { AtReferenceMember } from '@/components/tasks/follow-up/composerAtReferences';
import { SessionComposerFrame } from '@/components/tasks/follow-up/SessionComposerFrame';
import {
  createUploadedImageAttachment,
  revokeComposerImagePreviewUrl,
  type SessionComposerImageAttachment,
} from '@/components/tasks/follow-up/sessionComposerImages';
import {
  SessionComposerAttachmentDrawer,
  SessionComposerInput,
} from '@/components/tasks/follow-up/SessionComposerInput';
import type { ExecutorProfileId } from 'shared/types';
import {
  getSessionComposerFileRefs,
  serializeSessionComposerBackendMessage,
} from '@/components/tasks/follow-up/sessionComposerStructuredTokens';
import { useSessionComposerPromptEnhancement } from '@/components/tasks/follow-up/useSessionComposerPromptEnhancement';
import { Button } from '@/components/ui/button';
import type { AgentAvailableCommand } from '@/features/agents/types';
import {
  beginCollaborationComposerSend,
  restoreCollaborationComposerAfterSendFailure,
  revokeCollaborationSendAttachments,
} from '@/features/collaboration/collaborationComposerSend';
import {
  CollaborationReplyCapsule,
  replyCapsuleText,
} from '@/features/collaboration/CollaborationReplyCapsule';
import { sharedSpaceComposerDraftStore } from '@/features/collaboration/spaceComposerDrafts';
import '@/features/collaboration/collaboration.css';
import { imagesApi } from '@/lib/api';
import type { PromptEnhancementContextMessage } from '@/lib/api/config';
import { useBackendTransport } from '@/lib/transport';
import { prepareImageFileForUpload } from '@/utils/clipboard';

export interface ComposerSendAttachments {
  images?: string[];
  fileRefs?: Array<{ path: string; startLine?: number; endLine?: number }>;
}

export interface CollaborationV2ComposerProps {
  /** Scopes draft / attachment persistence & prompt enhancement run state. */
  scopeKey: string;
  sessionId: string;
  placeholder: string;
  sendLabel: string;
  stopLabel?: string;
  disabled?: boolean;
  sending?: boolean;
  isWorking?: boolean;
  error?: string | null;
  onErrorChange?: (error: string | null) => void;
  spaceMembers?: AtReferenceMember[];
  /** Optional workspace id so image uploads stage directly into the workspace `.vibe-images/` folder. */
  workspaceId?: string | null;
  /** Working directory (e.g. Bot Home path) for resolving local skills in `/` and `$` triggers. */
  workspacePath?: string | null;
  /** Active Agent executor profile for resolving agent slash commands and skills. */
  executorProfile?: ExecutorProfileId | null;
  /** Live runtime slash commands advertised by the active Agent session. */
  availableCommands?: AgentAvailableCommand[] | null;
  /** Whether the active Agent session is still loading its slash command catalog. */
  commandsLoading?: boolean;
  /** Include project/Bot-directory skills in `/` search even for `$`-skill agents. */
  includeWorkspaceSkillsInSlash?: boolean;
  contextMessages?: PromptEnhancementContextMessage[];
  /** Optional ref exposed so parent actions (e.g. quick member mention chips, quote selection) can replace draft text. */
  externalReplaceDraftRef?: React.MutableRefObject<
    ((next: string) => void) | null
  >;
  /** Optional controlled draft value getter/setter hook when parent inserts text. */
  onDraftChange?: (value: string) => void;
  /** Optional reply target rendered as a V1 reply capsule above the composer. */
  replyingTo?: { id: string; text: string } | null;
  onDismissReply?: () => void;
  /** Optional overlay stack (e.g. PermissionRequestStack / AgentQuestionCard) anchored above the composer. */
  overlay?: ReactNode;
  /** Optional upward-extending cockpit dock (e.g. BotWorkersComposerDock) tucked behind the composer's top edge. */
  tabs?: ReactNode;
  /** Optional extra controls rendered right after the `@` button on the left side. */
  leadingExtra?: ReactNode;
  /** Optional session configuration summary rendered right-aligned before the send button. */
  sessionSettingsSlot?: ReactNode;
  /** Optional footer row rendered below the composer frame (e.g. context usage ring). */
  footer?: ReactNode;
  /** Sends the composed message text along with any structured image/file attachments. */
  onSend: (
    content: string,
    attachments?: ComposerSendAttachments
  ) => Promise<void> | void;
  /** Stops the currently running assistant turn when working. */
  onStop?: () => void | Promise<void>;
  testId?: string;
}

export function CollaborationV2Composer({
  scopeKey,
  sessionId,
  placeholder,
  sendLabel,
  stopLabel,
  disabled = false,
  sending = false,
  isWorking = false,
  error = null,
  onErrorChange,
  spaceMembers,
  workspaceId = null,
  workspacePath = null,
  executorProfile = null,
  availableCommands = null,
  commandsLoading = false,
  includeWorkspaceSkillsInSlash = false,
  contextMessages = [],
  externalReplaceDraftRef,
  onDraftChange,
  replyingTo = null,
  onDismissReply,
  overlay,
  tabs,
  leadingExtra,
  sessionSettingsSlot,
  footer,
  onSend,
  onStop,
  testId = 'collaboration-composer',
}: CollaborationV2ComposerProps) {
  const { t } = useTranslation(['panels', 'bots']);
  const transport = useBackendTransport();
  const userSystem = useOptionalUserSystem();

  const draftKey = `bot-v2:${scopeKey}`;
  const [draft, setDraftState] = useState(
    () => sharedSpaceComposerDraftStore.get(draftKey).text
  );
  const [attachedImages, setAttachedImages] = useState<
    SessionComposerImageAttachment[]
  >(() => sharedSpaceComposerDraftStore.get(draftKey).images);
  const [localError, setLocalError] = useState<string | null>(null);

  const composerContainerRef = useRef<HTMLDivElement | null>(null);
  const composerFileInputRef = useRef<HTMLInputElement | null>(null);
  const replaceDraftRef = useRef<((next: string) => void) | null>(null);
  const prevDraftKeyRef = useRef(draftKey);
  const draftRef = useRef(draft);
  draftRef.current = draft;
  const attachedImagesRef = useRef(attachedImages);
  attachedImagesRef.current = attachedImages;
  const sentAttachmentsRef = useRef<SessionComposerImageAttachment[]>([]);
  const onDraftChangeRef = useRef(onDraftChange);
  onDraftChangeRef.current = onDraftChange;

  const setDraft = useCallback(
    (next: string) => {
      draftRef.current = next;
      setDraftState(next);
      onDraftChangeRef.current?.(next);
      sharedSpaceComposerDraftStore.remember(
        { text: next, images: attachedImagesRef.current },
        draftKey
      );
    },
    [draftKey]
  );

  const applyDraftValue = useCallback(
    (next: string) => {
      setDraft(next);
      replaceDraftRef.current?.(next);
    },
    [setDraft]
  );

  useEffect(() => {
    if (!externalReplaceDraftRef) return;
    externalReplaceDraftRef.current = applyDraftValue;
    return () => {
      if (externalReplaceDraftRef.current === applyDraftValue) {
        externalReplaceDraftRef.current = null;
      }
    };
  }, [applyDraftValue, externalReplaceDraftRef]);

  useEffect(() => {
    const prevKey = prevDraftKeyRef.current;
    if (prevKey === draftKey) return;
    const nextSnapshot = sharedSpaceComposerDraftStore.switchThread(
      draftKey,
      { text: draftRef.current, images: attachedImagesRef.current },
      prevKey
    );
    prevDraftKeyRef.current = draftKey;
    draftRef.current = nextSnapshot.text;
    setDraftState(nextSnapshot.text);
    onDraftChangeRef.current?.(nextSnapshot.text);
    replaceDraftRef.current?.(nextSnapshot.text);
    setAttachedImages(nextSnapshot.images);
    setLocalError(null);
  }, [draftKey]);

  useEffect(() => {
    return () => {
      sharedSpaceComposerDraftStore.remember(
        { text: draftRef.current, images: attachedImagesRef.current },
        prevDraftKeyRef.current
      );
      revokeCollaborationSendAttachments(sentAttachmentsRef.current);
    };
  }, []);

  const reportError = useCallback(
    (message: string | null) => {
      setLocalError(message);
      onErrorChange?.(message);
    },
    [onErrorChange]
  );

  const promptEnhancementEnabled =
    userSystem?.config?.prompt_enhancement_enabled === true;

  const { isEnhancingPrompt, handleEnhancePrompt } =
    useSessionComposerPromptEnhancement({
      draftPrompt: draft,
      sessionId,
      workspaceId: null,
      contextMessages,
      applyEnhancedPrompt: applyDraftValue,
      setFollowUpError: (message) => reportError(message),
    });

  const handleRemoveAttachedImage = useCallback(
    (id: string) => {
      setAttachedImages((prev) => {
        const target = prev.find((item) => item.id === id);
        if (target) {
          revokeComposerImagePreviewUrl(target);
        }
        const next = prev.filter((item) => item.id !== id);
        sharedSpaceComposerDraftStore.remember(
          { text: draftRef.current, images: next },
          draftKey
        );
        return next;
      });
    },
    [draftKey]
  );

  const handleAttachFiles = useCallback(
    async (files: File[]) => {
      if (files.length === 0) return;
      reportError(null);
      for (const file of files) {
        if (file.type && !file.type.startsWith('image/')) {
          reportError(
            t('bots:chat.imageOnlyAttachmentError', {
              defaultValue: 'Only image attachments are supported here.',
            })
          );
          continue;
        }
        try {
          const prepared = prepareImageFileForUpload(file);
          const response = workspaceId
            ? await imagesApi.uploadForAttempt(workspaceId, prepared)
            : await imagesApi.upload(prepared);
          const nextAttachment = createUploadedImageAttachment(
            response,
            URL.createObjectURL(prepared)
          );
          setAttachedImages((prev) => {
            const next = [...prev, nextAttachment];
            sharedSpaceComposerDraftStore.remember(
              { text: draftRef.current, images: next },
              draftKey
            );
            return next;
          });
        } catch (cause) {
          reportError(
            cause instanceof Error ? cause.message : t('bots:chat.sendError')
          );
        }
      }
    },
    [draftKey, reportError, t, workspaceId]
  );

  const handleComposerFileSelect = useCallback(
    (event: ChangeEvent<HTMLInputElement>) => {
      const files = Array.from(event.target.files ?? []);
      event.target.value = '';
      if (files.length === 0) return;
      void handleAttachFiles(files);
    },
    [handleAttachFiles]
  );

  const handleTriggerAtReference = useCallback(() => {
    const currentDraft = draftRef.current;
    const nextValue = currentDraft.endsWith('@')
      ? currentDraft
      : currentDraft.length > 0 && !/\s$/.test(currentDraft)
        ? `${currentDraft} @`
        : `${currentDraft}@`;
    setDraft(nextValue);
    replaceDraftRef.current?.(nextValue);

    const root = composerContainerRef.current;
    const editable = root?.querySelector<HTMLDivElement>(
      '[contenteditable="true"], [contenteditable="false"][role="combobox"]'
    );
    if (!editable) return;
    editable.focus();

    let lastTextNode: Text | null = null;
    const walker = document.createTreeWalker(editable, NodeFilter.SHOW_TEXT);
    let current = walker.nextNode();
    while (current) {
      lastTextNode = current as Text;
      current = walker.nextNode();
    }
    if (!lastTextNode || !(lastTextNode.textContent ?? '').endsWith('@')) {
      const suffix =
        editable.textContent &&
        !editable.textContent.endsWith('@') &&
        !/\s$/.test(editable.textContent)
          ? ' @'
          : !editable.textContent?.endsWith('@')
            ? '@'
            : '';
      if (suffix) {
        if (lastTextNode) {
          lastTextNode.textContent = `${lastTextNode.textContent ?? ''}${suffix}`;
        } else {
          lastTextNode = document.createTextNode(nextValue || '@');
          editable.appendChild(lastTextNode);
        }
      }
    }
    if (lastTextNode) {
      const selection = window.getSelection();
      if (selection) {
        const range = document.createRange();
        const offset = (lastTextNode.textContent ?? '').length;
        range.setStart(lastTextNode, offset);
        range.collapse(true);
        selection.removeAllRanges();
        selection.addRange(range);
      }
    }
    editable.dispatchEvent(new Event('input', { bubbles: true }));
  }, [setDraft]);

  const submitComposed = useCallback(
    async (rawText?: string) => {
      const sourceText = rawText ?? draftRef.current;
      const sendingAttachments = attachedImagesRef.current;
      const textPart = serializeSessionComposerBackendMessage(sourceText)
        .replace(/\u00a0/g, ' ')
        .trim();
      const imagePaths = sendingAttachments
        .map((image) => image.path)
        .filter(Boolean);
      const fileRefs = getSessionComposerFileRefs(sourceText);
      const structuredAttachments: ComposerSendAttachments | undefined =
        imagePaths.length > 0 || fileRefs.length > 0
          ? {
              ...(imagePaths.length > 0 ? { images: imagePaths } : {}),
              ...(fileRefs.length > 0 ? { fileRefs } : {}),
            }
          : undefined;
      if ((!textPart && !structuredAttachments) || disabled || sending) return;

      const replySnippet = replyingTo ? replyCapsuleText(replyingTo.text) : '';
      const content = replySnippet
        ? textPart
          ? `> ${replySnippet}\n\n${textPart}`
          : `> ${replySnippet}`
        : textPart;

      const beforeSend = beginCollaborationComposerSend(sendingAttachments);
      sentAttachmentsRef.current = beforeSend.sentAttachments;
      reportError(null);
      setDraft(beforeSend.message);
      replaceDraftRef.current?.('');
      setAttachedImages(beforeSend.attachments);
      sharedSpaceComposerDraftStore.remember(
        { text: '', images: [] },
        draftKey
      );
      onDismissReply?.();

      try {
        if (structuredAttachments) {
          await onSend(content, structuredAttachments);
        } else {
          await onSend(content);
        }
        revokeCollaborationSendAttachments(sentAttachmentsRef.current);
        sentAttachmentsRef.current = [];
      } catch (cause) {
        applyDraftValue(sourceText);
        setAttachedImages((current) => {
          const restored = restoreCollaborationComposerAfterSendFailure({
            currentAttachments: current,
            sentAttachments: sentAttachmentsRef.current,
          });
          sentAttachmentsRef.current = [];
          sharedSpaceComposerDraftStore.remember(
            { text: sourceText, images: restored },
            draftKey
          );
          return restored;
        });
        reportError(
          cause instanceof Error ? cause.message : t('bots:chat.sendError')
        );
      }
    },
    [
      applyDraftValue,
      disabled,
      draftKey,
      onDismissReply,
      onSend,
      replyingTo,
      reportError,
      sending,
      setDraft,
      t,
    ]
  );

  const displayedError = error || localError;
  const effectiveDisabled = disabled || sending;
  const canSend =
    Boolean(draft.trim() || attachedImages.length > 0) && !effectiveDisabled;

  const chooseFileLabel = t('panels:ui.collabPage.chooseFile');
  const atButtonLabel = t('panels:ui.collabPage.bot');

  return (
    <div
      ref={composerContainerRef}
      className="collaboration-composer-wrap"
      data-testid={testId}
    >
      {displayedError ? (
        <p className="collaboration-error" role="alert">
          {displayedError}
        </p>
      ) : null}

      <SessionComposerFrame
        overlay={overlay}
        tabs={tabs}
        status={
          replyingTo && onDismissReply ? (
            <CollaborationReplyCapsule
              text={replyingTo.text}
              onDismiss={onDismissReply}
            />
          ) : null
        }
        drawer={
          <SessionComposerAttachmentDrawer
            images={attachedImages}
            disabled={effectiveDisabled}
            onRemoveImage={handleRemoveAttachedImage}
          />
        }
        footer={footer}
      >
        <SessionComposerInput
          value={draft}
          disabled={effectiveDisabled}
          placeholder={placeholder}
          replaceValueRef={replaceDraftRef}
          context={{
            sessionId,
            transport,
            ...(workspacePath ? { workspacePath } : {}),
            ...(executorProfile ? { executorProfile } : {}),
            ...(availableCommands !== null ? { availableCommands } : {}),
            ...(commandsLoading ? { commandsLoading } : {}),
            ...(includeWorkspaceSkillsInSlash
              ? { includeWorkspaceSkillsInSlash: true }
              : {}),
            ...(spaceMembers ? { spaceMembers } : {}),
          }}
          onChange={setDraft}
          onSubmit={(value) => {
            if (effectiveDisabled) return false;
            if (!value.trim() && attachedImagesRef.current.length === 0) {
              return false;
            }
            void submitComposed(value);
            return true;
          }}
          onAttachImages={(files) => {
            void handleAttachFiles(files);
          }}
        />

        <div className="flex flex-wrap items-center gap-1.5 pt-0.5">
          <input
            ref={composerFileInputRef}
            type="file"
            accept="image/*"
            multiple
            disabled={effectiveDisabled}
            className="hidden"
            onChange={handleComposerFileSelect}
          />
          <Button
            type="button"
            onClick={() => composerFileInputRef.current?.click()}
            disabled={effectiveDisabled}
            size="sm"
            variant="ghost"
            className="collaboration-icon-btn h-7 w-7 p-0"
            title={chooseFileLabel}
            aria-label={chooseFileLabel}
          >
            <Paperclip className="h-3.5 w-3.5" aria-hidden="true" />
          </Button>

          <ActionBarUtilityButtons
            compactContextEnabled={false}
            canCompactContext={false}
            isCompactingContext={false}
            promptEnhancementEnabled={promptEnhancementEnabled}
            isEnhancingPrompt={isEnhancingPrompt}
            canEnhancePrompt={Boolean(draft.trim()) && !effectiveDisabled}
            onCompactContext={() => {}}
            onEnhancePrompt={() => {
              void handleEnhancePrompt();
            }}
          />

          <Button
            type="button"
            onClick={handleTriggerAtReference}
            disabled={effectiveDisabled}
            size="sm"
            variant="ghost"
            className="collaboration-icon-btn h-7 w-7 p-0"
            title={atButtonLabel}
            aria-label={atButtonLabel}
          >
            <AtSign className="h-3.5 w-3.5" aria-hidden="true" />
          </Button>

          {leadingExtra}

          <div className="flex-1" />

          {sessionSettingsSlot}

          <Slot
            name="composer.toolbar"
            slotProps={{
              isEditable: !effectiveDisabled,
              isAttemptRunning: sending || isWorking,
            }}
          />

          {isWorking &&
          onStop &&
          !draft.trim() &&
          attachedImages.length === 0 ? (
            <ComposerPrimaryActionButton
              action="stop"
              label={stopLabel ?? sendLabel}
              onClick={() => void onStop()}
            />
          ) : (
            <ComposerPrimaryActionButton
              action="send"
              label={sendLabel}
              pending={sending}
              disabled={!canSend}
              onClick={() => void submitComposed(draft)}
            />
          )}
        </div>
      </SessionComposerFrame>
    </div>
  );
}
