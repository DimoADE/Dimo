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
import { useSessionComposerPromptEnhancement } from '@/components/tasks/follow-up/useSessionComposerPromptEnhancement';
import { Button } from '@/components/ui/button';
import {
  beginCollaborationComposerSend,
  buildCollaborationSendContent,
  restoreCollaborationComposerAfterSendFailure,
  revokeCollaborationSendAttachments,
} from '@/features/collaboration/collaborationComposerSend';
import '@/features/collaboration/collaboration.css';
import { imagesApi } from '@/lib/api';
import type { PromptEnhancementContextMessage } from '@/lib/api/config';
import { useBackendTransport } from '@/lib/transport';
import { prepareImageFileForUpload } from '@/utils/clipboard';

export interface CollaborationV2ComposerProps {
  /** Scopes draft / attachment reset & prompt enhancement run state. */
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
  contextMessages?: PromptEnhancementContextMessage[];
  /** Optional ref exposed so parent actions (e.g. quick member mention chips) can replace draft text. */
  externalReplaceDraftRef?: React.MutableRefObject<
    ((next: string) => void) | null
  >;
  /** Optional controlled draft value getter/setter hook when parent inserts text. */
  onDraftChange?: (value: string) => void;
  /** Optional extra controls rendered right after the `@` button on the left side. */
  leadingExtra?: ReactNode;
  /** Optional session configuration summary rendered right-aligned before the send button. */
  sessionSettingsSlot?: ReactNode;
  /** Sends the composed message text (including any uploaded attachment markdown). */
  onSend: (content: string) => Promise<void>;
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
  contextMessages = [],
  externalReplaceDraftRef,
  onDraftChange,
  leadingExtra,
  sessionSettingsSlot,
  onSend,
  onStop,
  testId = 'collaboration-composer',
}: CollaborationV2ComposerProps) {
  const { t } = useTranslation(['panels', 'bots']);
  const transport = useBackendTransport();
  const userSystem = useOptionalUserSystem();

  const [draft, setDraftState] = useState('');
  const [attachedImages, setAttachedImages] = useState<
    SessionComposerImageAttachment[]
  >([]);
  const [localError, setLocalError] = useState<string | null>(null);

  const composerContainerRef = useRef<HTMLDivElement | null>(null);
  const composerFileInputRef = useRef<HTMLInputElement | null>(null);
  const replaceDraftRef = useRef<((next: string) => void) | null>(null);
  const draftRef = useRef(draft);
  draftRef.current = draft;
  const attachedImagesRef = useRef(attachedImages);
  attachedImagesRef.current = attachedImages;
  const sentAttachmentsRef = useRef<SessionComposerImageAttachment[]>([]);

  const setDraft = useCallback(
    (next: string) => {
      draftRef.current = next;
      setDraftState(next);
      onDraftChange?.(next);
    },
    [onDraftChange]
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
    setDraft('');
    setLocalError(null);
    setAttachedImages((prev) => {
      revokeCollaborationSendAttachments(prev);
      return [];
    });
  }, [scopeKey, setDraft]);

  useEffect(() => {
    return () => {
      revokeCollaborationSendAttachments(attachedImagesRef.current);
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

  const handleRemoveAttachedImage = useCallback((id: string) => {
    setAttachedImages((prev) => {
      const target = prev.find((item) => item.id === id);
      if (target) {
        revokeComposerImagePreviewUrl(target);
      }
      return prev.filter((item) => item.id !== id);
    });
  }, []);

  const handleAttachFiles = useCallback(
    async (files: File[]) => {
      if (files.length === 0) return;
      reportError(null);
      for (const file of files) {
        try {
          const prepared = prepareImageFileForUpload(file);
          const response = await imagesApi.upload(prepared);
          const nextAttachment = createUploadedImageAttachment(
            response,
            URL.createObjectURL(prepared)
          );
          setAttachedImages((prev) => [...prev, nextAttachment]);
        } catch (cause) {
          reportError(
            cause instanceof Error ? cause.message : t('bots:chat.sendError')
          );
        }
      }
    },
    [reportError, t]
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
      const content = buildCollaborationSendContent(
        sourceText,
        sendingAttachments
      );
      if (!content || disabled || sending) return;

      const beforeSend = beginCollaborationComposerSend(sendingAttachments);
      sentAttachmentsRef.current = beforeSend.sentAttachments;
      reportError(null);
      setDraft(beforeSend.message);
      replaceDraftRef.current?.('');
      setAttachedImages(beforeSend.attachments);

      try {
        await onSend(content);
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
          return restored;
        });
        reportError(
          cause instanceof Error ? cause.message : t('bots:chat.sendError')
        );
      }
    },
    [applyDraftValue, disabled, onSend, reportError, sending, setDraft, t]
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
        drawer={
          <SessionComposerAttachmentDrawer
            images={attachedImages}
            disabled={effectiveDisabled}
            onRemoveImage={handleRemoveAttachedImage}
          />
        }
      >
        <SessionComposerInput
          value={draft}
          disabled={effectiveDisabled}
          placeholder={placeholder}
          replaceValueRef={replaceDraftRef}
          context={{
            sessionId,
            transport,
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

          {isWorking && onStop && !draft.trim() && attachedImages.length === 0 ? (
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
