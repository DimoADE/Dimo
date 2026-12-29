import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import type { IDockviewPanelProps } from 'dockview-react';
import {
  ChevronDown,
  ChevronRight,
  FolderGit2,
  FolderOpen,
  FolderTree,
} from 'lucide-react';
import { useShallow } from 'zustand/react/shallow';
import {
  useFileTreeStore,
  type FileTreeRevealTarget,
} from '@/stores/useFileTreeStore';
import { usePanelActions } from '@/hooks/usePanelActions';
import {
  useOptionalPanelActionsContext,
  type PanelActions,
} from '@/contexts/PanelActionsContext';
import { pickHostDirectory } from '@/lib/hostFs';
import { useProject } from '@/contexts/ProjectContext';
import { useProjectRepos } from '@/hooks/useProjectRepos';
import { useWorktree } from '@/contexts/WorktreeContext';
import { useAttempt } from '@/hooks/useAttempt';
import { useAttemptRepo } from '@/hooks/useAttemptRepo';
import { attemptsApi, fileTreeApi } from '@/lib/api';
import type { DirectoryChildrenResponse } from '@/lib/api';
import { repoApi } from '@/lib/api/repos';
import {
  subscribeFileTreeChanges,
  type FileTreeChange,
} from '@/lib/fileTreeChangeStream';
import { FileTreePanel } from '@/components/file-tree/FileTreePanel';
import type { FileOpenLocation } from '@/components/file-tree/file-tree-types';
import {
  normalizeDirectoryChildrenPageResponse,
  resolveFileTreeAbsolutePath,
  type FileTreeDirectoryPageInfo,
} from '@/components/file-tree/file-tree-utils';
import type { FileTreeChangedDirsSignal } from '@/components/file-tree/panel/useFileTreeLazyLoading';
import { getEditorOpenerService } from '@/features/plugins/providers/hostProviderServices';
import type {
  EditorType,
  RepoWithTargetBranch,
  WorkspaceRepoMemberStatus,
} from 'shared/types';
import { deriveWorkspaceRootPathCandidates } from './workspaceRootPath';
import { replaceFilePathPrefix } from '@/utils/filePaths';

const NOOP_REFRESH_ROOT = () => {};

function extractRootPageInfo(
  response: DirectoryChildrenResponse
): FileTreeDirectoryPageInfo | null {
  const normalized = normalizeDirectoryChildrenPageResponse(response);
  if (
    !normalized.truncated &&
    !normalized.nextCursor &&
    normalized.totalCount === null
  ) {
    return null;
  }
  return {
    nextCursor: normalized.nextCursor,
    totalCount: normalized.totalCount,
    truncated: normalized.truncated,
  };
}

function accumulateWatcherChange(
  change: FileTreeChange,
  pendingDirs: Set<string>
): boolean {
  if (change.changed_dirs_truncated) {
    return true;
  }
  if (Array.isArray(change.changed_dirs)) {
    for (const dir of change.changed_dirs) {
      pendingDirs.add(dir);
    }
    return false;
  }
  // Defensive fallback when a change payload omits changed_dirs metadata.
  return true;
}

function stripWindowsExtendedPathPrefix(path: string): string {
  return path
    .replace(/^\\\\\?\\UNC\\/i, '\\\\')
    .replace(/^\\\\\?\\/i, '')
    .replace(/^\/\?\//i, '')
    .replace(/^\\\?\\/i, '');
}

function normalizePathForComparison(path: string): string {
  return stripWindowsExtendedPathPrefix(path)
    .replace(/\\/g, '/')
    .replace(/\/+$/, '');
}

function deriveRelativeFileTreePath(
  workspacePath: string,
  absolutePath: string
): string | null {
  const normalizedWorkspacePath = normalizePathForComparison(workspacePath);
  const normalizedAbsolutePath = normalizePathForComparison(absolutePath);

  const isWindowsDrive =
    /^[a-z]:(?:\/|$)/i.test(normalizedWorkspacePath) &&
    /^[a-z]:(?:\/|$)/i.test(normalizedAbsolutePath);
  const compareWorkspacePath = isWindowsDrive
    ? normalizedWorkspacePath.toLowerCase()
    : normalizedWorkspacePath;
  const compareAbsolutePath = isWindowsDrive
    ? normalizedAbsolutePath.toLowerCase()
    : normalizedAbsolutePath;

  if (compareAbsolutePath === compareWorkspacePath) {
    return '';
  }

  if (!compareAbsolutePath.startsWith(`${compareWorkspacePath}/`)) {
    return null;
  }

  return normalizedAbsolutePath.slice(normalizedWorkspacePath.length + 1);
}

interface MultiRepoFileTreeSectionProps {
  repo: RepoWithTargetBranch;
  branch: string | null;
  expanded: boolean;
  activeWorktreeId: string | null;
  selectedFilePath: string | null;
  onToggle: () => void;
  onOpenFileForRoot: (
    repoRootPath: string,
    relativePath: string,
    location?: FileOpenLocation
  ) => void;
  onRenameForRoot: (
    repoRootPath: string,
    oldPath: string,
    newPath: string
  ) => void;
  onOpenInExternalEditor: (
    relativePath: string,
    editorType: EditorType
  ) => Promise<void>;
  onOpenInTerminalForRoot?: (
    repoRootPath: string,
    relativePath: string
  ) => void;
  onInvalidateGitQueries: () => void;
  revealTarget: FileTreeRevealTarget | null;
}

function MultiRepoFileTreeSection({
  repo,
  branch,
  expanded,
  activeWorktreeId,
  selectedFilePath,
  onToggle,
  onOpenFileForRoot,
  onRenameForRoot,
  onOpenInExternalEditor,
  onOpenInTerminalForRoot,
  onInvalidateGitQueries,
  revealTarget,
}: MultiRepoFileTreeSectionProps) {
  const { t } = useTranslation(['panels', 'common']);
  const [files, setFiles] = useState<string[]>([]);
  const [directories, setDirectories] = useState<string[]>([]);
  const [gitignoredFiles, setGitignoredFiles] = useState<Set<string>>(
    new Set()
  );
  const [gitignoredDirectories, setGitignoredDirectories] = useState<
    Set<string>
  >(new Set());
  const [rootPageInfo, setRootPageInfo] =
    useState<FileTreeDirectoryPageInfo | null>(null);
  const [sparseCheckoutActive, setSparseCheckoutActive] = useState(false);
  const [changedDirsSignal, setChangedDirsSignal] =
    useState<FileTreeChangedDirsSignal | null>(null);
  const [isLoading, setIsLoading] = useState(false);
  const [refreshToken, setRefreshToken] = useState(0);
  const loadRequestIdRef = useRef(0);
  const refreshTimerRef = useRef<number | null>(null);
  const pendingChangedDirsRef = useRef<Set<string>>(new Set());
  const pendingTruncatedRef = useRef(false);
  const changedDirsSeqRef = useRef(0);

  const loadChildren = useCallback(async (): Promise<boolean> => {
    if (!expanded || !repo.path) return false;
    const requestId = loadRequestIdRef.current + 1;
    loadRequestIdRef.current = requestId;
    setIsLoading(true);
    try {
      const response = await fileTreeApi.listDirectoryChildren(repo.path, '');
      if (requestId !== loadRequestIdRef.current) return false;
      setFiles(response.files);
      setDirectories(response.directories);
      setGitignoredFiles(new Set(response.gitignored_files));
      setGitignoredDirectories(new Set(response.gitignored_directories));
      setRootPageInfo(extractRootPageInfo(response));
      setSparseCheckoutActive(Boolean(response.sparse_checkout_active));
      return true;
    } catch {
      if (requestId !== loadRequestIdRef.current) return false;
      setFiles([]);
      setDirectories([]);
      setGitignoredFiles(new Set());
      setGitignoredDirectories(new Set());
      setRootPageInfo(null);
      setSparseCheckoutActive(false);
      return true;
    } finally {
      if (requestId === loadRequestIdRef.current) {
        setIsLoading(false);
      }
    }
  }, [expanded, repo.path]);

  const refresh = useCallback(async () => {
    const applied = await loadChildren();
    if (applied) {
      setRefreshToken((value) => value + 1);
    }
  }, [loadChildren]);

  useEffect(() => {
    if (!expanded) return;
    void loadChildren();
  }, [expanded, loadChildren]);

  useEffect(() => {
    if (!expanded || !repo.path) return;
    const pendingDirs = pendingChangedDirsRef.current;

    const flushPendingWatcherChanges = () => {
      refreshTimerRef.current = null;
      const dirs = Array.from(pendingDirs);
      const truncated = pendingTruncatedRef.current;
      pendingDirs.clear();
      pendingTruncatedRef.current = false;

      if (!truncated && dirs.length === 0) {
        return;
      }

      if (truncated || dirs.includes('')) {
        void loadChildren();
      }

      const nextId = changedDirsSeqRef.current + 1;
      changedDirsSeqRef.current = nextId;
      setChangedDirsSignal({ id: nextId, dirs, truncated });
    };

    const handleFileTreeChange = (change: FileTreeChange) => {
      const truncated = accumulateWatcherChange(change, pendingDirs);
      if (truncated) {
        pendingTruncatedRef.current = true;
      }
      if (refreshTimerRef.current !== null) return;
      refreshTimerRef.current = window.setTimeout(
        flushPendingWatcherChanges,
        120
      );
    };

    const unsubscribe = subscribeFileTreeChanges(
      repo.path,
      handleFileTreeChange
    );
    return () => {
      unsubscribe();
      pendingDirs.clear();
      pendingTruncatedRef.current = false;
      if (refreshTimerRef.current !== null) {
        window.clearTimeout(refreshTimerRef.current);
        refreshTimerRef.current = null;
      }
    };
  }, [expanded, loadChildren, repo.path]);

  const sectionRevealTarget = useMemo(() => {
    if (!revealTarget || !repo.path) return null;
    const relativePath = deriveRelativeFileTreePath(
      repo.path,
      revealTarget.path
    );
    if (relativePath === null) return null;
    return { ...revealTarget, path: relativePath };
  }, [repo.path, revealTarget]);

  const sectionActiveFilePath = useMemo(() => {
    if (!selectedFilePath || !repo.path) return null;
    return deriveRelativeFileTreePath(repo.path, selectedFilePath);
  }, [repo.path, selectedFilePath]);

  const handleRename = useCallback(
    (oldPath: string, newPath: string) => {
      const remap = (path: string) =>
        replaceFilePathPrefix(path, oldPath, newPath);
      setFiles((paths) => paths.map(remap));
      setDirectories((paths) => paths.map(remap));
      setGitignoredFiles((paths) => new Set(Array.from(paths, remap)));
      setGitignoredDirectories((paths) => new Set(Array.from(paths, remap)));
      onRenameForRoot(repo.path, oldPath, newPath);
    },
    [onRenameForRoot, repo.path]
  );

  const handleOpenInExternalEditorForRepo = useCallback(
    async (relativePath: string, editorType: EditorType) => {
      const trimmed = relativePath.trim();
      const targetPath = repo.path
        ? trimmed
          ? resolveFileTreeAbsolutePath(repo.path, trimmed)
          : repo.path
        : trimmed;
      await onOpenInExternalEditor(targetPath, editorType);
    },
    [onOpenInExternalEditor, repo.path]
  );

  const handleOpenInTerminalForRepo = useMemo(() => {
    if (!onOpenInTerminalForRoot || !repo.path) return undefined;
    return (relativePath: string) =>
      onOpenInTerminalForRoot(repo.path, relativePath);
  }, [onOpenInTerminalForRoot, repo.path]);

  const handleGitStageFile = useMemo(() => {
    if (!repo.id) return undefined;
    const canStageAttempt =
      Boolean(activeWorktreeId) && typeof attemptsApi?.stageFile === 'function';
    const canStageRepo = typeof repoApi?.stageFile === 'function';
    if (!canStageAttempt && !canStageRepo) return undefined;
    return async (relativePath: string) => {
      if (activeWorktreeId && canStageAttempt) {
        await attemptsApi.stageFile(activeWorktreeId, repo.id, relativePath);
      } else if (canStageRepo) {
        await repoApi.stageFile(repo.id, relativePath, repo.path);
      }
      onInvalidateGitQueries();
      await refresh();
    };
  }, [activeWorktreeId, onInvalidateGitQueries, refresh, repo.id, repo.path]);

  const handleGitUnstageFile = useMemo(() => {
    if (!repo.id) return undefined;
    const canUnstageAttempt =
      Boolean(activeWorktreeId) &&
      typeof attemptsApi?.unstageFile === 'function';
    const canUnstageRepo = typeof repoApi?.unstageFile === 'function';
    if (!canUnstageAttempt && !canUnstageRepo) return undefined;
    return async (relativePath: string) => {
      if (activeWorktreeId && canUnstageAttempt) {
        await attemptsApi.unstageFile(activeWorktreeId, repo.id, relativePath);
      } else if (canUnstageRepo) {
        await repoApi.unstageFile(repo.id, relativePath, repo.path);
      }
      onInvalidateGitQueries();
      await refresh();
    };
  }, [activeWorktreeId, onInvalidateGitQueries, refresh, repo.id, repo.path]);

  const handleGitDiscardFile = useMemo(() => {
    if (!repo.id) return undefined;
    const canRevertAttempt =
      Boolean(activeWorktreeId) &&
      typeof attemptsApi?.revertFile === 'function';
    const canRevertRepo = typeof repoApi?.revertFile === 'function';
    if (!canRevertAttempt && !canRevertRepo) return undefined;
    return async (relativePath: string) => {
      if (activeWorktreeId && canRevertAttempt) {
        await attemptsApi.revertFile(activeWorktreeId, repo.id, relativePath);
      } else if (canRevertRepo) {
        await repoApi.revertFile(repo.id, relativePath, repo.path);
      }
      onInvalidateGitQueries();
      await refresh();
    };
  }, [activeWorktreeId, onInvalidateGitQueries, refresh, repo.id, repo.path]);

  return (
    <section
      data-testid={`multi-repo-tree-section-${repo.id}`}
      className={
        expanded
          ? 'flex min-h-[160px] flex-1 flex-col overflow-hidden'
          : 'shrink-0'
      }
    >
      <button
        type="button"
        data-testid={`multi-repo-tree-toggle-${repo.id}`}
        aria-expanded={expanded}
        aria-label={t('fileTreePanel.multiRepoSectionAria', {
          name: repo.display_name,
        })}
        onClick={onToggle}
        className="min-h-8 w-full flex items-center gap-2 px-2.5 py-1.5 text-left hover:bg-muted/60 rounded-md transition-colors shrink-0"
      >
        {expanded ? (
          <ChevronDown className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
        ) : (
          <ChevronRight className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
        )}
        <FolderGit2 className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
        <span className="text-sm font-medium truncate flex-1 text-foreground">
          {repo.display_name}
        </span>
        {branch ? (
          <span className="font-mono text-xs text-muted-foreground truncate max-w-32">
            {branch}
          </span>
        ) : null}
      </button>
      {expanded && (
        <div
          data-testid={`multi-repo-tree-content-${repo.id}`}
          className="min-h-0 flex-1 overflow-hidden"
        >
          <FileTreePanel
            workspacePath={repo.path}
            workspaceName={repo.display_name}
            files={files}
            directories={directories}
            isLoading={isLoading}
            onOpenFile={(relativePath, location) =>
              onOpenFileForRoot(repo.path, relativePath, location)
            }
            gitignoredFiles={gitignoredFiles}
            gitignoredDirectories={gitignoredDirectories}
            onRefreshFiles={refresh}
            onRefreshRoot={NOOP_REFRESH_ROOT}
            onRenamePath={handleRename}
            onOpenInExternalEditor={handleOpenInExternalEditorForRepo}
            onOpenInTerminal={handleOpenInTerminalForRepo}
            onGitStageFile={handleGitStageFile}
            onGitUnstageFile={handleGitUnstageFile}
            onGitDiscardFile={handleGitDiscardFile}
            refreshToken={refreshToken}
            lazyLoadAllDirectories
            revealTarget={sectionRevealTarget}
            changedDirsSignal={changedDirsSignal}
            activeFilePath={sectionActiveFilePath}
            rootPageInfo={rootPageInfo}
            sparseCheckoutActive={sparseCheckoutActive}
          />
        </div>
      )}
    </section>
  );
}

/**
 * DockviewFileTreePanel - File tree sidebar panel for browsing project files.
 *
 * Uses the mossx-style FileTreePanel with lazy-loaded directories,
 * rich file icons, git status, and file preview.
 */
function DockviewFileTreePanel(_props: IDockviewPanelProps) {
  const { t } = useTranslation(['panels', 'common']);
  const queryClient = useQueryClient();
  const {
    rootPath,
    selectedFilePath,
    revealTarget,
    setRootPath,
    setSelectedFilePath,
    setDiffFilePath,
  } = useFileTreeStore(
    useShallow((state) => ({
      rootPath: state.rootPath,
      selectedFilePath: state.selectedFilePath,
      revealTarget: state.revealTarget,
      setRootPath: state.setRootPath,
      setSelectedFilePath: state.setSelectedFilePath,
      setDiffFilePath: state.setDiffFilePath,
    }))
  );
  const panelActions = usePanelActions();
  const panelActionsContext = useOptionalPanelActionsContext();
  const { openFilePreview, renameFilePreviews } = panelActions;
  const openTerminalEditorTab =
    (panelActions as Partial<PanelActions>).openTerminalEditorTab ??
    panelActionsContext?.openTerminalEditorTab;

  const { projectId, project } = useProject();
  const { data: repos } = useProjectRepos(projectId);
  const projectFolderPath =
    project?.root_path?.trim() || repos?.[0]?.path?.trim() || null;

  // Active workspace context
  const { activeWorktreeId } = useWorktree();
  const { data: workspace } = useAttempt(activeWorktreeId ?? undefined);
  const { repos: workspaceRepos } = useAttemptRepo(
    activeWorktreeId ?? undefined
  );

  // Track previous workspace ID to detect workspace switches
  const prevWorktreeIdRef = useRef<string | null>(null);
  const prevProjectIdRef = useRef<string | undefined>(projectId);
  const pendingProjectRootSyncRef = useRef<string | undefined>(projectId);

  // Directory listing state
  const [manualRootPath, setManualRootPath] = useState<string | null>(null);
  const [files, setFiles] = useState<string[]>([]);
  const [directories, setDirectories] = useState<string[]>([]);
  const [gitignoredFiles, setGitignoredFiles] = useState<Set<string>>(
    new Set()
  );
  const [gitignoredDirectories, setGitignoredDirectories] = useState<
    Set<string>
  >(new Set());
  const [rootPageInfo, setRootPageInfo] =
    useState<FileTreeDirectoryPageInfo | null>(null);
  const [sparseCheckoutActive, setSparseCheckoutActive] = useState(false);
  const [changedDirsSignal, setChangedDirsSignal] =
    useState<FileTreeChangedDirsSignal | null>(null);
  const [isLoading, setIsLoading] = useState(false);
  const [refreshToken, setRefreshToken] = useState(0);
  const loadRequestIdRef = useRef(0);
  const refreshTimerRef = useRef<number | null>(null);
  const watcherTimerRef = useRef<number | null>(null);
  const pendingChangedDirsRef = useRef<Set<string>>(new Set());
  const pendingTruncatedRef = useRef(false);
  const changedDirsSeqRef = useRef(0);

  const workspaceContainerRef = workspace?.container_ref ?? null;
  const workspaceUsesWorktree = workspace?.use_worktree ?? false;
  const workspaceAgentWorkingDir = workspace?.agent_working_dir ?? null;
  const workspaceBelongsToCurrentProject =
    Boolean(projectId) && workspace?.project_id === projectId;
  const isMultiRepoWorktree =
    Boolean(activeWorktreeId) &&
    workspaceUsesWorktree &&
    workspaceRepos.length > 1 &&
    !manualRootPath &&
    (!projectId || !workspace?.project_id || workspaceBelongsToCurrentProject);
  const { data: workspaceRepoStatuses = [] } = useQuery<
    WorkspaceRepoMemberStatus[]
  >({
    queryKey: ['workspaceRepoStatuses', activeWorktreeId],
    queryFn: () => attemptsApi.getRepoStatuses(activeWorktreeId!),
    enabled: isMultiRepoWorktree && Boolean(activeWorktreeId),
    staleTime: 10_000,
  });
  const branchByRepoId = useMemo(() => {
    const map = new Map<string, string>();
    for (const status of workspaceRepoStatuses) {
      const branch = status.branch?.trim();
      if (branch) {
        map.set(status.repo_id, branch);
      }
    }
    return map;
  }, [workspaceRepoStatuses]);
  const orderedWorkspaceRepos = useMemo(
    () =>
      [...workspaceRepos].sort(
        (a, b) => Number(Boolean(b.is_primary)) - Number(Boolean(a.is_primary))
      ),
    [workspaceRepos]
  );
  const primaryRepoId = useMemo(
    () =>
      orderedWorkspaceRepos.find((repo) => repo.is_primary)?.id ??
      orderedWorkspaceRepos[0]?.id ??
      (repos?.[0] as { id?: string } | undefined)?.id ??
      null,
    [orderedWorkspaceRepos, repos]
  );
  const [expandedRepoIds, setExpandedRepoIds] = useState<Set<string>>(() =>
    primaryRepoId ? new Set([primaryRepoId]) : new Set()
  );
  const expandedWorktreeKeyRef = useRef<string | null>(
    activeWorktreeId && primaryRepoId
      ? `${activeWorktreeId}:${primaryRepoId}`
      : null
  );
  useEffect(() => {
    if (!isMultiRepoWorktree || !activeWorktreeId || !primaryRepoId) return;
    const key = `${activeWorktreeId}:${primaryRepoId}`;
    if (expandedWorktreeKeyRef.current !== key) {
      expandedWorktreeKeyRef.current = key;
      setExpandedRepoIds(new Set([primaryRepoId]));
    }
  }, [activeWorktreeId, isMultiRepoWorktree, primaryRepoId]);

  useEffect(() => {
    if (!isMultiRepoWorktree || !revealTarget) return;
    const matchedRepo = orderedWorkspaceRepos.find(
      (repo) =>
        repo.path &&
        deriveRelativeFileTreePath(repo.path, revealTarget.path) !== null
    );
    if (!matchedRepo) return;
    setExpandedRepoIds((prev) => {
      if (prev.has(matchedRepo.id)) return prev;
      const next = new Set(prev);
      next.add(matchedRepo.id);
      return next;
    });
  }, [isMultiRepoWorktree, orderedWorkspaceRepos, revealTarget]);

  const effectiveWorkspaceRepos = useMemo(
    () => (workspaceRepos.length > 0 ? workspaceRepos : (repos ?? [])),
    [repos, workspaceRepos]
  );
  const workspaceRootCandidates = useMemo(() => {
    if (!activeWorktreeId || !workspaceBelongsToCurrentProject) {
      return [];
    }
    return deriveWorkspaceRootPathCandidates(
      {
        container_ref: workspaceContainerRef,
        use_worktree: workspaceUsesWorktree,
        agent_working_dir: workspaceAgentWorkingDir,
      },
      effectiveWorkspaceRepos
    );
  }, [
    activeWorktreeId,
    effectiveWorkspaceRepos,
    workspaceAgentWorkingDir,
    workspaceBelongsToCurrentProject,
    workspaceContainerRef,
    workspaceUsesWorktree,
  ]);
  const resolvedWorkspaceRootPath = useMemo(
    () => workspaceRootCandidates[0] ?? null,
    [workspaceRootCandidates]
  );

  useEffect(() => {
    if (activeWorktreeId) {
      if (!workspaceBelongsToCurrentProject) {
        return;
      }

      const worktreeChanged = activeWorktreeId !== prevWorktreeIdRef.current;
      if (
        resolvedWorkspaceRootPath &&
        (worktreeChanged ||
          (!manualRootPath && resolvedWorkspaceRootPath !== rootPath))
      ) {
        if (worktreeChanged) {
          setManualRootPath(null);
        }
        setRootPath(resolvedWorkspaceRootPath);
        setSelectedFilePath(null);
        setDiffFilePath(null);
        prevWorktreeIdRef.current = activeWorktreeId;
      }
    } else if (!activeWorktreeId && prevWorktreeIdRef.current !== null) {
      prevWorktreeIdRef.current = null;
      setManualRootPath(null);
      if (projectFolderPath) {
        setRootPath(projectFolderPath);
      }
    }
  }, [
    activeWorktreeId,
    manualRootPath,
    projectFolderPath,
    resolvedWorkspaceRootPath,
    rootPath,
    setDiffFilePath,
    setRootPath,
    setSelectedFilePath,
    workspaceBelongsToCurrentProject,
  ]);

  useEffect(() => {
    const projectChanged = prevProjectIdRef.current !== projectId;
    if (!projectChanged) {
      return;
    }

    prevProjectIdRef.current = projectId;
    pendingProjectRootSyncRef.current = projectId;
    prevWorktreeIdRef.current = null;

    setManualRootPath(null);
    setRootPath(null);
    setSelectedFilePath(null);
    setDiffFilePath(null);
    setFiles([]);
    setDirectories([]);
    setGitignoredFiles(new Set());
    setGitignoredDirectories(new Set());
    setRootPageInfo(null);
    setSparseCheckoutActive(false);
    setChangedDirsSignal(null);
    loadRequestIdRef.current += 1;
  }, [projectId, setDiffFilePath, setRootPath, setSelectedFilePath]);

  useEffect(() => {
    if (
      (activeWorktreeId && workspaceBelongsToCurrentProject) ||
      !projectId ||
      !projectFolderPath
    ) {
      return;
    }

    if (pendingProjectRootSyncRef.current !== projectId) {
      return;
    }

    setRootPath(projectFolderPath);
    setSelectedFilePath(null);
    setDiffFilePath(null);
    pendingProjectRootSyncRef.current = undefined;
  }, [
    activeWorktreeId,
    projectFolderPath,
    projectId,
    setDiffFilePath,
    setRootPath,
    setSelectedFilePath,
    workspaceBelongsToCurrentProject,
  ]);

  useEffect(() => {
    if (!rootPath && !activeWorktreeId && projectFolderPath) {
      setRootPath(projectFolderPath);
    }
  }, [rootPath, activeWorktreeId, projectFolderPath, setRootPath]);

  // Load root directory children
  const loadRootChildren = useCallback(async (): Promise<boolean> => {
    const allowedRoots = new Set(
      [manualRootPath, projectFolderPath, ...workspaceRootCandidates].filter(
        (candidate): candidate is string => Boolean(candidate)
      )
    );
    const loadRoot =
      (rootPath && allowedRoots.has(rootPath) ? rootPath : null) ||
      manualRootPath ||
      projectFolderPath;
    if (!loadRoot) return false;
    const requestId = loadRequestIdRef.current + 1;
    loadRequestIdRef.current = requestId;
    setIsLoading(true);

    const candidatePaths =
      manualRootPath && loadRoot === manualRootPath
        ? [loadRoot]
        : Array.from(
            new Set(
              [loadRoot, ...workspaceRootCandidates].filter(
                (candidate): candidate is string => Boolean(candidate)
              )
            )
          );

    try {
      let resolvedResponse: DirectoryChildrenResponse | null = null;
      let resolvedRootPath = loadRoot;

      for (const candidatePath of candidatePaths) {
        try {
          const response: DirectoryChildrenResponse =
            await fileTreeApi.listDirectoryChildren(candidatePath, '');
          const hasEntries =
            response.files.length > 0 ||
            response.directories.length > 0 ||
            response.gitignored_files.length > 0 ||
            response.gitignored_directories.length > 0;

          resolvedResponse = response;
          resolvedRootPath = candidatePath;

          if (hasEntries || candidatePath === candidatePaths.at(-1)) {
            break;
          }
        } catch {
          // Try the next candidate root before giving up.
        }
      }

      if (!resolvedResponse) {
        throw new Error('Failed to load workspace files');
      }

      if (requestId !== loadRequestIdRef.current) {
        return false;
      }

      if (resolvedRootPath !== rootPath && allowedRoots.has(resolvedRootPath)) {
        setRootPath(resolvedRootPath);
      }

      setFiles(resolvedResponse.files);
      setDirectories(resolvedResponse.directories);
      setGitignoredFiles(new Set(resolvedResponse.gitignored_files));
      setGitignoredDirectories(
        new Set(resolvedResponse.gitignored_directories)
      );
      setRootPageInfo(extractRootPageInfo(resolvedResponse));
      setSparseCheckoutActive(Boolean(resolvedResponse.sparse_checkout_active));
      return true;
    } catch {
      if (requestId !== loadRequestIdRef.current) {
        return false;
      }
      setFiles([]);
      setDirectories([]);
      setGitignoredFiles(new Set());
      setGitignoredDirectories(new Set());
      setRootPageInfo(null);
      setSparseCheckoutActive(false);
      return true;
    } finally {
      if (requestId === loadRequestIdRef.current) {
        setIsLoading(false);
      }
    }
  }, [
    manualRootPath,
    projectFolderPath,
    rootPath,
    setRootPath,
    workspaceRootCandidates,
  ]);

  const refreshFileTree = useCallback(async () => {
    const applied = await loadRootChildren();
    if (applied) {
      setRefreshToken((value) => value + 1);
    }
  }, [loadRootChildren]);

  const invalidateGitQueries = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: ['workspaceRepoStatuses'] });
    void queryClient.invalidateQueries({ queryKey: ['gitStatus'] });
    void queryClient.invalidateQueries({ queryKey: ['workspaceGitStatus'] });
    void queryClient.invalidateQueries({ queryKey: ['repoGitStatus'] });
  }, [queryClient]);

  useEffect(() => {
    if (isMultiRepoWorktree) return;
    void loadRootChildren();
  }, [isMultiRepoWorktree, loadRootChildren]);

  useEffect(() => {
    if (isMultiRepoWorktree || !rootPath) {
      return;
    }

    const pendingDirs = pendingChangedDirsRef.current;

    const scheduleFullRefresh = () => {
      if (refreshTimerRef.current !== null) {
        return;
      }
      refreshTimerRef.current = window.setTimeout(() => {
        refreshTimerRef.current = null;
        void refreshFileTree();
      }, 120);
    };

    const flushPendingWatcherChanges = () => {
      watcherTimerRef.current = null;
      const dirs = Array.from(pendingDirs);
      const truncated = pendingTruncatedRef.current;
      pendingDirs.clear();
      pendingTruncatedRef.current = false;

      if (!truncated && dirs.length === 0) {
        return;
      }

      if (truncated || dirs.includes('')) {
        void loadRootChildren();
      }

      const nextId = changedDirsSeqRef.current + 1;
      changedDirsSeqRef.current = nextId;
      setChangedDirsSignal({ id: nextId, dirs, truncated });
    };

    const handleFileTreeChange = (change: FileTreeChange) => {
      const truncated = accumulateWatcherChange(change, pendingDirs);
      if (truncated) {
        pendingTruncatedRef.current = true;
      }
      if (watcherTimerRef.current !== null) {
        return;
      }
      watcherTimerRef.current = window.setTimeout(
        flushPendingWatcherChanges,
        120
      );
    };

    const handleWindowFocus = () => {
      scheduleFullRefresh();
    };

    const handleVisibilityChange = () => {
      if (document.visibilityState === 'visible') {
        scheduleFullRefresh();
      }
    };

    const unsubscribe = subscribeFileTreeChanges(
      rootPath,
      handleFileTreeChange
    );

    window.addEventListener('focus', handleWindowFocus);
    document.addEventListener('visibilitychange', handleVisibilityChange);

    return () => {
      unsubscribe();
      pendingDirs.clear();
      pendingTruncatedRef.current = false;
      window.removeEventListener('focus', handleWindowFocus);
      document.removeEventListener('visibilitychange', handleVisibilityChange);
      if (refreshTimerRef.current !== null) {
        window.clearTimeout(refreshTimerRef.current);
        refreshTimerRef.current = null;
      }
      if (watcherTimerRef.current !== null) {
        window.clearTimeout(watcherTimerRef.current);
        watcherTimerRef.current = null;
      }
    };
  }, [isMultiRepoWorktree, loadRootChildren, refreshFileTree, rootPath]);

  const handleOpenFileForRoot = useCallback(
    (
      repoRootPath: string,
      relativePath: string,
      location?: FileOpenLocation
    ) => {
      const absolutePath = resolveFileTreeAbsolutePath(
        repoRootPath,
        relativePath
      );
      setSelectedFilePath(absolutePath);
      openFilePreview(absolutePath, location ? { location } : undefined);
    },
    [setSelectedFilePath, openFilePreview]
  );

  const handleRenameForRoot = useCallback(
    (repoRootPath: string, oldPath: string, newPath: string) => {
      renameFilePreviews(
        resolveFileTreeAbsolutePath(repoRootPath, oldPath),
        resolveFileTreeAbsolutePath(repoRootPath, newPath)
      );
    },
    [renameFilePreviews]
  );

  const handleOpenInTerminalForRoot = useMemo(() => {
    if (!openTerminalEditorTab) {
      return undefined;
    }
    return (targetRootPath: string, relativePath: string) => {
      const trimmed = relativePath.trim();
      const cwd = trimmed
        ? resolveFileTreeAbsolutePath(targetRootPath, trimmed)
        : targetRootPath;
      openTerminalEditorTab(undefined, { cwd });
    };
  }, [openTerminalEditorTab]);

  const handleToggleRepoSection = useCallback((repoId: string) => {
    setExpandedRepoIds((prev) => {
      const next = new Set(prev);
      if (next.has(repoId)) {
        next.delete(repoId);
      } else {
        next.add(repoId);
      }
      return next;
    });
  }, []);

  const handleOpenFile = useCallback(
    (relativePath: string, location?: FileOpenLocation) => {
      if (!rootPath) return;
      handleOpenFileForRoot(rootPath, relativePath, location);
    },
    [handleOpenFileForRoot, rootPath]
  );

  const handleOpenInTerminal = useMemo(() => {
    if (!handleOpenInTerminalForRoot || !rootPath) {
      return undefined;
    }
    return (relativePath: string) =>
      handleOpenInTerminalForRoot(rootPath, relativePath);
  }, [handleOpenInTerminalForRoot, rootPath]);

  const handleGitStageFile = useMemo(() => {
    if (!primaryRepoId || manualRootPath) {
      return undefined;
    }
    const useAttemptApi =
      Boolean(activeWorktreeId) &&
      workspaceBelongsToCurrentProject &&
      typeof attemptsApi?.stageFile === 'function';
    const useRepoApi = typeof repoApi?.stageFile === 'function';
    if (!useAttemptApi && !useRepoApi) {
      return undefined;
    }
    return async (relativePath: string) => {
      if (useAttemptApi && activeWorktreeId) {
        await attemptsApi.stageFile(
          activeWorktreeId,
          primaryRepoId,
          relativePath
        );
      } else if (useRepoApi) {
        await repoApi.stageFile(primaryRepoId, relativePath, rootPath);
      }
      invalidateGitQueries();
      await refreshFileTree();
    };
  }, [
    activeWorktreeId,
    invalidateGitQueries,
    manualRootPath,
    primaryRepoId,
    refreshFileTree,
    rootPath,
    workspaceBelongsToCurrentProject,
  ]);

  const handleGitUnstageFile = useMemo(() => {
    if (!primaryRepoId || manualRootPath) {
      return undefined;
    }
    const useAttemptApi =
      Boolean(activeWorktreeId) &&
      workspaceBelongsToCurrentProject &&
      typeof attemptsApi?.unstageFile === 'function';
    const useRepoApi = typeof repoApi?.unstageFile === 'function';
    if (!useAttemptApi && !useRepoApi) {
      return undefined;
    }
    return async (relativePath: string) => {
      if (useAttemptApi && activeWorktreeId) {
        await attemptsApi.unstageFile(
          activeWorktreeId,
          primaryRepoId,
          relativePath
        );
      } else if (useRepoApi) {
        await repoApi.unstageFile(primaryRepoId, relativePath, rootPath);
      }
      invalidateGitQueries();
      await refreshFileTree();
    };
  }, [
    activeWorktreeId,
    invalidateGitQueries,
    manualRootPath,
    primaryRepoId,
    refreshFileTree,
    rootPath,
    workspaceBelongsToCurrentProject,
  ]);

  const handleGitDiscardFile = useMemo(() => {
    if (!primaryRepoId || manualRootPath) {
      return undefined;
    }
    const useAttemptApi =
      Boolean(activeWorktreeId) &&
      workspaceBelongsToCurrentProject &&
      typeof attemptsApi?.revertFile === 'function';
    const useRepoApi = typeof repoApi?.revertFile === 'function';
    if (!useAttemptApi && !useRepoApi) {
      return undefined;
    }
    return async (relativePath: string) => {
      if (useAttemptApi && activeWorktreeId) {
        await attemptsApi.revertFile(
          activeWorktreeId,
          primaryRepoId,
          relativePath
        );
      } else if (useRepoApi) {
        await repoApi.revertFile(primaryRepoId, relativePath, rootPath);
      }
      invalidateGitQueries();
      await refreshFileTree();
    };
  }, [
    activeWorktreeId,
    invalidateGitQueries,
    manualRootPath,
    primaryRepoId,
    refreshFileTree,
    rootPath,
    workspaceBelongsToCurrentProject,
  ]);

  const handlePickFolder = useCallback(async () => {
    try {
      const selected = await pickHostDirectory({
        title: t('fileTreePanel.pickFolderTitle'),
      });
      if (selected && typeof selected === 'string') {
        const trimmed = selected.trim();
        if (trimmed) {
          setManualRootPath(trimmed);
          setRootPath(trimmed);
        }
      }
    } catch {
      // User cancelled
    }
  }, [setRootPath, t]);

  const handleRenamePath = (oldPath: string, newPath: string) => {
    const remap = (path: string) =>
      replaceFilePathPrefix(path, oldPath, newPath);
    setFiles((paths) => paths.map(remap));
    setDirectories((paths) => paths.map(remap));
    setGitignoredFiles((paths) => new Set(Array.from(paths, remap)));
    setGitignoredDirectories((paths) => new Set(Array.from(paths, remap)));
    if (rootPath) {
      handleRenameForRoot(rootPath, oldPath, newPath);
    }
  };

  const handleOpenInExternalEditor = useCallback(
    async (relativePath: string, editorType: EditorType) => {
      const targetFilePath = relativePath.trim() ? relativePath.trim() : null;
      if (activeWorktreeId && workspaceBelongsToCurrentProject) {
        const response = await getEditorOpenerService().openAttemptInEditor(
          activeWorktreeId,
          {
            editorType,
            filePath: targetFilePath,
          }
        );
        if (response.url) {
          window.open(response.url, '_blank');
        }
        return;
      }
      if (projectId) {
        const response = await getEditorOpenerService().openProjectInEditor(
          projectId,
          {
            editorType,
            filePath: targetFilePath,
          }
        );
        if (response.url) {
          window.open(response.url, '_blank');
        }
      }
    },
    [activeWorktreeId, projectId, workspaceBelongsToCurrentProject]
  );

  const relativeRevealTarget = useMemo(() => {
    if (!rootPath || !revealTarget) {
      return null;
    }

    const relativePath = deriveRelativeFileTreePath(
      rootPath,
      revealTarget.path
    );
    if (relativePath === null) {
      return null;
    }

    return {
      ...revealTarget,
      path: relativePath,
    };
  }, [revealTarget, rootPath]);

  const relativeActiveFilePath = useMemo(() => {
    if (!rootPath || !selectedFilePath) {
      return null;
    }
    return deriveRelativeFileTreePath(rootPath, selectedFilePath);
  }, [rootPath, selectedFilePath]);

  // Multi-repo worktree: collapsible member roots (primary expanded by default, secondary collapsed)
  if (isMultiRepoWorktree) {
    return (
      <div
        className="flex h-full w-full flex-col gap-1 overflow-y-auto bg-background p-1.5"
        data-panel="file-tree"
        data-testid="multi-repo-file-tree"
      >
        {orderedWorkspaceRepos.map((repo) => (
          <MultiRepoFileTreeSection
            key={repo.id}
            repo={repo}
            branch={branchByRepoId.get(repo.id) ?? workspace?.branch ?? null}
            expanded={expandedRepoIds.has(repo.id)}
            activeWorktreeId={
              workspaceBelongsToCurrentProject ? activeWorktreeId : null
            }
            selectedFilePath={selectedFilePath}
            onToggle={() => handleToggleRepoSection(repo.id)}
            onOpenFileForRoot={handleOpenFileForRoot}
            onRenameForRoot={handleRenameForRoot}
            onOpenInExternalEditor={handleOpenInExternalEditor}
            onOpenInTerminalForRoot={handleOpenInTerminalForRoot}
            onInvalidateGitQueries={invalidateGitQueries}
            revealTarget={revealTarget}
          />
        ))}
      </div>
    );
  }

  // No root path selected - show folder picker
  if (!rootPath) {
    return (
      <div
        className="h-full w-full overflow-auto bg-background p-2"
        data-panel="file-tree"
      >
        <div className="flex flex-col items-center justify-center h-full text-muted-foreground text-sm gap-3">
          <FolderTree className="h-8 w-8 opacity-40" />
          <div className="text-center space-y-2">
            <p className="font-medium">{t('fileTreePanel.title')}</p>
            <p className="text-xs">{t('fileTreePanel.noFolderSelected')}</p>
            <button
              className="flex items-center gap-1.5 px-3 py-1.5 text-xs bg-accent hover:bg-accent/80 rounded transition-colors mx-auto"
              onClick={handlePickFolder}
            >
              <FolderOpen className="w-3 h-3" />
              {t('fileTreePanel.openFolder')}
            </button>
          </div>
        </div>
      </div>
    );
  }

  return (
    <div className="h-full w-full overflow-hidden" data-panel="file-tree">
      <FileTreePanel
        workspacePath={rootPath}
        files={files}
        directories={directories}
        isLoading={isLoading}
        onOpenFile={handleOpenFile}
        gitignoredFiles={gitignoredFiles}
        gitignoredDirectories={gitignoredDirectories}
        onRefreshFiles={refreshFileTree}
        onRefreshRoot={NOOP_REFRESH_ROOT}
        onRenamePath={handleRenamePath}
        onOpenInExternalEditor={handleOpenInExternalEditor}
        onOpenInTerminal={handleOpenInTerminal}
        onGitStageFile={handleGitStageFile}
        onGitUnstageFile={handleGitUnstageFile}
        onGitDiscardFile={handleGitDiscardFile}
        refreshToken={refreshToken}
        lazyLoadAllDirectories
        revealTarget={relativeRevealTarget}
        changedDirsSignal={changedDirsSignal}
        activeFilePath={relativeActiveFilePath}
        rootPageInfo={rootPageInfo}
        sparseCheckoutActive={sparseCheckoutActive}
      />
    </div>
  );
}

export default DockviewFileTreePanel;
