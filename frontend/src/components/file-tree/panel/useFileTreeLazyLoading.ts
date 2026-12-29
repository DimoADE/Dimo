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
  appendFileTreeDirectoryPageListing,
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
  normalizeDirectoryChildrenPageResponse,
  pruneExpandedFileTreeFolders,
  replaceFileTreeDirectoryListing,
  takeNextFileTreeExpandAllPaths,
  toggleAllFileTreeFolders,
  toggleFileTreeFolder,
  type FileTreeDirectoryPageInfo,
  type FileTreeExpandAllSession,
  type FileTreeLazyListing,
} from '../file-tree-utils';

export const FILE_TREE_PAGE_LIMIT = 500;
export const FILE_TREE_REFRESH_CONCURRENCY = 4;

export type LoadLazyDirectoryChildrenResult =
  | { status: 'skipped' }
  | { status: 'loaded'; directories: string[] }
  | { status: 'error'; message: string };

export interface FileTreeChangedDirsSignal {
  id: number;
  dirs: readonly string[];
  truncated: boolean;
}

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
  changedDirsSignal?: FileTreeChangedDirsSignal | null;
  activeFilePath?: string | null;
  rootPageInfo?: FileTreeDirectoryPageInfo | null;
  onRefreshRoot?: () => void | Promise<void>;
  pageLimit?: number;
}

type ExtraRootListing = {
  files: string[];
  directories: string[];
  gitignoredFiles: string[];
  gitignoredDirectories: string[];
};

const EMPTY_EXTRA_ROOT_LISTING: ExtraRootListing = {
  files: [],
  directories: [],
  gitignoredFiles: [],
  gitignoredDirectories: [],
};

function normalizeRelativeDirPath(path: string): string {
  const normalized = path
    .replace(/\\/g, '/')
    .replace(/^\.\/+/, '')
    .replace(/^\/+/, '')
    .replace(/\/+$/, '');
  return normalized === '.' ? '' : normalized;
}

function normalizeActiveRelativeFilePath(
  workspacePath: string,
  activeFilePath: string | null | undefined
): string | null {
  if (!activeFilePath) {
    return null;
  }
  const trimmed = activeFilePath.trim();
  if (!trimmed) {
    return null;
  }

  const normalizedWorkspace = workspacePath
    .replace(/\\/g, '/')
    .replace(/\/+$/, '');
  const normalizedInput = trimmed.replace(/\\/g, '/');

  let candidate = normalizedInput;
  const isAbsoluteInput =
    /^[a-zA-Z]:\//.test(normalizedInput) ||
    normalizedInput.startsWith('/') ||
    normalizedInput.startsWith('//');

  if (isAbsoluteInput) {
    const lowerInput = normalizedInput.toLowerCase();
    const lowerWorkspace = normalizedWorkspace.toLowerCase();
    const workspacePrefix = `${lowerWorkspace}/`;
    if (lowerWorkspace && lowerInput.startsWith(workspacePrefix)) {
      candidate = normalizedInput.slice(normalizedWorkspace.length + 1);
    } else {
      return null;
    }
  }

  const cleaned = candidate
    .replace(/^\.\/+/, '')
    .replace(/^\/+/, '')
    .replace(/\/+$/, '');
  if (!cleaned) {
    return null;
  }
  const segments = cleaned.split('/').filter(Boolean);
  if (segments.length === 0 || segments.includes('..')) {
    return null;
  }
  return segments.join('/');
}

async function runWithConcurrencyLimit<T>(
  items: readonly T[],
  concurrency: number,
  worker: (item: T) => Promise<void>
): Promise<void> {
  if (items.length === 0) {
    return;
  }
  const workerCount = Math.max(1, Math.min(concurrency, items.length));
  let nextIndex = 0;

  const runWorker = async () => {
    while (nextIndex < items.length) {
      const currentIndex = nextIndex;
      nextIndex += 1;
      await worker(items[currentIndex]!);
    }
  };

  await Promise.all(Array.from({ length: workerCount }, () => runWorker()));
}

function rootPageInfoSignature(
  info: FileTreeDirectoryPageInfo | null | undefined
): string {
  if (!info) {
    return '';
  }
  return `${info.nextCursor ?? ''}|${info.totalCount ?? ''}|${info.truncated}`;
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
  changedDirsSignal = null,
  activeFilePath = null,
  rootPageInfo = null,
  onRefreshRoot,
  pageLimit,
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
  const compactFolders = useFileTreeStore((state) => state.compactFolders);
  const showHiddenFiles = useFileTreeStore((state) => state.showHiddenFiles);
  const autoReveal = useFileTreeStore((state) => state.autoReveal);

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
  const [loadingMoreDirectories, setLoadingMoreDirectories] = useState<
    Set<string>
  >(new Set());
  const [lazyDirectoryLoadErrors, setLazyDirectoryLoadErrors] = useState<
    Map<string, string>
  >(new Map());
  const [isExpandingAll, setIsExpandingAll] = useState(false);
  const [sparseCheckoutActive, setSparseCheckoutActive] = useState(false);
  const [extraRootListing, setExtraRootListing] = useState<ExtraRootListing>(
    EMPTY_EXTRA_ROOT_LISTING
  );

  const loadedLazyDirectoriesRef = useRef<Set<string>>(new Set());
  const loadingLazyDirectoriesRef = useRef<Set<string>>(new Set());
  const loadingMoreDirectoriesRef = useRef<Set<string>>(new Set());
  const inflightLazyDirectoryLoadsRef = useRef(
    new Map<string, Promise<LoadLazyDirectoryChildrenResult>>()
  );
  const lazyLoadGenerationRef = useRef(new Map<string, number>());
  const workspaceGenerationRef = useRef(0);
  const folderPathsRef = useRef<Set<string>>(new Set());
  const expandAllGenerationRef = useRef(0);
  const expandAllSessionRef = useRef<FileTreeExpandAllSession | null>(null);
  const previousRefreshTokenRef = useRef(refreshToken);
  const lastHandledRevealRequestIdRef = useRef<number | null>(null);
  const lastHandledChangedDirsIdRef = useRef<number | null>(
    changedDirsSignal?.id ?? null
  );
  const changedDirsSignalRef = useRef(changedDirsSignal);
  changedDirsSignalRef.current = changedDirsSignal;
  const lastAutoRevealedPathRef = useRef<string | null>(null);
  const onRefreshRootRef = useRef(onRefreshRoot);
  onRefreshRootRef.current = onRefreshRoot;
  const onRevealSelectRef = useRef(onRevealSelect);
  onRevealSelectRef.current = onRevealSelect;
  const rootPageInfoRef = useRef(rootPageInfo);
  rootPageInfoRef.current = rootPageInfo;
  const prevRootPageSignatureRef = useRef(rootPageInfoSignature(rootPageInfo));

  const effectiveRootFiles = useMemo(
    () =>
      extraRootListing.files.length > 0
        ? [...files, ...extraRootListing.files]
        : files,
    [extraRootListing.files, files]
  );

  const effectiveRootDirectories = useMemo(
    () =>
      extraRootListing.directories.length > 0
        ? [...directoryEntries, ...extraRootListing.directories]
        : directoryEntries,
    [directoryEntries, extraRootListing.directories]
  );

  const effectiveRootIgnoredFiles = useMemo(() => {
    if (extraRootListing.gitignoredFiles.length === 0) {
      return ignoredFileEntries;
    }
    const next = new Set(ignoredFileEntries);
    extraRootListing.gitignoredFiles.forEach((path) => next.add(path));
    return next;
  }, [extraRootListing.gitignoredFiles, ignoredFileEntries]);

  const effectiveRootIgnoredDirectories = useMemo(() => {
    if (extraRootListing.gitignoredDirectories.length === 0) {
      return ignoredDirectoryEntries;
    }
    const next = new Set(ignoredDirectoryEntries);
    extraRootListing.gitignoredDirectories.forEach((path) => next.add(path));
    return next;
  }, [extraRootListing.gitignoredDirectories, ignoredDirectoryEntries]);

  const {
    mergedFiles,
    mergedDirectories,
    mergedGitignoredFiles,
    mergedGitignoredDirectories,
    effectiveLazyLoadableDirectories,
  } = useMemo(
    () =>
      deriveFileTreeEntries({
        files: effectiveRootFiles,
        directories: effectiveRootDirectories,
        ignoredFiles: effectiveRootIgnoredFiles,
        ignoredDirectories: effectiveRootIgnoredDirectories,
        lazyFiles: lazyListing.files,
        lazyDirectories: lazyListing.directories,
        lazyGitignoredFiles: lazyListing.gitignoredFiles,
        lazyGitignoredDirectories: lazyListing.gitignoredDirectories,
        lazyLoadableDirectories: lazyListing.loadableDirectories,
        lazyLoadAllDirectories,
      }),
    [
      effectiveRootDirectories,
      effectiveRootFiles,
      effectiveRootIgnoredDirectories,
      effectiveRootIgnoredFiles,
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
        effectiveLazyLoadableDirectories,
        {
          compactFolders,
          showHiddenFiles,
        }
      ),
    [
      compactFolders,
      effectiveLazyLoadableDirectories,
      mergedDirectories,
      mergedFiles,
      showHiddenFiles,
    ]
  );

  const folderGitStatusMap = useMemo(() => {
    if (gitStatusMap.size === 0) {
      return new Map<string, string>();
    }
    return deriveFolderGitStatusMap(nodes, gitStatusMap);
  }, [nodes, gitStatusMap]);

  const directoryPages = useMemo<
    Record<string, FileTreeDirectoryPageInfo>
  >(() => {
    const lazyPages = lazyListing.directoryPages ?? {};
    if (!rootPageInfo || lazyPages[''] !== undefined) {
      return lazyPages;
    }
    return {
      ...lazyPages,
      '': rootPageInfo,
    };
  }, [lazyListing.directoryPages, rootPageInfo]);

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

  useEffect(() => {
    loadingMoreDirectoriesRef.current = loadingMoreDirectories;
  }, [loadingMoreDirectories]);

  // Clear stale root pagination overlay if rootPageInfo changes from an external root refresh
  useEffect(() => {
    const nextSignature = rootPageInfoSignature(rootPageInfo);
    if (prevRootPageSignatureRef.current === nextSignature) {
      return;
    }
    prevRootPageSignatureRef.current = nextSignature;
    setExtraRootListing(EMPTY_EXTRA_ROOT_LISTING);
    setLazyListing((current) => {
      if (!current.directoryPages || current.directoryPages[''] === undefined) {
        return current;
      }
      const nextPages = { ...current.directoryPages };
      delete nextPages[''];
      return {
        ...current,
        directoryPages: nextPages,
      };
    });
  }, [rootPageInfo, setLazyListing]);

  // Reset lazy loading and expand-all state when workspace changes
  useEffect(() => {
    workspaceGenerationRef.current += 1;
    setLoadingLazyDirectories(new Set());
    setLoadingMoreDirectories(new Set());
    setLazyDirectoryLoadErrors(new Map());
    setSparseCheckoutActive(false);
    setExtraRootListing(EMPTY_EXTRA_ROOT_LISTING);
    loadedLazyDirectoriesRef.current = new Set();
    loadingLazyDirectoriesRef.current = new Set();
    loadingMoreDirectoriesRef.current = new Set();
    inflightLazyDirectoryLoadsRef.current = new Map();
    lazyLoadGenerationRef.current = new Map();
    lastHandledRevealRequestIdRef.current = null;
    lastHandledChangedDirsIdRef.current =
      changedDirsSignalRef.current?.id ?? null;
    lastAutoRevealedPathRef.current = null;
    expandAllGenerationRef.current += 1;
    expandAllSessionRef.current = null;
    setIsExpandingAll(false);
    return () => {
      workspaceGenerationRef.current += 1;
      expandAllGenerationRef.current += 1;
      expandAllSessionRef.current = null;
    };
  }, [workspacePath]);

  const loadLazyDirectoryChildren = useCallback(
    async (
      path: string,
      options?: { force?: boolean; limit?: number }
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
      const workspaceGeneration = workspaceGenerationRef.current;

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
          const effectiveLimit = options?.limit ?? pageLimit;
          const rawResponse =
            effectiveLimit !== undefined
              ? await fileTreeApi.listDirectoryChildren(workspacePath, path, {
                  limit: effectiveLimit,
                })
              : await fileTreeApi.listDirectoryChildren(workspacePath, path);
          const response = normalizeDirectoryChildrenPageResponse(rawResponse);
          if (
            workspaceGenerationRef.current !== workspaceGeneration ||
            lazyLoadGenerationRef.current.get(path) !== generation
          ) {
            return { status: 'skipped' };
          }
          if (
            rawResponse &&
            typeof rawResponse === 'object' &&
            'sparse_checkout_active' in rawResponse &&
            rawResponse.sparse_checkout_active !== undefined
          ) {
            setSparseCheckoutActive(response.sparseCheckoutActive);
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
          if (
            workspaceGenerationRef.current !== workspaceGeneration ||
            lazyLoadGenerationRef.current.get(path) !== generation
          ) {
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
          if (
            workspaceGenerationRef.current === workspaceGeneration &&
            lazyLoadGenerationRef.current.get(path) === generation
          ) {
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
    [pageLimit, setLazyListing, workspacePath]
  );

  const loadMoreDirectory = useCallback(
    async (dirPath: string): Promise<void> => {
      if (loadingMoreDirectoriesRef.current.has(dirPath)) {
        return;
      }

      const currentLazyPages =
        useFileTreeStore.getState().lazyListingByRoot[workspacePath]
          ?.directoryPages;
      const pageInfo =
        dirPath === ''
          ? (currentLazyPages?.[''] ?? rootPageInfoRef.current ?? undefined)
          : currentLazyPages?.[dirPath];
      const cursor = pageInfo?.nextCursor ?? null;
      if (!cursor) {
        return;
      }

      const workspaceGeneration = workspaceGenerationRef.current;
      const dirGeneration = lazyLoadGenerationRef.current.get(dirPath) ?? 0;

      const nextLoadingMore = new Set(loadingMoreDirectoriesRef.current);
      nextLoadingMore.add(dirPath);
      loadingMoreDirectoriesRef.current = nextLoadingMore;
      setLoadingMoreDirectories(nextLoadingMore);

      try {
        const rawResponse = await fileTreeApi.listDirectoryChildren(
          workspacePath,
          dirPath,
          {
            cursor,
            limit: pageLimit ?? FILE_TREE_PAGE_LIMIT,
          }
        );
        if (
          workspaceGenerationRef.current !== workspaceGeneration ||
          (lazyLoadGenerationRef.current.get(dirPath) ?? 0) !== dirGeneration
        ) {
          return;
        }

        const response = normalizeDirectoryChildrenPageResponse(rawResponse);
        if (
          rawResponse &&
          typeof rawResponse === 'object' &&
          'sparse_checkout_active' in rawResponse &&
          rawResponse.sparse_checkout_active !== undefined
        ) {
          setSparseCheckoutActive(response.sparseCheckoutActive);
        }

        if (dirPath === '') {
          setExtraRootListing((prev) => ({
            files: Array.from(new Set([...prev.files, ...response.files])),
            directories: Array.from(
              new Set([...prev.directories, ...response.directories])
            ),
            gitignoredFiles: Array.from(
              new Set([...prev.gitignoredFiles, ...response.gitignoredFiles])
            ),
            gitignoredDirectories: Array.from(
              new Set([
                ...prev.gitignoredDirectories,
                ...response.gitignoredDirectories,
              ])
            ),
          }));
        }

        setLazyListing((current) => {
          const next = appendFileTreeDirectoryPageListing({
            parentPath: dirPath,
            listing: response,
            current,
          });
          loadedLazyDirectoriesRef.current = new Set(next.loadedDirectories);
          return next;
        });
      } catch (error) {
        if (
          workspaceGenerationRef.current !== workspaceGeneration ||
          (lazyLoadGenerationRef.current.get(dirPath) ?? 0) !== dirGeneration
        ) {
          return;
        }
        const message = error instanceof Error ? error.message : String(error);
        setLazyDirectoryLoadErrors((prev) => {
          const next = new Map(prev);
          next.set(dirPath, message);
          return next;
        });
      } finally {
        if (workspaceGenerationRef.current === workspaceGeneration) {
          const nextLoadingMore = new Set(loadingMoreDirectoriesRef.current);
          nextLoadingMore.delete(dirPath);
          loadingMoreDirectoriesRef.current = nextLoadingMore;
          setLoadingMoreDirectories(nextLoadingMore);
        }
      }
    },
    [pageLimit, setLazyListing, workspacePath]
  );

  const refreshExpandedDirectories = useCallback(
    async (targets: readonly string[]): Promise<void> => {
      const uniqueTargets = Array.from(
        new Set(
          targets.map((dir) => normalizeRelativeDirPath(dir)).filter(Boolean)
        )
      );
      if (uniqueTargets.length === 0) {
        return;
      }

      const workspaceGeneration = workspaceGenerationRef.current;
      await runWithConcurrencyLimit(
        uniqueTargets,
        FILE_TREE_REFRESH_CONCURRENCY,
        async (dir) => {
          if (workspaceGenerationRef.current !== workspaceGeneration) {
            return;
          }
          await loadLazyDirectoryChildren(dir, { force: true });
        }
      );
    },
    [loadLazyDirectoryChildren]
  );

  useEffect(() => {
    const expanded = useFileTreeStore.getState().expandedByRoot[workspacePath];
    if (!expanded || expanded.size === 0) {
      return;
    }
    const workspaceGeneration = workspaceGenerationRef.current;
    const targets = Array.from(expanded).filter(Boolean);
    void runWithConcurrencyLimit(
      targets,
      FILE_TREE_REFRESH_CONCURRENCY,
      async (path) => {
        if (workspaceGenerationRef.current !== workspaceGeneration) {
          return;
        }
        await loadLazyDirectoryChildren(path);
      }
    );
  }, [loadLazyDirectoryChildren, workspacePath]);

  useEffect(() => {
    if (previousRefreshTokenRef.current === refreshToken) {
      return;
    }
    previousRefreshTokenRef.current = refreshToken;

    const currentExpanded =
      useFileTreeStore.getState().expandedByRoot[workspacePath] ??
      (EMPTY_EXPANDED_FOLDERS as Set<string>);
    const expandedDirectoriesToRefresh =
      Array.from(currentExpanded).filter(Boolean);

    setExtraRootListing(EMPTY_EXTRA_ROOT_LISTING);
    setLazyListing((current) => {
      const nextLoaded = new Set(
        Array.from(current.loadedDirectories).filter((path) =>
          currentExpanded.has(path)
        )
      );
      loadedLazyDirectoriesRef.current = nextLoaded;
      const nextPages = current.directoryPages
        ? { ...current.directoryPages }
        : {};
      delete nextPages[''];
      return {
        ...current,
        loadedDirectories: nextLoaded,
        directoryPages: nextPages,
      };
    });

    void refreshExpandedDirectories(expandedDirectoriesToRefresh);
  }, [refreshExpandedDirectories, refreshToken, setLazyListing, workspacePath]);

  // Incremental watcher refresh on changedDirsSignal
  useEffect(() => {
    if (!changedDirsSignal) {
      return;
    }
    if (lastHandledChangedDirsIdRef.current === changedDirsSignal.id) {
      return;
    }
    lastHandledChangedDirsIdRef.current = changedDirsSignal.id;

    const currentExpanded =
      useFileTreeStore.getState().expandedByRoot[workspacePath] ??
      (EMPTY_EXPANDED_FOLDERS as Set<string>);

    if (changedDirsSignal.truncated) {
      const expandedDirectoriesToRefresh =
        Array.from(currentExpanded).filter(Boolean);

      setExtraRootListing(EMPTY_EXTRA_ROOT_LISTING);
      setLazyListing((current) => {
        const nextLoaded = new Set(
          Array.from(current.loadedDirectories).filter((path) =>
            currentExpanded.has(path)
          )
        );
        loadedLazyDirectoriesRef.current = nextLoaded;
        const nextPages = current.directoryPages
          ? { ...current.directoryPages }
          : {};
        delete nextPages[''];
        return {
          ...current,
          loadedDirectories: nextLoaded,
          directoryPages: nextPages,
        };
      });

      void onRefreshRootRef.current?.();
      void refreshExpandedDirectories(expandedDirectoriesToRefresh);
      return;
    }

    const normalizedDirs = Array.from(
      new Set(
        changedDirsSignal.dirs.map((dir) => normalizeRelativeDirPath(dir))
      )
    );
    const shouldRefreshRoot = normalizedDirs.includes('');
    const nonRootChangedDirs = normalizedDirs.filter(Boolean);
    const matchedExpandedDirs = nonRootChangedDirs.filter((dir) =>
      currentExpanded.has(dir)
    );
    const collapsedChangedDirs = new Set(
      nonRootChangedDirs.filter((dir) => !currentExpanded.has(dir))
    );

    if (shouldRefreshRoot) {
      setExtraRootListing(EMPTY_EXTRA_ROOT_LISTING);
    }

    if (shouldRefreshRoot || collapsedChangedDirs.size > 0) {
      setLazyListing((current) => {
        let changed = false;
        const nextLoaded = new Set(current.loadedDirectories);
        collapsedChangedDirs.forEach((dir) => {
          if (nextLoaded.delete(dir)) {
            changed = true;
          }
        });
        let nextPages = current.directoryPages;
        if (shouldRefreshRoot && nextPages && nextPages[''] !== undefined) {
          nextPages = { ...nextPages };
          delete nextPages[''];
          changed = true;
        }
        if (!changed) {
          return current;
        }
        loadedLazyDirectoriesRef.current = nextLoaded;
        return {
          ...current,
          loadedDirectories: nextLoaded,
          ...(nextPages !== undefined ? { directoryPages: nextPages } : {}),
        };
      });
    }

    if (shouldRefreshRoot) {
      void onRefreshRootRef.current?.();
    }

    if (matchedExpandedDirs.length > 0) {
      void refreshExpandedDirectories(matchedExpandedDirs);
    }
  }, [
    changedDirsSignal,
    refreshExpandedDirectories,
    setLazyListing,
    workspacePath,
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
    onRevealSelectRef.current(revealTarget.path, revealTarget.nodeType);

    const workspaceGeneration = workspaceGenerationRef.current;
    const expansionPaths = getFileTreeExpansionPaths(
      revealTarget.path,
      revealTarget.nodeType
    );
    void runWithConcurrencyLimit(
      expansionPaths,
      FILE_TREE_REFRESH_CONCURRENCY,
      async (expansionPath) => {
        if (workspaceGenerationRef.current !== workspaceGeneration) {
          return;
        }
        await loadLazyDirectoryChildren(expansionPath);
      }
    );

    clearRevealTarget(revealTarget.requestId);
  }, [
    clearRevealTarget,
    loadLazyDirectoryChildren,
    revealTarget,
    setExpandedFolders,
  ]);

  // Auto-reveal active file path when autoReveal preference is enabled
  useEffect(() => {
    const normalizedPath = normalizeActiveRelativeFilePath(
      workspacePath,
      activeFilePath
    );
    if (!normalizedPath) {
      lastAutoRevealedPathRef.current = null;
      return;
    }
    if (!autoReveal) {
      return;
    }
    if (lastAutoRevealedPathRef.current === normalizedPath) {
      return;
    }
    lastAutoRevealedPathRef.current = normalizedPath;

    setExpandedFolders((prev) =>
      expandFileTreeFoldersForSelection(prev, normalizedPath, 'file')
    );
    onRevealSelectRef.current(normalizedPath, 'file');

    const ancestorPaths = getFileTreeExpansionPaths(normalizedPath, 'file');
    const unloadedAncestors = ancestorPaths.filter(
      (ancestor) => !loadedLazyDirectoriesRef.current.has(ancestor)
    );
    if (unloadedAncestors.length > 0) {
      const workspaceGeneration = workspaceGenerationRef.current;
      void runWithConcurrencyLimit(
        unloadedAncestors,
        FILE_TREE_REFRESH_CONCURRENCY,
        async (ancestor) => {
          if (workspaceGenerationRef.current !== workspaceGeneration) {
            return;
          }
          await loadLazyDirectoryChildren(ancestor);
        }
      );
    }
  }, [
    activeFilePath,
    autoReveal,
    loadLazyDirectoryChildren,
    setExpandedFolders,
    workspacePath,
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

  const collapseFolderSubtree = useCallback(
    (folderPath: string) => {
      if (!folderPath) {
        return;
      }
      const prefix = `${folderPath}/`;
      setExpandedFolders((prev) => {
        let changed = false;
        const next = new Set<string>();
        prev.forEach((path) => {
          if (path === folderPath || path.startsWith(prefix)) {
            changed = true;
            return;
          }
          next.add(path);
        });
        return changed ? next : prev;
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
    loadingMoreDirectories,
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
    compactFolders,
    showHiddenFiles,
    autoReveal,
    sparseCheckoutActive,
    directoryPages,
    loadLazyDirectoryChildren,
    loadMoreDirectory,
    refreshExpandedDirectories,
    retryLazyDirectory,
    toggleAllFolders,
    toggleFolder,
    expandFolderPath,
    collapseFolderSubtree,
  };
}
