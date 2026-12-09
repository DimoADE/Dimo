import type { MouseEvent, PointerEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { Plus } from 'lucide-react';
import type { FileReferencePayload } from '@/utils/fileReferences';
import FileIcon from '../../FileIcon';
import { FileTreeNameInput } from '../FileTreeNameInput';
import {
  WorkspaceFileSearchResults,
  type WorkspaceTextSearchController,
} from '../WorkspaceFileSearch';
import type { FileOpenLocation, FileTreeNode } from '../file-tree-types';
import {
  deriveFileTreeNodeViewState,
  getFileTreeInlineNewInputConfig,
  getFileTreeMentionText,
} from '../file-tree-utils';

export interface FileTreeInlineInputState {
  newFileParent: string | null;
  newFileName: string;
  setNewFileName: (value: string) => void;
  confirmNewFile: () => Promise<void>;
  cancelNewFile: () => void;
  newFolderParent: string | null;
  newFolderName: string;
  setNewFolderName: (value: string) => void;
  confirmNewFolder: () => Promise<void>;
  cancelNewFolder: () => void;
  renameTarget: FileTreeNode | null;
  renameName: string;
  setRenameName: (value: string) => void;
  renameError: string | null;
  setRenameError: (value: string | null) => void;
  confirmRename: () => Promise<void>;
  cancelRename: () => void;
}

export interface FileTreeNodeListProps {
  searchOpen: boolean;
  search: WorkspaceTextSearchController;
  showLoading: boolean;
  nodes: FileTreeNode[];
  expandedFolders: Set<string>;
  loadingLazyDirectories: Set<string>;
  lazyDirectoryLoadErrors: Map<string, string>;
  folderGitStatusMap: Map<string, string>;
  gitStatusMap: Map<string, string>;
  mergedGitignoredDirectories: Set<string>;
  mergedGitignoredFiles: Set<string>;
  selectedNodePath: string | null;
  dropTargetPath: string | null;
  inlineInput: FileTreeInlineInputState;
  onOpenFile?: (path: string, location?: FileOpenLocation) => void;
  onInsertText?: (text: string) => void;
  onSelectBlankArea: () => void;
  onContextMenuBlankArea: (event: MouseEvent<HTMLElement>) => void;
  onNodeClick: (
    node: FileTreeNode,
    isFolder: boolean,
    canExpand: boolean,
    isLazyFolder: boolean,
    event: MouseEvent<HTMLButtonElement>
  ) => void;
  onNodeContextMenu: (
    node: FileTreeNode,
    isFolder: boolean,
    event: MouseEvent<HTMLElement>
  ) => void;
  onNodePointerDown: (
    payload: FileReferencePayload,
    event: PointerEvent
  ) => void;
  onRetryLazyDirectory: (path: string) => void;
}

export function FileTreeNodeList({
  searchOpen,
  search,
  showLoading,
  nodes,
  expandedFolders,
  loadingLazyDirectories,
  lazyDirectoryLoadErrors,
  folderGitStatusMap,
  gitStatusMap,
  mergedGitignoredDirectories,
  mergedGitignoredFiles,
  selectedNodePath,
  dropTargetPath,
  inlineInput,
  onOpenFile,
  onInsertText,
  onSelectBlankArea,
  onContextMenuBlankArea,
  onNodeClick,
  onNodeContextMenu,
  onNodePointerDown,
  onRetryLazyDirectory,
}: FileTreeNodeListProps) {
  const { t } = useTranslation(['panels', 'common']);

  const renderInlineNewInput = (
    type: 'file' | 'folder',
    depth: number,
    rename = false
  ) => {
    const isFile = type === 'file';
    const inputConfig = getFileTreeInlineNewInputConfig(type);
    const name = rename
      ? inlineInput.renameName
      : isFile
        ? inlineInput.newFileName
        : inlineInput.newFolderName;
    const setName = rename
      ? inlineInput.setRenameName
      : isFile
        ? inlineInput.setNewFileName
        : inlineInput.setNewFolderName;
    const doConfirm = rename
      ? inlineInput.confirmRename
      : isFile
        ? inlineInput.confirmNewFile
        : inlineInput.confirmNewFolder;
    const doCancel = rename
      ? inlineInput.cancelRename
      : isFile
        ? inlineInput.cancelNewFile
        : inlineInput.cancelNewFolder;

    return (
      <div key={`__inline-new-${type}`} className="file-tree-row-wrap">
        <div
          className="file-tree-row is-file file-tree-inline-new-row"
          style={{ paddingLeft: `${depth * 10}px` }}
        >
          <span className="file-tree-spacer" aria-hidden />
          <span className="file-tree-icon" aria-hidden>
            <FileIcon
              filePath={inputConfig.iconPath}
              isFolder={inputConfig.isFolder}
              isOpen={false}
            />
          </span>
          <FileTreeNameInput
            label={t(
              rename
                ? 'fileTreeMenu.rename'
                : isFile
                  ? 'fileTreeMenu.newFile'
                  : 'fileTreeMenu.newFolder'
            )}
            value={name}
            placeholder={inputConfig.fallbackName}
            selectName={rename}
            error={rename ? inlineInput.renameError : null}
            onChange={(value) => {
              setName(value);
              if (rename) inlineInput.setRenameError(null);
            }}
            onConfirm={doConfirm}
            onCancel={doCancel}
          />
        </div>
      </div>
    );
  };

  const renderNode = (node: FileTreeNode, depth: number) => {
    const {
      isFolder,
      isLazyFolder,
      hasChildren,
      canExpand,
      isExpanded,
      isLazyLoading,
      lazyLoadError,
      gitStatusClass,
      rowClassName,
    } = deriveFileTreeNodeViewState({
      node,
      expandedFolders,
      loadingLazyDirectories,
      lazyDirectoryLoadErrors,
      folderGitStatusMap,
      gitStatusMap,
      mergedGitignoredDirectories,
      mergedGitignoredFiles,
      selectedNodePath,
      dropTargetPath,
    });

    return (
      <div key={node.path}>
        {inlineInput.renameTarget?.path === node.path ? (
          renderInlineNewInput(node.type, depth, true)
        ) : (
          <div className="file-tree-row-wrap">
            <button
              type="button"
              className={rowClassName}
              style={{ paddingLeft: `${depth * 10}px` }}
              onClick={(event) =>
                onNodeClick(node, isFolder, canExpand, isLazyFolder, event)
              }
              onContextMenu={(event) =>
                onNodeContextMenu(node, isFolder, event)
              }
              onPointerDown={(event) =>
                onNodePointerDown(
                  {
                    fileName: node.name,
                    relativePath: node.path,
                    kind: isFolder ? 'directory' : 'file',
                  },
                  event
                )
              }
              data-file-tree-drop-path={isFolder ? node.path : undefined}
            >
              {isFolder && canExpand ? (
                <span
                  className={`file-tree-chevron${isExpanded ? ' is-open' : ''}`}
                >
                  {'>'}
                </span>
              ) : (
                <span className="file-tree-spacer" aria-hidden />
              )}
              <span className="file-tree-icon" aria-hidden>
                <FileIcon
                  filePath={node.name}
                  isFolder={isFolder}
                  isOpen={isExpanded}
                />
              </span>
              <span className={`file-tree-name${gitStatusClass}`}>
                {node.name}
              </span>
            </button>
            {onInsertText && (
              <button
                type="button"
                className={`ghost icon-button file-tree-action${selectedNodePath === node.path ? ' is-visible' : ''}`}
                onMouseDown={(event) => {
                  event.stopPropagation();
                }}
                onClick={(event) => {
                  event.stopPropagation();
                  onInsertText(getFileTreeMentionText(node.path, node.type));
                }}
                aria-label={t('fileTreeMenu.referenceNode', {
                  name: node.name,
                })}
                title={t('fileTreeMenu.referenceToChat')}
              >
                <Plus size={10} aria-hidden />
              </button>
            )}
          </div>
        )}
        {isFolder &&
          isExpanded &&
          !(isLazyFolder && node.children.length === 0) &&
          (hasChildren ||
            inlineInput.newFolderParent === node.path ||
            inlineInput.newFileParent === node.path) && (
            <div className="file-tree-children">
              {inlineInput.newFolderParent === node.path &&
                renderInlineNewInput('folder', depth + 1)}
              {inlineInput.newFileParent === node.path &&
                renderInlineNewInput('file', depth + 1)}
              {node.children.map((child) => renderNode(child, depth + 1))}
            </div>
          )}
        {isLazyFolder &&
          isExpanded &&
          node.children.length === 0 &&
          (isLazyLoading ||
            lazyLoadError ||
            inlineInput.newFolderParent === node.path ||
            inlineInput.newFileParent === node.path) && (
            <div className="file-tree-children">
              {inlineInput.newFolderParent === node.path &&
                renderInlineNewInput('folder', depth + 1)}
              {inlineInput.newFileParent === node.path &&
                renderInlineNewInput('file', depth + 1)}
              {isLazyLoading ? (
                <div className="file-tree-lazy-state">
                  {t('fileTreeMenu.loading')}
                </div>
              ) : lazyLoadError ? (
                <button
                  type="button"
                  className="file-tree-lazy-retry"
                  onClick={() => onRetryLazyDirectory(node.path)}
                  title={lazyLoadError}
                >
                  {t('fileTreeMenu.loadFailedRetry')}
                </button>
              ) : null}
            </div>
          )}
      </div>
    );
  };

  return (
    <div
      className="file-tree-list"
      data-overlay-scrollbar="off"
      onClick={(event) => {
        if (event.target !== event.currentTarget) {
          return;
        }
        onSelectBlankArea();
      }}
      onContextMenu={(event) => {
        if (event.target !== event.currentTarget) {
          return;
        }
        onContextMenuBlankArea(event);
      }}
    >
      {searchOpen && search.isSearchMode ? (
        <WorkspaceFileSearchResults
          search={search}
          onOpenFile={(path, location) => onOpenFile?.(path, location)}
        />
      ) : showLoading ? (
        <div className="file-tree-skeleton">
          {Array.from({ length: 8 }).map((_, index) => (
            <div
              className="file-tree-skeleton-row"
              key={`file-tree-skeleton-${index}`}
              style={{ width: `${68 + index * 3}%` }}
            />
          ))}
        </div>
      ) : (
        <>
          {inlineInput.newFolderParent === '' &&
            renderInlineNewInput('folder', 1)}
          {inlineInput.newFileParent === '' && renderInlineNewInput('file', 1)}
          {nodes.map((node) => renderNode(node, 1))}
        </>
      )}
    </div>
  );
}
