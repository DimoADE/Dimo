import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useQueries, useQuery } from '@tanstack/react-query';
import type {
  BundlePreflightIssue,
  GitBranch,
  LinkedWorktreeRepoInput,
  ProjectLinkView,
  Repo,
} from 'shared/types';
import { useUserSystem } from '@/components/ConfigProvider';
import { repoBranchKeys, repoBranchesStaleTime } from '@/hooks/useRepoBranches';
import { attemptsApi, projectsApi, repoApi } from '@/lib/api';
import { getSessionUiErrorMessage } from '@/lib/sessionUiErrors';

export const DEFAULT_AUTO_SELECT_LINKED_REPO_LIMIT = 16;

const EMPTY_LINKS: ProjectLinkView[] = [];
const EMPTY_BRANCHES: GitBranch[] = [];

export interface LinkedWorktreeOption {
  projectId: string;
  displayName: string;
  repoId: string | null;
  branches: GitBranch[];
  selected: boolean;
  baseBranch: string | null;
  isLoadingBranches: boolean;
}

export interface UseLinkedWorktreeSelectionOptions {
  projectId?: string | null;
  enabled?: boolean;
  autoSelectLimit?: number | null;
}

export interface RunLinkedWorktreePreflightInput {
  includeUncommitted: boolean;
  repos: Array<{ repo_id: string; target_branch: string }>;
  fallbackErrorMessage?: string;
}

export interface RunLinkedWorktreePreflightResult {
  ok: boolean;
  linkedWorktreeRepos: LinkedWorktreeRepoInput[];
}

export function resolveDefaultLinkedBaseBranch(
  repo: Repo | undefined,
  branches: GitBranch[]
): string | null {
  const defaultTarget = repo?.default_target_branch?.trim() || null;
  if (
    defaultTarget &&
    (branches.length === 0 || branches.some((b) => b.name === defaultTarget))
  ) {
    return defaultTarget;
  }
  const currentBranch = branches.find((b) => b.is_current);
  return currentBranch?.name ?? branches[0]?.name ?? defaultTarget;
}

function issueMatchesProject(
  issue: BundlePreflightIssue,
  projectId: string,
  repoId: string | null
): boolean {
  if (issue.project_id && issue.project_id === projectId) {
    return true;
  }
  if (repoId && issue.repo_id && issue.repo_id === repoId) {
    return true;
  }
  return false;
}

export function useLinkedWorktreeSelection({
  projectId,
  enabled = true,
  autoSelectLimit,
}: UseLinkedWorktreeSelectionOptions) {
  const { config } = useUserSystem();
  const effectiveAutoSelectLimit: number | null =
    autoSelectLimit !== undefined
      ? autoSelectLimit
      : config?.worktree_settings?.auto_select_linked_repo_limit !== undefined
        ? config.worktree_settings.auto_select_linked_repo_limit
        : DEFAULT_AUTO_SELECT_LINKED_REPO_LIMIT;

  const [manualSelection, setManualSelection] = useState<Record<
    string,
    boolean
  > | null>(null);
  const [branchOverrides, setBranchOverrides] = useState<
    Record<string, string>
  >({});
  const [preflightIssues, setPreflightIssues] = useState<
    BundlePreflightIssue[]
  >([]);
  const [isPreflighting, setIsPreflighting] = useState(false);

  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const activeProjectIdRef = useRef(projectId ?? null);
  activeProjectIdRef.current = projectId ?? null;
  const preflightSeqRef = useRef(0);

  useEffect(() => {
    preflightSeqRef.current += 1;
    setManualSelection(null);
    setBranchOverrides({});
    setPreflightIssues([]);
    setIsPreflighting(false);
  }, [projectId]);

  useEffect(() => {
    if (!enabled) {
      preflightSeqRef.current += 1;
      setPreflightIssues([]);
      setIsPreflighting(false);
    }
  }, [enabled]);

  const linksQuery = useQuery<ProjectLinkView[]>({
    queryKey: ['projectLinks', projectId],
    queryFn: () => projectsApi.listLinks(projectId!),
    enabled: enabled && Boolean(projectId),
    staleTime: 15_000,
  });

  const eligibleLinks = useMemo(() => {
    const raw = linksQuery.data ?? EMPTY_LINKS;
    const seen = new Set<string>();
    const result: Array<ProjectLinkView & { target_project_id: string }> = [];
    for (const link of raw) {
      if (!link.target_project_id || !link.is_git || !link.path_exists) {
        continue;
      }
      if (projectId && link.target_project_id === projectId) {
        continue;
      }
      if (seen.has(link.target_project_id)) {
        continue;
      }
      seen.add(link.target_project_id);
      result.push(link as ProjectLinkView & { target_project_id: string });
    }
    return result;
  }, [linksQuery.data, projectId]);

  const repoQueries = useQueries({
    queries: eligibleLinks.map((link) => ({
      queryKey: ['projectRepositories', link.target_project_id],
      queryFn: () => projectsApi.getRepositories(link.target_project_id),
      enabled: enabled && Boolean(link.target_project_id),
      staleTime: 30_000,
    })),
  });

  const branchQueries = useQueries({
    queries: eligibleLinks.map((link, index) => {
      const primaryRepo = repoQueries[index]?.data?.[0];
      return {
        queryKey: primaryRepo?.id
          ? repoBranchKeys.byRepo(primaryRepo.id)
          : ['repoBranches', 'pending', link.target_project_id],
        queryFn: () => repoApi.getBranches(primaryRepo!.id),
        enabled: enabled && Boolean(primaryRepo?.id),
        staleTime: repoBranchesStaleTime,
      };
    }),
  });

  const defaultSelected =
    effectiveAutoSelectLimit !== null &&
    eligibleLinks.length > 0 &&
    eligibleLinks.length <= effectiveAutoSelectLimit;

  const items = useMemo<LinkedWorktreeOption[]>(() => {
    return eligibleLinks.map((link, index) => {
      const targetProjectId = link.target_project_id;
      const repoQuery = repoQueries[index];
      const primaryRepo = repoQuery?.data?.[0];
      const branchQuery = branchQueries[index];
      const branches = branchQuery?.data ?? EMPTY_BRANCHES;
      const selected =
        manualSelection !== null &&
        Object.prototype.hasOwnProperty.call(manualSelection, targetProjectId)
          ? Boolean(manualSelection[targetProjectId])
          : defaultSelected;
      const baseBranch =
        branchOverrides[targetProjectId] ??
        resolveDefaultLinkedBaseBranch(primaryRepo, branches);
      const isLoadingBranches = Boolean(
        repoQuery?.isLoading || (primaryRepo?.id && branchQuery?.isLoading)
      );

      return {
        projectId: targetProjectId,
        displayName: link.display_name,
        repoId: primaryRepo?.id ?? null,
        branches,
        selected,
        baseBranch,
        isLoadingBranches,
      };
    });
  }, [
    branchOverrides,
    branchQueries,
    defaultSelected,
    eligibleLinks,
    manualSelection,
    repoQueries,
  ]);

  const itemsRef = useRef(items);
  itemsRef.current = items;
  const defaultSelectedRef = useRef(defaultSelected);
  defaultSelectedRef.current = defaultSelected;

  const totalCount = items.length;
  const selectedCount = useMemo(
    () => items.filter((item) => item.selected).length,
    [items]
  );
  const allSelected = totalCount > 0 && selectedCount === totalCount;

  const clearProjectIssues = useCallback((targetProjectId: string) => {
    const repoId =
      itemsRef.current.find((item) => item.projectId === targetProjectId)
        ?.repoId ?? null;
    setPreflightIssues((current) => {
      if (current.length === 0) return current;
      const next = current.filter(
        (issue) => !issueMatchesProject(issue, targetProjectId, repoId)
      );
      return next.length === current.length ? current : next;
    });
  }, []);

  const toggleItem = useCallback(
    (targetProjectId: string) => {
      setManualSelection((prev) => {
        const next: Record<string, boolean> = {};
        for (const item of itemsRef.current) {
          next[item.projectId] =
            prev !== null &&
            Object.prototype.hasOwnProperty.call(prev, item.projectId)
              ? Boolean(prev[item.projectId])
              : defaultSelectedRef.current;
        }
        next[targetProjectId] = !next[targetProjectId];
        return next;
      });
      clearProjectIssues(targetProjectId);
    },
    [clearProjectIssues]
  );

  const toggleAll = useCallback(() => {
    const currentItems = itemsRef.current;
    const currentlyAllSelected =
      currentItems.length > 0 && currentItems.every((item) => item.selected);
    const nextSelected = !currentlyAllSelected;
    const next: Record<string, boolean> = {};
    for (const item of currentItems) {
      next[item.projectId] = nextSelected;
    }
    setManualSelection(next);
    setPreflightIssues([]);
  }, []);

  const setBaseBranch = useCallback(
    (targetProjectId: string, branch: string) => {
      setBranchOverrides((prev) => ({
        ...prev,
        [targetProjectId]: branch,
      }));
      clearProjectIssues(targetProjectId);
    },
    [clearProjectIssues]
  );

  const clearPreflightIssues = useCallback(() => {
    setPreflightIssues([]);
  }, []);

  const reset = useCallback(() => {
    preflightSeqRef.current += 1;
    setManualSelection(null);
    setBranchOverrides({});
    setPreflightIssues([]);
    setIsPreflighting(false);
  }, []);

  const toPayload = useCallback(
    (includeUncommitted: boolean): LinkedWorktreeRepoInput[] => {
      return itemsRef.current
        .filter((item) => item.selected)
        .map((item) => ({
          project_id: item.projectId,
          base_branch: item.baseBranch,
          include_uncommitted: includeUncommitted,
        }));
    },
    []
  );

  const runPreflight = useCallback(
    async ({
      includeUncommitted,
      repos,
      fallbackErrorMessage,
    }: RunLinkedWorktreePreflightInput): Promise<RunLinkedWorktreePreflightResult> => {
      const seq = ++preflightSeqRef.current;
      const targetProjectId = activeProjectIdRef.current;
      const linkedWorktreeRepos = toPayload(includeUncommitted);
      if (!targetProjectId || linkedWorktreeRepos.length === 0) {
        setPreflightIssues([]);
        setIsPreflighting(false);
        return { ok: true, linkedWorktreeRepos: [] };
      }

      setIsPreflighting(true);
      try {
        const preflight = await attemptsApi.preflightBundle({
          projectId: targetProjectId,
          includeUncommitted,
          repos: repos.map((repo) => ({
            repoId: repo.repo_id,
            targetBranch: repo.target_branch,
          })),
          linkedWorktreeRepos,
        });
        if (
          !mountedRef.current ||
          seq !== preflightSeqRef.current ||
          activeProjectIdRef.current !== targetProjectId
        ) {
          return { ok: false, linkedWorktreeRepos };
        }
        if (!preflight.ok) {
          setPreflightIssues(preflight.issues);
          return { ok: false, linkedWorktreeRepos };
        }
        setPreflightIssues([]);
        return { ok: true, linkedWorktreeRepos };
      } catch (error) {
        if (
          mountedRef.current &&
          seq === preflightSeqRef.current &&
          activeProjectIdRef.current === targetProjectId
        ) {
          setPreflightIssues([
            {
              project_id: null,
              repo_id: null,
              display_name: '',
              code: 'not_a_git_repo',
              severity: 'error',
              message: getSessionUiErrorMessage(
                error,
                fallbackErrorMessage ??
                  'Failed to validate linked repositories.'
              ),
            },
          ]);
        }
        return { ok: false, linkedWorktreeRepos };
      } finally {
        if (mountedRef.current && seq === preflightSeqRef.current) {
          setIsPreflighting(false);
        }
      }
    },
    [toPayload]
  );

  const isLoading = Boolean(
    enabled &&
      projectId &&
      (linksQuery.isLoading ||
        repoQueries.some((query) => query.isLoading) ||
        branchQueries.some(
          (query, index) =>
            Boolean(repoQueries[index]?.data?.[0]?.id) && query.isLoading
        ))
  );

  return {
    items,
    selectedCount,
    totalCount,
    allSelected,
    isLoading,
    toggleItem,
    toggleAll,
    setBaseBranch,
    toPayload,
    preflightIssues,
    setPreflightIssues,
    clearPreflightIssues,
    isPreflighting,
    runPreflight,
    reset,
  };
}
