import { useTranslation } from 'react-i18next';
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
        return <Wrench className="size-3.5 shrink-0" aria-hidden="true" />;
      case 'automations':
        return <Clock className="size-3.5 shrink-0" aria-hidden="true" />;
      case 'artifacts':
        return <Archive className="size-3.5 shrink-0" aria-hidden="true" />;
      case 'collection':
        return <BookOpen className="size-3.5 shrink-0" aria-hidden="true" />;
      case 'memory':
        return <Brain className="size-3.5 shrink-0" aria-hidden="true" />;
      default:
        return isExpanded ? (
          <FolderOpen className="size-3.5 shrink-0" aria-hidden="true" />
        ) : (
          <Folder className="size-3.5 shrink-0" aria-hidden="true" />
        );
    }
  }

  if (isHostManagedFile(node.relativePath)) {
    return <Lock className="size-3.5 shrink-0" aria-hidden="true" />;
  }
  if (node.relativePath === 'SOUL.md') {
    return <Sparkles className="size-3.5 shrink-0" aria-hidden="true" />;
  }
  if (node.relativePath === 'MEMORY.md') {
    return <Brain className="size-3.5 shrink-0" aria-hidden="true" />;
  }
  if (node.relativePath === 'connectors.json') {
    return <Plug className="size-3.5 shrink-0" aria-hidden="true" />;
  }
  if (node.name.endsWith('.json')) {
    return <FileJson className="size-3.5 shrink-0" aria-hidden="true" />;
  }
  if (node.name.endsWith('.md')) {
    return <FileText className="size-3.5 shrink-0" aria-hidden="true" />;
  }
  return <FileCode2 className="size-3.5 shrink-0" aria-hidden="true" />;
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
  const { t } = useTranslation('bots');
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
        title={
          special ? t(special.descriptionKey as never) : node.relativePath
        }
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
              <ChevronDown className="size-3" aria-hidden="true" />
            ) : (
              <ChevronRight className="size-3" aria-hidden="true" />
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

        <span className="min-w-0 flex-1 truncate font-mono text-xs">
          {node.name}
          {node.isDir ? '/' : ''}
        </span>

        {special ? (
          <span
            className={cn(
              'shrink-0 text-2xs leading-none',
              isSelected
                ? 'opacity-85'
                : special.tone === 'readonly'
                  ? 'text-[var(--status-warning-text)]'
                  : 'text-muted-foreground'
            )}
          >
            {t(special.badgeKey as never)}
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
