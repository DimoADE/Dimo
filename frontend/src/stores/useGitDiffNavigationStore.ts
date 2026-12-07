import { create } from 'zustand';
import type { Diff } from 'shared/types';

export type DiffReviewSource =
  | {
      kind: 'worktree';
      repoId: string;
      worktreePath: string | null;
      workspaceId: string | null;
      label: string;
      branch: string | null;
      isMain: boolean;
    }
  | {
      kind: 'branch';
      repoId: string;
      branch: string;
      baseBranch: string | null;
      diffs: Diff[];
      isLoading?: boolean;
    };

interface GitDiffNavigationState {
  targetPath: string | null;
  targetRepoId: string | null;
  requestToken: number;
  reviewSource: DiffReviewSource | null;
  focusPath: (path: string, repoId?: string | null) => void;
  clearTargetPath: () => void;
  setReviewSource: (source: DiffReviewSource | null) => void;
  clearReviewSource: () => void;
}

function normalizePath(path: string): string {
  return path.replace(/\\/g, '/');
}

export const useGitDiffNavigationStore = create<GitDiffNavigationState>(
  (set) => ({
    targetPath: null,
    targetRepoId: null,
    requestToken: 0,
    reviewSource: null,
    focusPath: (path, repoId) =>
      set((state) => ({
        targetPath: normalizePath(path),
        targetRepoId: repoId ?? null,
        requestToken: state.requestToken + 1,
      })),
    clearTargetPath: () => set({ targetPath: null, targetRepoId: null }),
    setReviewSource: (reviewSource) => set({ reviewSource }),
    clearReviewSource: () => set({ reviewSource: null }),
  })
);
