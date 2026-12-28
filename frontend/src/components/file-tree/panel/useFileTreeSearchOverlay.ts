import { useCallback, useEffect, useState } from 'react';
import {
  acknowledgeFileTreeSearch,
  subscribeFileTreeSearch,
} from '../fileTreeSearchRequest';
import {
  useWorkspaceTextSearch,
  type WorkspaceSearchMode,
} from '../WorkspaceFileSearch';

export interface OpenFileSearchOptions {
  scopeFolder?: string | null;
  initialQuery?: string;
}

export function useFileTreeSearchOverlay(
  workspacePath: string,
  mergedFiles: string[]
) {
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchFocusNonce, setSearchFocusNonce] = useState(0);
  const search = useWorkspaceTextSearch(workspacePath || null, mergedFiles);
  const setSearchQuery = search.setQuery;
  const setSearchMode = search.setMode;
  const setScopeFolder = search.setScopeFolder;
  const setIncludePattern = search.setIncludePattern;
  const setExcludePattern = search.setExcludePattern;

  const closeFileSearch = useCallback(() => {
    setSearchOpen(false);
    setSearchQuery('');
    setScopeFolder(null);
    setIncludePattern('');
    setExcludePattern('');
  }, [setExcludePattern, setIncludePattern, setScopeFolder, setSearchQuery]);

  const openFileSearch = useCallback(
    (mode: WorkspaceSearchMode, options?: OpenFileSearchOptions) => {
      setSearchMode(mode);
      if (options && 'scopeFolder' in options) {
        setScopeFolder(options.scopeFolder ?? null);
      } else {
        setScopeFolder(null);
      }
      if (options?.initialQuery !== undefined) {
        setSearchQuery(options.initialQuery);
      }
      setSearchOpen(true);
      setSearchFocusNonce((value) => value + 1);
    },
    [setScopeFolder, setSearchMode, setSearchQuery]
  );

  useEffect(() => {
    return subscribeFileTreeSearch(() => {
      openFileSearch('content');
      acknowledgeFileTreeSearch();
    });
  }, [openFileSearch]);

  useEffect(() => {
    if (!searchOpen) return;

    const onPointerDown = (event: PointerEvent) => {
      const target = event.target;
      const element =
        target instanceof Element
          ? target
          : target instanceof Node
            ? target.parentElement
            : null;
      if (!element) return;
      if (element.closest('[data-file-tree-search-overlay]')) return;
      if (element.closest('[data-file-tree-search-result]')) return;
      if (element.closest('[data-file-tree-search-chrome]')) return;
      if (element.closest('.product-context-menu')) return;
      if (element.closest('.file-tree-row')) return;
      if (element.closest('[popover]')) return;
      if (element.closest('.astryx-typeahead-dropdown')) return;
      closeFileSearch();
    };

    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      event.preventDefault();
      closeFileSearch();
    };

    document.addEventListener('pointerdown', onPointerDown);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [closeFileSearch, searchOpen]);

  return {
    searchOpen,
    searchFocusNonce,
    search,
    openFileSearch,
    closeFileSearch,
  };
}
