import { useCallback, useMemo, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import {
  TreeList,
  type TreeListItemData,
} from '@astryxdesign/core/TreeList';
import {
  Brain,
  FileCode2,
  FileJson,
  FileText,
  Folder,
  FolderOpen,
  Lock,
  Plug,
  Sparkles,
} from 'lucide-react';
import type { BotHomeFileEntry } from 'shared/types';

import { EmptyState } from '@/components/ui/empty-state';
import { cn } from '@/lib/utils';

import {
  buildFileTree,
  getSpecialEntryMeta,
  type HomeFileTreeNode,
  isHostManagedFile,
  normalizeRelativePath,
} from './homeFileMeta';

export interface HomeFileTreeProps {
  entries: BotHomeFileEntry[];
  selectedPath: string | null;
  onSelectFile: (relativePath: string) => void;
  isLoading?: boolean;
  className?: string;
}

const DEFAULT_EXPANDED_DIRS = new Set([
  'memory',
  'memory/topics',
  'skills',
  'automations',
  'artifacts',
  'collection',
]);

function collectAncestorDirs(path: string | null): Set<string> {
  const ancestors = new Set<string>();
  if (!path) return ancestors;
  const normalized = normalizeRelativePath(path);
  const parts = normalized.split('/');
  for (let i = 1; i < parts.length; i += 1) {
    ancestors.add(parts.slice(0, i).join('/'));
  }
  return ancestors;
}

function renderEntryIcon(
  node: HomeFileTreeNode,
  isSelected: boolean,
  isEmptyDirOpen: boolean
): ReactNode {
  const isReadOnly = !node.isDir && isHostManagedFile(node.relativePath);
  const iconClass = cn(
    'size-3.5 shrink-0',
    isReadOnly
      ? 'text-[var(--status-warning-text)]'
      : isSelected
        ? 'text-foreground'
        : 'text-muted-foreground'
  );

  if (node.isDir) {
    if (node.children.length === 0) {
      return (
        <span
          className="inline-flex shrink-0 items-center"
          data-home-tree-dir-icon=""
          data-empty-dir-open={isEmptyDirOpen ? 'true' : 'false'}
        >
          {isEmptyDirOpen ? (
            <FolderOpen
              className={cn(iconClass, 'home-tree-folder-open text-foreground')}
              aria-hidden="true"
            />
          ) : (
            <Folder
              className={cn(iconClass, 'home-tree-folder-closed')}
              aria-hidden="true"
            />
          )}
        </span>
      );
    }

    return (
      <span
        className="inline-flex shrink-0 items-center"
        data-home-tree-dir-icon=""
      >
        <Folder
          className={cn(iconClass, 'home-tree-folder-closed')}
          aria-hidden="true"
        />
        <FolderOpen
          className={cn(iconClass, 'home-tree-folder-open hidden')}
          aria-hidden="true"
        />
      </span>
    );
  }

  if (isReadOnly) {
    return <Lock className={iconClass} aria-hidden="true" />;
  }
  if (node.relativePath === 'SOUL.md') {
    return <Sparkles className={iconClass} aria-hidden="true" />;
  }
  if (node.relativePath === 'MEMORY.md') {
    return <Brain className={iconClass} aria-hidden="true" />;
  }
  if (node.relativePath === 'connectors.json') {
    return <Plug className={iconClass} aria-hidden="true" />;
  }
  if (node.name.endsWith('.json')) {
    return <FileJson className={iconClass} aria-hidden="true" />;
  }
  if (node.name.endsWith('.md')) {
    return <FileText className={iconClass} aria-hidden="true" />;
  }
  return <FileCode2 className={iconClass} aria-hidden="true" />;
}

export function HomeFileTree({
  entries,
  selectedPath,
  onSelectFile,
  isLoading = false,
  className,
}: HomeFileTreeProps) {
  const { t } = useTranslation('bots');
  const [openEmptyDirs, setOpenEmptyDirs] = useState<Set<string>>(
    () => new Set()
  );

  const toggleEmptyDir = useCallback((relativePath: string) => {
    setOpenEmptyDirs((prev) => {
      const next = new Set(prev);
      if (next.has(relativePath)) {
        next.delete(relativePath);
      } else {
        next.add(relativePath);
      }
      return next;
    });
  }, []);

  const normalizedSelectedPath = selectedPath
    ? normalizeRelativePath(selectedPath)
    : null;
  const selectedAncestors = useMemo(
    () => collectAncestorDirs(normalizedSelectedPath),
    [normalizedSelectedPath]
  );

  const tree = useMemo(() => buildFileTree(entries), [entries]);

  const treeItems = useMemo<TreeListItemData[]>(() => {
    const toTreeListItems = (nodes: HomeFileTreeNode[]): TreeListItemData[] =>
      nodes.map((node) => {
        const isSelected =
          !node.isDir && normalizedSelectedPath === node.relativePath;
        const isEmptyDir = node.isDir && node.children.length === 0;
        const isEmptyDirOpen =
          isEmptyDir && openEmptyDirs.has(node.relativePath);
        const special = getSpecialEntryMeta(node.relativePath, node.isDir);
        const tooltip = special
          ? t(special.descriptionKey as never)
          : node.relativePath;

        return {
          id: node.relativePath,
          label: (
            <span
              className={cn(
                'block truncate font-mono text-xs leading-5',
                isSelected && 'font-medium'
              )}
              title={tooltip}
            >
              {node.name}
            </span>
          ),
          startContent: renderEntryIcon(node, isSelected, isEmptyDirOpen),
          isSelected,
          isExpanded:
            node.isDir &&
            (DEFAULT_EXPANDED_DIRS.has(node.relativePath) ||
              selectedAncestors.has(node.relativePath)),
          children:
            node.isDir && node.children.length > 0
              ? toTreeListItems(node.children)
              : undefined,
          onClick: isEmptyDir
            ? () => toggleEmptyDir(node.relativePath)
            : node.isDir
              ? undefined
              : () => onSelectFile(node.relativePath),
        };
      });

    return isLoading && entries.length === 0 ? [] : toTreeListItems(tree);
  }, [
    entries.length,
    isLoading,
    normalizedSelectedPath,
    onSelectFile,
    openEmptyDirs,
    selectedAncestors,
    t,
    toggleEmptyDir,
    tree,
  ]);

  const showLoadingSkeleton = isLoading && entries.length === 0;
  const showEmptyState = !showLoadingSkeleton && tree.length === 0;

  return (
    <div className={cn('flex h-full flex-col', className)}>
      <div className="min-h-0 flex-1 overflow-y-auto pr-0.5">
        <TreeList
          items={treeItems}
          density="compact"
          variant="lineGuides"
          header={
            <span className="sr-only">{t('homeFiles.tree.ariaLabel')}</span>
          }
          className={cn(
            '-ml-3 [&>div:first-child]:mb-0',
            '[&_.astryx-tree-list-chevron.expanded+span_.home-tree-folder-closed]:hidden',
            '[&_.astryx-tree-list-chevron.expanded+span_.home-tree-folder-open]:block'
          )}
          data-testid="home-file-tree-list"
        />

        {showLoadingSkeleton ? (
          <div className="space-y-1.5 p-1">
            <div className="h-6 rounded-sm bg-[var(--surface-control)]" />
            <div className="h-6 rounded-sm bg-[var(--surface-control)]" />
            <div className="h-6 rounded-sm bg-[var(--surface-control)]" />
          </div>
        ) : showEmptyState ? (
          <EmptyState
            size="compact"
            icon={<Folder />}
            title={t('homeFiles.empty')}
            description={t('homeFiles.tree.emptyHint')}
          />
        ) : null}
      </div>
    </div>
  );
}
