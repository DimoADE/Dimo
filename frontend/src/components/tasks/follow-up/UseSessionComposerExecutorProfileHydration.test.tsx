import { act, renderHook } from '@testing-library/react';
import { useRef, useState, type RefObject } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { type AgentKind, type ExecutorProfileId } from 'shared/types';
import { useSessionComposerExecutorProfileHydration } from './useSessionComposerExecutorProfileHydration';

const defaultProfile = {
  executor: 'codex' as const,
  variant: null,
};
const planProfile = {
  executor: 'codex' as const,
  variant: 'PLAN',
};
const scratchProfile = {
  executor: 'claude_code' as const,
  variant: 'REVIEW',
};

function renderProfileHook(initialProps: {
  scratchId: string | undefined;
  scratchExecutorProfile: ExecutorProfileId | null;
  defaultExecutorProfile: ExecutorProfileId | null;
  initialSelectedExecutorProfile: ExecutorProfileId | null;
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
  return renderHook(
    (props: typeof initialProps) => {
      const [selectedExecutorProfile, setSelectedExecutorProfile] =
        useState<ExecutorProfileId | null>(
          props.initialSelectedExecutorProfile
        );
      const executorProfileRef = useRef<ExecutorProfileId | null>(null);
      const effectiveExecutorProfile =
        selectedExecutorProfile ?? props.defaultExecutorProfile;

      useSessionComposerExecutorProfileHydration({
        scratchId: props.scratchId,
        scratchExecutorProfile: props.scratchExecutorProfile,
        defaultExecutorProfile: props.defaultExecutorProfile,
        selectedExecutorProfile,
        setSelectedExecutorProfile,
        effectiveExecutorProfile,
        executorProfileRef,
        isScratchLoading: props.isScratchLoading,
        isDraftHydrated: props.isDraftHydrated,
        isSessionExecutorLoading: props.isSessionExecutorLoading,
        resolvedSessionExecutor: props.resolvedSessionExecutor,
        localMessage: props.localMessage,
        saveToScratch: props.saveToScratch,
      });

      return {
        selectedExecutorProfile,
        setSelectedExecutorProfile,
        effectiveExecutorProfile,
        executorProfileRef:
          executorProfileRef as RefObject<ExecutorProfileId | null>,
      };
    },
    { initialProps }
  );
}

describe('useSessionComposerExecutorProfileHydration', () => {
  it('resets missing selection to the default profile and hydrates only once per scratch id', () => {
    const saveToScratch = vi.fn().mockResolvedValue(undefined);
    const { result, rerender } = renderProfileHook({
      scratchId: 'session-1',
      scratchExecutorProfile: null,
      defaultExecutorProfile: defaultProfile,
      initialSelectedExecutorProfile: null,
      isScratchLoading: true,
      localMessage: '',
      saveToScratch,
    });

    expect(result.current.selectedExecutorProfile).toBe(defaultProfile);

    rerender({
      scratchId: 'session-1',
      scratchExecutorProfile: null,
      defaultExecutorProfile: defaultProfile,
      initialSelectedExecutorProfile: null,
      isScratchLoading: false,
      localMessage: '',
      saveToScratch,
    });

    expect(result.current.selectedExecutorProfile).toBe(defaultProfile);

    rerender({
      scratchId: 'session-1',
      scratchExecutorProfile: null,
      defaultExecutorProfile: { executor: 'opencode' as const },
      initialSelectedExecutorProfile: null,
      isScratchLoading: false,
      localMessage: '',
      saveToScratch,
    });

    expect(result.current.selectedExecutorProfile).toBe(defaultProfile);
  });

  it('preserves a selected variant while switching scratch ids during scratch loading', () => {
    const saveToScratch = vi.fn().mockResolvedValue(undefined);
    const { result, rerender } = renderProfileHook({
      scratchId: undefined,
      scratchExecutorProfile: null,
      defaultExecutorProfile: defaultProfile,
      initialSelectedExecutorProfile: planProfile,
      isScratchLoading: true,
      localMessage: '',
      saveToScratch,
    });

    rerender({
      scratchId: 'session-2',
      scratchExecutorProfile: null,
      defaultExecutorProfile: defaultProfile,
      initialSelectedExecutorProfile: planProfile,
      isScratchLoading: true,
      localMessage: '',
      saveToScratch,
    });

    expect(result.current.selectedExecutorProfile).toBe(planProfile);
  });

  it('applies scratch executor profiles once per scratch/profile key', () => {
    const saveToScratch = vi.fn().mockResolvedValue(undefined);
    const { result, rerender } = renderProfileHook({
      scratchId: 'session-1',
      scratchExecutorProfile: null,
      defaultExecutorProfile: defaultProfile,
      initialSelectedExecutorProfile: defaultProfile,
      isScratchLoading: false,
      localMessage: '',
      saveToScratch,
    });

    rerender({
      scratchId: 'session-1',
      scratchExecutorProfile: scratchProfile,
      defaultExecutorProfile: defaultProfile,
      initialSelectedExecutorProfile: defaultProfile,
      isScratchLoading: false,
      localMessage: '',
      saveToScratch,
    });

    expect(result.current.selectedExecutorProfile).toBe(scratchProfile);

    rerender({
      scratchId: 'session-1',
      scratchExecutorProfile: { ...scratchProfile },
      defaultExecutorProfile: defaultProfile,
      initialSelectedExecutorProfile: defaultProfile,
      isScratchLoading: false,
      localMessage: '',
      saveToScratch,
    });

    expect(result.current.selectedExecutorProfile).toBe(scratchProfile);
  });

  it('syncs the latest effective profile ref and autosaves only profile key changes', () => {
    const saveToScratch = vi.fn().mockResolvedValue(undefined);
    const { result, rerender } = renderProfileHook({
      scratchId: 'session-1',
      scratchExecutorProfile: null,
      defaultExecutorProfile: defaultProfile,
      initialSelectedExecutorProfile: defaultProfile,
      isScratchLoading: false,
      localMessage: 'draft',
      saveToScratch,
    });

    expect(result.current.executorProfileRef.current).toBe(defaultProfile);
    expect(saveToScratch).toHaveBeenCalledWith('draft', defaultProfile);

    rerender({
      scratchId: 'session-1',
      scratchExecutorProfile: null,
      defaultExecutorProfile: defaultProfile,
      initialSelectedExecutorProfile: defaultProfile,
      isScratchLoading: false,
      localMessage: 'draft changed',
      saveToScratch,
    });

    expect(saveToScratch).toHaveBeenCalledTimes(1);

    rerender({
      scratchId: 'session-1',
      scratchExecutorProfile: planProfile,
      defaultExecutorProfile: defaultProfile,
      initialSelectedExecutorProfile: defaultProfile,
      isScratchLoading: false,
      localMessage: 'draft changed',
      saveToScratch,
    });

    expect(result.current.executorProfileRef.current).toBe(planProfile);
    expect(saveToScratch).toHaveBeenLastCalledWith(
      'draft changed',
      planProfile
    );
  });

  it('waits for an existing session executor to finish loading after project switch instead of locking a fallback profile or poisoning scratch', () => {
    const saveToScratch = vi.fn().mockResolvedValue(undefined);
    const antigravityProfile = {
      executor: 'antigravity' as const,
      variant: null,
    };

    // Mount after switching back to Project A while sessionsApi.getById is still pending.
    const { result, rerender } = renderProfileHook({
      scratchId: 'session-a',
      scratchExecutorProfile: null,
      defaultExecutorProfile: null,
      initialSelectedExecutorProfile: null,
      isScratchLoading: false,
      isSessionExecutorLoading: true,
      resolvedSessionExecutor: null,
      localMessage: '',
      saveToScratch,
    });

    expect(result.current.selectedExecutorProfile).toBeNull();
    expect(saveToScratch).not.toHaveBeenCalled();

    // Session details arrive with Antigravity; selection hydrates cleanly without fake handoff.
    rerender({
      scratchId: 'session-a',
      scratchExecutorProfile: null,
      defaultExecutorProfile: antigravityProfile,
      initialSelectedExecutorProfile: null,
      isScratchLoading: false,
      isSessionExecutorLoading: false,
      resolvedSessionExecutor: 'antigravity' as AgentKind,
      localMessage: '',
      saveToScratch,
    });

    expect(result.current.selectedExecutorProfile).toEqual(antigravityProfile);
    expect(result.current.effectiveExecutorProfile).toEqual(antigravityProfile);
  });

  it('reconciles a fallback selection when the authoritative session executor arrives late, without reverting an explicit manual switch', () => {
    const saveToScratch = vi.fn().mockResolvedValue(undefined);
    const antigravityProfile = {
      executor: 'antigravity' as const,
      variant: null,
    };

    // Even if an initial fallback seeded Codex before storedPersona resolved:
    const { result, rerender } = renderProfileHook({
      scratchId: 'session-a',
      scratchExecutorProfile: null,
      defaultExecutorProfile: defaultProfile,
      initialSelectedExecutorProfile: defaultProfile,
      isScratchLoading: false,
      isSessionExecutorLoading: false,
      resolvedSessionExecutor: null,
      localMessage: '',
      saveToScratch,
    });

    expect(result.current.selectedExecutorProfile).toEqual(defaultProfile);

    // Authoritative session executor arrives late as Antigravity -> reconciles away from Codex.
    rerender({
      scratchId: 'session-a',
      scratchExecutorProfile: null,
      defaultExecutorProfile: antigravityProfile,
      initialSelectedExecutorProfile: defaultProfile,
      isScratchLoading: false,
      isSessionExecutorLoading: false,
      resolvedSessionExecutor: 'antigravity' as AgentKind,
      localMessage: '',
      saveToScratch,
    });

    expect(result.current.selectedExecutorProfile).toEqual(antigravityProfile);

    // Explicit user click switching to Codex while resolvedSessionExecutor stays Antigravity is preserved.
    act(() => {
      result.current.setSelectedExecutorProfile(defaultProfile);
    });
    expect(result.current.selectedExecutorProfile).toEqual(defaultProfile);
  });

  it('does not overwrite a saved draft with an empty message before draft hydration completes', () => {
    const saveToScratch = vi.fn().mockResolvedValue(undefined);
    const { rerender } = renderProfileHook({
      scratchId: 'session-a',
      scratchExecutorProfile: defaultProfile,
      defaultExecutorProfile: defaultProfile,
      initialSelectedExecutorProfile: null,
      isScratchLoading: false,
      isDraftHydrated: false,
      localMessage: '',
      saveToScratch,
    });

    // Scratch stream became ready before draft hydration updated localMessage:
    // autosave must NOT write empty localMessage back to scratch.
    expect(saveToScratch).not.toHaveBeenCalled();

    // Draft hydrates with the saved text; still no redundant write for the same profile.
    rerender({
      scratchId: 'session-a',
      scratchExecutorProfile: defaultProfile,
      defaultExecutorProfile: defaultProfile,
      initialSelectedExecutorProfile: null,
      isScratchLoading: false,
      isDraftHydrated: true,
      localMessage: 'project A saved draft',
      saveToScratch,
    });
    expect(saveToScratch).not.toHaveBeenCalled();
  });
});
