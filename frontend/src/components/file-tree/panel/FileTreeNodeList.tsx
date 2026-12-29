import { Fragment, useEffect, useMemo, useRef } from 'react';
import type { DragEvent, MouseEvent, PointerEvent, RefObject } from 'react';
import { useTranslation } from 'react-i18next';
import { ChevronRight, Plus } from 'lucide-react';
import {
  observeElementRect as defaultObserveElementRect,
  useVirtualizer,
  type Rect,
  type Virtualizer,
} from '@tanstack/react-virtual';
import type { FileReferencePayload } from '@/utils/fileReferences';
import FileIcon from '../../FileIcon';
import { FileTreeNameInput } from '../FileTreeNameInput';
import {
  WorkspaceFileSearchResults,
  type WorkspaceTextSearchController,
} from '../WorkspaceFileSearch';
import type { FileOpenLocation, FileTreeNode } from '../file-tree-types';
import {
  getFileTreeInlineNewInputConfig,
  getFileTreeMentionText,
  type FileTreeDirectoryPageInfo,
} from '../file-tree-utils';
import {
  findProjectedRowIndexByPath,
  projectFileTreeRows,
  type FileTreeProjectedRow,
} from './fileTreeProjection';

const DEFAULT_FALLBACK_RECT: Rect = { width: 280, height: 600 };

function observeElementRectWithFallback<T extends Element>(
  instance: Virtualizer<T, Element>,
  cb: (rect: Rect) => void
) {
  return defaultObserveElementRect(instance, (rect) => {
    cb({
      width: rect.width > 0 ? rect.width : DEFAULT_FALLBACK_RECT.width,
      height: rect.height > 0 ? rect.height : DEFAULT_FALLBACK_RECT.height,
    });
  });
}

export interface FileTreeInlineInputState {
  newFileParent: string | null;
  newFileName: string;
  setNewFileName: (value: string) => void;
  newFileError: string | null;
  setNewFileError: (value: string | null) => void;
  confirmNewFile: () => Promise<void>;
  cancelNewFile: () => void;
  newFolderParent: string | null;
  newFolderName: string;
  setNewFolderName: (value: string) => void;
  newFolderError: string | null;
  setNewFolderError: (value: string | null) => void;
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
  projectedRows?: FileTreeProjectedRow[];
  expandedFolders: Set<string>;
  loadingLazyDirectories: Set<string>;
  loadingMoreDirectories?: ReadonlySet<string>;
  lazyDirectoryLoadErrors: Map<string, string>;
  directoryPages?: Record<string, FileTreeDirectoryPageInfo>;
  folderGitStatusMap: Map<string, string>;
  gitStatusMap: Map<string, string>;
  mergedGitignoredDirectories: Set<string>;
  mergedGitignoredFiles: Set<string>;
  selectedNodePath: string | null;
  selectedPaths?: ReadonlySet<string>;
  activeNodePath?: string | null;
  scrollToPath?: string | null;
  scrollToRequestId?: number;
  dropTargetPath: string | null;
  nativeDropTargetPath?: string | null;
  isExternalDragActive?: boolean;
  scrollContainerRef?: RefObject<HTMLDivElement | null>;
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
  onCompactSegmentClick?: (
    segmentPath: string,
    event: MouseEvent<HTMLElement>
  ) => void;
  onCompactSegmentContextMenu?: (
    segmentPath: string,
    event: MouseEvent<HTMLElement>
  ) => void;
  onNodePointerDown: (
    payload: FileReferencePayload,
    event: PointerEvent
  ) => void;
  onRetryLazyDirectory: (path: string) => void;
  onLoadMoreDirectory?: (folderPath: string) => void;
  onNativeDragOver?: (event: DragEvent<HTMLElement>) => void;
  onNativeDragLeave?: (event: DragEvent<HTMLElement>) => void;
  onNativeDrop?: (event: DragEvent<HTMLElement>) => void;
}

export function FileTreeNodeList({
  searchOpen,
  search,
  showLoading,
  nodes,
  projectedRows: projectedRowsProp,
  expandedFolders,
  loadingLazyDirectories,
  loadingMoreDirectories,
  lazyDirectoryLoadErrors,
  directoryPages,
  folderGitStatusMap,
  gitStatusMap,
  mergedGitignoredDirectories,
  mergedGitignoredFiles,
  selectedNodePath,
  selectedPaths,
  activeNodePath,
  scrollToPath,
  scrollToRequestId = 0,
  dropTargetPath,
  nativeDropTargetPath = null,
  isExternalDragActive = false,
  scrollContainerRef: scrollContainerRefProp,
  inlineInput,
  onOpenFile,
  onInsertText,
  onSelectBlankArea,
  onContextMenuBlankArea,
  onNodeClick,
  onNodeContextMenu,
  onCompactSegmentClick,
  onCompactSegmentContextMenu,
  onNodePointerDown,
  onRetryLazyDirectory,
  onLoadMoreDirectory,
  onNativeDragOver,
  onNativeDragLeave,
  onNativeDrop,
}: FileTreeNodeListProps) {
  const { t } = useTranslation(['panels', 'common']);
  const internalScrollRef = useRef<HTMLDivElement | null>(null);
  const scrollContainerRef = scrollContainerRefProp ?? internalScrollRef;
  const lastScrolledKeyRef = useRef<string | null>(null);

  const effectiveDropTargetPath = dropTargetPath ?? nativeDropTargetPath;

  const projectedRows = useMemo(() => {
    if (projectedRowsProp) {
      return projectedRowsProp;
    }
    return projectFileTreeRows({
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
        newFolderParent: inlineInput.newFolderParent,
        newFileParent: inlineInput.newFileParent,
        renameTarget: inlineInput.renameTarget,
      },
      directoryPages,
      loadingMoreDirectories,
    });
  }, [
    directoryPages,
    effectiveDropTargetPath,
    expandedFolders,
    folderGitStatusMap,
    gitStatusMap,
    inlineInput.newFileParent,
    inlineInput.newFolderParent,
    inlineInput.renameTarget,
    lazyDirectoryLoadErrors,
    loadingLazyDirectories,
    loadingMoreDirectories,
    mergedGitignoredDirectories,
    mergedGitignoredFiles,
    nodes,
    projectedRowsProp,
    selectedNodePath,
    selectedPaths,
  ]);

  const hasInlineError = Boolean(
    inlineInput.newFileError ||
      inlineInput.newFolderError ||
      inlineInput.renameError
  );

  const virtualizer = useVirtualizer({
    count: projectedRows.length,
    getScrollElement: () => scrollContainerRef.current,
    estimateSize: (index) => {
      const row = projectedRows[index];
      if (row?.kind === 'inline-input' && hasInlineError) {
        return 52;
      }
      return 26;
    },
    getItemKey: (index) => projectedRows[index]?.key ?? index,
    overscan: 12,
    initialRect: DEFAULT_FALLBACK_RECT,
    observeElementRect: observeElementRectWithFallback,
  });

  useEffect(() => {
    virtualizer.measure();
  }, [hasInlineError, virtualizer]);

  useEffect(() => {
    const targetPath = scrollToPath ?? null;
    if (!targetPath) {
      return;
    }
    const requestKey = `${scrollToRequestId}:${targetPath}`;
    if (lastScrolledKeyRef.current === requestKey) {
      return;
    }
    const index = findProjectedRowIndexByPath(projectedRows, targetPath);
    if (index < 0) {
      return;
    }
    lastScrolledKeyRef.current = requestKey;
    virtualizer.scrollToIndex(index, { align: 'auto' });
  }, [projectedRows, scrollToPath, scrollToRequestId, virtualizer]);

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
    const error = rename
      ? inlineInput.renameError
      : isFile
        ? inlineInput.newFileError
        : inlineInput.newFolderError;
    const setError = rename
      ? inlineInput.setRenameError
      : isFile
        ? inlineInput.setNewFileError
        : inlineInput.setNewFolderError;
    const trimmedName = name.trim();
    const leafName = trimmedName.endsWith('/')
      ? ''
      : (trimmedName.split('/').filter(Boolean).pop() ?? '');
    const resolvedIconPath = leafName || inputConfig.iconPath;
    const nestedPathBadge =
      !rename && name.includes('/') ? t('fileTreeMenu.nestedPathBadge') : null;

    return (
      <div className="file-tree-row-wrap">
        <FileTreeNameInput
          label={t(
            rename
              ? 'fileTreeMenu.rename'
              : isFile
                ? 'fileTreeMenu.newFile'
                : 'fileTreeMenu.newFolder'
          )}
          value={name}
          placeholder={
            rename
              ? inputConfig.fallbackName
              : isFile
                ? t('fileTreeMenu.newFilePlaceholder')
                : t('fileTreeMenu.newFolderPlaceholder')
          }
          selectName={rename}
          error={error}
          depth={depth}
          icon={
            <FileIcon
              filePath={resolvedIconPath}
              isFolder={inputConfig.isFolder}
              isOpen={false}
            />
          }
          nestedPathBadge={nestedPathBadge}
          onChange={(value) => {
            setName(value);
            setError(null);
          }}
          onConfirm={doConfirm}
          onCancel={doCancel}
        />
      </div>
    );
  };

  const renderProjectedRow = (row: FileTreeProjectedRow) => {
    if (row.kind === 'inline-input') {
      return renderInlineNewInput(
        row.inputType,
        row.depth,
        row.renameTarget !== null
      );
    }

    if (row.kind === 'lazy-state') {
      return (
        <div
          className="file-tree-row-wrap"
          style={{ paddingLeft: `${row.depth * 10}px` }}
        >
          {row.isLoading ? (
            <div className="file-tree-lazy-state">
              {t('fileTreeMenu.loading')}
            </div>
          ) : row.error ? (
            <button
              type="button"
              className="file-tree-lazy-retry"
              onClick={() => onRetryLazyDirectory(row.folderPath)}
              title={row.error}
            >
              {t('fileTreeMenu.loadFailedRetry')}
            </button>
          ) : null}
        </div>
      );
    }

    if (row.kind === 'load-more') {
      return (
        <div
          className="file-tree-row-wrap"
          style={{ paddingLeft: `${row.depth * 10}px` }}
        >
          <button
            type="button"
            className="file-tree-load-more"
            disabled={row.isLoading}
            onClick={() => onLoadMoreDirectory?.(row.folderPath)}
          >
            {row.isLoading
              ? t('fileTreeMenu.loading')
              : row.remainingCount !== null && row.remainingCount > 0
                ? t('fileTreeMenu.loadMoreItems', {
                    count: row.remainingCount,
                  })
                : t('fileTreeMenu.loadMoreGeneric')}
          </button>
        </div>
      );
    }

    const { node, depth, viewState } = row;
    const {
      isFolder,
      isLazyFolder,
      canExpand,
      isExpanded,
      gitStatusClass,
      rowClassName,
    } = viewState;
    const isSelected = Boolean(
      selectedPaths?.has(node.path) || selectedNodePath === node.path
    );
    const isFocused = Boolean(activeNodePath && activeNodePath === node.path);
    const isNativeDropTarget = isFolder && nativeDropTargetPath === node.path;
    const computedRowClassName = `${rowClassName}${
      isSelected && !rowClassName.includes('is-selected') ? ' is-selected' : ''
    }${isFocused ? ' is-focused' : ''}${
      isNativeDropTarget && !rowClassName.includes('is-drop-target')
        ? ' is-drop-target'
        : ''
    }`;
    const compactSegments =
      node.compactSegments && node.compactSegments.length > 1
        ? node.compactSegments
        : null;

    return (
      <div className="file-tree-row-wrap">
        <button
          type="button"
          className={computedRowClassName}
          style={{ paddingLeft: `${depth * 10}px` }}
          onClick={(event) =>
            onNodeClick(node, isFolder, canExpand, isLazyFolder, event)
          }
          onContextMenu={(event) => onNodeContextMenu(node, isFolder, event)}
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
          data-file-tree-path={node.path}
          aria-selected={isSelected}
          aria-current={isFocused ? 'true' : undefined}
        >
          {isFolder && canExpand ? (
            <span
              className={`file-tree-chevron${isExpanded ? ' is-open' : ''}`}
              aria-hidden
            >
              <ChevronRight size={12} strokeWidth={1.8} aria-hidden />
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
            {compactSegments ? (
              <span className="file-tree-compact-segments">
                {compactSegments.map((seg, segIndex) => {
                  const isLastSegment = segIndex === compactSegments.length - 1;
                  return (
                    <Fragment key={seg.path}>
                      {segIndex > 0 ? (
                        <span className="file-tree-compact-sep">/</span>
                      ) : null}
                      <span
                        className="file-tree-compact-segment"
                        data-compact-path={seg.path}
                        onClick={
                          !isLastSegment && onCompactSegmentClick
                            ? (event) => {
                                event.stopPropagation();
                                onCompactSegmentClick(seg.path, event);
                              }
                            : undefined
                        }
                        onContextMenu={
                          !isLastSegment && onCompactSegmentContextMenu
                            ? (event) => {
                                event.stopPropagation();
                                onCompactSegmentContextMenu(seg.path, event);
                              }
                            : undefined
                        }
                      >
                        {seg.name}
                      </span>
                    </Fragment>
                  );
                })}
              </span>
            ) : (
              node.name
            )}
          </span>
        </button>
        {onInsertText && (
          <button
            type="button"
            className={`ghost icon-button file-tree-action${isSelected ? ' is-visible' : ''}`}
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
    );
  };

  const virtualItems = virtualizer.getVirtualItems();

  return (
    <div
      ref={scrollContainerRef}
      className={`file-tree-list${
        isExternalDragActive && nativeDropTargetPath === ''
          ? ' is-external-drop-active'
          : ''
      }`}
      data-overlay-scrollbar="off"
      onDragOver={onNativeDragOver}
      onDragLeave={onNativeDragLeave}
      onDrop={onNativeDrop}
      onClick={(event) => {
        if (
          event.target !== event.currentTarget &&
          !(
            event.target instanceof HTMLElement &&
            event.target.classList.contains('file-tree-virtual-viewport')
          )
        ) {
          return;
        }
        onSelectBlankArea();
      }}
      onContextMenu={(event) => {
        if (
          event.target !== event.currentTarget &&
          !(
            event.target instanceof HTMLElement &&
            event.target.classList.contains('file-tree-virtual-viewport')
          )
        ) {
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
        <div
          className="file-tree-virtual-viewport"
          style={{
            height: `${virtualizer.getTotalSize()}px`,
          }}
        >
          {virtualItems.map((virtualRow) => {
            const row = projectedRows[virtualRow.index];
            if (!row) {
              return null;
            }
            return (
              <div
                key={String(virtualRow.key)}
                className="file-tree-virtual-row"
                data-index={virtualRow.index}
                style={{
                  transform: `translateY(${virtualRow.start}px)`,
                }}
              >
                {renderProjectedRow(row)}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
