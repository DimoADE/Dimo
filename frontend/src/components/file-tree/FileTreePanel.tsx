import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { MouseEvent } from 'react';
import { EditorType } from 'shared/types';
import { useOptionalUserSystem } from '@/components/ConfigProvider';
import {
  useFileTreeStore,
  type FileTreeRevealTarget,
} from '@/stores/useFileTreeStore';
import type { FileOpenLocation, FileTreeNode } from './file-tree-types';
import {
  getFileTreeMentionText,
  resolveFileTreeAbsolutePath,
  resolveWorkspaceRootLabel,
  type FileTreeDirectoryPageInfo,
} from './file-tree-utils';
import {
  useFileTreeLazyLoading,
  type FileTreeChangedDirsSignal,
} from './panel/useFileTreeLazyLoading';
import { useFileTreeSearchOverlay } from './panel/useFileTreeSearchOverlay';
import { useFileTreePreview } from './panel/useFileTreePreview';
import { useFileTreeItemActions } from './panel/useFileTreeItemActions';
import { useFileTreeDragAndDrop } from './panel/useFileTreeDragAndDrop';
import { useFileTreeMenus } from './panel/useFileTreeMenus';
import {
  collectProjectedNodePaths,
  projectFileTreeRows,
} from './panel/fileTreeProjection';
import {
  createEmptyFileTreeSelection,
  preserveSelectionForContextMenu,
  selectNodeRange,
  selectSingleNode,
  toggleNodeSelection,
  type FileTreeSelectionState,
} from './panel/fileTreeSelection';
import { resolveFileTreeKeyIntent } from './panel/fileTreeKeyboard';
import {
  getParentDirectoryPath,
  resolveParentFolderForNode,
} from './panel/fileTreePathHelpers';
import { FileTreeTopBar } from './panel/FileTreeTopBar';
import { FileTreeNodeList } from './panel/FileTreeNodeList';
import { FileTreePortals } from './panel/FileTreePortals';
import '@/styles/file-tree.css';

export type FileTreePanelProps = {
  workspacePath: string;
  workspaceName?: string;
  files: string[];
  directories?: string[];
  isLoading: boolean;
  onOpenFile?: (path: string, location?: FileOpenLocation) => void;
  onInsertText?: (text: string) => void;
  gitStatusFiles?: { path: string; status: string }[];
  gitignoredFiles?: Set<string>;
  gitignoredDirectories?: Set<string>;
  onRefreshFiles?: () => void;
  onRefreshRoot?: () => void | Promise<void>;
  onRenamePath?: (oldPath: string, newPath: string) => void;
  onOpenInExternalEditor?: (
    relativePath: string,
    editorType: EditorType
  ) => void | Promise<void>;
  refreshToken?: number;
  lazyLoadAllDirectories?: boolean;
  revealTarget?: FileTreeRevealTarget | null;
  changedDirsSignal?: FileTreeChangedDirsSignal | null;
  activeFilePath?: string | null;
  rootPageInfo?: FileTreeDirectoryPageInfo | null;
  sparseCheckoutActive?: boolean;
  onOpenInTerminal?: (relativePath: string) => void;
  onGitStageFile?: (relativePath: string) => Promise<void>;
  onGitUnstageFile?: (relativePath: string) => Promise<void>;
  onGitDiscardFile?: (relativePath: string) => Promise<void>;
  pageLimit?: number;
};

export function FileTreePanel({
  workspaceName,
  workspacePath,
  files,
  directories,
  isLoading,
  onInsertText,
  onOpenFile,
  gitStatusFiles,
  gitignoredFiles,
  gitignoredDirectories,
  onRefreshFiles,
  onRefreshRoot,
  onRenamePath,
  onOpenInExternalEditor,
  refreshToken = 0,
  lazyLoadAllDirectories = true,
  revealTarget = null,
  changedDirsSignal = null,
  activeFilePath = null,
  rootPageInfo = null,
  sparseCheckoutActive: sparseCheckoutActiveProp = false,
  onOpenInTerminal,
  onGitStageFile,
  onGitUnstageFile,
  onGitDiscardFile,
  pageLimit,
}: FileTreePanelProps) {
  const userSystem = useOptionalUserSystem();
  const configuredEditorType =
    userSystem?.config?.editor?.editor_type ?? EditorType.VS_CODE;

  const panelRef = useRef<HTMLElement | null>(null);
  const scrollContainerRef = useRef<HTMLDivElement | null>(null);
  const [selection, setSelection] = useState<FileTreeSelectionState>(
    createEmptyFileTreeSelection
  );
  const [scrollRequest, setScrollRequest] = useState<{
    path: string | null;
    id: number;
  }>({ path: null, id: 0 });

  useEffect(() => {
    setSelection(createEmptyFileTreeSelection());
    setScrollRequest({ path: null, id: 0 });
  }, [workspacePath]);

  const selectedNodePath = selection.activePath;
  const selectedNodeType = selection.activeType;
  const selectedPaths = selection.selectedPaths;

  const setSelectedNodePath = useCallback((path: string | null) => {
    setSelection((prev) => {
      if (path === null) {
        return createEmptyFileTreeSelection();
      }
      return {
        activePath: path,
        activeType: prev.activeType,
        anchorPath: path,
        selectedPaths: new Set([path]),
      };
    });
  }, []);

  const setSelectedNodeType = useCallback((type: 'file' | 'folder' | null) => {
    setSelection((prev) => {
      if (prev.activeType === type) {
        return prev;
      }
      return {
        ...prev,
        activeType: type,
      };
    });
  }, []);

  const clearSelection = useCallback(() => {
    setSelection(createEmptyFileTreeSelection());
  }, []);

  const requestScrollToPath = useCallback((path: string) => {
    setScrollRequest((prev) => ({ path, id: prev.id + 1 }));
  }, []);

  const handleRevealSelect = useCallback(
    (path: string, nodeType: 'file' | 'folder') => {
      setSelection(selectSingleNode(path, nodeType));
      requestScrollToPath(path);
    },
    [requestScrollToPath]
  );

  const workspaceRootLabel = useMemo(
    () => resolveWorkspaceRootLabel(workspacePath, workspaceName),
    [workspaceName, workspacePath]
  );

  const resolvePath = useCallback(
    (relativePath: string) =>
      resolveFileTreeAbsolutePath(workspacePath, relativePath),
    [workspacePath]
  );

  const toggleCompactFolders = useFileTreeStore(
    (state) => state.toggleCompactFolders
  );
  const toggleShowHiddenFiles = useFileTreeStore(
    (state) => state.toggleShowHiddenFiles
  );
  const toggleAutoReveal = useFileTreeStore((state) => state.toggleAutoReveal);

  const {
    expandedFolders,
    setExpandedFolders,
    setLazyListing,
    loadingLazyDirectories,
    loadingMoreDirectories,
    lazyDirectoryLoadErrors,
    mergedFiles,
    mergedDirectories,
    mergedGitignoredFiles,
    mergedGitignoredDirectories,
    gitStatusMap,
    folderGitStatusMap,
    nodes,
    hasFolders,
    showCollapseAll,
    compactFolders,
    showHiddenFiles,
    autoReveal,
    sparseCheckoutActive: lazySparseCheckoutActive,
    directoryPages,
    loadLazyDirectoryChildren,
    loadMoreDirectory,
    retryLazyDirectory,
    toggleAllFolders,
    toggleFolder,
    expandFolderPath,
    collapseFolderSubtree,
  } = useFileTreeLazyLoading({
    workspacePath,
    files,
    directories,
    gitStatusFiles,
    gitignoredFiles,
    gitignoredDirectories,
    refreshToken,
    lazyLoadAllDirectories,
    revealTarget,
    onRevealSelect: handleRevealSelect,
    changedDirsSignal,
    activeFilePath,
    rootPageInfo,
    onRefreshRoot: onRefreshRoot ?? onRefreshFiles,
    pageLimit,
  });

  const { searchOpen, searchFocusNonce, search, openFileSearch } =
    useFileTreeSearchOverlay(workspacePath, mergedFiles);

  const preview = useFileTreePreview({
    workspacePath,
    resolvePath,
    onInsertText,
  });

  const actions = useFileTreeItemActions({
    workspacePath,
    configuredEditorType,
    panelRef,
    selectedNodePath,
    selectedNodeType,
    setSelectedNodePath,
    setSelectedNodeType,
    resolvePath,
    setExpandedFolders,
    setLazyListing,
    loadLazyDirectoryChildren,
    closePreview: preview.closePreview,
    onRefreshFiles,
    onRenamePath,
    onOpenInExternalEditor,
    selectedPaths,
    onClearSelection: clearSelection,
    onOpenInTerminal,
    onGitStageFile,
    onGitUnstageFile,
    onGitDiscardFile,
    gitStatusMap,
  });

  const dragAndDrop = useFileTreeDragAndDrop({
    workspacePath,
    resolvePath,
    setExpandedFolders,
    setLazyListing,
    setSelectedNodePath,
    setSelectedNodeType,
    closePreview: preview.closePreview,
    loadLazyDirectoryChildren,
    onRenamePath,
    onRefreshFiles,
    selectedPaths,
    expandedFolders,
    scrollContainerRef,
    onMoveRecorded: actions.recordMoveUndo,
  });

  const effectiveDropTargetPath =
    dragAndDrop.dropTargetPath ?? dragAndDrop.nativeDropTargetPath;

  const projectedRows = useMemo(
    () =>
      projectFileTreeRows({
        nodes,
        expandedFolders,
        loadingLazyDirectories,
        lazyDirectoryLoadErrors,
        folderGitStatusMap,
        gitStatusMap,
        mergedGitignoredDirectories,
        mergedGitignoredFiles,
        selectedNodePath,
        selectedPaths,
        dropTargetPath: effectiveDropTargetPath,
        inlineInput: {
          newFolderParent: actions.newFolderParent,
          newFileParent: actions.newFileParent,
          renameTarget: actions.renameTarget,
        },
        directoryPages,
        loadingMoreDirectories,
      }),
    [
      actions.newFileParent,
      actions.newFolderParent,
      actions.renameTarget,
      directoryPages,
      effectiveDropTargetPath,
      expandedFolders,
      folderGitStatusMap,
      gitStatusMap,
      lazyDirectoryLoadErrors,
      loadingLazyDirectories,
      loadingMoreDirectories,
      mergedGitignoredDirectories,
      mergedGitignoredFiles,
      nodes,
      selectedNodePath,
      selectedPaths,
    ]
  );

  const projectedNodePaths = useMemo(
    () => collectProjectedNodePaths(projectedRows),
    [projectedRows]
  );

  const mergedDirectorySet = useMemo(
    () => new Set(mergedDirectories),
    [mergedDirectories]
  );

  const nodeByPath = useMemo(() => {
    const map = new Map<string, FileTreeNode>();
    for (const row of projectedRows) {
      if (row.kind === 'node') {
        map.set(row.node.path, row.node);
      }
    }
    return map;
  }, [projectedRows]);

  const isPathFolder = useCallback(
    (path: string): boolean => {
      if (!path) {
        return true;
      }
      const node = nodeByPath.get(path);
      if (node) {
        return node.type === 'folder';
      }
      return mergedDirectorySet.has(path);
    },
    [mergedDirectorySet, nodeByPath]
  );

  const handleTrashSelected = useCallback(
    async (paths: string[]) => {
      await actions.trashItems(
        paths.map((path) => ({
          path,
          isFolder: isPathFolder(path),
        }))
      );
    },
    [actions, isPathFolder]
  );

  const handleReferenceSelectedToChat = useCallback(
    (paths: string[]) => {
      if (!onInsertText || paths.length === 0) {
        return;
      }
      const text = paths
        .map((path) =>
          getFileTreeMentionText(path, isPathFolder(path) ? 'folder' : 'file')
        )
        .join(' ');
      onInsertText(text);
    },
    [isPathFolder, onInsertText]
  );

  const handleOpenInTerminalMenu = useCallback(
    (relativePath: string) => {
      actions.openInTerminal(relativePath, true);
    },
    [actions]
  );

  const menus = useFileTreeMenus({
    workspacePath,
    configuredEditorType,
    selectedNodePath,
    selectedNodeType,
    nodes,
    showCollapseAll,
    toggleAllFolders,
    openFileSearch,
    openNewFilePrompt: actions.openNewFilePrompt,
    openNewFolderPrompt: actions.openNewFolderPrompt,
    openRenamePrompt: actions.openRenamePrompt,
    copyAbsolutePath: actions.copyAbsolutePath,
    copyRelativePath: actions.copyRelativePath,
    openInFileManager: actions.openInFileManager,
    openInConfiguredExternalViewer: actions.openInConfiguredExternalViewer,
    duplicateItem: actions.duplicateItem,
    trashItem: actions.trashItem,
    selectedPaths,
    expandedFolders,
    gitStatusMap,
    compactFolders,
    showHiddenFiles,
    autoReveal,
    onToggleCompactFolders: toggleCompactFolders,
    onToggleHiddenFiles: toggleShowHiddenFiles,
    onToggleAutoReveal: toggleAutoReveal,
    onCollapseFolderSubtree: collapseFolderSubtree,
    onOpenInTerminal: onOpenInTerminal ? handleOpenInTerminalMenu : undefined,
    onDownloadFile: actions.downloadFile,
    onCopyFile: actions.copyFileToClipboard,
    onTrashSelected: handleTrashSelected,
    onCopySelectedPaths: actions.copyMultiplePaths,
    onReferenceSelectedToChat: onInsertText
      ? handleReferenceSelectedToChat
      : undefined,
    onGitStageFile: onGitStageFile ? actions.stageGitFile : undefined,
    onGitUnstageFile: onGitUnstageFile ? actions.unstageGitFile : undefined,
    onGitDiscardFile: onGitDiscardFile ? actions.discardGitFile : undefined,
  });

  const focusNodeButton = useCallback((path: string) => {
    const focus = () => {
      const container = scrollContainerRef.current;
      if (!container) {
        return;
      }
      const buttons = container.querySelectorAll<HTMLButtonElement>(
        'button[data-file-tree-path]'
      );
      for (const button of buttons) {
        if (button.getAttribute('data-file-tree-path') === path) {
          button.focus({ preventScroll: true });
          return;
        }
      }
    };
    if (typeof requestAnimationFrame === 'function') {
      requestAnimationFrame(focus);
    } else {
      focus();
    }
  }, []);

  useEffect(() => {
    const panelElement = panelRef.current;
    if (!panelElement) {
      return;
    }

    const handleKeyDown = (event: KeyboardEvent) => {
      const target = event.target instanceof HTMLElement ? event.target : null;
      const isEditingInput = Boolean(
        target &&
          (target.tagName === 'INPUT' ||
            target.tagName === 'TEXTAREA' ||
            target.isContentEditable ||
            target.closest('input, textarea, [contenteditable="true"]'))
      );
      const isTreeFocused = Boolean(
        target && scrollContainerRef.current?.contains(target)
      );
      const isMac =
        typeof navigator !== 'undefined' &&
        /mac/i.test(navigator.platform || navigator.userAgent);

      const intent = resolveFileTreeKeyIntent({
        key: event.key,
        code: event.code,
        ctrlKey: event.ctrlKey,
        metaKey: event.metaKey,
        shiftKey: event.shiftKey,
        altKey: event.altKey,
        isMac,
        hasSelection: Boolean(selectedNodePath),
        selectedNodeType,
        isEditingInput,
        isTreeFocused,
      });

      if (!intent) {
        return;
      }

      event.preventDefault();
      event.stopPropagation();

      switch (intent.type) {
        case 'move': {
          if (projectedNodePaths.length === 0) {
            return;
          }
          const currentIndex = selectedNodePath
            ? projectedNodePaths.indexOf(selectedNodePath)
            : -1;
          let nextIndex: number;
          switch (intent.direction) {
            case 'first':
              nextIndex = 0;
              break;
            case 'last':
              nextIndex = projectedNodePaths.length - 1;
              break;
            case 'next':
              nextIndex =
                currentIndex < 0
                  ? 0
                  : Math.min(projectedNodePaths.length - 1, currentIndex + 1);
              break;
            case 'prev':
              nextIndex =
                currentIndex < 0
                  ? projectedNodePaths.length - 1
                  : Math.max(0, currentIndex - 1);
              break;
          }
          const nextPath = projectedNodePaths[nextIndex];
          if (!nextPath) {
            return;
          }
          const nextType = isPathFolder(nextPath) ? 'folder' : 'file';
          if (intent.extendSelection) {
            setSelection((prev) =>
              selectNodeRange(prev, projectedNodePaths, nextPath, nextType)
            );
          } else {
            setSelection(selectSingleNode(nextPath, nextType));
          }
          requestScrollToPath(nextPath);
          focusNodeButton(nextPath);
          return;
        }
        case 'expandOrDescend': {
          if (!selectedNodePath) {
            return;
          }
          const node = nodeByPath.get(selectedNodePath);
          if (!node || node.type !== 'folder') {
            return;
          }
          const isLazyFolder = Boolean(node.isLazyLoadable);
          const canExpand = node.children.length > 0 || isLazyFolder;
          if (!expandedFolders.has(node.path) && canExpand) {
            expandFolderPath(node.path);
            if (isLazyFolder) {
              void loadLazyDirectoryChildren(node.path, { force: true });
            }
            return;
          }
          if (expandedFolders.has(node.path) && node.children.length > 0) {
            const firstChild = node.children[0]!;
            setSelection(selectSingleNode(firstChild.path, firstChild.type));
            requestScrollToPath(firstChild.path);
            focusNodeButton(firstChild.path);
          }
          return;
        }
        case 'collapseOrAscend': {
          if (!selectedNodePath) {
            return;
          }
          const node = nodeByPath.get(selectedNodePath);
          if (
            node &&
            node.type === 'folder' &&
            expandedFolders.has(node.path)
          ) {
            toggleFolder(node.path);
            return;
          }
          let cursor = getParentDirectoryPath(selectedNodePath);
          while (cursor) {
            const ancestorNode = nodeByPath.get(cursor);
            if (ancestorNode) {
              setSelection(
                selectSingleNode(ancestorNode.path, ancestorNode.type)
              );
              requestScrollToPath(ancestorNode.path);
              focusNodeButton(ancestorNode.path);
              return;
            }
            cursor = getParentDirectoryPath(cursor);
          }
          return;
        }
        case 'activate': {
          if (!selectedNodePath) {
            return;
          }
          const node = nodeByPath.get(selectedNodePath);
          if (!node) {
            return;
          }
          if (node.type === 'folder') {
            const isLazyFolder = Boolean(node.isLazyLoadable);
            const canExpand = node.children.length > 0 || isLazyFolder;
            if (canExpand) {
              const shouldExpand = !expandedFolders.has(node.path);
              toggleFolder(node.path);
              if (shouldExpand && isLazyFolder) {
                void loadLazyDirectoryChildren(node.path, { force: true });
              }
            }
            return;
          }
          if (onOpenFile) {
            onOpenFile(node.path);
          } else if (target) {
            preview.openPreview(node.path, target);
          }
          return;
        }
        case 'rename': {
          if (!selectedNodePath) {
            return;
          }
          actions.openRenamePrompt(
            selectedNodePath,
            selectedNodeType === 'folder'
          );
          return;
        }
        case 'delete': {
          if (!selectedNodePath) {
            return;
          }
          if (selectedPaths.size > 1 && selectedPaths.has(selectedNodePath)) {
            void handleTrashSelected(Array.from(selectedPaths));
          } else {
            void actions.trashItem(
              selectedNodePath,
              selectedNodeType === 'folder'
            );
          }
          return;
        }
        case 'copyAbsolutePath': {
          if (!selectedNodePath) {
            return;
          }
          if (selectedPaths.size > 1 && selectedPaths.has(selectedNodePath)) {
            void actions.copyMultiplePaths(
              Array.from(selectedPaths),
              'absolute'
            );
          } else {
            void actions.copyAbsolutePath(selectedNodePath);
          }
          return;
        }
        case 'copyRelativePath': {
          if (!selectedNodePath) {
            return;
          }
          if (selectedPaths.size > 1 && selectedPaths.has(selectedNodePath)) {
            void actions.copyMultiplePaths(
              Array.from(selectedPaths),
              'relative'
            );
          } else {
            void actions.copyRelativePath(selectedNodePath);
          }
          return;
        }
        case 'openSearch': {
          openFileSearch('filename');
          return;
        }
        case 'findInFolder': {
          const scopeFolder = resolveParentFolderForNode(
            selectedNodePath,
            selectedNodeType
          );
          openFileSearch('content', { scopeFolder: scopeFolder || null });
          return;
        }
        case 'toggleHiddenFiles': {
          useFileTreeStore.getState().toggleShowHiddenFiles();
          return;
        }
        case 'undo': {
          void actions.performUndo();
          return;
        }
        case 'redo': {
          void actions.performRedo();
          return;
        }
        case 'typeToFilter': {
          openFileSearch('filename', { initialQuery: intent.char });
          return;
        }
      }
    };

    panelElement.addEventListener('keydown', handleKeyDown);
    return () => {
      panelElement.removeEventListener('keydown', handleKeyDown);
    };
  }, [
    actions,
    expandFolderPath,
    expandedFolders,
    focusNodeButton,
    handleTrashSelected,
    isPathFolder,
    loadLazyDirectoryChildren,
    nodeByPath,
    onOpenFile,
    openFileSearch,
    preview,
    projectedNodePaths,
    requestScrollToPath,
    selectedNodePath,
    selectedNodeType,
    selectedPaths,
    toggleFolder,
  ]);

  const showLoading =
    isLoading && mergedFiles.length === 0 && mergedDirectories.length === 0;

  const effectiveSparseCheckoutActive = Boolean(
    sparseCheckoutActiveProp || lazySparseCheckoutActive
  );

  const handleRootClick = useCallback(() => {
    if (dragAndDrop.consumeSuppressedClick('')) {
      return;
    }
    setSelection(selectSingleNode('', 'folder'));
  }, [dragAndDrop]);

  const handleRootContextMenu = useCallback(
    (event: MouseEvent<HTMLElement>) => {
      setSelection(selectSingleNode('', 'folder'));
      menus.showContextMenu(event, '', true);
    },
    [menus]
  );

  const handleSelectBlankArea = useCallback(() => {
    setSelection(selectSingleNode('', 'folder'));
  }, []);

  const handleContextMenuBlankArea = useCallback(
    (event: MouseEvent<HTMLElement>) => {
      menus.showContextMenu(event, '', true);
    },
    [menus]
  );

  const handleNodeClick = useCallback(
    (
      node: FileTreeNode,
      isFolder: boolean,
      canExpand: boolean,
      isLazyFolder: boolean,
      event: MouseEvent<HTMLButtonElement>
    ) => {
      if (dragAndDrop.consumeSuppressedClick(node.path)) {
        event.preventDefault();
        return;
      }

      if (event.shiftKey) {
        setSelection((prev) =>
          selectNodeRange(prev, projectedNodePaths, node.path, node.type)
        );
        return;
      }

      if (event.metaKey || event.ctrlKey) {
        setSelection((prev) => toggleNodeSelection(prev, node.path, node.type));
        return;
      }

      setSelection(selectSingleNode(node.path, node.type));
      if (isFolder) {
        if (canExpand) {
          const shouldExpand = !expandedFolders.has(node.path);
          toggleFolder(node.path);
          if (shouldExpand && isLazyFolder) {
            void loadLazyDirectoryChildren(node.path, { force: true });
          }
        }
        return;
      }
      if (onOpenFile) {
        onOpenFile(node.path);
      } else {
        preview.openPreview(node.path, event.currentTarget);
      }
    },
    [
      dragAndDrop,
      expandedFolders,
      loadLazyDirectoryChildren,
      onOpenFile,
      preview,
      projectedNodePaths,
      toggleFolder,
    ]
  );

  const handleNodeContextMenu = useCallback(
    (node: FileTreeNode, isFolder: boolean, event: MouseEvent<HTMLElement>) => {
      setSelection((prev) =>
        preserveSelectionForContextMenu(prev, node.path, node.type)
      );
      menus.showContextMenu(event, node.path, isFolder);
    },
    [menus]
  );

  const handleCompactSegmentClick = useCallback(
    (segmentPath: string, event: MouseEvent<HTMLElement>) => {
      if (event.shiftKey) {
        setSelection((prev) =>
          selectNodeRange(prev, projectedNodePaths, segmentPath, 'folder')
        );
        return;
      }
      if (event.metaKey || event.ctrlKey) {
        setSelection((prev) =>
          toggleNodeSelection(prev, segmentPath, 'folder')
        );
        return;
      }
      setSelection(selectSingleNode(segmentPath, 'folder'));
    },
    [projectedNodePaths]
  );

  const handleCompactSegmentContextMenu = useCallback(
    (segmentPath: string, event: MouseEvent<HTMLElement>) => {
      setSelection((prev) =>
        preserveSelectionForContextMenu(prev, segmentPath, 'folder')
      );
      menus.showContextMenu(event, segmentPath, true);
    },
    [menus]
  );

  return (
    <aside className="diff-panel file-tree-panel" ref={panelRef}>
      <FileTreeTopBar
        searchOpen={searchOpen}
        search={search}
        searchFocusNonce={searchFocusNonce}
        workspaceRootLabel={workspaceRootLabel}
        selectedNodePath={selectedNodePath}
        dropTargetPath={effectiveDropTargetPath}
        isLoading={isLoading}
        hasFolders={hasFolders}
        showCollapseAll={showCollapseAll}
        moreMenuOpen={menus.moreMenuAnchor !== null}
        sparseCheckoutActive={effectiveSparseCheckoutActive}
        selectedCount={selectedPaths.size}
        onRefreshFiles={onRefreshFiles}
        onToggleAllFolders={toggleAllFolders}
        onToggleMoreMenu={menus.toggleMoreMenu}
        onRootClick={handleRootClick}
        onRootContextMenu={handleRootContextMenu}
        onRootPointerDown={dragAndDrop.beginPointerDrag}
      />
      <FileTreeNodeList
        searchOpen={searchOpen}
        search={search}
        showLoading={showLoading}
        nodes={nodes}
        projectedRows={projectedRows}
        expandedFolders={expandedFolders}
        loadingLazyDirectories={loadingLazyDirectories}
        loadingMoreDirectories={loadingMoreDirectories}
        lazyDirectoryLoadErrors={lazyDirectoryLoadErrors}
        directoryPages={directoryPages}
        folderGitStatusMap={folderGitStatusMap}
        gitStatusMap={gitStatusMap}
        mergedGitignoredDirectories={mergedGitignoredDirectories}
        mergedGitignoredFiles={mergedGitignoredFiles}
        selectedNodePath={selectedNodePath}
        selectedPaths={selectedPaths}
        activeNodePath={selectedNodePath}
        scrollToPath={scrollRequest.path}
        scrollToRequestId={scrollRequest.id}
        dropTargetPath={dragAndDrop.dropTargetPath}
        nativeDropTargetPath={dragAndDrop.nativeDropTargetPath}
        isExternalDragActive={dragAndDrop.isExternalDragActive}
        scrollContainerRef={scrollContainerRef}
        inlineInput={actions}
        onOpenFile={onOpenFile}
        onInsertText={onInsertText}
        onSelectBlankArea={handleSelectBlankArea}
        onContextMenuBlankArea={handleContextMenuBlankArea}
        onNodeClick={handleNodeClick}
        onNodeContextMenu={handleNodeContextMenu}
        onCompactSegmentClick={handleCompactSegmentClick}
        onCompactSegmentContextMenu={handleCompactSegmentContextMenu}
        onNodePointerDown={dragAndDrop.beginPointerDrag}
        onRetryLazyDirectory={retryLazyDirectory}
        onLoadMoreDirectory={loadMoreDirectory}
        onNativeDragOver={dragAndDrop.handleNativeDragOver}
        onNativeDragLeave={dragAndDrop.handleNativeDragLeave}
        onNativeDrop={dragAndDrop.handleNativeDrop}
      />
      <FileTreePortals
        moreMenuAnchor={menus.moreMenuAnchor}
        moreMenuItems={menus.moreMenuItems}
        onCloseMoreMenu={menus.closeMoreMenu}
        contextMenu={menus.contextMenu}
        contextMenuItems={menus.fileTreeContextMenuItems}
        onCloseContextMenu={menus.closeContextMenu}
        previewPath={preview.previewPath}
        previewAnchor={preview.previewAnchor}
        previewAbsolutePath={
          preview.previewPath ? resolvePath(preview.previewPath) : null
        }
        previewContent={preview.previewContent}
        previewTruncated={preview.previewTruncated}
        previewKind={preview.previewKind}
        previewImageSrc={preview.previewImageSrc}
        previewSelection={preview.previewSelection}
        effectivePreviewLoading={preview.effectivePreviewLoading}
        effectivePreviewError={preview.effectivePreviewError}
        selectionHints={preview.selectionHints}
        onSelectLine={preview.handleSelectLine}
        onLineMouseDown={preview.handleLineMouseDown}
        onLineMouseEnter={preview.handleLineMouseEnter}
        onLineMouseUp={preview.handleLineMouseUp}
        onClearPreviewSelection={preview.clearPreviewSelection}
        onAddSelection={preview.handleAddSelection}
        onClosePreview={preview.closePreview}
        dragOverlay={dragAndDrop.dragOverlay}
      />
    </aside>
  );
}
