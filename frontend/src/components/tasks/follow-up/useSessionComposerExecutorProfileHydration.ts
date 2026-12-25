import {
  useEffect,
  useRef,
  type Dispatch,
  type RefObject,
  type SetStateAction,
} from 'react';
import type { AgentKind, ExecutorProfileId } from 'shared/types';
import { normalizeAgentIdentity } from '@/features/conversation/conversationStore';
import {
  getDefaultProfileHydrationDecision,
  getExecutorProfileAutosaveDecision,
  getScratchExecutorProfileApplication,
  getScratchProfileResetDecision,
} from './sessionComposerDraft';

export function useSessionComposerExecutorProfileHydration({
  scratchId,
  scratchExecutorProfile,
  defaultExecutorProfile,
  selectedExecutorProfile,
  setSelectedExecutorProfile,
  effectiveExecutorProfile,
  executorProfileRef,
  isScratchLoading,
  isDraftHydrated = true,
  isSessionExecutorLoading = false,
  resolvedSessionExecutor,
  localMessage,
  saveToScratch,
}: {
  scratchId: string | undefined;
  scratchExecutorProfile: ExecutorProfileId | null;
  defaultExecutorProfile: ExecutorProfileId | null;
  selectedExecutorProfile: ExecutorProfileId | null;
  setSelectedExecutorProfile: Dispatch<
    SetStateAction<ExecutorProfileId | null>
  >;
  effectiveExecutorProfile: ExecutorProfileId | null;
  executorProfileRef: RefObject<ExecutorProfileId | null>;
  isScratchLoading: boolean;
  isDraftHydrated?: boolean;
  isSessionExecutorLoading?: boolean;
  resolvedSessionExecutor?: AgentKind | null;
  localMessage: string;
  saveToScratch: (
    message: string,
    executorProfileId: ExecutorProfileId | null
  ) => Promise<void>;
}) {
  const previousScratchIdRef = useRef<string | undefined>(scratchId);
  const hydratedExecutorProfileScratchIdRef = useRef<string | undefined>(
    undefined
  );
  const appliedScratchExecutorProfileKeyRef = useRef<string | null>(null);
  const previousExecutorProfileKeyRef = useRef<string | null>(null);
  const previousResolvedSessionRef = useRef<{
    scratchId: string | undefined;
    executor: string | null;
  }>({
    scratchId,
    executor: resolvedSessionExecutor
      ? normalizeAgentIdentity(resolvedSessionExecutor)
      : null,
  });

  useEffect(() => {
    const decision = getScratchProfileResetDecision({
      previousScratchId: previousScratchIdRef.current,
      scratchId,
      selectedExecutorProfile,
      defaultExecutorProfile,
    });
    previousScratchIdRef.current = decision.previousScratchId;
    if (decision.shouldApplySelectedExecutorProfile) {
      setSelectedExecutorProfile(decision.nextSelectedExecutorProfile);
    }
  }, [
    defaultExecutorProfile,
    scratchId,
    selectedExecutorProfile,
    setSelectedExecutorProfile,
  ]);

  useEffect(() => {
    const decision = getDefaultProfileHydrationDecision({
      isScratchLoading,
      isProfileLoading: isSessionExecutorLoading,
      hydratedScratchId: hydratedExecutorProfileScratchIdRef.current,
      scratchId,
      defaultExecutorProfile,
    });
    hydratedExecutorProfileScratchIdRef.current = decision.hydratedScratchId;
    if (decision.shouldApplySelectedExecutorProfile) {
      setSelectedExecutorProfile(decision.nextSelectedExecutorProfile);
    }
  }, [
    defaultExecutorProfile,
    isScratchLoading,
    isSessionExecutorLoading,
    scratchId,
    setSelectedExecutorProfile,
  ]);

  useEffect(() => {
    const nextNormalizedExecutor = resolvedSessionExecutor
      ? normalizeAgentIdentity(resolvedSessionExecutor)
      : null;
    const previous = previousResolvedSessionRef.current;
    previousResolvedSessionRef.current = {
      scratchId,
      executor: nextNormalizedExecutor,
    };

    if (previous.scratchId !== scratchId) {
      return;
    }
    if (!resolvedSessionExecutor || !nextNormalizedExecutor) {
      return;
    }
    if (previous.executor === nextNormalizedExecutor) {
      return;
    }
    const currentNormalized = selectedExecutorProfile?.executor
      ? normalizeAgentIdentity(selectedExecutorProfile.executor)
      : null;
    if (currentNormalized === nextNormalizedExecutor) {
      return;
    }
    setSelectedExecutorProfile(
      defaultExecutorProfile ?? {
        executor: resolvedSessionExecutor,
        variant: null,
      }
    );
  }, [
    defaultExecutorProfile,
    resolvedSessionExecutor,
    scratchId,
    selectedExecutorProfile?.executor,
    setSelectedExecutorProfile,
  ]);

  useEffect(() => {
    const decision = getScratchExecutorProfileApplication({
      isScratchLoading: isScratchLoading || isSessionExecutorLoading,
      scratchId,
      scratchExecutorProfile,
      appliedKey: appliedScratchExecutorProfileKeyRef.current,
      currentExecutorProfile: selectedExecutorProfile,
    });
    appliedScratchExecutorProfileKeyRef.current = decision.appliedKey;
    if (decision.nextSelectedExecutorProfile) {
      setSelectedExecutorProfile(decision.nextSelectedExecutorProfile);
    }
  }, [
    isScratchLoading,
    isSessionExecutorLoading,
    scratchExecutorProfile,
    scratchId,
    selectedExecutorProfile,
    setSelectedExecutorProfile,
  ]);

  useEffect(() => {
    executorProfileRef.current = effectiveExecutorProfile;
  }, [effectiveExecutorProfile, executorProfileRef]);

  useEffect(() => {
    const decision = getExecutorProfileAutosaveDecision({
      previousProfileKey: previousExecutorProfileKeyRef.current,
      executorProfile: effectiveExecutorProfile,
      isScratchLoading:
        isScratchLoading || isSessionExecutorLoading || !isDraftHydrated,
    });
    previousExecutorProfileKeyRef.current = decision.previousProfileKey;
    if (decision.shouldSaveDraft) {
      void saveToScratch(localMessage, effectiveExecutorProfile);
    }
  }, [
    effectiveExecutorProfile,
    isDraftHydrated,
    isScratchLoading,
    isSessionExecutorLoading,
    localMessage,
    saveToScratch,
  ]);
}
