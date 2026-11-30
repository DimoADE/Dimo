import { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Folder, Search } from 'lucide-react';
import type { BotHomeFileEntry } from 'shared/types';

import { EmptyState } from '@/components/ui/empty-state';
import { cn } from '@/lib/utils';

import {
  buildFileTree,
  type HomeFileTreeNode,
  normalizeRelativePath,
} from './homeFileMeta';
import { HomeFileTreeNodeRow } from './HomeFileTreeNodeRow';

export interface HomeFileTreeProps {
  entries: BotHomeFileEntry[];
  selectedPath: string | null;
  onSelectFile: (relativePath: string) => void;
  isLoading?: boolean;
  className?: string;
}

const DEFAULT_EXPANDED_DIRS = [
  'memory',
  'memory/topics',
  'skills',
  'automations',
  'artifacts',
  'collection',
];

function collectAncestorDirs(path: string | null): string[] {
  if (!path) return [];
  const normalized = normalizeRelativePath(path);
  const parts = normalized.split('/');
  const ancestors: string[] = [];
  for (let i = 1; i < parts.length; i += 1) {
    ancestors.push(parts.slice(0, i).join('/'));
  }
  return ancestors;
}

function filterTree(
  nodes: HomeFileTreeNode[],
  query: string
): HomeFileTreeNode[] {
  const lowered = query.trim().toLowerCase();
  if (!lowered) return nodes;

  const matched: HomeFileTreeNode[] = [];
  for (const node of nodes) {
    const filteredChildren = filterTree(node.children, lowered);
    const selfMatches =
      node.name.toLowerCase().includes(lowered) ||
      node.relativePath.toLowerCase().includes(lowered);

    if (selfMatches || filteredChildren.length > 0) {
      matched.push({
        ...node,
        children: selfMatches ? node.children : filteredChildren,
      });
    }
  }
  return matched;
}

export function HomeFileTree({
  entries,
  selectedPath,
  onSelectFile,
  isLoading = false,
  className,
}: HomeFileTreeProps) {
  const { t } = useTranslation('bots');
  const [filterQuery, setFilterQuery] = useState('');
  const [expandedDirs, setExpandedDirs] = useState<Set<string>>(
    () => new Set(DEFAULT_EXPANDED_DIRS)
  );

  useEffect(() => {
    const ancestors = collectAncestorDirs(selectedPath);
    if (ancestors.length === 0) return;
    setExpandedDirs((prev) => {
      const next = new Set(prev);
      let changed = false;
      for (const dir of ancestors) {
        if (!next.has(dir)) {
          next.add(dir);
          changed = true;
        }
      }
      return changed ? next : prev;
    });
  }, [selectedPath]);

  const tree = useMemo(() => buildFileTree(entries), [entries]);
  const visibleTree = useMemo(
    () => filterTree(tree, filterQuery),
    [tree, filterQuery]
  );

  const handleToggleDir = (path: string) => {
    setExpandedDirs((prev) => {
      const next = new Set(prev);
      if (next.has(path)) {
        next.delete(path);
      } else {
        next.add(path);
      }
      return next;
    });
  };

  return (
    <div className={cn('flex h-full flex-col gap-2', className)}>
      <div className="flex h-8 items-center gap-1.5 rounded-md border border-[var(--border-subtle)] bg-[var(--surface-raised-control)] px-2.5 focus-within:ring-2 focus-within:ring-[var(--focus-ring)]">
        <Search
          className="size-3.5 shrink-0 text-muted-foreground"
          aria-hidden="true"
        />
        <input
          type="search"
          value={filterQuery}
          onChange={(event) => setFilterQuery(event.target.value)}
          placeholder={t('homeFiles.searchPlaceholder')}
          aria-label={t('homeFiles.tree.filterAria')}
          className="w-full border-0 bg-transparent text-xs text-foreground placeholder:text-muted-foreground focus:outline-none"
        />
      </div>

      <div
        role="tree"
        aria-label={t('homeFiles.tree.ariaLabel')}
        className="min-h-0 flex-1 overflow-y-auto pr-1"
      >
        {isLoading && entries.length === 0 ? (
          <div className="space-y-1.5 p-1">
            <div className="h-6 rounded-sm bg-[var(--surface-control)]" />
            <div className="h-6 rounded-sm bg-[var(--surface-control)]" />
            <div className="h-6 rounded-sm bg-[var(--surface-control)]" />
          </div>
        ) : visibleTree.length === 0 ? (
          <EmptyState
            size="compact"
            icon={<Folder />}
            title={
              filterQuery
                ? t('homeFiles.noMatchingFiles')
                : t('homeFiles.empty')
            }
            description={
              filterQuery
                ? t('homeFiles.tree.noMatchingHint')
                : t('homeFiles.tree.emptyHint')
            }
          />
        ) : (
          <div className="space-y-0.5">
            {visibleTree.map((node) => (
              <HomeFileTreeNodeRow
                key={node.relativePath}
                node={node}
                depth={0}
                selectedPath={selectedPath}
                expandedDirs={expandedDirs}
                forceExpand={filterQuery.trim().length > 0}
                onToggleDir={handleToggleDir}
                onSelectFile={onSelectFile}
              />
            ))}
          </div>
        )}
      </div>
    </div>
  );
}
