import { describe, expect, it, vi } from 'vitest';
import {
  appendFileTreeDirectoryPageListing,
  buildTree,
  compareFileTreeNames,
  emptyFileTreeLazyListing,
  normalizeDirectoryChildrenPageResponse,
  replaceFileTreeDirectoryListing,
} from '../file-tree-utils';
import {
  collectProjectedNodePaths,
  findProjectedRowIndexByPath,
  projectFileTreeRows,
} from './fileTreeProjection';
import {
  createEmptyFileTreeSelection,
  preserveSelectionForContextMenu,
  pruneFileTreeSelection,
  selectNodeRange,
  selectSingleNode,
  toggleNodeSelection,
} from './fileTreeSelection';
import { createFileTreeUndoManager } from './fileTreeUndoRedo';
import {
  resolveFileTreeKeyIntent,
  type FileTreeKeyIntentInput,
} from './fileTreeKeyboard';

describe('compareFileTreeNames & buildTree enhancements', () => {
  it('sorts names using natural numeric ordering with deterministic case tie-breaking', () => {
    const unsorted = ['file10.ts', 'file2.ts', 'file1.ts', 'File2.ts'];
    const sorted = [...unsorted].sort(compareFileTreeNames);

    expect(sorted).toEqual(['file1.ts', 'File2.ts', 'file2.ts', 'file10.ts']);
  });

  it('uses natural numeric sorting inside buildTree', () => {
    const { nodes } = buildTree(
      ['step10.md', 'step2.md', 'step1.md'],
      ['dir10', 'dir2', 'dir1'],
      new Set()
    );

    expect(nodes.map((node) => node.name)).toEqual([
      'dir1',
      'dir2',
      'dir10',
      'step1.md',
      'step2.md',
      'step10.md',
    ]);
  });

  it('populates compactSegments only when compactFolders collapses a chain', () => {
    const { nodes } = buildTree(
      ['com/example/app/Main.java', 'docs/readme.md'],
      ['com', 'com/example', 'com/example/app', 'docs'],
      new Set()
    );

    const compactNode = nodes.find((node) => node.path === 'com/example/app');
    expect(compactNode?.name).toBe('com.example.app');
    expect(compactNode?.compactSegments).toEqual([
      { name: 'com', path: 'com' },
      { name: 'example', path: 'com/example' },
      { name: 'app', path: 'com/example/app' },
    ]);

    const nonCompactNode = nodes.find((node) => node.path === 'docs');
    expect(nonCompactNode?.name).toBe('docs');
    expect(nonCompactNode?.compactSegments).toBeUndefined();
  });

  it('disables folder collapsing when compactFolders is false', () => {
    const { nodes, folderPaths } = buildTree(
      ['com/example/app/Main.java'],
      ['com', 'com/example', 'com/example/app'],
      new Set(),
      { compactFolders: false }
    );

    expect(nodes).toHaveLength(1);
    expect(nodes[0]?.name).toBe('com');
    expect(nodes[0]?.path).toBe('com');
    expect(nodes[0]?.compactSegments).toBeUndefined();
    expect(nodes[0]?.children[0]?.name).toBe('example');
    expect(nodes[0]?.children[0]?.children[0]?.name).toBe('app');
    expect(Array.from(folderPaths).sort()).toEqual([
      'com',
      'com/example',
      'com/example/app',
    ]);
  });

  it('filters dotfiles and dot-directories when showHiddenFiles is false', () => {
    const { nodes } = buildTree(
      [
        '.env',
        '.github/workflows/ci.yml',
        'src/.hidden.ts',
        'src/app.test.ts',
        'README.md',
      ],
      ['.github', '.github/workflows', 'src'],
      new Set(),
      { showHiddenFiles: false }
    );

    expect(nodes.map((node) => node.path)).toEqual(['src', 'README.md']);
    expect(nodes[0]?.children.map((child) => child.path)).toEqual([
      'src/app.test.ts',
    ]);
  });
});

describe('pagination & lazy directory listings', () => {
  it('normalizes directory children page responses including pagination fields', () => {
    expect(
      normalizeDirectoryChildrenPageResponse({
        files: ['src/a.ts'],
        directories: ['src/sub'],
        gitignored_files: ['src/dist.js'],
        gitignored_directories: ['src/cache'],
        truncated: true,
        next_cursor: 'cursor-2',
        total_count: 120,
        sparse_checkout_active: true,
      })
    ).toEqual({
      files: ['src/a.ts'],
      directories: ['src/sub'],
      gitignoredFiles: ['src/dist.js'],
      gitignoredDirectories: ['src/cache'],
      truncated: true,
      nextCursor: 'cursor-2',
      totalCount: 120,
      sparseCheckoutActive: true,
    });

    expect(
      normalizeDirectoryChildrenPageResponse({
        files: [],
        directories: [],
        next_cursor: '',
        total_count: -5,
      })
    ).toEqual({
      files: [],
      directories: [],
      gitignoredFiles: [],
      gitignoredDirectories: [],
      truncated: false,
      nextCursor: null,
      totalCount: null,
      sparseCheckoutActive: false,
    });
  });

  it('updates and prunes directoryPages in replaceFileTreeDirectoryListing', () => {
    const initial = emptyFileTreeLazyListing();
    expect(initial.directoryPages).toEqual({});

    const first = replaceFileTreeDirectoryListing({
      parentPath: 'src',
      listing: {
        files: ['src/a.ts'],
        directories: ['src/old'],
        gitignoredFiles: [],
        gitignoredDirectories: [],
        truncated: true,
        nextCursor: 'cur-1',
        totalCount: 50,
      },
      current: initial,
    });

    const withNestedPage = replaceFileTreeDirectoryListing({
      parentPath: 'src/old',
      listing: {
        files: ['src/old/x.ts'],
        directories: [],
        gitignoredFiles: [],
        gitignoredDirectories: [],
        truncated: true,
        nextCursor: 'nested-cur',
        totalCount: 10,
      },
      current: first,
    });

    expect(withNestedPage.directoryPages?.['src']).toEqual({
      nextCursor: 'cur-1',
      totalCount: 50,
      truncated: true,
    });
    expect(withNestedPage.directoryPages?.['src/old']).toEqual({
      nextCursor: 'nested-cur',
      totalCount: 10,
      truncated: true,
    });

    const replaced = replaceFileTreeDirectoryListing({
      parentPath: 'src',
      listing: {
        files: ['src/b.ts'],
        directories: [],
        gitignoredFiles: [],
        gitignoredDirectories: [],
        truncated: false,
        nextCursor: null,
        totalCount: 1,
      },
      current: withNestedPage,
    });

    expect(replaced.directoryPages?.['src/old']).toBeUndefined();
    expect(replaced.directoryPages?.['src']).toEqual({
      nextCursor: null,
      totalCount: 1,
      truncated: false,
    });
  });

  it('appends paginated children without dropping previously loaded entries', () => {
    const page1 = replaceFileTreeDirectoryListing({
      parentPath: 'big',
      listing: {
        files: ['big/file1.ts'],
        directories: ['big/dir1'],
        gitignoredFiles: ['big/ignored1.log'],
        gitignoredDirectories: [],
        truncated: true,
        nextCursor: 'page-2',
        totalCount: 4,
      },
      current: emptyFileTreeLazyListing(),
    });

    const page2 = appendFileTreeDirectoryPageListing({
      parentPath: 'big',
      listing: {
        files: ['big/file2.ts'],
        directories: ['big/dir2'],
        gitignoredFiles: [],
        gitignoredDirectories: ['big/dir2'],
        truncated: false,
        nextCursor: null,
      },
      current: page1,
    });

    expect(Array.from(page2.files).sort()).toEqual([
      'big/file1.ts',
      'big/file2.ts',
    ]);
    expect(Array.from(page2.directories).sort()).toEqual([
      'big/dir1',
      'big/dir2',
    ]);
    expect(Array.from(page2.gitignoredFiles)).toEqual(['big/ignored1.log']);
    expect(Array.from(page2.gitignoredDirectories)).toEqual(['big/dir2']);
    expect(page2.directoryPages?.['big']).toEqual({
      nextCursor: null,
      totalCount: 4,
      truncated: false,
    });
  });
});

describe('projectFileTreeRows', () => {
  const baseProjectionInput = () => {
    const { nodes } = buildTree(
      ['src/index.ts', 'src/utils.ts', 'README.md'],
      ['src', 'lazy-dir'],
      new Set(['lazy-dir'])
    );
    return {
      nodes,
      expandedFolders: new Set<string>(),
      loadingLazyDirectories: new Set<string>(),
      lazyDirectoryLoadErrors: new Map<string, string>(),
      folderGitStatusMap: new Map<string, string>(),
      gitStatusMap: new Map<string, string>(),
      mergedGitignoredDirectories: new Set<string>(),
      mergedGitignoredFiles: new Set<string>(),
      selectedNodePath: null as string | null,
      dropTargetPath: null as string | null,
    };
  };

  it('projects only collapsed top-level rows when folders are collapsed', () => {
    const rows = projectFileTreeRows(baseProjectionInput());

    expect(rows.map((row) => row.key)).toEqual([
      'node:lazy-dir',
      'node:src',
      'node:README.md',
    ]);
    expect(rows.every((row) => row.depth === 1)).toBe(true);
    expect(findProjectedRowIndexByPath(rows, 'src')).toBe(1);
    expect(findProjectedRowIndexByPath(rows, 'src/index.ts')).toBe(-1);
    expect(findProjectedRowIndexByPath(rows, '')).toBe(-1);
  });

  it('projects expanded children, inline inputs, rename replacement, lazy state, and load-more rows', () => {
    const base = baseProjectionInput();
    const srcNode = base.nodes.find((node) => node.path === 'src')!;
    const indexNode = srcNode.children.find(
      (node) => node.path === 'src/index.ts'
    )!;

    const rows = projectFileTreeRows({
      ...base,
      expandedFolders: new Set(['src', 'lazy-dir']),
      loadingLazyDirectories: new Set(['lazy-dir']),
      selectedNodePath: 'src/utils.ts',
      selectedPaths: new Set(['src/utils.ts', 'README.md']),
      inlineInput: {
        newFolderParent: '',
        newFileParent: 'src',
        renameTarget: indexNode,
      },
      directoryPages: {
        src: { nextCursor: 'cursor-src', totalCount: 12, truncated: true },
        '': { nextCursor: 'cursor-root', totalCount: null, truncated: true },
      },
      loadingMoreDirectories: new Set(['src']),
    });

    expect(
      rows.map((row) => ({ kind: row.kind, key: row.key, depth: row.depth }))
    ).toEqual([
      { kind: 'inline-input', key: 'inline-input:folder:', depth: 1 },
      { kind: 'node', key: 'node:lazy-dir', depth: 1 },
      { kind: 'lazy-state', key: 'lazy-state:lazy-dir', depth: 2 },
      { kind: 'node', key: 'node:src', depth: 1 },
      { kind: 'inline-input', key: 'inline-input:file:src', depth: 2 },
      { kind: 'inline-input', key: 'inline-rename:src/index.ts', depth: 2 },
      { kind: 'node', key: 'node:src/utils.ts', depth: 2 },
      { kind: 'load-more', key: 'load-more:src', depth: 2 },
      { kind: 'node', key: 'node:README.md', depth: 1 },
      { kind: 'load-more', key: 'load-more:', depth: 1 },
    ]);

    const lazyStateRow = rows[2];
    expect(lazyStateRow).toEqual({
      kind: 'lazy-state',
      key: 'lazy-state:lazy-dir',
      folderPath: 'lazy-dir',
      depth: 2,
      isLoading: true,
      error: null,
    });

    const srcLoadMoreRow = rows[7];
    expect(srcLoadMoreRow).toEqual({
      kind: 'load-more',
      key: 'load-more:src',
      folderPath: 'src',
      depth: 2,
      remainingCount: 10,
      isLoading: true,
    });

    const rootLoadMoreRow = rows[9];
    expect(rootLoadMoreRow).toEqual({
      kind: 'load-more',
      key: 'load-more:',
      folderPath: '',
      depth: 1,
      remainingCount: null,
      isLoading: false,
    });

    // Multi-selection class on README.md as well as src/utils.ts
    const readmeRow = rows[8];
    expect(readmeRow?.kind).toBe('node');
    if (readmeRow?.kind === 'node') {
      expect(readmeRow.viewState.rowClassName).toContain('is-selected');
    }

    // findProjectedRowIndexByPath locates renamed target row too
    expect(findProjectedRowIndexByPath(rows, 'src/index.ts')).toBe(5);
    expect(collectProjectedNodePaths(rows)).toEqual([
      'lazy-dir',
      'src',
      'src/index.ts',
      'src/utils.ts',
      'README.md',
    ]);
  });

  it('projects lazy directory error state when loading failed', () => {
    const base = baseProjectionInput();
    const rows = projectFileTreeRows({
      ...base,
      expandedFolders: new Set(['lazy-dir']),
      lazyDirectoryLoadErrors: new Map([['lazy-dir', 'permission denied']]),
    });

    const errorRow = rows.find((row) => row.kind === 'lazy-state');
    expect(errorRow).toEqual({
      kind: 'lazy-state',
      key: 'lazy-state:lazy-dir',
      folderPath: 'lazy-dir',
      depth: 2,
      isLoading: false,
      error: 'permission denied',
    });
  });
});

describe('fileTreeSelection', () => {
  const ordered = ['a', 'b', 'c', 'd', 'e'];

  it('handles single selection and toggle selection immutably', () => {
    const empty = createEmptyFileTreeSelection();
    expect(empty.activePath).toBeNull();
    expect(empty.selectedPaths.size).toBe(0);

    const single = selectSingleNode('b', 'file');
    expect(single.activePath).toBe('b');
    expect(single.activeType).toBe('file');
    expect(single.anchorPath).toBe('b');
    expect(Array.from(single.selectedPaths)).toEqual(['b']);

    const added = toggleNodeSelection(single, 'd', 'folder');
    expect(Array.from(single.selectedPaths)).toEqual(['b']);
    expect(Array.from(added.selectedPaths)).toEqual(['b', 'd']);
    expect(added.activePath).toBe('d');
    expect(added.activeType).toBe('folder');
    expect(added.anchorPath).toBe('d');

    const removedActive = toggleNodeSelection(added, 'd', 'folder');
    expect(Array.from(removedActive.selectedPaths)).toEqual(['b']);
    expect(removedActive.activePath).toBe('b');
    expect(removedActive.anchorPath).toBe('b');

    const cleared = toggleNodeSelection(removedActive, 'b', 'file');
    expect(cleared.activePath).toBeNull();
    expect(cleared.selectedPaths.size).toBe(0);
  });

  it('selects contiguous ranges forward and backward while keeping anchor', () => {
    const start = selectSingleNode('b', 'file');

    const forward = selectNodeRange(start, ordered, 'd', 'file');
    expect(Array.from(forward.selectedPaths)).toEqual(['b', 'c', 'd']);
    expect(forward.anchorPath).toBe('b');
    expect(forward.activePath).toBe('d');

    const backward = selectNodeRange(forward, ordered, 'a', 'folder');
    expect(Array.from(backward.selectedPaths)).toEqual(['a', 'b']);
    expect(backward.anchorPath).toBe('b');
    expect(backward.activePath).toBe('a');
    expect(backward.activeType).toBe('folder');

    const fallback = selectNodeRange(
      createEmptyFileTreeSelection(),
      ordered,
      'c',
      'file'
    );
    expect(Array.from(fallback.selectedPaths)).toEqual(['c']);
    expect(fallback.anchorPath).toBe('c');
  });

  it('preserves multi-selection on context menu only when target is already selected', () => {
    const multi = selectNodeRange(
      selectSingleNode('a', 'file'),
      ordered,
      'c',
      'file'
    );

    const preserved = preserveSelectionForContextMenu(multi, 'b', 'folder');
    expect(Array.from(preserved.selectedPaths)).toEqual(['a', 'b', 'c']);
    expect(preserved.activePath).toBe('b');
    expect(preserved.activeType).toBe('folder');

    const sameRef = preserveSelectionForContextMenu(preserved, 'b', 'folder');
    expect(sameRef).toBe(preserved);

    const replaced = preserveSelectionForContextMenu(multi, 'e', 'file');
    expect(Array.from(replaced.selectedPaths)).toEqual(['e']);
    expect(replaced.activePath).toBe('e');
  });

  it('prunes removed paths and preserves reference when all paths remain valid', () => {
    const multi = selectNodeRange(
      selectSingleNode('a', 'file'),
      ordered,
      'c',
      'file'
    );

    expect(pruneFileTreeSelection(multi, new Set(ordered))).toBe(multi);

    const pruned = pruneFileTreeSelection(multi, new Set(['a', 'b']));
    expect(Array.from(pruned.selectedPaths)).toEqual(['a', 'b']);
    expect(pruned.activePath).toBe('b');
    expect(pruned.anchorPath).toBe('a');

    const emptied = pruneFileTreeSelection(multi, new Set(['z']));
    expect(emptied.selectedPaths.size).toBe(0);
    expect(emptied.activePath).toBeNull();
    expect(emptied.anchorPath).toBeNull();
  });
});

describe('fileTreeUndoRedo', () => {
  it('supports scoped per-root undo/redo, redo invalidation on push, and maxSteps cap', async () => {
    const manager = createFileTreeUndoManager(2);
    const events: string[] = [];

    const makeEntry = (name: string) => ({
      label: name,
      undo: async () => {
        events.push(`undo:${name}`);
      },
      redo: async () => {
        events.push(`redo:${name}`);
      },
    });

    manager.push('/root-a', makeEntry('op1'));
    manager.push('/root-a', makeEntry('op2'));
    manager.push('/root-a', makeEntry('op3'));
    manager.push('/root-b', makeEntry('other'));

    expect(manager.canUndo('/root-a')).toBe(true);
    expect(manager.canRedo('/root-a')).toBe(false);
    expect(manager.peekUndo('/root-a')?.label).toBe('op3');

    // maxSteps = 2 evicted op1
    expect((await manager.undo('/root-a'))?.label).toBe('op3');
    expect((await manager.undo('/root-a'))?.label).toBe('op2');
    expect(await manager.undo('/root-a')).toBeNull();
    expect(manager.canUndo('/root-a')).toBe(false);
    expect(manager.canRedo('/root-a')).toBe(true);

    // root-b remained isolated
    expect(manager.canUndo('/root-b')).toBe(true);

    expect((await manager.redo('/root-a'))?.label).toBe('op2');
    expect(manager.canRedo('/root-a')).toBe(true);

    // pushing clears redo stack
    manager.push('/root-a', makeEntry('op4'));
    expect(manager.canRedo('/root-a')).toBe(false);
    expect(events).toEqual(['undo:op3', 'undo:op2', 'redo:op2']);

    manager.clear('/root-a');
    expect(manager.canUndo('/root-a')).toBe(false);
    expect(manager.canRedo('/root-a')).toBe(false);
  });

  it('prevents concurrent re-entrant replay and ignores push during replay', async () => {
    const manager = createFileTreeUndoManager();
    let resolveUndo!: () => void;
    const undoFn = vi.fn(
      () =>
        new Promise<void>((resolve) => {
          resolveUndo = resolve;
        })
    );
    const redoFn = vi.fn(async () => {});

    manager.push('/repo', { label: 'rename', undo: undoFn, redo: redoFn });

    const inFlight = manager.undo('/repo');
    expect(manager.isReplaying('/repo')).toBe(true);
    expect(manager.canUndo('/repo')).toBe(false);

    // Concurrent calls are ignored while replaying
    expect(await manager.undo('/repo')).toBeNull();
    expect(await manager.redo('/repo')).toBeNull();
    manager.push('/repo', {
      label: 'reentrant-push',
      undo: async () => {},
      redo: async () => {},
    });

    resolveUndo();
    const completed = await inFlight;
    expect(completed?.label).toBe('rename');
    expect(manager.isReplaying('/repo')).toBe(false);
    expect(manager.canUndo('/repo')).toBe(false);
    expect(manager.canRedo('/repo')).toBe(true);
    expect(undoFn).toHaveBeenCalledTimes(1);
  });

  it('restores stack position when undo or redo throws', async () => {
    const manager = createFileTreeUndoManager();
    let shouldFailUndo = true;
    let shouldFailRedo = true;

    manager.push('/repo', {
      label: 'move',
      undo: async () => {
        if (shouldFailUndo) {
          throw new Error('undo failed');
        }
      },
      redo: async () => {
        if (shouldFailRedo) {
          throw new Error('redo failed');
        }
      },
    });

    await expect(manager.undo('/repo')).rejects.toThrow('undo failed');
    expect(manager.isReplaying('/repo')).toBe(false);
    expect(manager.canUndo('/repo')).toBe(true);
    expect(manager.canRedo('/repo')).toBe(false);

    shouldFailUndo = false;
    expect((await manager.undo('/repo'))?.label).toBe('move');
    expect(manager.canRedo('/repo')).toBe(true);

    await expect(manager.redo('/repo')).rejects.toThrow('redo failed');
    expect(manager.isReplaying('/repo')).toBe(false);
    expect(manager.canRedo('/repo')).toBe(true);
    expect(manager.canUndo('/repo')).toBe(false);

    shouldFailRedo = false;
    expect((await manager.redo('/repo'))?.label).toBe('move');
    expect(manager.canUndo('/repo')).toBe(true);
  });
});

describe('resolveFileTreeKeyIntent', () => {
  const keyInput = (
    overrides: Partial<FileTreeKeyIntentInput>
  ): FileTreeKeyIntentInput => ({
    key: '',
    ctrlKey: false,
    metaKey: false,
    shiftKey: false,
    altKey: false,
    isMac: false,
    hasSelection: true,
    isEditingInput: false,
    isTreeFocused: true,
    ...overrides,
  });

  it('resolves navigation and range extension intents', () => {
    expect(resolveFileTreeKeyIntent(keyInput({ key: 'ArrowUp' }))).toEqual({
      type: 'move',
      direction: 'prev',
      extendSelection: false,
    });
    expect(
      resolveFileTreeKeyIntent(keyInput({ key: 'ArrowDown', shiftKey: true }))
    ).toEqual({
      type: 'move',
      direction: 'next',
      extendSelection: true,
    });
    expect(resolveFileTreeKeyIntent(keyInput({ key: 'Home' }))).toEqual({
      type: 'move',
      direction: 'first',
      extendSelection: false,
    });
    expect(
      resolveFileTreeKeyIntent(keyInput({ key: 'End', shiftKey: true }))
    ).toEqual({
      type: 'move',
      direction: 'last',
      extendSelection: true,
    });
    expect(resolveFileTreeKeyIntent(keyInput({ key: 'ArrowRight' }))).toEqual({
      type: 'expandOrDescend',
    });
    expect(resolveFileTreeKeyIntent(keyInput({ key: 'ArrowLeft' }))).toEqual({
      type: 'collapseOrAscend',
    });
  });

  it('resolves platform-specific activate and rename intents', () => {
    expect(
      resolveFileTreeKeyIntent(keyInput({ key: 'F2', isMac: false }))
    ).toEqual({ type: 'rename' });
    expect(
      resolveFileTreeKeyIntent(keyInput({ key: 'F2', isMac: true }))
    ).toEqual({ type: 'rename' });

    expect(
      resolveFileTreeKeyIntent(keyInput({ key: 'Enter', isMac: false }))
    ).toEqual({ type: 'activate' });
    expect(
      resolveFileTreeKeyIntent(keyInput({ key: 'Enter', isMac: true }))
    ).toEqual({ type: 'rename' });

    expect(
      resolveFileTreeKeyIntent(
        keyInput({ key: 'o', metaKey: true, isMac: true })
      )
    ).toEqual({ type: 'activate' });
    expect(
      resolveFileTreeKeyIntent(
        keyInput({ key: 'ArrowDown', metaKey: true, isMac: true })
      )
    ).toEqual({ type: 'activate' });
    expect(
      resolveFileTreeKeyIntent(keyInput({ key: ' ', isMac: true }))
    ).toEqual({ type: 'activate' });
  });

  it('resolves delete, clipboard, search, hidden files, and undo/redo shortcuts', () => {
    // Delete
    expect(
      resolveFileTreeKeyIntent(keyInput({ key: 'Delete', isMac: false }))
    ).toEqual({ type: 'delete' });
    expect(
      resolveFileTreeKeyIntent(keyInput({ key: 'Backspace', isMac: false }))
    ).toBeNull();
    expect(
      resolveFileTreeKeyIntent(
        keyInput({ key: 'Backspace', metaKey: true, isMac: true })
      )
    ).toEqual({ type: 'delete' });
    expect(
      resolveFileTreeKeyIntent(keyInput({ key: 'Backspace', isMac: true }))
    ).toBeNull();

    // Copy paths
    expect(
      resolveFileTreeKeyIntent(keyInput({ key: 'c', ctrlKey: true }))
    ).toEqual({ type: 'copyAbsolutePath' });
    expect(
      resolveFileTreeKeyIntent(
        keyInput({ key: 'C', ctrlKey: true, shiftKey: true })
      )
    ).toEqual({ type: 'copyRelativePath' });
    expect(
      resolveFileTreeKeyIntent(
        keyInput({
          key: 'c',
          metaKey: true,
          altKey: true,
          shiftKey: true,
          isMac: true,
        })
      )
    ).toEqual({ type: 'copyRelativePath' });

    // Search & Find in folder
    expect(
      resolveFileTreeKeyIntent(
        keyInput({ key: 'f', ctrlKey: true, hasSelection: false })
      )
    ).toEqual({ type: 'openSearch', mode: 'filename' });
    expect(
      resolveFileTreeKeyIntent(
        keyInput({
          key: 'F',
          metaKey: true,
          shiftKey: true,
          isMac: true,
          hasSelection: false,
        })
      )
    ).toEqual({ type: 'findInFolder', mode: 'content' });

    // Toggle hidden files
    expect(
      resolveFileTreeKeyIntent(
        keyInput({ key: '.', ctrlKey: true, shiftKey: true })
      )
    ).toEqual({ type: 'toggleHiddenFiles' });
    expect(
      resolveFileTreeKeyIntent(
        keyInput({
          key: '>',
          code: 'Period',
          metaKey: true,
          shiftKey: true,
          isMac: true,
        })
      )
    ).toEqual({ type: 'toggleHiddenFiles' });

    // Undo / Redo
    expect(
      resolveFileTreeKeyIntent(keyInput({ key: 'z', ctrlKey: true }))
    ).toEqual({ type: 'undo' });
    expect(
      resolveFileTreeKeyIntent(
        keyInput({ key: 'Z', ctrlKey: true, shiftKey: true })
      )
    ).toEqual({ type: 'redo' });
    expect(
      resolveFileTreeKeyIntent(keyInput({ key: 'y', ctrlKey: true }))
    ).toEqual({ type: 'redo' });
    expect(
      resolveFileTreeKeyIntent(
        keyInput({ key: 'z', metaKey: true, shiftKey: true, isMac: true })
      )
    ).toEqual({ type: 'redo' });
  });

  it('resolves typeToFilter only for printable non-space characters when tree is focused and not editing', () => {
    expect(resolveFileTreeKeyIntent(keyInput({ key: 'a' }))).toEqual({
      type: 'typeToFilter',
      char: 'a',
    });
    expect(
      resolveFileTreeKeyIntent(keyInput({ key: '_', shiftKey: true }))
    ).toEqual({
      type: 'typeToFilter',
      char: '_',
    });
    expect(
      resolveFileTreeKeyIntent(keyInput({ key: 'a', isTreeFocused: false }))
    ).toBeNull();
    expect(
      resolveFileTreeKeyIntent(keyInput({ key: 'a', isEditingInput: true }))
    ).toBeNull();
    expect(
      resolveFileTreeKeyIntent(
        keyInput({ key: 'ArrowDown', isEditingInput: true })
      )
    ).toBeNull();
  });
});
