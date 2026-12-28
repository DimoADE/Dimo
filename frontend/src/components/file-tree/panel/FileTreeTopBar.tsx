import type { MouseEvent, PointerEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { MoreHorizontal, RefreshCw, SquareMinus } from 'lucide-react';
import { ShellNavPanelDragHandle } from '@/components/layout/ShellNavPanelDragHandle';
import { PANEL_IDS } from '@/stores/useLayoutStore';
import type { FileReferencePayload } from '@/utils/fileReferences';
import {
  WorkspaceFileSearchField,
  type WorkspaceTextSearchController,
} from '../WorkspaceFileSearch';
import type { FileTreeMenuAnchor } from './useFileTreeMenus';

export interface FileTreeTopBarProps {
  searchOpen: boolean;
  search: WorkspaceTextSearchController;
  searchFocusNonce: number;
  workspaceRootLabel: string;
  selectedNodePath: string | null;
  dropTargetPath: string | null;
  isLoading: boolean;
  hasFolders: boolean;
  showCollapseAll: boolean;
  moreMenuOpen: boolean;
  sparseCheckoutActive?: boolean;
  selectedCount?: number;
  onRefreshFiles?: () => void;
  onToggleAllFolders: () => void;
  onToggleMoreMenu: (anchor: FileTreeMenuAnchor) => void;
  onRootClick: () => void;
  onRootContextMenu: (event: MouseEvent<HTMLElement>) => void;
  onRootPointerDown: (
    payload: FileReferencePayload,
    event: PointerEvent
  ) => void;
}

export function FileTreeTopBar({
  searchOpen,
  search,
  searchFocusNonce,
  workspaceRootLabel,
  selectedNodePath,
  dropTargetPath,
  isLoading,
  hasFolders,
  showCollapseAll,
  moreMenuOpen,
  sparseCheckoutActive = false,
  selectedCount = 0,
  onRefreshFiles,
  onToggleAllFolders,
  onToggleMoreMenu,
  onRootClick,
  onRootContextMenu,
  onRootPointerDown,
}: FileTreeTopBarProps) {
  const { t } = useTranslation(['panels', 'common']);

  return (
    <div className="file-tree-top-zone">
      {searchOpen ? (
        <div
          className="file-tree-search-overlay"
          data-file-tree-search-overlay=""
        >
          <WorkspaceFileSearchField
            search={search}
            autoFocus
            focusNonce={searchFocusNonce}
          />
        </div>
      ) : (
        <div className="file-tree-root-row">
          <div className="file-tree-root-wrap">
            <button
              type="button"
              className={`file-tree-row is-folder is-root${selectedNodePath === '' ? ' is-selected' : ''}${dropTargetPath === '' ? ' is-drop-target' : ''}`}
              data-file-tree-drop-path=""
              aria-expanded="true"
              onClick={onRootClick}
              onContextMenu={onRootContextMenu}
              onPointerDown={(event) =>
                onRootPointerDown(
                  {
                    fileName: workspaceRootLabel,
                    relativePath: '',
                    kind: 'directory',
                  },
                  event
                )
              }
            >
              <span className="file-tree-name">{workspaceRootLabel}</span>
            </button>
            {sparseCheckoutActive ? (
              <span
                className="file-tree-root-badge"
                title={t('fileTreeMenu.sparseCheckoutBadge')}
              >
                {t('fileTreeMenu.sparseCheckoutBadge')}
              </span>
            ) : null}
            {selectedCount > 1 ? (
              <span
                className="file-tree-root-badge is-selection"
                aria-label={t('fileTreeMenu.selectedCount', {
                  count: selectedCount,
                })}
                title={t('fileTreeMenu.selectedCount', {
                  count: selectedCount,
                })}
              >
                {selectedCount}
              </span>
            ) : null}
          </div>
          <div className="file-tree-root-actions">
            <button
              type="button"
              className="ghost icon-button file-tree-root-action"
              onClick={() => onRefreshFiles?.()}
              disabled={!onRefreshFiles}
              aria-label={t('fileTreeMenu.refreshFileTree')}
              title={t('fileTreeMenu.refreshFileTree')}
            >
              <RefreshCw
                size={14}
                aria-hidden
                className={isLoading ? 'animate-spin' : undefined}
              />
            </button>
            <button
              type="button"
              className="ghost icon-button file-tree-root-action"
              onClick={onToggleAllFolders}
              disabled={!hasFolders}
              aria-label={
                showCollapseAll
                  ? t('fileTreeMenu.collapseAllFolders')
                  : t('fileTreeMenu.expandAllFolders')
              }
              title={
                showCollapseAll
                  ? t('fileTreeMenu.collapseAllFolders')
                  : t('fileTreeMenu.expandAllFolders')
              }
            >
              <SquareMinus size={14} aria-hidden />
            </button>
            <button
              type="button"
              className="ghost icon-button file-tree-root-action"
              onPointerDown={(event) => {
                event.stopPropagation();
              }}
              onClick={(event) => {
                event.stopPropagation();
                const rect = event.currentTarget.getBoundingClientRect();
                onToggleMoreMenu({
                  x: rect.left,
                  y: rect.bottom + 4,
                });
              }}
              aria-label={t('fileTreeMenu.moreActions')}
              title={t('fileTreeMenu.moreActions')}
              aria-haspopup="menu"
              aria-expanded={moreMenuOpen}
            >
              <MoreHorizontal size={14} aria-hidden />
            </button>
            <ShellNavPanelDragHandle
              panelId={PANEL_IDS.FILE_TREE}
              className="ghost icon-button file-tree-root-action"
            />
          </div>
        </div>
      )}
    </div>
  );
}
