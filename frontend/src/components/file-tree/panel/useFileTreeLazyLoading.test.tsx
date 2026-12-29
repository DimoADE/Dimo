import { act, renderHook, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fileTreeApi, type DirectoryChildrenResponse } from '../../../lib/api';
import { useFileTreeStore } from '@/stores/useFileTreeStore';
import {
  FILE_TREE_PAGE_LIMIT,
  FILE_TREE_REFRESH_CONCURRENCY,
  useFileTreeLazyLoading,
  type UseFileTreeLazyLoadingOptions,
} from './useFileTreeLazyLoading';

vi.mock('../../../lib/api', () => ({
  fileTreeApi: {
    listDirectoryChildren: vi.fn(),
  },
}));

const WORKSPACE = '/repo';

function createBaseOptions(
  overrides: Partial<UseFileTreeLazyLoadingOptions> = {}
): UseFileTreeLazyLoadingOptions {
  return {
    workspacePath: WORKSPACE,
    files: [],
    directories: [],
    refreshToken: 0,
    lazyLoadAllDirectories: true,
    revealTarget: null,
    onRevealSelect: vi.fn(),
    ...overrides,
  };
}

describe('useFileTreeLazyLoading', () => {
  beforeEach(() => {
    window.localStorage.clear();
    useFileTreeStore.setState({
      rootPath: null,
      selectedFilePath: null,
      expandedByRoot: {},
      lazyListingByRoot: {},
      diffFilePath: null,
      revealTarget: null,
      compactFolders: true,
      showHiddenFiles: true,
      autoReveal: true,
    });
    vi.mocked(fileTreeApi.listDirectoryChildren).mockReset();
    vi.mocked(fileTreeApi.listDirectoryChildren).mockResolvedValue({
      files: [],
      directories: [],
      gitignored_files: [],
      gitignored_directories: [],
      truncated: false,
    });
  });

  it('incrementally refreshes only changed expanded directories and respects the 4-way concurrency cap', async () => {
    const allDirs = [
      'dir1',
      'dir2',
      'dir3',
      'dir4',
      'dir5',
      'dir6',
      'untouched',
      'collapsed',
    ];
    const expanded = [
      'dir1',
      'dir2',
      'dir3',
      'dir4',
      'dir5',
      'dir6',
      'untouched',
    ];
    useFileTreeStore
      .getState()
      .setExpandedFolders(WORKSPACE, new Set(expanded));

    const onRefreshRoot = vi.fn();

    const { rerender } = renderHook(
      (props: UseFileTreeLazyLoadingOptions) => useFileTreeLazyLoading(props),
      {
        initialProps: createBaseOptions({
          directories: allDirs,
          changedDirsSignal: null,
          onRefreshRoot,
        }),
      }
    );

    // Wait for initial mount loads of expanded directories to settle
    await waitFor(() => {
      expect(fileTreeApi.listDirectoryChildren).toHaveBeenCalledTimes(
        expanded.length
      );
    });

    vi.mocked(fileTreeApi.listDirectoryChildren).mockClear();

    let activeCount = 0;
    let maxActiveCount = 0;
    const pending = new Map<
      string,
      (response: DirectoryChildrenResponse) => void
    >();

    vi.mocked(fileTreeApi.listDirectoryChildren).mockImplementation(
      (_root, relPath) => {
        activeCount += 1;
        maxActiveCount = Math.max(maxActiveCount, activeCount);
        return new Promise<DirectoryChildrenResponse>((resolve) => {
          pending.set(relPath, (response) => {
            pending.delete(relPath);
            activeCount -= 1;
            resolve(response);
          });
        });
      }
    );

    // Emit incremental signal touching 6 expanded dirs, 1 collapsed dir, and root ("")
    // Note: "untouched" is expanded but NOT in changedDirsSignal.dirs
    rerender(
      createBaseOptions({
        directories: allDirs,
        changedDirsSignal: {
          id: 1,
          dirs: [
            '',
            'dir1',
            'dir2',
            'dir3',
            'dir4',
            'dir5',
            'dir6',
            'collapsed',
          ],
          truncated: false,
        },
        onRefreshRoot,
      })
    );

    expect(onRefreshRoot).toHaveBeenCalledTimes(1);

    await waitFor(() => {
      expect(pending.size).toBe(FILE_TREE_REFRESH_CONCURRENCY);
    });
    expect(maxActiveCount).toBeLessThanOrEqual(FILE_TREE_REFRESH_CONCURRENCY);

    // Drain first batch of 4
    const firstBatch = Array.from(pending.keys());
    await act(async () => {
      for (const dir of firstBatch) {
        pending.get(dir)?.({
          files: [`${dir}/updated.ts`],
          directories: [],
          gitignored_files: [],
          gitignored_directories: [],
          truncated: false,
        });
      }
    });

    // Remaining 2 should now be in flight
    await waitFor(() => {
      expect(pending.size).toBe(2);
    });
    expect(maxActiveCount).toBeLessThanOrEqual(FILE_TREE_REFRESH_CONCURRENCY);

    const secondBatch = Array.from(pending.keys());
    await act(async () => {
      for (const dir of secondBatch) {
        pending.get(dir)?.({
          files: [`${dir}/updated.ts`],
          directories: [],
          gitignored_files: [],
          gitignored_directories: [],
          truncated: false,
        });
      }
    });

    const refreshedPaths = vi
      .mocked(fileTreeApi.listDirectoryChildren)
      .mock.calls.map((call) => call[1])
      .sort();

    expect(refreshedPaths).toEqual([
      'dir1',
      'dir2',
      'dir3',
      'dir4',
      'dir5',
      'dir6',
    ]);
    expect(refreshedPaths).not.toContain('untouched');
    expect(refreshedPaths).not.toContain('collapsed');
    expect(maxActiveCount).toBeLessThanOrEqual(FILE_TREE_REFRESH_CONCURRENCY);
  });

  it('refreshes all expanded directories and root with bounded concurrency when changedDirsSignal is truncated', async () => {
    const dirs = ['d1', 'd2', 'd3', 'd4', 'd5'];
    useFileTreeStore.getState().setExpandedFolders(WORKSPACE, new Set(dirs));
    const onRefreshRoot = vi.fn();

    const { rerender } = renderHook(
      (props: UseFileTreeLazyLoadingOptions) => useFileTreeLazyLoading(props),
      {
        initialProps: createBaseOptions({
          directories: dirs,
          changedDirsSignal: null,
          onRefreshRoot,
        }),
      }
    );

    await waitFor(() => {
      expect(fileTreeApi.listDirectoryChildren).toHaveBeenCalledTimes(
        dirs.length
      );
    });
    vi.mocked(fileTreeApi.listDirectoryChildren).mockClear();

    let activeCount = 0;
    let maxActiveCount = 0;
    const resolvers: Array<() => void> = [];

    vi.mocked(fileTreeApi.listDirectoryChildren).mockImplementation(
      (_root, relPath) => {
        activeCount += 1;
        maxActiveCount = Math.max(maxActiveCount, activeCount);
        return new Promise<DirectoryChildrenResponse>((resolve) => {
          resolvers.push(() => {
            activeCount -= 1;
            resolve({
              files: [`${relPath}/a.ts`],
              directories: [],
              gitignored_files: [],
              gitignored_directories: [],
              truncated: false,
            });
          });
        });
      }
    );

    rerender(
      createBaseOptions({
        directories: dirs,
        changedDirsSignal: { id: 2, dirs: [], truncated: true },
        onRefreshRoot,
      })
    );

    expect(onRefreshRoot).toHaveBeenCalledTimes(1);
    await waitFor(() => {
      expect(resolvers).toHaveLength(FILE_TREE_REFRESH_CONCURRENCY);
    });
    expect(maxActiveCount).toBeLessThanOrEqual(FILE_TREE_REFRESH_CONCURRENCY);

    await act(async () => {
      resolvers.splice(0).forEach((fn) => fn());
    });

    await waitFor(() => {
      expect(resolvers).toHaveLength(1);
    });
    await act(async () => {
      resolvers.splice(0).forEach((fn) => fn());
    });

    expect(fileTreeApi.listDirectoryChildren).toHaveBeenCalledTimes(5);
    expect(maxActiveCount).toBeLessThanOrEqual(FILE_TREE_REFRESH_CONCURRENCY);
  });

  it('appends next page via cursor in loadMoreDirectory without losing prior entries and tracks sparseCheckoutActive', async () => {
    vi.mocked(fileTreeApi.listDirectoryChildren)
      .mockResolvedValueOnce({
        files: ['big/file1.ts', 'big/file2.ts'],
        directories: ['big/sub1'],
        gitignored_files: [],
        gitignored_directories: [],
        truncated: true,
        next_cursor: 'f:big/file2.ts',
        total_count: 5,
        sparse_checkout_active: true,
      })
      .mockResolvedValueOnce({
        files: ['big/file3.ts', 'big/file4.ts'],
        directories: ['big/sub2'],
        gitignored_files: [],
        gitignored_directories: [],
        truncated: false,
        next_cursor: null,
        total_count: 5,
        sparse_checkout_active: true,
      });

    const { result } = renderHook(() =>
      useFileTreeLazyLoading(
        createBaseOptions({
          directories: ['big'],
          pageLimit: FILE_TREE_PAGE_LIMIT,
        })
      )
    );

    await act(async () => {
      await result.current.loadLazyDirectoryChildren('big');
    });

    expect(fileTreeApi.listDirectoryChildren).toHaveBeenNthCalledWith(
      1,
      WORKSPACE,
      'big',
      { limit: FILE_TREE_PAGE_LIMIT }
    );
    expect(result.current.sparseCheckoutActive).toBe(true);
    expect(result.current.directoryPages['big']).toEqual({
      nextCursor: 'f:big/file2.ts',
      totalCount: 5,
      truncated: true,
    });
    expect(result.current.mergedFiles).toEqual([
      'big/file1.ts',
      'big/file2.ts',
    ]);

    await act(async () => {
      await result.current.loadMoreDirectory('big');
    });

    expect(fileTreeApi.listDirectoryChildren).toHaveBeenNthCalledWith(
      2,
      WORKSPACE,
      'big',
      { cursor: 'f:big/file2.ts', limit: FILE_TREE_PAGE_LIMIT }
    );
    expect(result.current.mergedFiles.slice().sort()).toEqual([
      'big/file1.ts',
      'big/file2.ts',
      'big/file3.ts',
      'big/file4.ts',
    ]);
    expect(result.current.mergedDirectories.slice().sort()).toEqual([
      'big',
      'big/sub1',
      'big/sub2',
    ]);
    expect(result.current.directoryPages['big']).toEqual({
      nextCursor: null,
      totalCount: 5,
      truncated: false,
    });
    expect(result.current.loadingMoreDirectories.size).toBe(0);

    // Calling loadMoreDirectory again when nextCursor is null is a no-op
    await act(async () => {
      await result.current.loadMoreDirectory('big');
    });
    expect(fileTreeApi.listDirectoryChildren).toHaveBeenCalledTimes(2);
  });

  it('supports root cursor pagination via rootPageInfo and loadMoreDirectory("")', async () => {
    vi.mocked(fileTreeApi.listDirectoryChildren).mockResolvedValueOnce({
      files: ['page2.ts'],
      directories: ['extra-dir'],
      gitignored_files: [],
      gitignored_directories: [],
      truncated: false,
      next_cursor: null,
      total_count: 3,
    });

    const { result } = renderHook(() =>
      useFileTreeLazyLoading(
        createBaseOptions({
          files: ['page1.ts'],
          directories: [],
          rootPageInfo: {
            nextCursor: 'f:page1.ts',
            totalCount: 3,
            truncated: true,
          },
        })
      )
    );

    expect(result.current.directoryPages['']).toEqual({
      nextCursor: 'f:page1.ts',
      totalCount: 3,
      truncated: true,
    });

    await act(async () => {
      await result.current.loadMoreDirectory('');
    });

    expect(fileTreeApi.listDirectoryChildren).toHaveBeenCalledWith(
      WORKSPACE,
      '',
      { cursor: 'f:page1.ts', limit: FILE_TREE_PAGE_LIMIT }
    );
    expect(result.current.mergedFiles.slice().sort()).toEqual([
      'page1.ts',
      'page2.ts',
    ]);
    expect(result.current.mergedDirectories).toContain('extra-dir');
    expect(result.current.directoryPages['']).toEqual({
      nextCursor: null,
      totalCount: 3,
      truncated: false,
    });
  });

  it('enforces the 4-way concurrency cap when refreshToken increments', async () => {
    const dirs = ['r1', 'r2', 'r3', 'r4', 'r5', 'r6'];
    useFileTreeStore.getState().setExpandedFolders(WORKSPACE, new Set(dirs));

    const { rerender } = renderHook(
      (props: UseFileTreeLazyLoadingOptions) => useFileTreeLazyLoading(props),
      {
        initialProps: createBaseOptions({
          directories: dirs,
          refreshToken: 0,
        }),
      }
    );

    await waitFor(() => {
      expect(fileTreeApi.listDirectoryChildren).toHaveBeenCalledTimes(
        dirs.length
      );
    });
    vi.mocked(fileTreeApi.listDirectoryChildren).mockClear();

    let activeCount = 0;
    let maxActiveCount = 0;
    const resolvers: Array<() => void> = [];

    vi.mocked(fileTreeApi.listDirectoryChildren).mockImplementation(
      (_root, relPath) => {
        activeCount += 1;
        maxActiveCount = Math.max(maxActiveCount, activeCount);
        return new Promise<DirectoryChildrenResponse>((resolve) => {
          resolvers.push(() => {
            activeCount -= 1;
            resolve({
              files: [`${relPath}/refreshed.ts`],
              directories: [],
              gitignored_files: [],
              gitignored_directories: [],
              truncated: false,
            });
          });
        });
      }
    );

    rerender(
      createBaseOptions({
        directories: dirs,
        refreshToken: 1,
      })
    );

    await waitFor(() => {
      expect(resolvers).toHaveLength(FILE_TREE_REFRESH_CONCURRENCY);
    });
    expect(maxActiveCount).toBeLessThanOrEqual(FILE_TREE_REFRESH_CONCURRENCY);

    await act(async () => {
      resolvers.splice(0).forEach((fn) => fn());
    });
    await waitFor(() => {
      expect(resolvers).toHaveLength(2);
    });
    await act(async () => {
      resolvers.splice(0).forEach((fn) => fn());
    });

    expect(fileTreeApi.listDirectoryChildren).toHaveBeenCalledTimes(
      dirs.length
    );
    expect(maxActiveCount).toBeLessThanOrEqual(FILE_TREE_REFRESH_CONCURRENCY);
  });

  it('collapses target folder and all expanded descendants in collapseFolderSubtree', () => {
    const { result } = renderHook(() =>
      useFileTreeLazyLoading(
        createBaseOptions({
          files: [
            'src/index.ts',
            'src/a/index.ts',
            'src/a/b/file.ts',
            'src-other/index.ts',
            'docs/readme.md',
          ],
          directories: ['src', 'src/a', 'src/a/b', 'src-other', 'docs'],
          lazyLoadAllDirectories: false,
        })
      )
    );

    act(() => {
      result.current.setExpandedFolders(
        new Set(['src', 'src/a', 'src/a/b', 'src-other', 'docs'])
      );
    });

    act(() => {
      result.current.collapseFolderSubtree('src');
    });

    expect(Array.from(result.current.expandedFolders).sort()).toEqual([
      'docs',
      'src-other',
    ]);

    act(() => {
      result.current.expandFolderPath('src');
    });
    expect(result.current.expandedFolders.has('src')).toBe(true);
  });

  it('rebuilds the tree cleanly when compactFolders or showHiddenFiles toggles', () => {
    const { result } = renderHook(() =>
      useFileTreeLazyLoading(
        createBaseOptions({
          files: [
            'com/example/app/Main.java',
            '.env',
            '.github/workflows/ci.yml',
            'README.md',
          ],
          directories: [
            'com',
            'com/example',
            'com/example/app',
            '.github',
            '.github/workflows',
          ],
          lazyLoadAllDirectories: false,
        })
      )
    );

    // Defaults: compactFolders = true, showHiddenFiles = true
    expect(result.current.compactFolders).toBe(true);
    expect(result.current.showHiddenFiles).toBe(true);
    expect(result.current.nodes.map((node) => node.name)).toEqual([
      '.github.workflows',
      'com.example.app',
      '.env',
      'README.md',
    ]);

    // Disable compactFolders -> uncollapses chains
    act(() => {
      useFileTreeStore.getState().setCompactFolders(false);
    });
    expect(result.current.compactFolders).toBe(false);
    expect(result.current.nodes.map((node) => node.name)).toEqual([
      '.github',
      'com',
      '.env',
      'README.md',
    ]);
    const comNode = result.current.nodes.find((node) => node.path === 'com');
    expect(comNode?.children[0]?.path).toBe('com/example');
    expect(comNode?.children[0]?.children[0]?.path).toBe('com/example/app');

    // Disable showHiddenFiles -> hides dotfiles & dot-directories
    act(() => {
      useFileTreeStore.getState().setShowHiddenFiles(false);
    });
    expect(result.current.showHiddenFiles).toBe(false);
    expect(result.current.nodes.map((node) => node.name)).toEqual([
      'com',
      'README.md',
    ]);
  });

  it('auto-reveals ancestors and triggers lazy loads when activeFilePath changes and autoReveal is true', async () => {
    const onRevealSelect = vi.fn();
    vi.mocked(fileTreeApi.listDirectoryChildren).mockImplementation(
      async (_root, relPath) => {
        if (relPath === 'src') {
          return {
            files: [],
            directories: ['src/components'],
            gitignored_files: [],
            gitignored_directories: [],
            truncated: false,
          };
        }
        if (relPath === 'src/components') {
          return {
            files: ['src/components/Button.tsx'],
            directories: [],
            gitignored_files: [],
            gitignored_directories: [],
            truncated: false,
          };
        }
        return {
          files: [],
          directories: [],
          gitignored_files: [],
          gitignored_directories: [],
          truncated: false,
        };
      }
    );

    const { result, rerender } = renderHook(
      (props: UseFileTreeLazyLoadingOptions) => useFileTreeLazyLoading(props),
      {
        initialProps: createBaseOptions({
          directories: ['src'],
          activeFilePath: null,
          onRevealSelect,
        }),
      }
    );

    expect(result.current.expandedFolders.size).toBe(0);
    expect(onRevealSelect).not.toHaveBeenCalled();

    rerender(
      createBaseOptions({
        directories: ['src'],
        activeFilePath: 'src/components/Button.tsx',
        onRevealSelect,
      })
    );

    await waitFor(() => {
      expect(result.current.expandedFolders.has('src')).toBe(true);
      expect(result.current.expandedFolders.has('src/components')).toBe(true);
    });
    expect(onRevealSelect).toHaveBeenCalledWith(
      'src/components/Button.tsx',
      'file'
    );
    await waitFor(() => {
      expect(fileTreeApi.listDirectoryChildren).toHaveBeenCalledWith(
        WORKSPACE,
        'src'
      );
      expect(fileTreeApi.listDirectoryChildren).toHaveBeenCalledWith(
        WORKSPACE,
        'src/components'
      );
    });

    // Manually collapsing should NOT re-expand when rerendering with same activeFilePath
    onRevealSelect.mockClear();
    act(() => {
      result.current.collapseFolderSubtree('src');
    });
    rerender(
      createBaseOptions({
        directories: ['src'],
        activeFilePath: 'src/components/Button.tsx',
        onRevealSelect,
      })
    );
    expect(result.current.expandedFolders.has('src')).toBe(false);
    expect(onRevealSelect).not.toHaveBeenCalled();

    // Disabling autoReveal prevents expanding when activeFilePath changes
    act(() => {
      useFileTreeStore.getState().setAutoReveal(false);
    });
    rerender(
      createBaseOptions({
        directories: ['src', 'docs'],
        activeFilePath: 'docs/guide/intro.md',
        onRevealSelect,
      })
    );
    expect(result.current.expandedFolders.has('docs')).toBe(false);
    expect(onRevealSelect).not.toHaveBeenCalled();
  });
});
