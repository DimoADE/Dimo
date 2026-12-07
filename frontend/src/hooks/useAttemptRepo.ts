import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useCallback, useEffect, useMemo } from 'react';
import { attemptsApi } from '@/lib/api';
import { configuredBackendTransport } from '@/lib/backendTransport';
import type {
  RepoWithTargetBranch,
  WorkspaceReposChanged,
} from 'shared/types';

const WORKSPACE_REPOS_CHANGED_EVENT = 'workspace-repos-changed';

interface UseAttemptRepoOptions {
  enabled?: boolean;
}

export function useAttemptRepo(
  attemptId?: string,
  options: UseAttemptRepoOptions = {}
) {
  const { enabled = true } = options;
  const queryClient = useQueryClient();

  const query = useQuery<RepoWithTargetBranch[]>({
    queryKey: ['attemptRepo', attemptId],
    queryFn: async () => {
      const repos = await attemptsApi.getRepos(attemptId!);
      return repos;
    },
    enabled: enabled && !!attemptId,
    staleTime: 15_000,
  });

  useEffect(() => {
    const listen = configuredBackendTransport.listen?.bind(
      configuredBackendTransport
    );
    if (!enabled || !attemptId || !listen) return;
    let active = true;
    let unlisten: (() => void) | null = null;

    const register = async () => {
      try {
        const stop = await listen<WorkspaceReposChanged>(
          WORKSPACE_REPOS_CHANGED_EVENT,
          (payload) => {
            if (!active) return;
            if (!payload?.workspace_id || payload.workspace_id === attemptId) {
              void queryClient.invalidateQueries({
                queryKey: ['attemptRepo', attemptId],
              });
              void queryClient.invalidateQueries({
                queryKey: ['workspaceRepoStatuses', attemptId],
              });
            }
          }
        );
        if (!active) {
          stop();
          return;
        }
        unlisten = stop;
      } catch {
        // Ignore transport subscription errors in non-live environments.
      }
    };

    void register();
    return () => {
      active = false;
      unlisten?.();
    };
  }, [attemptId, enabled, queryClient]);

  const repos = useMemo(() => query.data ?? [], [query.data]);

  // Use React Query cache for shared state across all hook consumers
  const { data: selectedRepoId = null } = useQuery<string | null>({
    queryKey: ['attemptRepoSelection', attemptId],
    queryFn: () => null,
    enabled: false,
    staleTime: Infinity,
  });

  const setSelectedRepoId = useCallback(
    (id: string | null) => {
      queryClient.setQueryData(['attemptRepoSelection', attemptId], id);
    },
    [queryClient, attemptId]
  );

  const effectiveSelectedRepoId = useMemo(() => {
    if (repos.length === 0) return null;
    if (
      selectedRepoId !== null &&
      repos.some((repo) => repo.id === selectedRepoId)
    ) {
      return selectedRepoId;
    }
    return repos[0].id;
  }, [repos, selectedRepoId]);

  // Auto-select first repo when none selected or when the current selection
  // does not belong to the active workspace anymore.
  useEffect(() => {
    if (repos.length === 0) {
      if (selectedRepoId !== null) {
        setSelectedRepoId(null);
      }
      return;
    }

    const hasSelectedRepo =
      selectedRepoId !== null &&
      repos.some((repo) => repo.id === selectedRepoId);

    if (!hasSelectedRepo) {
      setSelectedRepoId(repos[0].id);
    }
  }, [repos, selectedRepoId, setSelectedRepoId]);

  return {
    repos,
    selectedRepoId: effectiveSelectedRepoId,
    setSelectedRepoId,
    isLoading: query.isLoading,
    refetch: query.refetch,
  } as const;
}
