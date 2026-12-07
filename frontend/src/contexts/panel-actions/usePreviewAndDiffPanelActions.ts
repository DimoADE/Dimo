import { useCallback, useEffect } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { fileContentKeys } from '@/hooks/useFileContent';
import {
  deriveRelativeFilePath,
  isAbsoluteFilePath,
  normalizeFilePath,
  replaceFilePathPrefix,
} from '@/utils/filePaths';
import { PANEL_IDS, useLayoutStore } from '@/stores/useLayoutStore';
import { useCommitDiffStore } from '@/stores/useCommitDiffStore';
import { isPreviewPanelDirty } from '@/components/panels/previewPanelDirty';
import { preloadMonacoEditor } from '@/lib/monacoPreload';
import {
  buildExternalDirectoryPanelParams,
  buildPreviewPanelParams,
  type OpenDirectoryExplorerOptions,
  type PreviewPanelParams,
  type OpenFilePreviewOptions,
  type OpenFilePreviewResult,
} from '@/types/panels';
import { useGitDiffNavigationStore } from '@/stores/useGitDiffNavigationStore';
import {
  drainDesktopOpenFiles,
  requeueDesktopOpenFiles,
  subscribeDesktopOpenFiles,
} from '@/lib/desktopOpenFiles';
import { useFileTreeStore } from '@/stores/useFileTreeStore';
import { registerImagePreviewSource } from '@/lib/imagePreviewRegistry';
import { getCanvasWorkspaceController } from '@/components/kanban/canvas/canvasWorkspaceBridge';
import {
  buildDiffPreviewPanelId,
  buildImagePreviewPanelId,
  MAX_OPEN_DIFF_PREVIEW_PANELS,
} from './panelHelpers';
import type { DockviewCore, RevealInFileTreeOptions } from './types';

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

      clearCommitDiff();
      clearGitDiffTargetPath();

      const panelId = buildDiffPreviewPanelId(path);
      const fileName = options?.title ?? (path.split(/[/\\]/).pop() || path);
      const params = buildPreviewPanelParams(path, {
        mode: 'diff',
        diffViewMode: options?.diffViewMode,
        modifiedContent: options?.modifiedContent,
        originalContent: options?.originalContent,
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
        existingPanel.api.setActive();
        markDiffPreviewPanelAsRecent(panelId);
        return;
      }

      const panel = addPanelToActiveEditorGroup({
        id: panelId,
        component: PANEL_IDS.PREVIEW,
        title: fileName,
        params,
      });

      if (!panel) return;

      panel.api.setActive();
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
