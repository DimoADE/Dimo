import { useState } from 'react';
import {
  ChevronRight,
  ChevronDown,
  Folder,
  FolderGit2,
  File,
} from 'lucide-react';

export interface DiffFile {
  id: string;
  path: string;
  repoId?: string | null;
  repoLabel?: string | null;
  badge: { label: string; color: string };
  additions: number | null | undefined;
  deletions: number | null | undefined;
}

interface TreeNode {
  key: string;
  name: string;
  fullPath: string;
  isRepoGroup?: boolean;
  repoId?: string | null;
  children: Record<string, TreeNode>;
  file?: DiffFile;
}

function buildTree(files: DiffFile[], groupByRepo: boolean): TreeNode {
  const root: TreeNode = {
    key: '__root__',
    name: '',
    fullPath: '',
    children: {},
  };
  const distinctRepoIds = new Set(
    files.map((file) => file.repoId).filter((id): id is string => Boolean(id))
  );
  const shouldGroupByRepo = groupByRepo || distinctRepoIds.size > 1;

  for (const file of files) {
    const normalizedPath = file.path.replace(/\\/g, '/');
    const parts = normalizedPath.split('/');
    let node = root;
    const repoPrefix =
      shouldGroupByRepo && file.repoId ? `repo:${file.repoId}` : '';

    if (shouldGroupByRepo && file.repoId) {
      if (!node.children[repoPrefix]) {
        node.children[repoPrefix] = {
          key: repoPrefix,
          name: file.repoLabel || file.repoId,
          fullPath: repoPrefix,
          isRepoGroup: true,
          repoId: file.repoId,
          children: {},
        };
      }
      node = node.children[repoPrefix];
    }

    for (let i = 0; i < parts.length; i++) {
      const part = parts[i];
      const isLeaf = i === parts.length - 1;
      const relativePath = parts.slice(0, i + 1).join('/');
      const childKey = isLeaf
        ? `file:${file.id}`
        : `${repoPrefix ? `${repoPrefix}/` : ''}dir:${relativePath}`;

      if (!node.children[childKey]) {
        node.children[childKey] = {
          key: childKey,
          name: part,
          fullPath: relativePath,
          repoId: file.repoId ?? null,
          children: {},
        };
      }
      node = node.children[childKey];
      if (isLeaf) {
        node.file = { ...file, path: normalizedPath };
      }
    }
  }
  return root;
}

function countFiles(node: TreeNode): number {
  if (node.file) return 1;
  return Object.values(node.children).reduce(
    (sum, child) => sum + countFiles(child),
    0
  );
}

interface TreeNodeViewProps {
  node: TreeNode;
  depth: number;
  onFileClick: (id: string, file: DiffFile) => void;
  activeFileId?: string | null;
}

function TreeNodeView({
  node,
  depth,
  onFileClick,
  activeFileId,
}: TreeNodeViewProps) {
  const [collapsed, setCollapsed] = useState(false);
  const children = Object.values(node.children);
  const isDir = !node.file && children.length > 0;
  const indent = depth * 14;

  if (node.file) {
    const hasStats = node.file.additions != null || node.file.deletions != null;
    const isActive = node.file.id === activeFileId;
    return (
      <button
        type="button"
        data-file-id={node.file.id}
        data-repo-id={node.file.repoId ?? undefined}
        onClick={() => onFileClick(node.file!.id, node.file!)}
        className={`group flex w-full min-w-0 items-center gap-1.5 rounded-md border px-2 py-[3px] text-left transition-colors ${
          isActive
            ? 'border-primary/40 bg-accent/60'
            : 'border-transparent hover:bg-accent/50'
        }`}
        style={{ paddingLeft: `${10 + indent}px` }}
      >
        <span
          className={`text-[10px] font-semibold w-4 text-center leading-none shrink-0 rounded-sm ${node.file.badge.color}`}
        >
          {node.file.badge.label}
        </span>
        <File className="h-3.5 w-3.5 shrink-0 text-muted-foreground/60" />
        <span className="min-w-0 flex-1 truncate font-mono text-xs text-foreground/90">
          {node.name}
        </span>
        {hasStats && (
          <span className="text-[10px] shrink-0 font-mono tabular-nums opacity-70 group-hover:opacity-100">
            {(node.file.additions ?? 0) > 0 && (
              <span className="text-[hsl(var(--success))]">
                +{node.file.additions}
              </span>
            )}
            {(node.file.deletions ?? 0) > 0 && (
              <span className="ml-0.5 text-destructive">
                -{node.file.deletions}
              </span>
            )}
          </span>
        )}
      </button>
    );
  }

  if (isDir) {
    const fileCount = countFiles(node);
    return (
      <div
        data-testid={
          node.isRepoGroup && node.repoId
            ? `diff-tree-repo-${node.repoId}`
            : undefined
        }
      >
        <button
          type="button"
          onClick={() => setCollapsed(!collapsed)}
          className="flex w-full min-w-0 items-center gap-1 rounded-md px-2 py-[3px] text-left transition-colors hover:bg-accent/30"
          style={{ paddingLeft: `${10 + indent}px` }}
        >
          {collapsed ? (
            <ChevronRight className="h-3 w-3 text-muted-foreground/60 shrink-0" />
          ) : (
            <ChevronDown className="h-3 w-3 text-muted-foreground/60 shrink-0" />
          )}
          {node.isRepoGroup ? (
            <FolderGit2 className="h-3.5 w-3.5 shrink-0 text-muted-foreground/70" />
          ) : (
            <Folder className="h-3.5 w-3.5 shrink-0 text-muted-foreground/50" />
          )}
          <span
            className={`min-w-0 flex-1 truncate text-xs ${
              node.isRepoGroup
                ? 'font-medium text-foreground/85'
                : 'text-muted-foreground'
            }`}
          >
            {node.name}
          </span>
          <span className="text-[10px] text-muted-foreground/60 shrink-0 tabular-nums">
            {fileCount}
          </span>
        </button>
        {!collapsed &&
          children.map((child) => (
            <TreeNodeView
              key={child.key}
              node={child}
              depth={depth + 1}
              onFileClick={onFileClick}
              activeFileId={activeFileId}
            />
          ))}
      </div>
    );
  }

  return null;
}

interface DiffFileTreeProps {
  files: DiffFile[];
  onFileClick: (id: string, file?: DiffFile) => void;
  activeFileId?: string | null;
  groupByRepo?: boolean;
}

export function DiffFileTree({
  files,
  onFileClick,
  activeFileId,
  groupByRepo = false,
}: DiffFileTreeProps) {
  const root = buildTree(files, groupByRepo);
  const children = Object.values(root.children);

  return (
    <div className="flex flex-col">
      {children.map((child) => (
        <TreeNodeView
          key={child.key}
          node={child}
          depth={0}
          onFileClick={onFileClick}
          activeFileId={activeFileId}
        />
      ))}
    </div>
  );
}
