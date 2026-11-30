import {
  Archive,
  BookOpen,
  Brain,
  ChevronDown,
  ChevronRight,
  Clock,
  FileCode2,
  FileJson,
  FileText,
  Folder,
  FolderOpen,
  Lock,
  Plug,
  Sparkles,
  Wrench,
} from 'lucide-react';

import { cn } from '@/lib/utils';

import {
  getSpecialEntryMeta,
  type HomeFileTreeNode,
  isHostManagedFile,
  normalizeRelativePath,
} from './homeFileMeta';

function renderEntryIcon(node: HomeFileTreeNode, isExpanded: boolean) {
  if (node.isDir) {
    switch (node.relativePath) {
      case 'skills':
        return <Wrench className="size-3.5 shrink-0" />;
      case 'automations':
        return <Clock className="size-3.5 shrink-0" />;
      case 'artifacts':
        return <Archive className="size-3.5 shrink-0" />;
      case 'collection':
        return <BookOpen className="size-3.5 shrink-0" />;
      case 'memory':
        return <Brain className="size-3.5 shrink-0" />;
      default:
        return isExpanded ? (
          <FolderOpen className="size-3.5 shrink-0" />
        ) : (
          <Folder className="size-3.5 shrink-0" />
        );
    }
  }

  if (isHostManagedFile(node.relativePath)) {
    return <Lock className="size-3.5 shrink-0" />;
  }
  if (node.relativePath === 'SOUL.md') {
    return <Sparkles className="size-3.5 shrink-0" />;
  }
  if (node.relativePath === 'MEMORY.md') {
    return <Brain className="size-3.5 shrink-0" />;
  }
  if (node.relativePath === 'connectors.json') {
    return <Plug className="size-3.5 shrink-0" />;
  }
  if (node.name.endsWith('.json')) {
    return <FileJson className="size-3.5 shrink-0" />;
  }
  if (node.name.endsWith('.md')) {
    return <FileText className="size-3.5 shrink-0" />;
  }
  return <FileCode2 className="size-3.5 shrink-0" />;
}

export interface HomeFileTreeNodeRowProps {
  node: HomeFileTreeNode;
  depth: number;
  selectedPath: string | null;
  expandedDirs: Set<string>;
  forceExpand: boolean;
  onToggleDir: (path: string) => void;
  onSelectFile: (path: string) => void;
}

export function HomeFileTreeNodeRow({
  node,
  depth,
  selectedPath,
  expandedDirs,
  forceExpand,
  onToggleDir,
  onSelectFile,
}: HomeFileTreeNodeRowProps) {
  const isExpanded = forceExpand || expandedDirs.has(node.relativePath);
  const isSelected =
    !node.isDir &&
    selectedPath != null &&
    normalizeRelativePath(selectedPath) === node.relativePath;
  const special = getSpecialEntryMeta(node.relativePath, node.isDir);
  const isReadonly = !node.isDir && isHostManagedFile(node.relativePath);

  const handleClick = () => {
    if (node.isDir) {
      onToggleDir(node.relativePath);
    } else {
      onSelectFile(node.relativePath);
    }
  };

  return (
    <div
      role="treeitem"
      aria-selected={isSelected}
      aria-expanded={node.isDir ? isExpanded : undefined}
    >
      <button
        type="button"
        onClick={handleClick}
        title={special?.description ?? node.relativePath}
        data-path={node.relativePath}
        className={cn(
          'group flex h-7 w-full items-center gap-1.5 rounded-sm px-2 text-left text-xs transition-colors',
          'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)]',
          isSelected
            ? 'bg-primary font-medium text-[var(--primary-control-foreground)]'
            : 'text-foreground hover:bg-[var(--surface-control-hover)]'
        )}
        style={{ paddingLeft: `${depth * 14 + 8}px` }}
      >
        <span className="flex size-3.5 shrink-0 items-center justify-center opacity-70">
          {node.isDir ? (
            isExpanded ? (
              <ChevronDown className="size-3" />
            ) : (
              <ChevronRight className="size-3" />
            )
          ) : null}
        </span>

        <span
          className={cn(
            'shrink-0',
            isSelected
              ? 'text-[var(--primary-control-foreground)]'
              : isReadonly
                ? 'text-[var(--status-warning-text)]'
                : special?.highlight
                  ? 'text-foreground'
                  : 'text-muted-foreground'
          )}
        >
          {renderEntryIcon(node, isExpanded)}
        </span>

        <span className="min-w-0 flex-1 truncate font-mono text-[12px]">
          {node.name}
          {node.isDir ? '/' : ''}
        </span>

        {special ? (
          <span
            className={cn(
              'shrink-0 rounded-full px-1.5 py-0.5 text-[10px] font-medium leading-none',
              isSelected
                ? 'bg-[var(--primary-control-foreground)]/15 text-[var(--primary-control-foreground)]'
                : special.tone === 'readonly'
                  ? 'bg-[hsl(var(--warning)/0.14)] text-[var(--status-warning-text)]'
                  : 'bg-[var(--surface-control)] text-muted-foreground'
            )}
          >
            {special.badge}
          </span>
        ) : null}
      </button>

      {node.isDir && isExpanded && node.children.length > 0 ? (
        <div role="group">
          {node.children.map((child) => (
            <HomeFileTreeNodeRow
              key={child.relativePath}
              node={child}
              depth={depth + 1}
              selectedPath={selectedPath}
              expandedDirs={expandedDirs}
              forceExpand={forceExpand}
              onToggleDir={onToggleDir}
              onSelectFile={onSelectFile}
            />
          ))}
        </div>
      ) : null}
    </div>
  );
}
