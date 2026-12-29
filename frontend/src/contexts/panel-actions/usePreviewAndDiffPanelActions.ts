import { useCallback, useEffect, useRef } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { backendListen } from '@/lib/backendTransport';
import { fileContentKeys } from '@/hooks/useFileContent';
import {
  deriveRelativeFilePath,
  isAbsoluteFilePath,
  normalizeFilePath,
  replaceFilePathPrefix,
  resolveFilePathFromRoot,
} from '@/utils/filePaths';
import { PANEL_IDS, useLayoutStore } from '@/stores/useLayoutStore';
import { useCommitDiffStore } from '@/stores/useCommitDiffStore';
import { isPreviewPanelDirty } from '@/components/panels/previewPanelDirty';
import { preloadMonacoEditor } from '@/lib/monacoPreload';
import {
  buildExternalDirectoryPanelParams,
  buildPreviewPanelParams,
  type OpenDirectoryExplorerOptions,
  type PreviewDiffViewMode,
  type PreviewPanelParams,
  type OpenFilePreviewOptions,
  type OpenFilePreviewResult,
} from '@/types/panels';
import type { FileOpenLocation } from '@/components/file-tree/file-tree-types';
import { useGitDiffNavigationStore } from '@/stores/useGitDiffNavigationStore';
import {
  drainDesktopOpenFiles,
  requeueDesktopOpenFiles,
  subscribeDesktopOpenFiles,
} from '@/lib/desktopOpenFiles';
import { useOptionalProject } from '@/contexts/ProjectContext';
import { useOptionalWorktreeActions } from '@/contexts/WorktreeContext';
import { useFileTreeStore } from '@/stores/useFileTreeStore';
import { registerImagePreviewSource } from '@/lib/imagePreviewRegistry';
import { getCanvasWorkspaceController } from '@/components/kanban/canvas/canvasWorkspaceBridge';
import type { Project } from 'shared/types';
import {
  buildDiffPreviewPanelId,
  buildImagePreviewPanelId,
  MAX_OPEN_DIFF_PREVIEW_PANELS,
} from './panelHelpers';
import type { DockviewCore, RevealInFileTreeOptions } from './types';

export const WORKBENCH_UI_INTENT_EVENT = 'workbench-ui-intent';
export const UI_OPEN_FILE_EVENT = 'ui.open_file';
export const UI_OPEN_DIFF_EVENT = 'ui.open_diff';
export const UI_OPEN_CHANGED_FILES_EVENT = 'ui.open_changed_files';

function isRecord(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === 'object' && !Array.isArray(value);
}

function readTrimmedString(
  record: Record<string, unknown>,
  ...keys: string[]
): string | null {
  for (const key of keys) {
    const val = record[key];
    if (typeof val === 'string') {
      const trimmed = val.trim();
      if (trimmed.length > 0) return trimmed;
    }
  }
  return null;
}

function readOptionalString(
  record: Record<string, unknown>,
  ...keys: string[]
): string | undefined {
  for (const key of keys) {
    const val = record[key];
    if (typeof val === 'string') return val;
  }
  return undefined;
}

function readBoolean(
  record: Record<string, unknown>,
  ...keys: string[]
): boolean | undefined {
  for (const key of keys) {
    const val = record[key];
    if (typeof val === 'boolean') return val;
  }
  return undefined;
}

function readPositiveInt(
  record: Record<string, unknown>,
  ...keys: string[]
): number | null {
  for (const key of keys) {
    const val = record[key];
    if (typeof val === 'number' && Number.isFinite(val) && val >= 1) {
      return Math.floor(val);
    }
    if (typeof val === 'string' && /^\d+$/.test(val.trim())) {
      const parsed = Number.parseInt(val.trim(), 10);
      if (Number.isFinite(parsed) && parsed >= 1) return parsed;
    }
  }
  return null;
}

function readDiffViewMode(
  record: Record<string, unknown>
): PreviewDiffViewMode | undefined {
  const mode = readTrimmedString(record, 'diffViewMode', 'diff_view_mode');
  if (mode === 'inline' || mode === 'split') return mode;
  return undefined;
}

function normalizeComparablePath(path: string): string {
  const normalized = normalizeFilePath(path);
  return /^[a-zA-Z]:(?:\/|$)/.test(normalized)
    ? normalized.toLowerCase()
    : normalized;
}

function isPathInsideDirectory(candidate: string, directory: string): boolean {
  const normCandidate = normalizeComparablePath(candidate);
  const normDir = normalizeComparablePath(directory);
  if (!normCandidate || !normDir) return false;
  return normCandidate === normDir || normCandidate.startsWith(`${normDir}/`);
}

export interface ActiveWorkbenchScope {
  projectId: string | undefined;
  project: Project | undefined;
  projectsById: Record<string, Project>;
  activeWorktreeId: string | null;
}

export function shouldHandleWorkbenchIntent(
  payload: Record<string, unknown>,
  resolvedPaths: readonly string[],
  scope: ActiveWorkbenchScope,
  currentRootPath: string | null
): boolean {
  const intentProjectId = readTrimmedString(payload, 'projectId', 'project_id');
  if (
    intentProjectId &&
    scope.projectId &&
    intentProjectId !== scope.projectId
  ) {
    return false;
  }

  const intentWorkspaceId = readTrimmedString(
    payload,
    'workspaceId',
    'workspace_id'
  );
  if (
    intentWorkspaceId &&
    scope.activeWorktreeId &&
    intentWorkspaceId !== scope.activeWorktreeId &&
    !(intentProjectId && scope.projectId && intentProjectId === scope.projectId)
  ) {
    return false;
  }

  const intentRoot = readTrimmedString(
    payload,
    'workspaceRoot',
    'workspace_root',
    'rootPath',
    'root_path'
  );
  if (
    intentRoot &&
    currentRootPath &&
    normalizeComparablePath(intentRoot) !==
      normalizeComparablePath(currentRootPath)
  ) {
    return false;
  }

  if (scope.projectId && resolvedPaths.length > 0) {
    const activeRoots = [
      currentRootPath,
      scope.project?.root_path?.trim() || null,
    ].filter((root): root is string => Boolean(root));
    const otherProjectRoots = Object.values(scope.projectsById)
      .filter((item) => item.id !== scope.projectId)
      .map((item) => item.root_path?.trim() || null)
      .filter((root): root is string => Boolean(root));

    if (otherProjectRoots.length > 0) {
      for (const candidate of resolvedPaths) {
        if (!isAbsoluteFilePath(candidate)) continue;
        const insideActive = activeRoots.some((root) =>
          isPathInsideDirectory(candidate, root)
        );
        if (insideActive) continue;
        const insideOtherProject = otherProjectRoots.some((root) =>
          isPathInsideDirectory(candidate, root)
        );
        if (insideOtherProject) {
          return false;
        }
      }
    }
  }

  return true;
}

function resolveIntentPath(rawPath: string): {
  resolvedPath: string;
  defaultDisplayPath?: string;
} {
  const rootPath = useFileTreeStore.getState().rootPath;
  const resolvedPath = resolveFilePathFromRoot(rawPath, rootPath);
  const defaultDisplayPath = isAbsoluteFilePath(rawPath) ? undefined : rawPath;
  return { resolvedPath, defaultDisplayPath };
}

interface PreviewAndDiffPanelDeps {
  showFileTree: () => void;
  openOrFocusPanel: (
    panelId: string,
    title: string,
    params?: Record<string, unknown>
  ) => void;
}

export function usePreviewAndDiffPanelActions(
  core: DockviewCore,
  deps: PreviewAndDiffPanelDeps
) {
  const queryClient = useQueryClient();
  const {
    apiRef,
    diffPreviewPanelQueueRef,
    dockviewEpoch,
    addPanelToActiveEditorGroup,
  } = core;
  const { showFileTree, openOrFocusPanel } = deps;

  const clearCommitDiff = useCommitDiffStore((state) => state.clearCommitDiff);
  const clearGitDiffTargetPath = useGitDiffNavigationStore(
    (state) => state.clearTargetPath
  );
  const revealInTree = useFileTreeStore((state) => state.revealInTree);
  const setSelectedFilePath = useFileTreeStore(
    (state) => state.setSelectedFilePath
  );

  const openFilePreview = useCallback(
    (
      filePath: string,
      options?: OpenFilePreviewOptions
    ): OpenFilePreviewResult => {
      void preloadMonacoEditor();
      const canvasController = getCanvasWorkspaceController();
      const dockviewApi = apiRef.current;
      if (!dockviewApi && !canvasController) return 'unavailable';

      // Absent an explicit choice, opening a file is the user asking for it.
      const activate = options?.activate ?? true;

      if (activate) {
        const currentRootPath = useFileTreeStore.getState().rootPath;
        const isInsideWorkspace =
          !isAbsoluteFilePath(filePath) ||
          (Boolean(currentRootPath) &&
            deriveRelativeFilePath(filePath, currentRootPath) !== null);
        if (isInsideWorkspace) {
          setSelectedFilePath(filePath);
          revealInTree(filePath, 'file');
        }
      }

      const basePanelId = `file:${filePath}`;
      let panelId = basePanelId;
      const fileName = filePath.split(/[/\\]/).pop() || filePath;
      const title = options?.title ?? options?.displayPath ?? fileName;
      const params = buildPreviewPanelParams(filePath, options);

      if (canvasController) {
        canvasController.openOrFocusPanel({
          id: basePanelId,
          component: PANEL_IDS.PREVIEW,
          title,
          params: params as unknown as Record<string, unknown>,
        });
        return 'opened';
      }
      if (!dockviewApi) return 'unavailable';

      const existingPanel = dockviewApi.panels.find(
        (panel) =>
          panel.view.contentComponent === PANEL_IDS.PREVIEW &&
          panel.params?.filePath === filePath
      );
      if (existingPanel) {
        existingPanel.api.updateParameters(params);
        if (existingPanel.title !== title) {
          existingPanel.api.setTitle(title);
        }
        existingPanel.group.api.setVisible(true);
        if (activate) {
          existingPanel.api.setActive();
        }
        return 'focused';
      }

      for (let suffix = 1; dockviewApi.getPanel(panelId); suffix += 1) {
        panelId = `${basePanelId}:${suffix}`;
      }

      const panel = addPanelToActiveEditorGroup({
        id: panelId,
        component: PANEL_IDS.PREVIEW,
        title,
        params,
        ...(activate ? {} : { inactive: true }),
      });

      if (!panel) return 'unavailable';

      if (activate) {
        panel.api.setActive();
      }
      return 'opened';
    },
    [addPanelToActiveEditorGroup, apiRef, revealInTree, setSelectedFilePath]
  );

  const openDirectoryExplorer = useCallback(
    (dirPath: string, options?: OpenDirectoryExplorerOptions) => {
      const canvasController = getCanvasWorkspaceController();
      const dockviewApi = apiRef.current;
      if (!dockviewApi && !canvasController) return;

      const normalizedRoot = dirPath.replace(/[\\/]+$/, '') || dirPath;
      const activate = options?.activate ?? true;
      const basePanelId = `dir:${normalizedRoot}`;
      let panelId = basePanelId;
      const folderName =
        normalizedRoot.split(/[/\\]/).filter(Boolean).pop() || normalizedRoot;
      const title = options?.title?.trim() || folderName;
      const params = buildExternalDirectoryPanelParams(normalizedRoot, options);

      if (canvasController) {
        canvasController.openOrFocusPanel({
          id: basePanelId,
          component: PANEL_IDS.EXTERNAL_DIRECTORY,
          title,
          params: params as unknown as Record<string, unknown>,
        });
        return;
      }
      if (!dockviewApi) return;

      const existingPanel = dockviewApi.panels.find(
        (panel) =>
          panel.view.contentComponent === PANEL_IDS.EXTERNAL_DIRECTORY &&
          panel.params?.rootPath === normalizedRoot
      );
      if (existingPanel) {
        existingPanel.api.updateParameters(params);
        if (existingPanel.title !== title) {
          existingPanel.api.setTitle(title);
        }
        existingPanel.group.api.setVisible(true);
        if (activate) {
          existingPanel.api.setActive();
        }
        return;
      }

      for (let suffix = 1; dockviewApi.getPanel(panelId); suffix += 1) {
        panelId = `${basePanelId}:${suffix}`;
      }

      const panel = addPanelToActiveEditorGroup({
        id: panelId,
        component: PANEL_IDS.EXTERNAL_DIRECTORY,
        title,
        params,
      });

      if (activate) {
        panel?.api.setActive();
      }
    },
    [addPanelToActiveEditorGroup, apiRef]
  );

  const renameFilePreviews = useCallback(
    (oldPath: string, newPath: string) => {
      const remap = (path: string) =>
        replaceFilePathPrefix(path, oldPath, newPath);
      for (const [key, data] of queryClient.getQueriesData({
        queryKey: fileContentKeys.all,
      })) {
        if (typeof key[1] !== 'string' || data === undefined) continue;
        const path = remap(key[1]);
        if (path !== key[1])
          queryClient.setQueryData(fileContentKeys.byPath(path), data);
      }
      for (const panel of apiRef.current?.panels ?? []) {
        if (panel.view.contentComponent !== PANEL_IDS.PREVIEW) continue;
        const params = panel.params as Partial<PreviewPanelParams>;
        if (!params.filePath) continue;
        const path = remap(params.filePath);
        if (path === params.filePath) continue;
        let displayPath = params.displayPath ?? null;
        if (displayPath) {
          if (isAbsoluteFilePath(displayPath)) {
            displayPath = remap(displayPath);
          } else {
            const originalPath = normalizeFilePath(params.filePath);
            const relativeDisplayPath = normalizeFilePath(displayPath);
            const displayRoot = originalPath.endsWith(`/${relativeDisplayPath}`)
              ? originalPath.slice(0, -(relativeDisplayPath.length + 1))
              : useFileTreeStore.getState().rootPath;
            displayPath =
              deriveRelativeFilePath(path, displayRoot) ?? displayPath;
          }
        }
        panel.api.updateParameters({
          ...params,
          filePath: path,
          renamedFrom: params.filePath,
          displayPath,
        });
        panel.api.setTitle(path.split(/[/\\]/).pop() ?? path);
      }
      useFileTreeStore.setState((state) => ({
        selectedFilePath: state.selectedFilePath
          ? remap(state.selectedFilePath)
          : null,
        diffFilePath: state.diffFilePath ? remap(state.diffFilePath) : null,
        revealTarget: state.revealTarget
          ? { ...state.revealTarget, path: remap(state.revealTarget.path) }
          : null,
      }));
    },
    [apiRef, queryClient]
  );

  const openImagePreview = useCallback(
    (imageUrl: string, options?: { title?: string | null }) => {
      const canvasController = getCanvasWorkspaceController();
      const dockviewApi = apiRef.current;
      if (!dockviewApi && !canvasController) return;

      const panelId = buildImagePreviewPanelId(imageUrl);
      const title = options?.title?.trim() || 'Image';
      registerImagePreviewSource(panelId, imageUrl);
      const params = {
        filePath: '',
        mode: 'editor',
        diffViewMode: 'split',
        modifiedContent: null,
        originalContent: null,
        displayPath: options?.title ?? null,
        location: null,
        imagePreviewId: panelId,
      };

      if (canvasController) {
        canvasController.openOrFocusPanel({
          id: panelId,
          component: PANEL_IDS.PREVIEW,
          title,
          params,
        });
        return;
      }
      if (!dockviewApi) return;

      const existingPanel = dockviewApi.getPanel(panelId);
      if (existingPanel) {
        existingPanel.api.updateParameters(params);
        if (existingPanel.title !== title) {
          existingPanel.api.setTitle(title);
        }
        existingPanel.group.api.setVisible(true);
        existingPanel.api.setActive();
        return;
      }

      const panel = addPanelToActiveEditorGroup({
        id: panelId,
        component: PANEL_IDS.PREVIEW,
        title,
        params,
      });

      panel?.api.setActive();
    },
    [addPanelToActiveEditorGroup, apiRef]
  );

  const syncDiffPreviewPanelQueue = useCallback(() => {
    const dockviewApi = apiRef.current;
    if (!dockviewApi) {
      diffPreviewPanelQueueRef.current = [];
      return;
    }

    diffPreviewPanelQueueRef.current = diffPreviewPanelQueueRef.current.filter(
      (panelId) => !!dockviewApi.getPanel(panelId)
    );
  }, [apiRef, diffPreviewPanelQueueRef]);

  const markDiffPreviewPanelAsRecent = useCallback(
    (panelId: string) => {
      syncDiffPreviewPanelQueue();
      diffPreviewPanelQueueRef.current = [
        ...diffPreviewPanelQueueRef.current.filter((id) => id !== panelId),
        panelId,
      ];
    },
    [diffPreviewPanelQueueRef, syncDiffPreviewPanelQueue]
  );

  const enforceDiffPreviewPanelLimit = useCallback(
    (keepPanelId?: string) => {
      const dockviewApi = apiRef.current;
      if (!dockviewApi) return;

      syncDiffPreviewPanelQueue();

      while (
        diffPreviewPanelQueueRef.current.length > MAX_OPEN_DIFF_PREVIEW_PANELS
      ) {
        const candidateIndex = diffPreviewPanelQueueRef.current.findIndex(
          (panelId) =>
            Boolean(panelId) &&
            panelId !== keepPanelId &&
            !isPreviewPanelDirty(panelId)
        );
        if (candidateIndex < 0) {
          break;
        }

        const [evictPanelId] = diffPreviewPanelQueueRef.current.splice(
          candidateIndex,
          1
        );
        if (!evictPanelId) {
          break;
        }

        const oldestPanel = dockviewApi.getPanel(evictPanelId);
        if (!oldestPanel) {
          continue;
        }

        try {
          dockviewApi.removePanel(oldestPanel);
        } catch {
          // Ignore failures caused by concurrent panel transitions.
        }
      }
    },
    [apiRef, diffPreviewPanelQueueRef, syncDiffPreviewPanelQueue]
  );

  const revealInFileTree = useCallback(
    (path: string, options?: RevealInFileTreeOptions) => {
      const nodeType = options?.nodeType ?? 'file';
      const currentRootPath = useFileTreeStore.getState().rootPath;
      const isInsideWorkspace =
        !isAbsoluteFilePath(path) ||
        (Boolean(currentRootPath) &&
          deriveRelativeFilePath(path, currentRootPath) !== null);

      if (nodeType === 'folder' && !isInsideWorkspace) {
        openDirectoryExplorer(path, {
          title:
            options?.displayPath?.trim() ||
            path
              .replace(/[\\/]+$/, '')
              .split(/[/\\]/)
              .pop() ||
            path,
        });
        return;
      }

      if (nodeType === 'file') {
        setSelectedFilePath(path);
      }
      revealInTree(path, nodeType);
      showFileTree();
    },
    [openDirectoryExplorer, revealInTree, setSelectedFilePath, showFileTree]
  );

  const openMergePanel = useCallback(
    (params: { workspaceId: string; repoId: string; filePath: string }) => {
      const canvasController = getCanvasWorkspaceController();
      const dockviewApi = apiRef.current;
      if (!dockviewApi && !canvasController) return;
      const panelId = `merge:${params.filePath}`;
      const title = params.filePath.split(/[/\\]/).pop() || params.filePath;
      if (canvasController) {
        canvasController.openOrFocusPanel({
          id: panelId,
          component: PANEL_IDS.MERGE,
          title,
          params,
        });
        return;
      }
      if (!dockviewApi) return;
      const existingPanel = dockviewApi.getPanel(panelId);
      if (existingPanel) {
        existingPanel.api.updateParameters(params);
        existingPanel.group.api.setVisible(true);
        existingPanel.api.setActive();
        return;
      }
      const panel = addPanelToActiveEditorGroup({
        id: panelId,
        component: PANEL_IDS.MERGE,
        title,
        params,
      });
      panel?.api.setActive();
    },
    [addPanelToActiveEditorGroup, apiRef]
  );

  const openDiffPreview = useCallback(() => {
    clearCommitDiff();
    clearGitDiffTargetPath();
    openOrFocusPanel(PANEL_IDS.DIFFS, 'Diffs');
  }, [clearCommitDiff, clearGitDiffTargetPath, openOrFocusPanel]);

  const openDiffPreviewAtPath = useCallback(
    (path: string, options?: OpenFilePreviewOptions & { title?: string }) => {
      const canvasController = getCanvasWorkspaceController();
      const dockviewApi = apiRef.current;
      if (!dockviewApi && !canvasController) return;

      const activate = options?.activate ?? true;

      clearCommitDiff();
      clearGitDiffTargetPath();

      const panelId = buildDiffPreviewPanelId(path);
      const fileName = options?.title ?? (path.split(/[/\\]/).pop() || path);
      const params = buildPreviewPanelParams(path, {
        mode: 'diff',
        diffViewMode: options?.diffViewMode,
        modifiedContent: options?.modifiedContent,
        originalContent: options?.originalContent,
        displayPath: options?.displayPath,
      });

      if (canvasController) {
        canvasController.openOrFocusPanel({
          id: panelId,
          component: PANEL_IDS.PREVIEW,
          title: fileName,
          params: params as unknown as Record<string, unknown>,
        });
        return;
      }
      if (!dockviewApi) return;
      const existingPanel = dockviewApi.getPanel(panelId);

      if (existingPanel) {
        existingPanel.api.updateParameters(params);
        if (existingPanel.title !== fileName) {
          existingPanel.api.setTitle(fileName);
        }
        existingPanel.group.api.setVisible(true);
        if (activate) {
          existingPanel.api.setActive();
        }
        markDiffPreviewPanelAsRecent(panelId);
        return;
      }

      const panel = addPanelToActiveEditorGroup({
        id: panelId,
        component: PANEL_IDS.PREVIEW,
        title: fileName,
        params,
        ...(activate ? {} : { inactive: true }),
      });

      if (!panel) return;

      if (activate) {
        panel.api.setActive();
      }
      markDiffPreviewPanelAsRecent(panelId);
      enforceDiffPreviewPanelLimit(panelId);
    },
    [
      addPanelToActiveEditorGroup,
      apiRef,
      clearCommitDiff,
      clearGitDiffTargetPath,
      enforceDiffPreviewPanelLimit,
      markDiffPreviewPanelAsRecent,
    ]
  );

  const openCommitDiff = useCallback(() => {
    openOrFocusPanel(PANEL_IDS.DIFFS, 'Commit Diff');
  }, [openOrFocusPanel]);

  useEffect(() => {
    const flushPendingOpenFiles = () => {
      const canvasController = getCanvasWorkspaceController();
      if (!apiRef.current && !canvasController) {
        return;
      }
      const queued = drainDesktopOpenFiles();
      if (queued.length === 0) {
        return;
      }
      if (
        !canvasController &&
        useLayoutStore.getState().activeTab !== 'workspace'
      ) {
        useLayoutStore.getState().setActiveTab('workspace');
      }
      const retry: string[] = [];
      for (const filePath of queued) {
        const result = openFilePreview(filePath, { activate: true });
        if (result === 'unavailable') {
          retry.push(filePath);
        }
      }
      if (retry.length > 0) {
        requeueDesktopOpenFiles(retry);
      }
    };

    flushPendingOpenFiles();
    return subscribeDesktopOpenFiles(flushPendingOpenFiles);
  }, [apiRef, dockviewEpoch, openFilePreview]);

  const projectContext = useOptionalProject();
  const worktreeActions = useOptionalWorktreeActions();
  const worktreeActionsRef = useRef(worktreeActions);
  worktreeActionsRef.current = worktreeActions;
  const projectScopeRef = useRef({
    projectId: projectContext?.projectId,
    project: projectContext?.project,
    projectsById: projectContext?.projectsById ?? {},
  });
  projectScopeRef.current = {
    projectId: projectContext?.projectId,
    project: projectContext?.project,
    projectsById: projectContext?.projectsById ?? {},
  };
  const getActiveScope = (): ActiveWorkbenchScope => ({
    ...projectScopeRef.current,
    activeWorktreeId: worktreeActionsRef.current?.getActiveWorktreeId() ?? null,
  });

  const uiIntentActionsRef = useRef({
    openFilePreview,
    openDiffPreviewAtPath,
    openDiffPreview,
  });
  uiIntentActionsRef.current = {
    openFilePreview,
    openDiffPreviewAtPath,
    openDiffPreview,
  };

  useEffect(() => {
    const ensureWorkspaceTabWhenFocused = (focus: boolean) => {
      if (
        focus &&
        !getCanvasWorkspaceController() &&
        useLayoutStore.getState().activeTab !== 'workspace'
      ) {
        useLayoutStore.getState().setActiveTab('workspace');
      }
    };

    const handleOpenFileIntent = (payload: unknown) => {
      if (!isRecord(payload)) return;
      const rawPath = readTrimmedString(
        payload,
        'path',
        'filePath',
        'file_path'
      );
      if (!rawPath) return;

      const focus = readBoolean(payload, 'focus', 'activate') ?? false;
      const line = readPositiveInt(
        payload,
        'line',
        'lineNumber',
        'line_number'
      );
      const column = readPositiveInt(
        payload,
        'column',
        'col',
        'columnNumber',
        'column_number'
      );
      const endLine = readPositiveInt(payload, 'endLine', 'end_line');
      const location: FileOpenLocation | undefined =
        line !== null
          ? {
              line,
              column: column ?? 1,
              ...(endLine !== null ? { endLine } : {}),
            }
          : undefined;
      const { resolvedPath, defaultDisplayPath } = resolveIntentPath(rawPath);
      if (
        !shouldHandleWorkbenchIntent(
          payload,
          [resolvedPath],
          getActiveScope(),
          useFileTreeStore.getState().rootPath
        )
      ) {
        return;
      }
      const displayPath =
        readTrimmedString(payload, 'displayPath', 'display_path') ??
        defaultDisplayPath;
      const title = readTrimmedString(payload, 'title');

      ensureWorkspaceTabWhenFocused(focus);
      uiIntentActionsRef.current.openFilePreview(resolvedPath, {
        activate: focus,
        ...(location ? { location } : {}),
        ...(displayPath ? { displayPath } : {}),
        ...(title ? { title } : {}),
      });
    };

    const handleOpenDiffIntent = (payload: unknown) => {
      if (!isRecord(payload)) return;
      const rawPath = readTrimmedString(
        payload,
        'path',
        'filePath',
        'file_path'
      );
      if (!rawPath) return;

      const focus = readBoolean(payload, 'focus', 'activate') ?? false;
      const { resolvedPath, defaultDisplayPath } = resolveIntentPath(rawPath);
      if (
        !shouldHandleWorkbenchIntent(
          payload,
          [resolvedPath],
          getActiveScope(),
          useFileTreeStore.getState().rootPath
        )
      ) {
        return;
      }
      const displayPath =
        readTrimmedString(payload, 'displayPath', 'display_path') ??
        defaultDisplayPath;
      const title = readTrimmedString(payload, 'title');
      const diffViewMode = readDiffViewMode(payload);
      const originalContent = readOptionalString(
        payload,
        'originalContent',
        'original_content'
      );
      const modifiedContent = readOptionalString(
        payload,
        'modifiedContent',
        'modified_content'
      );

      ensureWorkspaceTabWhenFocused(focus);
      uiIntentActionsRef.current.openDiffPreviewAtPath(resolvedPath, {
        activate: focus,
        ...(diffViewMode ? { diffViewMode } : {}),
        ...(originalContent !== undefined ? { originalContent } : {}),
        ...(modifiedContent !== undefined ? { modifiedContent } : {}),
        ...(displayPath ? { displayPath } : {}),
        ...(title ? { title } : {}),
      });
    };

    const handleOpenChangedFilesIntent = (payload: unknown) => {
      if (!isRecord(payload)) return;
      const currentRootPath = useFileTreeStore.getState().rootPath;
      const focus = readBoolean(payload, 'focus', 'activate') ?? false;
      const rawMode =
        readTrimmedString(payload, 'mode')?.toLowerCase() ?? 'diff';
      const mode =
        rawMode === 'edit' || rawMode === 'editor'
          ? 'edit'
          : rawMode === 'both'
            ? 'both'
            : 'diff';

      const rawList =
        payload.files ??
        payload.paths ??
        payload.changedFiles ??
        payload.changed_files;

      if (rawList === undefined) {
        if (
          !shouldHandleWorkbenchIntent(
            payload,
            [],
            getActiveScope(),
            currentRootPath
          )
        ) {
          return;
        }
        if (mode !== 'edit') {
          ensureWorkspaceTabWhenFocused(focus);
          uiIntentActionsRef.current.openDiffPreview();
        }
        return;
      }

      if (!Array.isArray(rawList) || rawList.length === 0) {
        return;
      }

      const candidateResolvedPaths: string[] = [];
      for (const entry of rawList) {
        const entryRecord = isRecord(entry) ? entry : null;
        const rawPath =
          typeof entry === 'string'
            ? entry.trim()
            : entryRecord
              ? readTrimmedString(entryRecord, 'path', 'filePath', 'file_path')
              : null;
        if (rawPath) {
          candidateResolvedPaths.push(resolveIntentPath(rawPath).resolvedPath);
        }
      }
      if (
        !shouldHandleWorkbenchIntent(
          payload,
          candidateResolvedPaths,
          getActiveScope(),
          currentRootPath
        )
      ) {
        return;
      }

      ensureWorkspaceTabWhenFocused(focus);

      let openedCount = 0;
      for (const entry of rawList) {
        const entryRecord = isRecord(entry) ? entry : null;
        const rawPath =
          typeof entry === 'string'
            ? entry.trim()
            : entryRecord
              ? readTrimmedString(entryRecord, 'path', 'filePath', 'file_path')
              : null;
        if (!rawPath) continue;

        const { resolvedPath, defaultDisplayPath } = resolveIntentPath(rawPath);
        const displayPath =
          (entryRecord
            ? readTrimmedString(entryRecord, 'displayPath', 'display_path')
            : null) ?? defaultDisplayPath;
        const title = entryRecord
          ? readTrimmedString(entryRecord, 'title')
          : null;
        const diffViewMode = entryRecord
          ? readDiffViewMode(entryRecord)
          : undefined;
        const originalContent = entryRecord
          ? readOptionalString(
              entryRecord,
              'originalContent',
              'original_content'
            )
          : undefined;
        const modifiedContent = entryRecord
          ? readOptionalString(
              entryRecord,
              'modifiedContent',
              'modified_content'
            )
          : undefined;
        const shouldActivate = focus && openedCount === 0;
        openedCount += 1;

        if (mode === 'edit') {
          uiIntentActionsRef.current.openFilePreview(resolvedPath, {
            activate: shouldActivate,
            ...(displayPath ? { displayPath } : {}),
            ...(title ? { title } : {}),
          });
        } else if (mode === 'both') {
          uiIntentActionsRef.current.openFilePreview(resolvedPath, {
            activate: false,
            ...(displayPath ? { displayPath } : {}),
            ...(title ? { title } : {}),
          });
          uiIntentActionsRef.current.openDiffPreviewAtPath(resolvedPath, {
            activate: shouldActivate,
            ...(diffViewMode ? { diffViewMode } : {}),
            ...(originalContent !== undefined ? { originalContent } : {}),
            ...(modifiedContent !== undefined ? { modifiedContent } : {}),
            ...(displayPath ? { displayPath } : {}),
            ...(title ? { title } : {}),
          });
        } else {
          uiIntentActionsRef.current.openDiffPreviewAtPath(resolvedPath, {
            activate: shouldActivate,
            ...(diffViewMode ? { diffViewMode } : {}),
            ...(originalContent !== undefined ? { originalContent } : {}),
            ...(modifiedContent !== undefined ? { modifiedContent } : {}),
            ...(displayPath ? { displayPath } : {}),
            ...(title ? { title } : {}),
          });
        }
      }
    };

    let disposed = false;
    const unlisteners: Array<() => void> = [];
    const register = (
      eventName: string,
      handler: (payload: unknown) => void
    ) => {
      void backendListen<unknown>(eventName, (payload) => {
        if (!disposed) {
          handler(payload);
        }
      })
        .then((unlisten) => {
          if (disposed) {
            unlisten();
          } else {
            unlisteners.push(unlisten);
          }
        })
        .catch(() => {
          // Ignore listener registration errors outside a live Host transport.
        });
    };

    register(WORKBENCH_UI_INTENT_EVENT, (payload) => {
      if (!isRecord(payload)) return;
      const kind = readTrimmedString(payload, 'kind');
      if (kind === 'open_file') {
        handleOpenFileIntent(payload);
      } else if (kind === 'open_diff') {
        handleOpenDiffIntent(payload);
      } else if (kind === 'open_changed_files') {
        handleOpenChangedFilesIntent(payload);
      }
    });
    register(UI_OPEN_FILE_EVENT, handleOpenFileIntent);
    register(UI_OPEN_DIFF_EVENT, handleOpenDiffIntent);
    register(UI_OPEN_CHANGED_FILES_EVENT, handleOpenChangedFilesIntent);

    return () => {
      disposed = true;
      for (const unlisten of unlisteners) {
        unlisten();
      }
    };
  }, []);

  return {
    openFilePreview,
    openDirectoryExplorer,
    renameFilePreviews,
    openImagePreview,
    revealInFileTree,
    openMergePanel,
    openDiffPreview,
    openDiffPreviewAtPath,
    openCommitDiff,
  };
}
