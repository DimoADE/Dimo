import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { fileTreeApi } from '../../../lib/api';
import {
  EMPTY_EXPANDED_FOLDERS,
  EMPTY_LAZY_LISTING,
  useFileTreeStore,
  type FileTreeRevealTarget,
} from '@/stores/useFileTreeStore';
import { EMPTY_DIRECTORIES, EMPTY_SET } from '../file-tree-constants';
import {
  buildTree,
  collectDirectChildFolderPaths,
  collectFileTreeExpandAllSeedPaths,
  completeFileTreeExpandAllPath,
  createFileTreeExpandAllSession,
  deriveFileTreeEntries,
  deriveFileTreeGitStatusMap,
  deriveFolderGitStatusMap,
  enqueueFileTreeExpandAllPaths,
  expandFileTreeFoldersForSelection,
  FILE_TREE_EXPAND_ALL_CONCURRENCY,
  getAreAllVisibleFileTreeFoldersExpanded,
  getFileTreeExpansionPaths,
  isFileTreeExpandAllSessionIdle,
  normalizeDirectoryChildrenResponse,
  pruneExpandedFileTreeFolders,
  replaceFileTreeDirectoryListing,
  takeNextFileTreeExpandAllPaths,
  toggleAllFileTreeFolders,
  toggleFileTreeFolder,
  type FileTreeExpandAllSession,
  type FileTreeLazyListing,
} from '../file-tree-utils';

export type LoadLazyDirectoryChildrenResult =
  | { status: 'skipped' }
  | { status: 'loaded'; directories: string[] }
  | { status: 'error'; message: string };

export interface UseFileTreeLazyLoadingOptions {
  workspacePath: string;
  files: string[];
  directories?: string[];
  gitStatusFiles?: { path: string; status: string }[];
  gitignoredFiles?: Set<string>;
  gitignoredDirectories?: Set<string>;
  refreshToken: number;
  lazyLoadAllDirectories: boolean;
  revealTarget: FileTreeRevealTarget | null;
  onRevealSelect: (path: string, nodeType: 'file' | 'folder') => void;
}

export function useFileTreeLazyLoading({
  workspacePath,
  files,
  directories,
  gitStatusFiles,
  gitignoredFiles,
  gitignoredDirectories,
  refreshToken,
  lazyLoadAllDirectories,
  revealTarget,
  onRevealSelect,
}: UseFileTreeLazyLoadingOptions) {
  const directoryEntries = directories ?? EMPTY_DIRECTORIES;
  const ignoredFileEntries = gitignoredFiles ?? EMPTY_SET;
  const ignoredDirectoryEntries = gitignoredDirectories ?? EMPTY_SET;

  const expandedFolders = useFileTreeStore(
    (state) =>
      state.expandedByRoot[workspacePath] ??
      (EMPTY_EXPANDED_FOLDERS as Set<string>)
  );
  const setExpandedFoldersForRoot = useFileTreeStore(
    (state) => state.setExpandedFolders
  );
  const setExpandedFolders = useCallback(
    (update: Set<string> | ((previous: Set<string>) => Set<string>)) => {
      setExpandedFoldersForRoot(workspacePath, update);
    },
    [setExpandedFoldersForRoot, workspacePath]
  );

  const lazyListing = useFileTreeStore(
    (state) => state.lazyListingByRoot[workspacePath] ?? EMPTY_LAZY_LISTING
  );
  const setLazyListingForRoot = useFileTreeStore(
    (state) => state.setLazyListing
  );
  const clearRevealTarget = useFileTreeStore(
    (state) => state.clearRevealTarget
  );
  const setLazyListing = useCallback(
    (
      update:
        | FileTreeLazyListing
        | ((previous: FileTreeLazyListing) => FileTreeLazyListing)
    ) => {
      setLazyListingForRoot(workspacePath, update);
    },
    [setLazyListingForRoot, workspacePath]
  );

  const [loadingLazyDirectories, setLoadingLazyDirectories] = useState<
    Set<string>
  >(new Set());
  const [lazyDirectoryLoadErrors, setLazyDirectoryLoadErrors] = useState<
    Map<string, string>
  >(new Map());
  const [isExpandingAll, setIsExpandingAll] = useState(false);

  const loadedLazyDirectoriesRef = useRef<Set<string>>(new Set());
  const loadingLazyDirectoriesRef = useRef<Set<string>>(new Set());
  const inflightLazyDirectoryLoadsRef = useRef(
    new Map<string, Promise<LoadLazyDirectoryChildrenResult>>()
  );
  const lazyLoadGenerationRef = useRef(new Map<string, number>());
  const folderPathsRef = useRef<Set<string>>(new Set());
  const expandAllGenerationRef = useRef(0);
  const expandAllSessionRef = useRef<FileTreeExpandAllSession | null>(null);
  const previousRefreshTokenRef = useRef(refreshToken);
  const lastHandledRevealRequestIdRef = useRef<number | null>(null);

  const {
    mergedFiles,
    mergedDirectories,
    mergedGitignoredFiles,
    mergedGitignoredDirectories,
    effectiveLazyLoadableDirectories,
  } = useMemo(
    () =>
      deriveFileTreeEntries({
        files,
        directories: directoryEntries,
        ignoredFiles: ignoredFileEntries,
        ignoredDirectories: ignoredDirectoryEntries,
        lazyFiles: lazyListing.files,
        lazyDirectories: lazyListing.directories,
        lazyGitignoredFiles: lazyListing.gitignoredFiles,
        lazyGitignoredDirectories: lazyListing.gitignoredDirectories,
        lazyLoadableDirectories: lazyListing.loadableDirectories,
        lazyLoadAllDirectories,
      }),
    [
      directoryEntries,
      files,
      ignoredDirectoryEntries,
      ignoredFileEntries,
      lazyListing,
      lazyLoadAllDirectories,
    ]
  );

  const gitStatusMap = useMemo(
    () => deriveFileTreeGitStatusMap(gitStatusFiles),
    [gitStatusFiles]
  );

  const { nodes, folderPaths } = useMemo(
    () =>
      buildTree(
        mergedFiles,
        mergedDirectories,
        effectiveLazyLoadableDirectories
      ),
    [effectiveLazyLoadableDirectories, mergedDirectories, mergedFiles]
  );

  const folderGitStatusMap = useMemo(() => {
    if (gitStatusMap.size === 0) {
      return new Map<string, string>();
    }
    return deriveFolderGitStatusMap(nodes, gitStatusMap);
  }, [nodes, gitStatusMap]);

  const visibleFolderPaths = folderPaths;
  folderPathsRef.current = folderPaths;
  const hasFolders = visibleFolderPaths.size > 0;
  const allVisibleExpanded = getAreAllVisibleFileTreeFoldersExpanded(
    visibleFolderPaths,
    expandedFolders
  );
  const showCollapseAll = isExpandingAll || allVisibleExpanded;

  useEffect(() => {
    setExpandedFolders((prev) =>
      pruneExpandedFileTreeFolders(
        prev,
        folderPaths,
        lazyListing.loadedDirectories
      )
    );
  }, [folderPaths, lazyListing.loadedDirectories, setExpandedFolders]);

  useEffect(() => {
    loadedLazyDirectoriesRef.current = new Set(lazyListing.loadedDirectories);
  }, [lazyListing.loadedDirectories]);

  useEffect(() => {
    loadingLazyDirectoriesRef.current = loadingLazyDirectories;
  }, [loadingLazyDirectories]);

  // Reset lazy loading and expand-all state when workspace changes
  useEffect(() => {
    setLoadingLazyDirectories(new Set());
    setLazyDirectoryLoadErrors(new Map());
    loadedLazyDirectoriesRef.current = new Set();
    loadingLazyDirectoriesRef.current = new Set();
    inflightLazyDirectoryLoadsRef.current = new Map();
    lazyLoadGenerationRef.current = new Map();
    lastHandledRevealRequestIdRef.current = null;
    expandAllGenerationRef.current += 1;
    expandAllSessionRef.current = null;
    setIsExpandingAll(false);
    return () => {
      expandAllGenerationRef.current += 1;
      expandAllSessionRef.current = null;
    };
  }, [workspacePath]);

  const loadLazyDirectoryChildren = useCallback(
    async (
      path: string,
      options?: { force?: boolean }
    ): Promise<LoadLazyDirectoryChildrenResult> => {
      if (!options?.force) {
        const inflight = inflightLazyDirectoryLoadsRef.current.get(path);
        if (inflight) {
          return inflight;
        }
        if (loadedLazyDirectoriesRef.current.has(path)) {
          return { status: 'skipped' };
        }
      }

      const generation = (lazyLoadGenerationRef.current.get(path) ?? 0) + 1;
      lazyLoadGenerationRef.current.set(path, generation);

      const run = (async (): Promise<LoadLazyDirectoryChildrenResult> => {
        if (options?.force) {
          const nextLoaded = new Set(loadedLazyDirectoriesRef.current);
          nextLoaded.delete(path);
          loadedLazyDirectoriesRef.current = nextLoaded;
        }

        const nextLoading = new Set(loadingLazyDirectoriesRef.current);
        nextLoading.add(path);
        loadingLazyDirectoriesRef.current = nextLoading;
        setLoadingLazyDirectories(nextLoading);

        setLazyDirectoryLoadErrors((prev) => {
          if (!prev.has(path)) {
            return prev;
          }
          const next = new Map(prev);
          next.delete(path);
          return next;
        });

        try {
          const response = normalizeDirectoryChildrenResponse(
            await fileTreeApi.listDirectoryChildren(workspacePath, path)
          );
          if (lazyLoadGenerationRef.current.get(path) !== generation) {
            return { status: 'skipped' };
          }
          setLazyListing((current) => {
            const next = replaceFileTreeDirectoryListing({
              parentPath: path,
              listing: response,
              current,
            });
            loadedLazyDirectoriesRef.current = new Set(next.loadedDirectories);
            return next;
          });
          return { status: 'loaded', directories: response.directories };
        } catch (error) {
          if (lazyLoadGenerationRef.current.get(path) !== generation) {
            return { status: 'skipped' };
          }
          const message =
            error instanceof Error ? error.message : String(error);
          setLazyDirectoryLoadErrors((prev) => {
            const next = new Map(prev);
            next.set(path, message);
            return next;
          });
          return { status: 'error', message };
        } finally {
          if (lazyLoadGenerationRef.current.get(path) === generation) {
            const nextLoading = new Set(loadingLazyDirectoriesRef.current);
            nextLoading.delete(path);
            loadingLazyDirectoriesRef.current = nextLoading;
            setLoadingLazyDirectories(nextLoading);
          }
        }
      })();

      inflightLazyDirectoryLoadsRef.current.set(path, run);
      try {
        return await run;
      } finally {
        if (inflightLazyDirectoryLoadsRef.current.get(path) === run) {
          inflightLazyDirectoryLoadsRef.current.delete(path);
        }
      }
    },
    [setLazyListing, workspacePath]
  );

  useEffect(() => {
    const expanded = useFileTreeStore.getState().expandedByRoot[workspacePath];
    expanded?.forEach((path) => {
      void loadLazyDirectoryChildren(path);
    });
  }, [loadLazyDirectoryChildren, workspacePath]);

  useEffect(() => {
    if (previousRefreshTokenRef.current === refreshToken) {
      return;
    }
    previousRefreshTokenRef.current = refreshToken;

    const expandedDirectoriesToRefresh = Array.from(expandedFolders).filter(
      Boolean
    );

    setLazyListing((current) => {
      const nextLoaded = new Set(
        Array.from(current.loadedDirectories).filter((path) =>
          expandedFolders.has(path)
        )
      );
      loadedLazyDirectoriesRef.current = nextLoaded;
      return {
        ...current,
        loadedDirectories: nextLoaded,
      };
    });

    expandedDirectoriesToRefresh.forEach((path) => {
      void loadLazyDirectoryChildren(path, { force: true });
    });
  }, [
    expandedFolders,
    loadLazyDirectoryChildren,
    refreshToken,
    setLazyListing,
  ]);

  useEffect(() => {
    if (!revealTarget) {
      return;
    }
    if (lastHandledRevealRequestIdRef.current === revealTarget.requestId) {
      return;
    }
    lastHandledRevealRequestIdRef.current = revealTarget.requestId;

    setExpandedFolders((prev) =>
      expandFileTreeFoldersForSelection(
        prev,
        revealTarget.path,
        revealTarget.nodeType
      )
    );
    onRevealSelect(revealTarget.path, revealTarget.nodeType);

    for (const expansionPath of getFileTreeExpansionPaths(
      revealTarget.path,
      revealTarget.nodeType
    )) {
      void loadLazyDirectoryChildren(expansionPath);
    }

    clearRevealTarget(revealTarget.requestId);
  }, [
    clearRevealTarget,
    loadLazyDirectoryChildren,
    onRevealSelect,
    revealTarget,
    setExpandedFolders,
  ]);

  const stopExpandAll = useCallback(() => {
    expandAllGenerationRef.current += 1;
    expandAllSessionRef.current = null;
    setIsExpandingAll(false);
  }, []);

  const expandFolderPath = useCallback(
    (path: string) => {
      setExpandedFolders((prev) => {
        if (prev.has(path)) {
          return prev;
        }
        const next = new Set(prev);
        next.add(path);
        return next;
      });
    },
    [setExpandedFolders]
  );

  const childFoldersOf = useCallback((path: string) => {
    return collectDirectChildFolderPaths(path, folderPathsRef.current);
  }, []);

  const pumpExpandAll = useCallback(() => {
    const session = expandAllSessionRef.current;
    if (!session) {
      return;
    }
    const generation = session.generation;
    const batch = takeNextFileTreeExpandAllPaths(
      session,
      FILE_TREE_EXPAND_ALL_CONCURRENCY
    );
    if (batch.length === 0) {
      if (isFileTreeExpandAllSessionIdle(session)) {
        expandAllSessionRef.current = null;
        setIsExpandingAll(false);
      }
      return;
    }

    for (const path of batch) {
      void (async () => {
        let childDirectories: string[] = [];
        if (loadedLazyDirectoriesRef.current.has(path)) {
          expandFolderPath(path);
          childDirectories = childFoldersOf(path);
        } else {
          const result = await loadLazyDirectoryChildren(path);
          if (expandAllGenerationRef.current !== generation) {
            return;
          }
          if (result.status === 'loaded') {
            childDirectories = result.directories;
          } else if (result.status === 'skipped') {
            childDirectories = childFoldersOf(path);
          }
          expandFolderPath(path);
        }

        if (expandAllGenerationRef.current !== generation) {
          return;
        }
        const currentSession = expandAllSessionRef.current;
        if (!currentSession || currentSession.generation !== generation) {
          return;
        }
        completeFileTreeExpandAllPath(currentSession, path, childDirectories);
        pumpExpandAll();
      })();
    }
  }, [childFoldersOf, expandFolderPath, loadLazyDirectoryChildren]);

  const retryLazyDirectory = useCallback(
    (path: string) => {
      void (async () => {
        const result = await loadLazyDirectoryChildren(path, { force: true });
        const session = expandAllSessionRef.current;
        if (
          !session ||
          result.status !== 'loaded' ||
          expandAllGenerationRef.current !== session.generation
        ) {
          return;
        }
        enqueueFileTreeExpandAllPaths(session, result.directories);
        pumpExpandAll();
      })();
    },
    [loadLazyDirectoryChildren, pumpExpandAll]
  );

  const toggleAllFolders = useCallback(() => {
    if (!hasFolders) {
      return;
    }
    if (showCollapseAll) {
      stopExpandAll();
      setExpandedFolders((prev) =>
        toggleAllFileTreeFolders({
          expandedFolders: prev,
          visibleFolderPaths,
          allVisibleExpanded: true,
        })
      );
      return;
    }

    const generation = expandAllGenerationRef.current + 1;
    expandAllGenerationRef.current = generation;
    const session = createFileTreeExpandAllSession(
      generation,
      collectFileTreeExpandAllSeedPaths(folderPaths)
    );
    expandAllSessionRef.current = session;
    setIsExpandingAll(true);
    pumpExpandAll();
  }, [
    folderPaths,
    hasFolders,
    pumpExpandAll,
    setExpandedFolders,
    showCollapseAll,
    stopExpandAll,
    visibleFolderPaths,
  ]);

  const toggleFolder = useCallback(
    (path: string) => {
      setExpandedFolders((prev) => toggleFileTreeFolder(prev, path));
    },
    [setExpandedFolders]
  );

  return {
    expandedFolders,
    setExpandedFolders,
    setLazyListing,
    loadingLazyDirectories,
    lazyDirectoryLoadErrors,
    mergedFiles,
    mergedDirectories,
    mergedGitignoredFiles,
    mergedGitignoredDirectories,
    gitStatusMap,
    folderGitStatusMap,
    nodes,
    hasFolders,
    showCollapseAll,
    loadLazyDirectoryChildren,
    retryLazyDirectory,
    toggleAllFolders,
    toggleFolder,
  };
}
