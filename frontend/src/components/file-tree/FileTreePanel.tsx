import { useCallback, useMemo, useRef, useState } from 'react';
import type { MouseEvent } from 'react';
import { EditorType } from 'shared/types';
import { useOptionalUserSystem } from '@/components/ConfigProvider';
import type { FileTreeRevealTarget } from '@/stores/useFileTreeStore';
import type { FileOpenLocation, FileTreeNode } from './file-tree-types';
import {
  resolveFileTreeAbsolutePath,
  resolveWorkspaceRootLabel,
} from './file-tree-utils';
import { useFileTreeLazyLoading } from './panel/useFileTreeLazyLoading';
import { useFileTreeSearchOverlay } from './panel/useFileTreeSearchOverlay';
import { useFileTreePreview } from './panel/useFileTreePreview';
import { useFileTreeItemActions } from './panel/useFileTreeItemActions';
import { useFileTreeDragAndDrop } from './panel/useFileTreeDragAndDrop';
import { useFileTreeMenus } from './panel/useFileTreeMenus';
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
  onRenamePath?: (oldPath: string, newPath: string) => void;
  onOpenInExternalEditor?: (
    relativePath: string,
    editorType: EditorType
  ) => void | Promise<void>;
  refreshToken?: number;
  lazyLoadAllDirectories?: boolean;
  revealTarget?: FileTreeRevealTarget | null;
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
  onRenamePath,
  onOpenInExternalEditor,
  refreshToken = 0,
  lazyLoadAllDirectories = true,
  revealTarget = null,
}: FileTreePanelProps) {
  const userSystem = useOptionalUserSystem();
  const configuredEditorType =
    userSystem?.config?.editor?.editor_type ?? EditorType.VS_CODE;

  const panelRef = useRef<HTMLElement | null>(null);
  const [selectedNodePath, setSelectedNodePath] = useState<string | null>(null);
  const [selectedNodeType, setSelectedNodeType] = useState<
    'file' | 'folder' | null
  >(null);

  const handleRevealSelect = useCallback(
    (path: string, nodeType: 'file' | 'folder') => {
      setSelectedNodePath(path);
      setSelectedNodeType(nodeType);
    },
    []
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

  const {
    expandedFolders,
    setExpandedFolders,
    setLazyListing,
    loadingLazyDirectories,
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
    loadLazyDirectoryChildren,
    retryLazyDirectory,
    toggleAllFolders,
    toggleFolder,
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
  });

  const menus = useFileTreeMenus({
    workspacePath,
    workspaceRootLabel,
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
  });

  const showLoading =
    isLoading && mergedFiles.length === 0 && mergedDirectories.length === 0;

  const handleRootClick = useCallback(() => {
    if (dragAndDrop.consumeSuppressedClick('')) {
      return;
    }
    setSelectedNodePath('');
    setSelectedNodeType('folder');
  }, [dragAndDrop]);

  const handleRootContextMenu = useCallback(
    (event: MouseEvent<HTMLElement>) => {
      setSelectedNodePath('');
      setSelectedNodeType('folder');
      menus.showContextMenu(event, '', true);
    },
    [menus]
  );

  const handleSelectBlankArea = useCallback(() => {
    setSelectedNodePath('');
    setSelectedNodeType('folder');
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
      setSelectedNodePath(node.path);
      setSelectedNodeType(node.type);
      if (isFolder) {
        if (canExpand) {
          const shouldExpand = !expandedFolders.has(node.path);
          toggleFolder(node.path);
          if (shouldExpand && isLazyFolder) {
            void loadLazyDirectoryChildren(node.path);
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
      toggleFolder,
    ]
  );

  const handleNodeContextMenu = useCallback(
    (
      node: FileTreeNode,
      isFolder: boolean,
      event: MouseEvent<HTMLElement>
    ) => {
      setSelectedNodePath(node.path);
      setSelectedNodeType(node.type);
      menus.showContextMenu(event, node.path, isFolder);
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
        dropTargetPath={dragAndDrop.dropTargetPath}
        isLoading={isLoading}
        hasFolders={hasFolders}
        showCollapseAll={showCollapseAll}
        moreMenuOpen={menus.moreMenuAnchor !== null}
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
        expandedFolders={expandedFolders}
        loadingLazyDirectories={loadingLazyDirectories}
        lazyDirectoryLoadErrors={lazyDirectoryLoadErrors}
        folderGitStatusMap={folderGitStatusMap}
        gitStatusMap={gitStatusMap}
        mergedGitignoredDirectories={mergedGitignoredDirectories}
        mergedGitignoredFiles={mergedGitignoredFiles}
        selectedNodePath={selectedNodePath}
        dropTargetPath={dragAndDrop.dropTargetPath}
        inlineInput={actions}
        onOpenFile={onOpenFile}
        onInsertText={onInsertText}
        onSelectBlankArea={handleSelectBlankArea}
        onContextMenuBlankArea={handleContextMenuBlankArea}
        onNodeClick={handleNodeClick}
        onNodeContextMenu={handleNodeContextMenu}
        onNodePointerDown={dragAndDrop.beginPointerDrag}
        onRetryLazyDirectory={retryLazyDirectory}
      />
      <FileTreePortals
        moreMenuAnchor={menus.moreMenuAnchor}
        moreMenuItems={menus.moreMenuItems}
        onCloseMoreMenu={menus.closeMoreMenu}
        contextMenu={menus.contextMenu}
        contextMenuHeader={menus.contextMenuHeader}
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
