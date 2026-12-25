import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type RefObject,
} from 'react';
import type { ExecutorProfileId } from 'shared/types';
import { ScratchType } from 'shared/types';
import { useScratch } from '@/hooks/useScratch';
import { useDebouncedCallback } from '@/hooks/useDebouncedCallback';
import {
  buildDraftFollowUpScratchUpdate,
  extractDraftFollowUpData,
  getDraftExecutorProfile,
  shouldPersistDraftFollowUp,
} from './sessionComposerDraft';

export function useSessionComposerDraftScratch({
  scratchId,
  workspaceId,
  attachedImagePaths,
  executorProfile,
  executorProfileRef,
  preserveSessionControls = true,
}: {
  scratchId: string | undefined;
  workspaceId: string | null | undefined;
  attachedImagePaths: string[];
  executorProfile?: ExecutorProfileId | null;
  executorProfileRef?: RefObject<ExecutorProfileId | null>;
  localMessage?: string;
  preserveSessionControls?: boolean;
}) {
  const {
    scratch,
    updateScratch,
    deleteScratch,
    isLoading: isScratchLoading,
  } = useScratch(ScratchType.DRAFT_FOLLOW_UP, scratchId ?? '');

  const scratchData = extractDraftFollowUpData(scratch);
  const scratchExecutorProfile = useMemo(
    () => getDraftExecutorProfile(scratchData),
    [scratchData]
  );

  const attachedImagePathsRef = useRef<string[]>(attachedImagePaths);
  useEffect(() => {
    attachedImagePathsRef.current = attachedImagePaths;
  }, [attachedImagePaths]);

  const latestExecutorProfileRef = useRef<ExecutorProfileId | null>(
    executorProfile ?? null
  );
  useEffect(() => {
    latestExecutorProfileRef.current = executorProfile ?? null;
  }, [executorProfile]);

  const scratchRef = useRef(scratch);
  useEffect(() => {
    scratchRef.current = scratch;
  }, [scratch]);

  const lastSavedRevisionRef = useRef<number | null>(scratch?.revision ?? null);
  const saveGenerationRef = useRef(0);
  const cancelDebouncedSaveRef = useRef(() => {});
  const [lastSavedRevision, setLastSavedRevision] = useState<number | null>(
    scratch?.revision ?? null
  );

  type PendingDraftSnapshot = {
    scratchId: string | undefined;
    workspaceId: string | null | undefined;
    message: string;
    images: string[];
    executorProfileId: ExecutorProfileId | null;
    hasExistingScratch: boolean;
    scratchData: ReturnType<typeof extractDraftFollowUpData>;
    preserveSessionControls: boolean;
    expectedRevision: number;
    updateScratch: typeof updateScratch;
  };
  const pendingDraftRef = useRef<PendingDraftSnapshot | null>(null);

  const rememberRevision = (revision: number) => {
    lastSavedRevisionRef.current = revision;
    setLastSavedRevision(revision);
  };

  const flushPendingDraftForDeparture = useCallback(() => {
    const pending = pendingDraftRef.current;
    pendingDraftRef.current = null;
    cancelDebouncedSaveRef.current();
    if (!pending || !pending.workspaceId || !pending.scratchId) return;
    if (
      !shouldPersistDraftFollowUp({
        message: pending.message,
        images: pending.images,
        executorProfileId: pending.executorProfileId,
        hasExistingScratch: pending.hasExistingScratch,
      })
    ) {
      return;
    }
    const update = buildDraftFollowUpScratchUpdate(
      pending.message,
      pending.images,
      pending.executorProfileId,
      pending.preserveSessionControls ? pending.scratchData : undefined
    );
    if (!update) return;
    void pending
      .updateScratch({
        ...update,
        expected_revision: pending.expectedRevision,
      })
      .catch((e) => {
        console.error('Failed to flush follow-up draft', e);
      });
  }, []);

  const discardInFlightSaves = () => {
    saveGenerationRef.current += 1;
    pendingDraftRef.current = null;
    cancelDebouncedSaveRef.current();
  };

  const activeScratchIdRef = useRef(scratchId);
  useEffect(() => {
    if (activeScratchIdRef.current === scratchId) return;
    // Flush any unsaved debounced edit for the previous scratch target before
    // switching projects or sessions so drafts are never lost within the
    // debounce window.
    flushPendingDraftForDeparture();
    activeScratchIdRef.current = scratchId;
    saveGenerationRef.current += 1;
    lastSavedRevisionRef.current = null;
    setLastSavedRevision(null);
  }, [flushPendingDraftForDeparture, scratchId]);

  // Flush any pending debounced draft on unmount (e.g., switching projects
  // before the 500ms debounce fires).
  useEffect(() => {
    return () => {
      flushPendingDraftForDeparture();
    };
  }, [flushPendingDraftForDeparture]);

  useEffect(() => {
    if (!scratch) {
      lastSavedRevisionRef.current = null;
      setLastSavedRevision(null);
      return;
    }
    if (
      lastSavedRevisionRef.current == null ||
      scratch.revision > lastSavedRevisionRef.current
    ) {
      rememberRevision(scratch.revision);
    }
  }, [scratch]);

  const saveToScratch = useCallback(
    async (
      message: string,
      executorProfileId: ExecutorProfileId | null,
      images: string[] = attachedImagePathsRef.current
    ) => {
      pendingDraftRef.current = null;
      cancelDebouncedSaveRef.current();
      if (!workspaceId) return;
      if (
        !shouldPersistDraftFollowUp({
          message,
          images,
          executorProfileId,
          hasExistingScratch: !!scratchRef.current,
        })
      ) {
        return;
      }

      const update = buildDraftFollowUpScratchUpdate(
        message,
        images,
        executorProfileId,
        preserveSessionControls ? scratchData : undefined
      );
      if (!update) return;

      const generation = saveGenerationRef.current;
      try {
        const outcome = await updateScratch({
          ...update,
          expected_revision:
            lastSavedRevisionRef.current ?? scratchRef.current?.revision ?? 0,
        });
        if (generation !== saveGenerationRef.current) return;
        if (outcome.kind === 'saved') {
          rememberRevision(outcome.scratch.revision);
        } else {
          rememberRevision(outcome.server.revision);
        }
      } catch (e) {
        console.error('Failed to save follow-up draft', e);
      }
    },
    [preserveSessionControls, scratchData, updateScratch, workspaceId]
  );

  const { debounced: scheduleDebouncedSave, cancel: cancelDebouncedSave } =
    useDebouncedCallback(
      useCallback(
        (value: string) =>
          void saveToScratch(
            value,
            executorProfileRef?.current ?? latestExecutorProfileRef.current
          ),
        [executorProfileRef, saveToScratch]
      ),
      500
    );
  const setFollowUpMessage = useCallback(
    (value: string) => {
      pendingDraftRef.current = {
        scratchId,
        workspaceId,
        message: value,
        images: [...attachedImagePathsRef.current],
        executorProfileId:
          executorProfileRef?.current ?? latestExecutorProfileRef.current,
        hasExistingScratch: !!scratchRef.current,
        scratchData,
        preserveSessionControls,
        expectedRevision:
          lastSavedRevisionRef.current ?? scratchRef.current?.revision ?? 0,
        updateScratch,
      };
      scheduleDebouncedSave(value);
    },
    [
      executorProfileRef,
      preserveSessionControls,
      scheduleDebouncedSave,
      scratchData,
      scratchId,
      updateScratch,
      workspaceId,
    ]
  );
  const cancelPendingDraftWrites = useCallback(() => {
    discardInFlightSaves();
  }, []);
  cancelDebouncedSaveRef.current = cancelDebouncedSave;

  return {
    scratch,
    scratchData,
    scratchExecutorProfile,
    deleteScratch,
    isScratchLoading,
    saveToScratch,
    setFollowUpMessage,
    cancelDebouncedSave: cancelPendingDraftWrites,
    lastSavedRevision,
    scratchRevision: scratch?.revision ?? null,
  };
}
