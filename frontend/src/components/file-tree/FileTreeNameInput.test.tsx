import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { ReactElement } from 'react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { AppContextMenuHost } from '@/components/context-menu';
import { fileTreeApi } from '../../lib/api';
import { FileTreeNameInput } from './FileTreeNameInput';
import { FileTreePanel } from './FileTreePanel';
import {
  collectAncestorDirectoryPaths,
  isInvalidFileTreeRelativePath,
} from './panel/fileTreePathHelpers';

vi.mock('../../lib/api', () => ({
  desktopApi: {
    openPath: vi.fn(),
    revealInFileManager: vi.fn(),
  },
  fileTreeApi: {
    copyItem: vi.fn(),
    createDirectory: vi.fn(),
    getTree: vi.fn(),
    listDirectoryChildren: vi.fn(),
    moveItem: vi.fn(),
    saveFile: vi.fn(),
    searchText: vi.fn(),
    trashItem: vi.fn(),
  },
}));

function renderTree(element: ReactElement) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return render(
    <QueryClientProvider client={queryClient}>
      <AppContextMenuHost>{element}</AppContextMenuHost>
    </QueryClientProvider>
  );
}

describe('FileTreeNameInput', () => {
  it('renders the compact focused field, nested badge, and linked error alert', () => {
    const { container } = render(
      <FileTreeNameInput
        label="新建文件"
        value="hooks/useTree.ts"
        placeholder="untitled"
        depth={2}
        nestedPathBadge="自动建目录"
        error="请输入有效路径"
        onChange={vi.fn()}
        onConfirm={vi.fn().mockResolvedValue(undefined)}
        onCancel={vi.fn()}
      />
    );

    const input = screen.getByRole('textbox', { name: '新建文件' });
    const field = container.querySelector('.file-tree-name-field');
    const alert = screen.getByRole('alert');

    expect(field).not.toBeNull();
    expect(field).toHaveClass('is-invalid');
    expect(field?.contains(input)).toBe(true);
    expect(screen.getByText('自动建目录')).toBeInTheDocument();
    expect(alert).toHaveTextContent('请输入有效路径');
    expect(input).toHaveAttribute('aria-invalid', 'true');
    expect(input).toHaveAttribute('aria-describedby', alert.id);
  });

  it('confirms on Enter and cancels on Escape', async () => {
    const onConfirm = vi.fn().mockResolvedValue(undefined);
    const onCancel = vi.fn();

    render(
      <FileTreeNameInput
        label="新建文件"
        value="Button.tsx"
        onChange={vi.fn()}
        onConfirm={onConfirm}
        onCancel={onCancel}
      />
    );

    const input = screen.getByRole('textbox', { name: '新建文件' });
    fireEvent.keyDown(input, { key: 'Enter' });
    await waitFor(() => expect(onConfirm).toHaveBeenCalledTimes(1));

    fireEvent.keyDown(input, { key: 'Escape' });
    expect(onCancel).toHaveBeenCalledTimes(1);
  });
});

describe('fileTreePathHelpers nested path helpers', () => {
  it('validates nested relative paths cleanly', () => {
    expect(isInvalidFileTreeRelativePath('Button.tsx')).toBe(false);
    expect(isInvalidFileTreeRelativePath('hooks/useTree.ts')).toBe(false);
    expect(isInvalidFileTreeRelativePath('a/b/c')).toBe(false);

    expect(isInvalidFileTreeRelativePath('')).toBe(true);
    expect(isInvalidFileTreeRelativePath('/leading.ts')).toBe(true);
    expect(isInvalidFileTreeRelativePath('trailing/')).toBe(true);
    expect(isInvalidFileTreeRelativePath('a//b.ts')).toBe(true);
    expect(isInvalidFileTreeRelativePath('../escape.ts')).toBe(true);
    expect(isInvalidFileTreeRelativePath('bad:name.ts')).toBe(true);
  });

  it('collects ancestor directories in creation order', () => {
    expect(collectAncestorDirectoryPaths('file.ts')).toEqual([]);
    expect(collectAncestorDirectoryPaths('src/hooks/useTree.ts')).toEqual([
      'src',
      'src/hooks',
    ]);
  });
});

describe('FileTreePanel inline creation flow', () => {
  beforeEach(() => {
    vi.mocked(fileTreeApi.createDirectory)
      .mockReset()
      .mockResolvedValue(undefined);
    vi.mocked(fileTreeApi.saveFile).mockReset().mockResolvedValue(undefined);
    vi.mocked(fileTreeApi.listDirectoryChildren)
      .mockReset()
      .mockResolvedValue({
        files: [],
        directories: [],
        gitignored_files: [],
        gitignored_directories: [],
        truncated: false,
      });
  });

  it('shows nested badge and creates parent directories before saving a nested new file', async () => {
    renderTree(
      <FileTreePanel
        workspacePath="/repo"
        files={['readme.md']}
        directories={['src']}
        isLoading={false}
      />
    );

    fireEvent.contextMenu(screen.getByRole('button', { name: /src/ }));
    fireEvent.click(screen.getByRole('button', { name: '新建文件' }));

    const input = screen.getByRole('textbox', { name: '新建文件' });
    fireEvent.change(input, { target: { value: 'hooks/useTree.ts' } });
    expect(screen.getByText('自动建目录')).toBeInTheDocument();

    fireEvent.keyDown(input, { key: 'Enter' });

    await waitFor(() => {
      expect(fileTreeApi.createDirectory).toHaveBeenCalledWith(
        '/repo/src/hooks'
      );
      expect(fileTreeApi.saveFile).toHaveBeenCalledWith(
        '/repo/src/hooks/useTree.ts',
        ''
      );
    });
  });

  it('shows an inline validation alert when creating a file with reserved characters', async () => {
    renderTree(
      <FileTreePanel
        workspacePath="/repo"
        files={['readme.md']}
        directories={[]}
        isLoading={false}
      />
    );

    fireEvent.click(screen.getByRole('button', { name: '更多操作' }));
    fireEvent.mouseEnter(screen.getByRole('button', { name: '新建' }));
    fireEvent.click(screen.getByRole('button', { name: '新建文件' }));

    const input = screen.getByRole('textbox', { name: '新建文件' });
    fireEvent.change(input, { target: { value: 'bad:name.ts' } });
    fireEvent.keyDown(input, { key: 'Enter' });

    expect(await screen.findByRole('alert')).toBeInTheDocument();
    expect(fileTreeApi.saveFile).not.toHaveBeenCalled();
  });
});
