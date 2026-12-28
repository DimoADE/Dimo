import { create } from 'zustand';
import {
  emptyFileTreeLazyListing,
  type FileTreeLazyListing,
} from '@/components/file-tree/file-tree-utils';

export type FileTreeNodeType = 'file' | 'folder';

export interface FileTreeRevealTarget {
  path: string;
  nodeType: FileTreeNodeType;
  requestId: number;
}

export type FileTreeExpandedUpdater =
  | Set<string>
  | ((previous: Set<string>) => Set<string>);

export type FileTreeLazyListingUpdater =
  | FileTreeLazyListing
  | ((previous: FileTreeLazyListing) => FileTreeLazyListing);

export const EMPTY_EXPANDED_FOLDERS: ReadonlySet<string> = new Set<string>();
export const EMPTY_LAZY_LISTING = emptyFileTreeLazyListing();

interface FileTreeState {
  /** Root path currently being browsed */
  rootPath: string | null;
  /** Currently selected file path (for editor) */
  selectedFilePath: string | null;
  /** Expanded directory paths keyed by workspace root */
  expandedByRoot: Record<string, Set<string>>;
  /** Lazy directory listings keyed by workspace root */
  lazyListingByRoot: Record<string, FileTreeLazyListing>;
  /** File path currently open in diff view */
  diffFilePath: string | null;
  /** Pending request to reveal a path inside the file tree */
  revealTarget: FileTreeRevealTarget | null;
  /** UI preferences */
  compactFolders: boolean;
  showHiddenFiles: boolean;
  autoReveal: boolean;

  /** Actions */
  setRootPath: (path: string | null) => void;
  setSelectedFilePath: (path: string | null) => void;
  expandedFoldersFor: (rootPath: string) => Set<string>;
  setExpandedFolders: (
    rootPath: string,
    update: FileTreeExpandedUpdater
  ) => void;
  lazyListingFor: (rootPath: string) => FileTreeLazyListing;
  setLazyListing: (
    rootPath: string,
    update: FileTreeLazyListingUpdater
  ) => void;
  toggleDir: (path: string) => void;
  expandDir: (path: string) => void;
  collapseDir: (path: string) => void;
  setDiffFilePath: (path: string | null) => void;
  revealInTree: (path: string, nodeType: FileTreeNodeType) => void;
  clearRevealTarget: (requestId?: number) => void;
  setCompactFolders: (value: boolean) => void;
  toggleCompactFolders: () => void;
  setShowHiddenFiles: (value: boolean) => void;
  toggleShowHiddenFiles: () => void;
  setAutoReveal: (value: boolean) => void;
  toggleAutoReveal: () => void;
}

let nextRevealRequestId = 1;
const MAX_CACHED_FILE_TREE_ROOTS = 8;
const FILE_TREE_PREFS_STORAGE_KEY = 'dimo:file-tree-preferences';

interface PersistedFileTreePreferences {
  compactFolders: boolean;
  showHiddenFiles: boolean;
  autoReveal: boolean;
}

const DEFAULT_FILE_TREE_PREFERENCES: PersistedFileTreePreferences = {
  compactFolders: true,
  showHiddenFiles: true,
  autoReveal: true,
};

function readStoredFileTreePreferences(): PersistedFileTreePreferences {
  if (typeof window === 'undefined' || !window.localStorage) {
    return DEFAULT_FILE_TREE_PREFERENCES;
  }
  try {
    const raw = window.localStorage.getItem(FILE_TREE_PREFS_STORAGE_KEY);
    if (!raw) {
      return DEFAULT_FILE_TREE_PREFERENCES;
    }
    const parsed = JSON.parse(raw) as Partial<PersistedFileTreePreferences>;
    return {
      compactFolders:
        typeof parsed.compactFolders === 'boolean'
          ? parsed.compactFolders
          : DEFAULT_FILE_TREE_PREFERENCES.compactFolders,
      showHiddenFiles:
        typeof parsed.showHiddenFiles === 'boolean'
          ? parsed.showHiddenFiles
          : DEFAULT_FILE_TREE_PREFERENCES.showHiddenFiles,
      autoReveal:
        typeof parsed.autoReveal === 'boolean'
          ? parsed.autoReveal
          : DEFAULT_FILE_TREE_PREFERENCES.autoReveal,
    };
  } catch {
    return DEFAULT_FILE_TREE_PREFERENCES;
  }
}

function writeStoredFileTreePreferences(
  prefs: PersistedFileTreePreferences
): void {
  if (typeof window === 'undefined' || !window.localStorage) {
    return;
  }
  try {
    window.localStorage.setItem(
      FILE_TREE_PREFS_STORAGE_KEY,
      JSON.stringify(prefs)
    );
  } catch {
    // Ignore storage quota or restricted environment errors.
  }
}

const initialFileTreePreferences = readStoredFileTreePreferences();

function setBoundedRootRecord<T>(
  record: Record<string, T>,
  rootPath: string,
  value: T
): Record<string, T> {
  const next: Record<string, T> = {};
  for (const key of Object.keys(record)) {
    if (key !== rootPath) {
      next[key] = record[key];
    }
  }
  next[rootPath] = value;
  const keys = Object.keys(next);
  if (keys.length > MAX_CACHED_FILE_TREE_ROOTS) {
    const overflow = keys.length - MAX_CACHED_FILE_TREE_ROOTS;
    for (let i = 0; i < overflow; i += 1) {
      delete next[keys[i]];
    }
  }
  return next;
}

function updateExpandedForRoot(
  expandedByRoot: Record<string, Set<string>>,
  rootPath: string,
  update: FileTreeExpandedUpdater
): Record<string, Set<string>> {
  const previous =
    expandedByRoot[rootPath] ?? (EMPTY_EXPANDED_FOLDERS as Set<string>);
  const next = typeof update === 'function' ? update(previous) : update;
  if (next === previous) {
    return expandedByRoot;
  }
  return setBoundedRootRecord(expandedByRoot, rootPath, next);
}

export const useFileTreeStore = create<FileTreeState>()((set, get) => ({
  rootPath: null,
  selectedFilePath: null,
  expandedByRoot: {},
  lazyListingByRoot: {},
  diffFilePath: null,
  revealTarget: null,
  compactFolders: initialFileTreePreferences.compactFolders,
  showHiddenFiles: initialFileTreePreferences.showHiddenFiles,
  autoReveal: initialFileTreePreferences.autoReveal,

  setRootPath: (path) => set({ rootPath: path }),

  setSelectedFilePath: (path) => set({ selectedFilePath: path }),

  expandedFoldersFor: (rootPath) =>
    get().expandedByRoot[rootPath] ?? (EMPTY_EXPANDED_FOLDERS as Set<string>),

  setExpandedFolders: (rootPath, update) =>
    set((state) => {
      const expandedByRoot = updateExpandedForRoot(
        state.expandedByRoot,
        rootPath,
        update
      );
      if (expandedByRoot === state.expandedByRoot) {
        return state;
      }
      return { expandedByRoot };
    }),

  lazyListingFor: (rootPath) =>
    get().lazyListingByRoot[rootPath] ?? EMPTY_LAZY_LISTING,

  setLazyListing: (rootPath, update) =>
    set((state) => {
      const previous = state.lazyListingByRoot[rootPath] ?? EMPTY_LAZY_LISTING;
      const next = typeof update === 'function' ? update(previous) : update;
      if (next === previous) {
        return state;
      }
      return {
        lazyListingByRoot: setBoundedRootRecord(
          state.lazyListingByRoot,
          rootPath,
          next
        ),
      };
    }),

  toggleDir: (path) =>
    set((state) => {
      if (!state.rootPath) {
        return state;
      }
      return {
        expandedByRoot: updateExpandedForRoot(
          state.expandedByRoot,
          state.rootPath,
          (previous) => {
            const next = new Set(previous);
            if (next.has(path)) {
              next.delete(path);
            } else {
              next.add(path);
            }
            return next;
          }
        ),
      };
    }),

  expandDir: (path) =>
    set((state) => {
      if (!state.rootPath) {
        return state;
      }
      return {
        expandedByRoot: updateExpandedForRoot(
          state.expandedByRoot,
          state.rootPath,
          (previous) => {
            if (previous.has(path)) {
              return previous;
            }
            const next = new Set(previous);
            next.add(path);
            return next;
          }
        ),
      };
    }),

  collapseDir: (path) =>
    set((state) => {
      if (!state.rootPath) {
        return state;
      }
      return {
        expandedByRoot: updateExpandedForRoot(
          state.expandedByRoot,
          state.rootPath,
          (previous) => {
            if (!previous.has(path)) {
              return previous;
            }
            const next = new Set(previous);
            next.delete(path);
            return next;
          }
        ),
      };
    }),

  setDiffFilePath: (path) => set({ diffFilePath: path }),

  revealInTree: (path, nodeType) =>
    set({
      revealTarget: {
        path,
        nodeType,
        requestId: nextRevealRequestId++,
      },
      selectedFilePath: nodeType === 'file' ? path : null,
    }),

  clearRevealTarget: (requestId) =>
    set((state) => {
      if (!state.revealTarget) {
        return state;
      }
      if (
        requestId !== undefined &&
        state.revealTarget.requestId !== requestId
      ) {
        return state;
      }
      return { revealTarget: null };
    }),

  setCompactFolders: (value) =>
    set((state) => {
      if (state.compactFolders === value) {
        return state;
      }
      writeStoredFileTreePreferences({
        compactFolders: value,
        showHiddenFiles: state.showHiddenFiles,
        autoReveal: state.autoReveal,
      });
      return { compactFolders: value };
    }),

  toggleCompactFolders: () => {
    get().setCompactFolders(!get().compactFolders);
  },

  setShowHiddenFiles: (value) =>
    set((state) => {
      if (state.showHiddenFiles === value) {
        return state;
      }
      writeStoredFileTreePreferences({
        compactFolders: state.compactFolders,
        showHiddenFiles: value,
        autoReveal: state.autoReveal,
      });
      return { showHiddenFiles: value };
    }),

  toggleShowHiddenFiles: () => {
    get().setShowHiddenFiles(!get().showHiddenFiles);
  },

  setAutoReveal: (value) =>
    set((state) => {
      if (state.autoReveal === value) {
        return state;
      }
      writeStoredFileTreePreferences({
        compactFolders: state.compactFolders,
        showHiddenFiles: state.showHiddenFiles,
        autoReveal: value,
      });
      return { autoReveal: value };
    }),

  toggleAutoReveal: () => {
    get().setAutoReveal(!get().autoReveal);
  },
}));
