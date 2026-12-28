import type { FileTreeNode } from '../file-tree-types';
import {
  deriveFileTreeNodeViewState,
  type FileTreeDirectoryPageInfo,
  type FileTreeNodeViewState,
} from '../file-tree-utils';

export type FileTreeProjectedNodeRow = {
  kind: 'node';
  key: string;
  node: FileTreeNode;
  depth: number;
  viewState: FileTreeNodeViewState;
};

export type FileTreeProjectedInlineInputRow = {
  kind: 'inline-input';
  key: string;
  inputType: 'file' | 'folder';
  parentPath: string;
  depth: number;
  renameTarget: FileTreeNode | null;
};

export type FileTreeProjectedLazyStateRow = {
  kind: 'lazy-state';
  key: string;
  folderPath: string;
  depth: number;
  isLoading: boolean;
  error: string | null;
};

export type FileTreeProjectedLoadMoreRow = {
  kind: 'load-more';
  key: string;
  folderPath: string;
  depth: number;
  remainingCount: number | null;
  isLoading: boolean;
};

export type FileTreeProjectedRow =
  | FileTreeProjectedNodeRow
  | FileTreeProjectedInlineInputRow
  | FileTreeProjectedLazyStateRow
  | FileTreeProjectedLoadMoreRow;

export type FileTreeProjectionInlineInput = {
  newFolderParent: string | null;
  newFileParent: string | null;
  renameTarget: FileTreeNode | null;
};

export type ProjectFileTreeRowsInput = {
  nodes: FileTreeNode[];
  expandedFolders: Set<string>;
  loadingLazyDirectories: Set<string>;
  lazyDirectoryLoadErrors: Map<string, string>;
  folderGitStatusMap: Map<string, string>;
  gitStatusMap: Map<string, string>;
  mergedGitignoredDirectories: Set<string>;
  mergedGitignoredFiles: Set<string>;
  selectedNodePath: string | null;
  selectedPaths?: ReadonlySet<string>;
  dropTargetPath: string | null;
  inlineInput?: FileTreeProjectionInlineInput;
  directoryPages?: Record<string, FileTreeDirectoryPageInfo>;
  loadingMoreDirectories?: ReadonlySet<string>;
  initialDepth?: number;
};

function getParentPath(path: string): string {
  const separatorIndex = path.lastIndexOf('/');
  return separatorIndex >= 0 ? path.slice(0, separatorIndex) : '';
}

function computeRemainingCount(
  pageInfo: FileTreeDirectoryPageInfo,
  loadedCount: number
): number | null {
  if (pageInfo.totalCount === null) {
    return null;
  }
  return Math.max(0, pageInfo.totalCount - loadedCount);
}

export function projectFileTreeRows({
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
  dropTargetPath,
  inlineInput,
  directoryPages,
  loadingMoreDirectories,
  initialDepth = 1,
}: ProjectFileTreeRowsInput): FileTreeProjectedRow[] {
  const rows: FileTreeProjectedRow[] = [];

  const pushInlineNewRows = (parentPath: string, depth: number) => {
    if (!inlineInput) {
      return;
    }
    if (inlineInput.newFolderParent === parentPath) {
      rows.push({
        kind: 'inline-input',
        key: `inline-input:folder:${parentPath}`,
        inputType: 'folder',
        parentPath,
        depth,
        renameTarget: null,
      });
    }
    if (inlineInput.newFileParent === parentPath) {
      rows.push({
        kind: 'inline-input',
        key: `inline-input:file:${parentPath}`,
        inputType: 'file',
        parentPath,
        depth,
        renameTarget: null,
      });
    }
  };

  const pushLoadMoreIfNeeded = (
    folderPath: string,
    depth: number,
    loadedCount: number
  ) => {
    const pageInfo = directoryPages?.[folderPath];
    if (!pageInfo?.nextCursor) {
      return;
    }
    rows.push({
      kind: 'load-more',
      key: `load-more:${folderPath}`,
      folderPath,
      depth,
      remainingCount: computeRemainingCount(pageInfo, loadedCount),
      isLoading: Boolean(loadingMoreDirectories?.has(folderPath)),
    });
  };

  const walkNode = (node: FileTreeNode, depth: number) => {
    const viewState = deriveFileTreeNodeViewState({
      node,
      expandedFolders,
      loadingLazyDirectories,
      lazyDirectoryLoadErrors,
      folderGitStatusMap,
      gitStatusMap,
      mergedGitignoredDirectories,
      mergedGitignoredFiles,
      selectedNodePath,
      selectedPaths,
      dropTargetPath,
    });

    if (inlineInput?.renameTarget?.path === node.path) {
      rows.push({
        kind: 'inline-input',
        key: `inline-rename:${node.path}`,
        inputType: node.type,
        parentPath: getParentPath(node.path),
        depth,
        renameTarget: node,
      });
    } else {
      rows.push({
        kind: 'node',
        key: `node:${node.path}`,
        node,
        depth,
        viewState,
      });
    }

    if (!viewState.isFolder) {
      return;
    }

    const hasInlineNewChild =
      inlineInput?.newFolderParent === node.path ||
      inlineInput?.newFileParent === node.path;

    if (!viewState.isExpanded && !hasInlineNewChild) {
      return;
    }

    const childDepth = depth + 1;
    const isEmptyLazyFolder =
      viewState.isLazyFolder && node.children.length === 0;

    if (!isEmptyLazyFolder) {
      if (viewState.hasChildren || hasInlineNewChild) {
        pushInlineNewRows(node.path, childDepth);
        for (const child of node.children) {
          walkNode(child, childDepth);
        }
        pushLoadMoreIfNeeded(node.path, childDepth, node.children.length);
      }
      return;
    }

    const pageInfo = directoryPages?.[node.path];
    const hasLoadMore = Boolean(pageInfo?.nextCursor);
    if (
      viewState.isLazyLoading ||
      viewState.lazyLoadError ||
      hasInlineNewChild ||
      hasLoadMore
    ) {
      pushInlineNewRows(node.path, childDepth);
      if (viewState.isLazyLoading || viewState.lazyLoadError) {
        rows.push({
          kind: 'lazy-state',
          key: `lazy-state:${node.path}`,
          folderPath: node.path,
          depth: childDepth,
          isLoading: viewState.isLazyLoading,
          error: viewState.isLazyLoading ? null : viewState.lazyLoadError,
        });
      } else if (hasLoadMore) {
        pushLoadMoreIfNeeded(node.path, childDepth, 0);
      }
    }
  };

  pushInlineNewRows('', initialDepth);
  for (const node of nodes) {
    walkNode(node, initialDepth);
  }
  pushLoadMoreIfNeeded('', initialDepth, nodes.length);

  return rows;
}

export function findProjectedRowIndexByPath(
  rows: readonly FileTreeProjectedRow[],
  path: string
): number {
  if (!path) {
    return -1;
  }
  for (let index = 0; index < rows.length; index += 1) {
    const row = rows[index]!;
    if (row.kind === 'node' && row.node.path === path) {
      return index;
    }
    if (row.kind === 'inline-input' && row.renameTarget?.path === path) {
      return index;
    }
  }
  return -1;
}

export function collectProjectedNodePaths(
  rows: readonly FileTreeProjectedRow[]
): string[] {
  const paths: string[] = [];
  for (const row of rows) {
    if (row.kind === 'node') {
      paths.push(row.node.path);
    } else if (row.kind === 'inline-input' && row.renameTarget) {
      paths.push(row.renameTarget.path);
    }
  }
  return paths;
}
