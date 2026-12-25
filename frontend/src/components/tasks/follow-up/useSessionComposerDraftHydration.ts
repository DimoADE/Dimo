import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type Dispatch,
  type SetStateAction,
} from 'react';
import type { DraftFollowUpData } from 'shared/types';
import {
  draftRepeatsQueuedMessage,
  getDraftScratchHydrationDecision,
  getQueuedDraftEchoSuppression,
} from './sessionComposerDraft';
import { getAfterSendCleanup } from './sessionComposerSubmit';
import {
  imageAttachmentFromPath,
  revokeComposerImagePreviewUrl,
  type SessionComposerImageAttachment,
} from './sessionComposerImages';

const NO_QUEUED_MESSAGES: readonly string[] = [];

export function useSessionComposerDraftHydration({
  scratchId,
  isScratchLoading,
  scratchData,
  localMessage,
  hasLocalImages = false,
  setLocalMessage,
  setAttachedImages,
  setSelectedMode,
  setSelectedConfigValues,
  allowSessionControlsHydration = true,
  cancelDebouncedSave,
  deleteScratch,
  savedRevision,
  serverRevision,
  queuedMessageTexts = NO_QUEUED_MESSAGES,
  isEditingQueued = false,
  onQueuedDraftSuppressed,
}: {
  scratchId: string | undefined;
  isScratchLoading: boolean;
  scratchData: DraftFollowUpData | undefined;
  localMessage?: string;
  hasLocalImages?: boolean;
  setLocalMessage: Dispatch<SetStateAction<string>>;
  setAttachedImages: Dispatch<SetStateAction<SessionComposerImageAttachment[]>>;
  /** Pending ACP session-mode state, seeded from a create-form preset. */
  setSelectedMode?: Dispatch<SetStateAction<string | null>>;
  /** Pending ACP config-option state, seeded from a create-form preset. */
  setSelectedConfigValues?: Dispatch<SetStateAction<Record<string, string>>>;
  /**
   * Only hydrate mode/config overrides from draft scratch for pre-creation or
   * brand-new sessions without live/persisted controls. Once a session has live
   * controls or prior turns, the backend binding is the sole authority.
   */
  allowSessionControlsHydration?: boolean;
  cancelDebouncedSave: () => void;
  deleteScratch: () => Promise<void>;
  savedRevision?: number | null;
  serverRevision?: number | null;
  queuedMessageTexts?: readonly string[];
  isEditingQueued?: boolean;
  onQueuedDraftSuppressed?: () => void;
}) {
  const previousScratchIdRef = useRef<string | undefined>(scratchId);
  const hydratedScratchIdRef = useRef<string | undefined>(undefined);
  const [hydratedScratchId, setHydratedScratchId] = useState<
    string | undefined
  >(undefined);
  const hydratedEchoRef = useRef('');
  const userEditedRef = useRef(false);
  const suppressedEchoRef = useRef<string | null>(null);
  const queuedDraftSuppressedRef = useRef(onQueuedDraftSuppressed);
  queuedDraftSuppressedRef.current = onQueuedDraftSuppressed;

  useEffect(() => {
    const previousScratchId = previousScratchIdRef.current;
    const switchedBetweenDistinctTargets =
      previousScratchId !== undefined && previousScratchId !== scratchId;
    previousScratchIdRef.current = scratchId;

    let effectiveLocalMessage = localMessage;
    let effectiveHasLocalImages = hasLocalImages;
    if (switchedBetweenDistinctTargets) {
      // Switching to a different project/session while staying mounted must
      // clear the previous target's local text and attachments before
      // hydrating the new target's draft.
      hydratedScratchIdRef.current = undefined;
      setHydratedScratchId(undefined);
      hydratedEchoRef.current = '';
      userEditedRef.current = false;
      suppressedEchoRef.current = null;
      effectiveLocalMessage = '';
      effectiveHasLocalImages = false;
      setLocalMessage('');
      setAttachedImages((prev) => {
        if (prev.length === 0) return prev;
        prev.forEach(revokeComposerImagePreviewUrl);
        return [];
      });
    } else if (
      hydratedScratchIdRef.current &&
      hydratedScratchIdRef.current !== scratchId
    ) {
      hydratedEchoRef.current = '';
      userEditedRef.current = false;
      suppressedEchoRef.current = null;
    }
    const hydration = getDraftScratchHydrationDecision({
      isScratchLoading,
      hydratedScratchId: hydratedScratchIdRef.current,
      scratchId,
      scratchData,
      localMessage: effectiveLocalMessage,
      hasLocalImages: effectiveHasLocalImages,
      queuedMessageTexts,
    });
    hydratedScratchIdRef.current = hydration.hydratedScratchId;
    if (hydration.hydratedScratchId === scratchId && !isScratchLoading) {
      setHydratedScratchId(scratchId);
    }
    if (!hydration.shouldHydrate) return;

    hydratedEchoRef.current = hydration.message ?? '';
    userEditedRef.current = false;
    suppressedEchoRef.current = null;
    setLocalMessage(hydration.message ?? '');
    setAttachedImages((prev) => {
      const prevByPath = new Map(prev.map((image) => [image.path, image]));
      const nextPaths = new Set(hydration.imagePaths);
      for (const image of prev) {
        if (!nextPaths.has(image.path)) {
          revokeComposerImagePreviewUrl(image);
        }
      }
      return hydration.imagePaths.map(
        (path) => prevByPath.get(path) ?? imageAttachmentFromPath(path)
      );
    });
    if (allowSessionControlsHydration) {
      if (hydration.modeOverride !== null) {
        setSelectedMode?.(hydration.modeOverride);
      }
      if (Object.keys(hydration.configOverrides).length > 0) {
        setSelectedConfigValues?.(hydration.configOverrides);
      }
    }
    const scratchMessage =
      typeof scratchData?.message === 'string' ? scratchData.message : '';
    if (draftRepeatsQueuedMessage(scratchMessage, queuedMessageTexts)) {
      queuedDraftSuppressedRef.current?.();
    }
  }, [
    allowSessionControlsHydration,
    hasLocalImages,
    isScratchLoading,
    localMessage,
    queuedMessageTexts,
    scratchData,
    scratchId,
    setAttachedImages,
    setLocalMessage,
    setSelectedMode,
    setSelectedConfigValues,
  ]);

  useEffect(() => {
    const decision = getQueuedDraftEchoSuppression({
      isEditingQueued,
      userEdited: userEditedRef.current,
      hydratedEcho: hydratedEchoRef.current,
      localMessage: localMessage ?? '',
      queuedMessageTexts,
      alreadySuppressedEcho: suppressedEchoRef.current,
    });
    userEditedRef.current = decision.userEdited;
    if (!decision.suppress) return;
    const echo = hydratedEchoRef.current.trim();
    suppressedEchoRef.current = echo;
    hydratedEchoRef.current = '';
    setLocalMessage('');
    setAttachedImages((prev) => {
      prev.forEach(revokeComposerImagePreviewUrl);
      return [];
    });
    queuedDraftSuppressedRef.current?.();
  }, [
    isEditingQueued,
    localMessage,
    queuedMessageTexts,
    setAttachedImages,
    setLocalMessage,
  ]);

  const handleAfterSendCleanup = useCallback(async () => {
    cancelDebouncedSave();
    const cleanup = getAfterSendCleanup({
      attachments: [],
      scratchId,
      savedRevision,
      serverRevision,
    });
    setLocalMessage(cleanup.message);
    setAttachedImages((prev) => {
      const imageCleanup = getAfterSendCleanup({
        attachments: prev,
        scratchId,
        savedRevision,
        serverRevision,
      });
      imageCleanup.imagesToRevoke.forEach(revokeComposerImagePreviewUrl);
      return imageCleanup.attachments;
    });
    hydratedScratchIdRef.current = cleanup.hydratedScratchId;
    setHydratedScratchId(cleanup.hydratedScratchId);
    if (cleanup.shouldDeleteScratch) {
      await deleteScratch();
    }
  }, [
    cancelDebouncedSave,
    deleteScratch,
    savedRevision,
    scratchId,
    serverRevision,
    setAttachedImages,
    setLocalMessage,
  ]);

  const isDraftHydrated =
    scratchId === undefined || hydratedScratchId === scratchId;

  return { handleAfterSendCleanup, isDraftHydrated };
}
