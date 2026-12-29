import { act, cleanup, renderHook } from '@testing-library/react';
import type { MouseEvent } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { EditorType } from 'shared/types';
import { ConfirmDialog } from '@/components/dialogs';
import { toast } from '@/components/ui/toast';
import { fileTreeApi } from '@/lib/api';
import { emptyFileTreeLazyListing } from '../file-tree-utils';
import {
  clearFileTreeUndoHistory,
  deduplicateFileTreeTrashItems,
  useFileTreeItemActions,
  type UseFileTreeItemActionsOptions,
} from './useFileTreeItemActions';
import {
  useFileTreeMenus,
  type UseFileTreeMenusOptions,
} from './useFileTreeMenus';

vi.mock('@/lib/api', () => ({
  desktopApi: {
    revealInFileManager: vi.fn(),
  },
  fileTreeApi: {
    copyItem: vi.fn(),
    createDirectory: vi.fn(),
    getTree: vi.fn(),
    listDirectoryChildren: vi.fn(),
    moveItem: vi.fn(),
    readBinaryAsset: vi.fn(),
    readFile: vi.fn(),
    saveFile: vi.fn(),
    searchText: vi.fn(),
    trashItem: vi.fn(),
  },
}));

vi.mock('@/components/dialogs', () => ({
  ConfirmDialog: {
    show: vi.fn(),
  },
}));

vi.mock('@/components/ui/toast', () => ({
  toast: {
    success: vi.fn(),
    error: vi.fn(),
    info: vi.fn(),
    warning: vi.fn(),
    loading: vi.fn(),
    dismiss: vi.fn(),
  },
}));

vi.mock('@/lib/desktopShell', () => ({
  useLocalDesktopHost: vi.fn(() => true),
}));

const WORKSPACE = '/repo-test';

function createBaseActionOptions(
  overrides: Partial<UseFileTreeItemActionsOptions> = {}
): UseFileTreeItemActionsOptions {
  return {
    workspacePath: WORKSPACE,
    configuredEditorType: EditorType.VS_CODE,
    panelRef: { current: null },
    selectedNodePath: null,
    selectedNodeType: null,
    setSelectedNodePath: vi.fn(),
    setSelectedNodeType: vi.fn(),
    resolvePath: (rel) => (rel ? `${WORKSPACE}/${rel}` : WORKSPACE),
    setExpandedFolders: vi.fn(),
    setLazyListing: vi.fn(),
    loadLazyDirectoryChildren: vi
      .fn()
      .mockResolvedValue({ ok: true, truncated: false }),
    closePreview: vi.fn(),
    onRefreshFiles: vi.fn(),
    onRenamePath: vi.fn(),
    ...overrides,
  };
}

function createBaseMenuOptions(
  overrides: Partial<UseFileTreeMenusOptions> = {}
): UseFileTreeMenusOptions {
  return {
    workspacePath: WORKSPACE,
    configuredEditorType: EditorType.VS_CODE,
    selectedNodePath: null,
    selectedNodeType: null,
    nodes: [],
    showCollapseAll: false,
    toggleAllFolders: vi.fn(),
    openFileSearch: vi.fn(),
    openNewFilePrompt: vi.fn(),
    openNewFolderPrompt: vi.fn(),
    openRenamePrompt: vi.fn(),
    copyAbsolutePath: vi.fn().mockResolvedValue(undefined),
    copyRelativePath: vi.fn().mockResolvedValue(undefined),
    openInFileManager: vi.fn().mockResolvedValue(undefined),
    openInConfiguredExternalViewer: vi.fn().mockResolvedValue(undefined),
    duplicateItem: vi.fn().mockResolvedValue(undefined),
    trashItem: vi.fn().mockResolvedValue(undefined),
    ...overrides,
  };
}

function createMouseEvent(x = 120, y = 80): MouseEvent<HTMLElement> {
  return {
    clientX: x,
    clientY: y,
    preventDefault: vi.fn(),
    stopPropagation: vi.fn(),
  } as unknown as MouseEvent<HTMLElement>;
}

describe('useFileTreeItemActions', () => {
  const writeTextMock = vi.fn().mockResolvedValue(undefined);

  beforeEach(() => {
    clearFileTreeUndoHistory(WORKSPACE);
    vi.clearAllMocks();
    vi.mocked(fileTreeApi.createDirectory).mockResolvedValue(undefined);
    vi.mocked(fileTreeApi.saveFile).mockResolvedValue(undefined);
    vi.mocked(fileTreeApi.moveItem).mockResolvedValue('');
    vi.mocked(fileTreeApi.trashItem).mockResolvedValue(undefined);
    vi.mocked(fileTreeApi.readFile).mockResolvedValue('hello world');
    vi.mocked(ConfirmDialog.show).mockResolvedValue('confirmed');
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText: writeTextMock },
    });
  });

  afterEach(() => {
    cleanup();
    clearFileTreeUndoHistory(WORKSPACE);
  });

  it('records and replays Undo/Redo for rename operations', async () => {
    const onRenamePath = vi.fn();
    const onRefreshFiles = vi.fn();
    const options = createBaseActionOptions({ onRenamePath, onRefreshFiles });

    const { result } = renderHook(() => useFileTreeItemActions(options));

    expect(result.current.canUndo).toBe(false);
    expect(result.current.canRedo).toBe(false);

    act(() => {
      result.current.openRenamePrompt('src/old.ts', false);
    });
    act(() => {
      result.current.setRenameName('renamed.ts');
    });

    await act(async () => {
      await result.current.confirmRename();
    });

    expect(fileTreeApi.moveItem).toHaveBeenCalledWith(
      `${WORKSPACE}/src/old.ts`,
      `${WORKSPACE}/src/renamed.ts`
    );
    expect(onRenamePath).toHaveBeenCalledWith('src/old.ts', 'src/renamed.ts');
    expect(result.current.canUndo).toBe(true);
    expect(result.current.canRedo).toBe(false);

    await act(async () => {
      await result.current.performUndo();
    });

    expect(fileTreeApi.moveItem).toHaveBeenLastCalledWith(
      `${WORKSPACE}/src/renamed.ts`,
      `${WORKSPACE}/src/old.ts`
    );
    expect(onRenamePath).toHaveBeenLastCalledWith(
      'src/renamed.ts',
      'src/old.ts'
    );
    expect(result.current.canUndo).toBe(false);
    expect(result.current.canRedo).toBe(true);
    expect(toast.success).toHaveBeenCalled();

    await act(async () => {
      await result.current.performRedo();
    });

    expect(fileTreeApi.moveItem).toHaveBeenLastCalledWith(
      `${WORKSPACE}/src/old.ts`,
      `${WORKSPACE}/src/renamed.ts`
    );
    expect(onRenamePath).toHaveBeenLastCalledWith(
      'src/old.ts',
      'src/renamed.ts'
    );
    expect(result.current.canUndo).toBe(true);
    expect(result.current.canRedo).toBe(false);
  });

  it('records and replays Undo/Redo for nested new file creation', async () => {
    const options = createBaseActionOptions();
    const { result } = renderHook(() => useFileTreeItemActions(options));

    act(() => {
      result.current.openNewFilePrompt('src');
    });
    act(() => {
      result.current.setNewFileName('nested/file.ts');
    });

    await act(async () => {
      await result.current.confirmNewFile();
    });

    expect(fileTreeApi.createDirectory).toHaveBeenCalledWith(
      `${WORKSPACE}/src/nested`
    );
    expect(fileTreeApi.saveFile).toHaveBeenCalledWith(
      `${WORKSPACE}/src/nested/file.ts`,
      ''
    );
    expect(result.current.canUndo).toBe(true);

    await act(async () => {
      await result.current.performUndo();
    });

    expect(fileTreeApi.trashItem).toHaveBeenCalledWith(
      `${WORKSPACE}/src/nested/file.ts`
    );
    expect(result.current.canUndo).toBe(false);
    expect(result.current.canRedo).toBe(true);

    vi.mocked(fileTreeApi.createDirectory).mockClear();
    vi.mocked(fileTreeApi.saveFile).mockClear();

    await act(async () => {
      await result.current.performRedo();
    });

    expect(fileTreeApi.createDirectory).toHaveBeenCalledWith(
      `${WORKSPACE}/src/nested`
    );
    expect(fileTreeApi.saveFile).toHaveBeenCalledWith(
      `${WORKSPACE}/src/nested/file.ts`,
      ''
    );
    expect(result.current.canUndo).toBe(true);
    expect(result.current.canRedo).toBe(false);
  });

  it('snapshots small text files on trashItem so Undo restores content and Redo trashes again', async () => {
    vi.mocked(fileTreeApi.readFile).mockResolvedValue('const x = 1;\n');
    const options = createBaseActionOptions();
    const { result } = renderHook(() => useFileTreeItemActions(options));

    await act(async () => {
      await result.current.trashItem('src/temp.ts', false);
    });

    expect(fileTreeApi.trashItem).toHaveBeenCalledWith(
      `${WORKSPACE}/src/temp.ts`
    );
    expect(result.current.canUndo).toBe(true);

    await act(async () => {
      await result.current.performUndo();
    });

    expect(fileTreeApi.saveFile).toHaveBeenCalledWith(
      `${WORKSPACE}/src/temp.ts`,
      'const x = 1;\n'
    );

    await act(async () => {
      await result.current.performRedo();
    });

    expect(fileTreeApi.trashItem).toHaveBeenCalledTimes(2);
  });

  it('records drag-and-drop move ops via recordMoveUndo on the shared undo stack', async () => {
    const onRenamePath = vi.fn();
    const options = createBaseActionOptions({ onRenamePath });
    const { result } = renderHook(() => useFileTreeItemActions(options));

    act(() => {
      result.current.recordMoveUndo('src/a.ts', 'lib/a.ts');
    });

    expect(result.current.canUndo).toBe(true);

    await act(async () => {
      await result.current.performUndo();
    });

    expect(fileTreeApi.moveItem).toHaveBeenCalledWith(
      `${WORKSPACE}/lib/a.ts`,
      `${WORKSPACE}/src/a.ts`
    );
    expect(onRenamePath).toHaveBeenCalledWith('lib/a.ts', 'src/a.ts');
  });

  it('deduplicates nested children under a selected parent folder in batch trashItems', async () => {
    const onClearSelection = vi.fn();
    const onRefreshFiles = vi.fn();
    let lazyListing = {
      ...emptyFileTreeLazyListing(),
      directories: new Set(['src', 'src/sub']),
      files: new Set(['src/a.ts', 'src/sub/b.ts', 'README.md', 'keep.ts']),
    };
    const setLazyListing = vi.fn((update) => {
      lazyListing = typeof update === 'function' ? update(lazyListing) : update;
    });

    expect(
      deduplicateFileTreeTrashItems([
        { path: 'src/a.ts', isFolder: false },
        { path: 'src', isFolder: true },
        { path: 'src/sub/b.ts', isFolder: false },
        { path: 'README.md', isFolder: false },
      ])
    ).toEqual([
      { path: 'README.md', isFolder: false },
      { path: 'src', isFolder: true },
    ]);

    const options = createBaseActionOptions({
      onClearSelection,
      onRefreshFiles,
      setLazyListing,
    });
    const { result } = renderHook(() => useFileTreeItemActions(options));

    await act(async () => {
      await result.current.trashItems([
        { path: 'src/a.ts', isFolder: false },
        { path: 'src', isFolder: true },
        { path: 'src/sub/b.ts', isFolder: false },
        { path: 'README.md', isFolder: false },
      ]);
    });

    expect(ConfirmDialog.show).toHaveBeenCalledTimes(1);
    expect(fileTreeApi.trashItem).toHaveBeenCalledTimes(2);
    expect(fileTreeApi.trashItem).toHaveBeenCalledWith(
      `${WORKSPACE}/README.md`
    );
    expect(fileTreeApi.trashItem).toHaveBeenCalledWith(`${WORKSPACE}/src`);
    expect(fileTreeApi.trashItem).not.toHaveBeenCalledWith(
      `${WORKSPACE}/src/a.ts`
    );
    expect(onClearSelection).toHaveBeenCalledTimes(1);
    expect(onRefreshFiles).toHaveBeenCalledTimes(1);
    expect(Array.from(lazyListing.files)).toEqual(['keep.ts']);
  });

  it('copies sorted unique multiple paths and supports copyFileToClipboard + downloadFile + git discard confirmation', async () => {
    const onGitStageFile = vi.fn().mockResolvedValue(undefined);
    const onGitDiscardFile = vi.fn().mockResolvedValue(undefined);
    const options = createBaseActionOptions({
      onGitStageFile,
      onGitDiscardFile,
    });
    const { result } = renderHook(() => useFileTreeItemActions(options));

    await act(async () => {
      await result.current.copyMultiplePaths(
        ['src/b.ts', 'src/a.ts', 'src/b.ts'],
        'relative'
      );
    });
    expect(writeTextMock).toHaveBeenLastCalledWith('src/a.ts\nsrc/b.ts');

    await act(async () => {
      await result.current.copyMultiplePaths(['b.ts', 'a.ts'], 'absolute');
    });
    expect(writeTextMock).toHaveBeenLastCalledWith(
      `${WORKSPACE}/a.ts\n${WORKSPACE}/b.ts`
    );

    vi.mocked(fileTreeApi.readFile).mockResolvedValue('file body');
    await act(async () => {
      await result.current.copyFileToClipboard('src/a.ts');
    });
    expect(writeTextMock).toHaveBeenLastCalledWith('file body');
    expect(toast.success).toHaveBeenCalled();

    // Download via readBinaryAsset
    vi.mocked(fileTreeApi.readBinaryAsset).mockResolvedValue({
      data_base64: btoa('hello'),
      mime_type: 'text/plain',
    });
    const originalCreateObjectURL = URL.createObjectURL;
    const originalRevokeObjectURL = URL.revokeObjectURL;
    const createObjectURLMock = vi.fn().mockReturnValue('blob:mock');
    const revokeObjectURLMock = vi.fn();
    Object.defineProperty(URL, 'createObjectURL', {
      configurable: true,
      writable: true,
      value: createObjectURLMock,
    });
    Object.defineProperty(URL, 'revokeObjectURL', {
      configurable: true,
      writable: true,
      value: revokeObjectURLMock,
    });
    const clickSpy = vi
      .spyOn(HTMLAnchorElement.prototype, 'click')
      .mockImplementation(() => {});

    try {
      await act(async () => {
        await result.current.downloadFile('docs/note.txt');
      });

      expect(fileTreeApi.readBinaryAsset).toHaveBeenCalledWith(
        `${WORKSPACE}/docs/note.txt`
      );
      expect(createObjectURLMock).toHaveBeenCalledTimes(1);
      expect(clickSpy).toHaveBeenCalledTimes(1);
      expect(revokeObjectURLMock).toHaveBeenCalledWith('blob:mock');
    } finally {
      Object.defineProperty(URL, 'createObjectURL', {
        configurable: true,
        writable: true,
        value: originalCreateObjectURL,
      });
      Object.defineProperty(URL, 'revokeObjectURL', {
        configurable: true,
        writable: true,
        value: originalRevokeObjectURL,
      });
      clickSpy.mockRestore();
    }

    // Git stage & discard
    await act(async () => {
      await result.current.stageGitFile('src/a.ts');
    });
    expect(onGitStageFile).toHaveBeenCalledWith('src/a.ts');

    await act(async () => {
      await result.current.discardGitFile('src/a.ts');
    });
    expect(ConfirmDialog.show).toHaveBeenCalledTimes(1);
    expect(onGitDiscardFile).toHaveBeenCalledWith('src/a.ts');
  });
});

describe('useFileTreeMenus', () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it('builds folder context menu with Find in Folder, Open in Terminal, and Collapse Folder when expanded', () => {
    const openFileSearch = vi.fn();
    const onOpenInTerminal = vi.fn();
    const onCollapseFolderSubtree = vi.fn();

    const { result } = renderHook(() =>
      useFileTreeMenus(
        createBaseMenuOptions({
          expandedFolders: new Set(['src/components']),
          openFileSearch,
          onOpenInTerminal,
          onCollapseFolderSubtree,
        })
      )
    );

    act(() => {
      result.current.showContextMenu(
        createMouseEvent(),
        'src/components',
        true
      );
    });

    const items = result.current.fileTreeContextMenuItems;
    const findItem = items.find((item) => item.id === 'find-in-folder');
    const collapseItem = items.find((item) => item.id === 'collapse-subtree');
    const terminalItem = items.find((item) => item.id === 'open-in-terminal');

    expect(findItem).toBeDefined();
    expect(collapseItem).toBeDefined();
    expect(terminalItem).toBeDefined();

    if (findItem && 'onSelect' in findItem && findItem.onSelect) {
      findItem.onSelect();
    }
    expect(openFileSearch).toHaveBeenCalledWith('content', {
      scopeFolder: 'src/components',
    });

    if (collapseItem && 'onSelect' in collapseItem && collapseItem.onSelect) {
      collapseItem.onSelect();
    }
    expect(onCollapseFolderSubtree).toHaveBeenCalledWith('src/components');

    if (terminalItem && 'onSelect' in terminalItem && terminalItem.onSelect) {
      terminalItem.onSelect();
    }
    expect(onOpenInTerminal).toHaveBeenCalledWith('src/components');
  });

  it('builds multi-select context menu with Delete N items, Copy Paths, Copy Relative Paths, and Reference N items', () => {
    const onTrashSelected = vi.fn().mockResolvedValue(undefined);
    const onCopySelectedPaths = vi.fn().mockResolvedValue(undefined);
    const onReferenceSelectedToChat = vi.fn();

    const selectedPaths = new Set(['src/a.ts', 'src/b.ts', 'README.md']);

    const { result } = renderHook(() =>
      useFileTreeMenus(
        createBaseMenuOptions({
          selectedPaths,
          onTrashSelected,
          onCopySelectedPaths,
          onReferenceSelectedToChat,
        })
      )
    );

    act(() => {
      result.current.showContextMenu(createMouseEvent(), 'src/a.ts', false);
    });

    const items = result.current.fileTreeContextMenuItems;
    const refItem = items.find((item) => item.id === 'reference-selected');
    const copyPathsItem = items.find((item) => item.id === 'copy-paths');
    const copyRelPathsItem = items.find(
      (item) => item.id === 'copy-relative-paths'
    );
    const deleteItem = items.find((item) => item.id === 'delete-selected');

    expect(refItem).toBeDefined();
    expect(copyPathsItem).toBeDefined();
    expect(copyRelPathsItem).toBeDefined();
    expect(deleteItem).toBeDefined();
    expect(items.find((item) => item.id === 'rename')).toBeUndefined();

    if (deleteItem && 'label' in deleteItem) {
      expect(deleteItem.label).toContain('3');
    }

    if (refItem && 'onSelect' in refItem && refItem.onSelect) {
      refItem.onSelect();
    }
    expect(onReferenceSelectedToChat).toHaveBeenCalledWith([
      'src/a.ts',
      'src/b.ts',
      'README.md',
    ]);

    if (
      copyPathsItem &&
      'onSelect' in copyPathsItem &&
      copyPathsItem.onSelect
    ) {
      copyPathsItem.onSelect();
    }
    expect(onCopySelectedPaths).toHaveBeenCalledWith(
      ['src/a.ts', 'src/b.ts', 'README.md'],
      'absolute'
    );

    if (deleteItem && 'onSelect' in deleteItem && deleteItem.onSelect) {
      deleteItem.onSelect();
    }
    expect(onTrashSelected).toHaveBeenCalledWith([
      'src/a.ts',
      'src/b.ts',
      'README.md',
    ]);
  });

  it('adds Git actions for modified files, Download when enabled, and view toggles in moreMenuItems', () => {
    const onGitStageFile = vi.fn().mockResolvedValue(undefined);
    const onGitUnstageFile = vi.fn().mockResolvedValue(undefined);
    const onGitDiscardFile = vi.fn().mockResolvedValue(undefined);
    const onDownloadFile = vi.fn().mockResolvedValue(undefined);
    const onCopyFile = vi.fn().mockResolvedValue(undefined);
    const onOpenInTerminal = vi.fn();
    const onToggleCompactFolders = vi.fn();
    const onToggleHiddenFiles = vi.fn();
    const onToggleAutoReveal = vi.fn();

    const { result } = renderHook(() =>
      useFileTreeMenus(
        createBaseMenuOptions({
          gitStatusMap: new Map([['src/app.ts', 'M']]),
          compactFolders: true,
          showHiddenFiles: false,
          autoReveal: true,
          showDownloadAction: true,
          onGitStageFile,
          onGitUnstageFile,
          onGitDiscardFile,
          onDownloadFile,
          onCopyFile,
          onOpenInTerminal,
          onToggleCompactFolders,
          onToggleHiddenFiles,
          onToggleAutoReveal,
        })
      )
    );

    // Check moreMenuItems view toggles
    const compactToggle = result.current.moreMenuItems.find(
      (item) => item.id === 'more-toggle-compact-folders'
    );
    const hiddenToggle = result.current.moreMenuItems.find(
      (item) => item.id === 'more-toggle-hidden-files'
    );
    const autoRevealToggle = result.current.moreMenuItems.find(
      (item) => item.id === 'more-toggle-auto-reveal'
    );
    expect(compactToggle).toBeDefined();
    expect(hiddenToggle).toBeDefined();
    expect(autoRevealToggle).toBeDefined();

    // Open menu on modified file
    act(() => {
      result.current.showContextMenu(createMouseEvent(), 'src/app.ts', false);
    });

    const items = result.current.fileTreeContextMenuItems;
    const stageItem = items.find((item) => item.id === 'git-stage');
    const unstageItem = items.find((item) => item.id === 'git-unstage');
    const discardItem = items.find((item) => item.id === 'git-discard');
    const downloadItem = items.find((item) => item.id === 'download-file');
    const terminalItem = items.find((item) => item.id === 'open-in-terminal');
    const copySubmenu = items.find((item) => item.id === 'copy');

    expect(stageItem).toBeDefined();
    expect(unstageItem).toBeDefined();
    expect(discardItem).toBeDefined();
    expect(downloadItem).toBeDefined();
    expect(terminalItem).toBeDefined();

    if (copySubmenu && copySubmenu.type === 'submenu') {
      const copyFileItem = copySubmenu.children.find(
        (child) => child.id === 'copy-file'
      );
      expect(copyFileItem).toBeDefined();
      if (copyFileItem && 'onSelect' in copyFileItem && copyFileItem.onSelect) {
        copyFileItem.onSelect();
      }
      expect(onCopyFile).toHaveBeenCalledWith('src/app.ts');
    } else {
      throw new Error('Expected copy submenu');
    }

    if (terminalItem && 'onSelect' in terminalItem && terminalItem.onSelect) {
      terminalItem.onSelect();
    }
    expect(onOpenInTerminal).toHaveBeenCalledWith('src');

    if (stageItem && 'onSelect' in stageItem && stageItem.onSelect) {
      stageItem.onSelect();
    }
    expect(onGitStageFile).toHaveBeenCalledWith('src/app.ts');

    if (discardItem && 'onSelect' in discardItem && discardItem.onSelect) {
      discardItem.onSelect();
    }
    expect(onGitDiscardFile).toHaveBeenCalledWith('src/app.ts');

    if (downloadItem && 'onSelect' in downloadItem && downloadItem.onSelect) {
      downloadItem.onSelect();
    }
    expect(onDownloadFile).toHaveBeenCalledWith('src/app.ts');

    // Clean file should not show Git items
    act(() => {
      result.current.showContextMenu(createMouseEvent(), 'src/clean.ts', false);
    });
    expect(
      result.current.fileTreeContextMenuItems.find(
        (item) => item.id === 'git-stage'
      )
    ).toBeUndefined();
  });
});
