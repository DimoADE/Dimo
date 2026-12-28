import {
  act,
  cleanup,
  fireEvent,
  renderHook,
  waitFor,
} from '@testing-library/react';
import type {
  DragEvent as ReactDragEvent,
  PointerEvent as ReactPointerEvent,
  RefObject,
} from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { toast } from '@/components/ui/toast';
import { fileTreeApi } from '../../../lib/api';
import { clearCurrentDraggedFileReference } from '../../../utils/fileReferenceDrag';
import type { FileReferencePayload } from '../../../utils/fileReferences';
import {
  useFileTreeDragAndDrop,
  type UseFileTreeDragAndDropOptions,
} from './useFileTreeDragAndDrop';

vi.mock('../../../lib/api', () => ({
  fileTreeApi: {
    moveItem: vi.fn(),
    createDirectory: vi.fn(),
    saveFile: vi.fn(),
  },
}));

vi.mock('@/components/ui/toast', () => ({
  toast: {
    success: vi.fn(),
    error: vi.fn(),
  },
}));

function createFilePayload(
  relativePath: string,
  kind: 'file' | 'directory' = 'file'
): FileReferencePayload {
  const fileName = relativePath.split('/').pop() ?? relativePath;
  return {
    relativePath,
    fileName,
    kind,
  };
}

function createBaseOptions(
  overrides: Partial<UseFileTreeDragAndDropOptions> = {}
): UseFileTreeDragAndDropOptions {
  return {
    workspacePath: '/repo',
    resolvePath: (relativePath) =>
      relativePath ? `/repo/${relativePath}` : '/repo',
    setExpandedFolders: vi.fn(),
    setLazyListing: vi.fn(),
    setSelectedNodePath: vi.fn(),
    setSelectedNodeType: vi.fn(),
    closePreview: vi.fn(),
    loadLazyDirectoryChildren: vi.fn().mockResolvedValue({
      files: [],
      directories: [],
      truncated: false,
    }),
    onRenamePath: vi.fn(),
    onRefreshFiles: vi.fn(),
    onMoveRecorded: vi.fn(),
    ...overrides,
  };
}

function createDropTargetElement(path: string): HTMLDivElement {
  const el = document.createElement('div');
  el.setAttribute('data-file-tree-drop-path', path);
  document.body.appendChild(el);
  return el;
}

function createNativeDragEvent(
  options: {
    clientX?: number;
    clientY?: number;
    types?: string[];
    files?: File[];
    items?: unknown[];
    relatedTarget?: EventTarget | null;
    currentTarget?: HTMLElement;
  } = {}
) {
  const preventDefault = vi.fn();
  const dataTransfer = {
    types: options.types ?? ['Files'],
    files: options.files ?? [],
    items: options.items ?? [],
    dropEffect: 'none',
  };
  const currentTarget = options.currentTarget ?? document.createElement('div');
  return {
    preventDefault,
    clientX: options.clientX ?? 20,
    clientY: options.clientY ?? 20,
    dataTransfer,
    currentTarget,
    relatedTarget: options.relatedTarget ?? null,
  } as unknown as ReactDragEvent<HTMLElement>;
}

describe('useFileTreeDragAndDrop', () => {
  const originalElementFromPoint = document.elementFromPoint;
  const createdElements: HTMLElement[] = [];

  beforeEach(() => {
    clearCurrentDraggedFileReference();
    vi.mocked(fileTreeApi.moveItem).mockReset().mockResolvedValue('');
    vi.mocked(fileTreeApi.createDirectory).mockReset().mockResolvedValue();
    vi.mocked(fileTreeApi.saveFile).mockReset().mockResolvedValue();
    vi.mocked(toast.success).mockReset();
    vi.mocked(toast.error).mockReset();
  });

  afterEach(() => {
    cleanup();
    clearCurrentDraggedFileReference();
    vi.useRealTimers();
    document.elementFromPoint = originalElementFromPoint;
    while (createdElements.length > 0) {
      createdElements.pop()?.remove();
    }
  });

  describe('hover auto-expand', () => {
    it('auto-expands a collapsed folder after 500ms of internal pointer drag hover', () => {
      vi.useFakeTimers();

      const folderEl = createDropTargetElement('src');
      createdElements.push(folderEl);
      document.elementFromPoint = vi.fn(() => folderEl);

      let expanded = new Set<string>();
      const setExpandedFolders = vi.fn(
        (update: Set<string> | ((prev: Set<string>) => Set<string>)) => {
          expanded = typeof update === 'function' ? update(expanded) : update;
        }
      );
      const loadLazyDirectoryChildren = vi.fn().mockResolvedValue({
        files: [],
        directories: [],
        truncated: false,
      });

      const options = createBaseOptions({
        expandedFolders: expanded,
        setExpandedFolders,
        loadLazyDirectoryChildren,
      });

      const { result } = renderHook(() => useFileTreeDragAndDrop(options));

      act(() => {
        result.current.beginPointerDrag(createFilePayload('readme.md'), {
          button: 0,
          clientX: 10,
          clientY: 10,
        } as ReactPointerEvent);
      });

      act(() => {
        fireEvent.pointerMove(window, { clientX: 50, clientY: 50 });
      });

      act(() => {
        vi.advanceTimersByTime(499);
      });
      expect(setExpandedFolders).not.toHaveBeenCalled();
      expect(loadLazyDirectoryChildren).not.toHaveBeenCalled();

      act(() => {
        vi.advanceTimersByTime(1);
      });
      expect(setExpandedFolders).toHaveBeenCalledTimes(1);
      expect(expanded.has('src')).toBe(true);
      expect(loadLazyDirectoryChildren).toHaveBeenCalledWith('src');

      act(() => {
        fireEvent.pointerCancel(window, { clientX: 50, clientY: 50 });
      });
    });

    it('cancels hover auto-expand if pointer moves away before 500ms', () => {
      vi.useFakeTimers();

      const folderEl = createDropTargetElement('src');
      const blankEl = document.createElement('div');
      document.body.appendChild(blankEl);
      createdElements.push(folderEl, blankEl);

      let hoveredEl: HTMLElement = folderEl;
      document.elementFromPoint = vi.fn(() => hoveredEl);

      const options = createBaseOptions({
        expandedFolders: new Set(),
      });

      const { result } = renderHook(() => useFileTreeDragAndDrop(options));

      act(() => {
        result.current.beginPointerDrag(createFilePayload('readme.md'), {
          button: 0,
          clientX: 10,
          clientY: 10,
        } as ReactPointerEvent);
      });

      act(() => {
        fireEvent.pointerMove(window, { clientX: 40, clientY: 40 });
      });

      act(() => {
        vi.advanceTimersByTime(300);
      });

      hoveredEl = blankEl;
      act(() => {
        fireEvent.pointerMove(window, { clientX: 60, clientY: 80 });
      });

      act(() => {
        vi.advanceTimersByTime(500);
      });

      expect(options.setExpandedFolders).not.toHaveBeenCalled();
      expect(options.loadLazyDirectoryChildren).not.toHaveBeenCalled();

      act(() => {
        fireEvent.pointerCancel(window, { clientX: 60, clientY: 80 });
      });
    });

    it('auto-expands a collapsed folder during native OS dragover and cancels on dragleave', () => {
      vi.useFakeTimers();

      const folderEl = createDropTargetElement('assets');
      createdElements.push(folderEl);
      document.elementFromPoint = vi.fn(() => folderEl);

      const options = createBaseOptions({
        expandedFolders: new Set(),
      });

      const { result } = renderHook(() => useFileTreeDragAndDrop(options));
      const container = document.createElement('div');
      createdElements.push(container);
      document.body.appendChild(container);

      act(() => {
        result.current.handleNativeDragOver(
          createNativeDragEvent({ currentTarget: container })
        );
      });

      expect(result.current.isExternalDragActive).toBe(true);
      expect(result.current.nativeDropTargetPath).toBe('assets');

      act(() => {
        vi.advanceTimersByTime(300);
      });

      act(() => {
        result.current.handleNativeDragLeave(
          createNativeDragEvent({
            currentTarget: container,
            relatedTarget: document.body,
          })
        );
      });

      expect(result.current.isExternalDragActive).toBe(false);
      expect(result.current.nativeDropTargetPath).toBeNull();

      act(() => {
        vi.advanceTimersByTime(500);
      });

      expect(options.setExpandedFolders).not.toHaveBeenCalled();
      expect(options.loadLazyDirectoryChildren).not.toHaveBeenCalled();

      // Now hover for full 500ms without leaving
      act(() => {
        result.current.handleNativeDragOver(
          createNativeDragEvent({ currentTarget: container })
        );
      });

      act(() => {
        vi.advanceTimersByTime(500);
      });

      expect(options.setExpandedFolders).toHaveBeenCalledTimes(1);
      expect(options.loadLazyDirectoryChildren).toHaveBeenCalledWith('assets');
    });
  });

  describe('external OS file drop import', () => {
    it('imports dropped files into the hovered target folder using base64 encoding', async () => {
      const folderEl = createDropTargetElement('src');
      createdElements.push(folderEl);
      document.elementFromPoint = vi.fn(() => folderEl);

      const options = createBaseOptions();
      const { result } = renderHook(() => useFileTreeDragAndDrop(options));

      const file = new File(['hello world'], 'hello.txt', {
        type: 'text/plain',
      });

      const dropEvent = createNativeDragEvent({
        clientX: 30,
        clientY: 40,
        files: [file],
      });

      act(() => {
        result.current.handleNativeDrop(dropEvent);
      });

      expect(dropEvent.preventDefault).toHaveBeenCalledTimes(1);

      await waitFor(() => {
        expect(fileTreeApi.saveFile).toHaveBeenCalledWith(
          '/repo/src/hello.txt',
          btoa('hello world'),
          { encoding: 'base64' }
        );
      });

      expect(options.loadLazyDirectoryChildren).toHaveBeenCalledWith('src', {
        force: true,
      });
      expect(options.onRefreshFiles).toHaveBeenCalledTimes(1);
      expect(toast.success).toHaveBeenCalledTimes(1);
    });

    it('imports dropped files into workspace root when dropped on blank area', async () => {
      const blankEl = document.createElement('div');
      document.body.appendChild(blankEl);
      createdElements.push(blankEl);
      document.elementFromPoint = vi.fn(() => blankEl);

      const options = createBaseOptions();
      const { result } = renderHook(() => useFileTreeDragAndDrop(options));

      const file = new File(['root data'], 'notes.md', {
        type: 'text/markdown',
      });

      act(() => {
        result.current.handleNativeDrop(
          createNativeDragEvent({
            files: [file],
          })
        );
      });

      await waitFor(() => {
        expect(fileTreeApi.saveFile).toHaveBeenCalledWith(
          '/repo/notes.md',
          btoa('root data'),
          { encoding: 'base64' }
        );
      });

      expect(options.loadLazyDirectoryChildren).toHaveBeenCalledWith('', {
        force: true,
      });
      expect(options.onRefreshFiles).toHaveBeenCalledTimes(1);
    });

    it('recursively imports dropped directories via webkitGetAsEntry and creates parent folders', async () => {
      const folderEl = createDropTargetElement('docs');
      createdElements.push(folderEl);
      document.elementFromPoint = vi.fn(() => folderEl);

      const options = createBaseOptions();
      const { result } = renderHook(() => useFileTreeDragAndDrop(options));

      const nestedFile = new File(['nested content'], 'guide.md', {
        type: 'text/markdown',
      });

      const fileEntry = {
        isFile: true,
        isDirectory: false,
        name: 'guide.md',
        file: (cb: (f: File) => void) => cb(nestedFile),
      };

      const unsafeEntry = {
        isFile: true,
        isDirectory: false,
        name: '../evil.txt',
        file: (cb: (f: File) => void) => cb(new File(['bad'], 'evil.txt')),
      };

      let readCount = 0;
      const dirEntry = {
        isFile: false,
        isDirectory: true,
        name: 'guides',
        createReader: () => ({
          readEntries: (cb: (entries: unknown[]) => void) => {
            if (readCount === 0) {
              readCount += 1;
              cb([fileEntry, unsafeEntry]);
            } else {
              cb([]);
            }
          },
        }),
      };

      const dropEvent = createNativeDragEvent({
        items: [{ webkitGetAsEntry: () => dirEntry }],
      });

      act(() => {
        result.current.handleNativeDrop(dropEvent);
      });

      await waitFor(() => {
        expect(fileTreeApi.createDirectory).toHaveBeenCalledWith(
          '/repo/docs/guides'
        );
        expect(fileTreeApi.saveFile).toHaveBeenCalledWith(
          '/repo/docs/guides/guide.md',
          btoa('nested content'),
          { encoding: 'base64' }
        );
      });

      expect(fileTreeApi.saveFile).toHaveBeenCalledTimes(1);
    });
  });

  describe('multi-item internal drag and move', () => {
    it('moves all non-redundant selected items, sets overlay itemCount, and invokes onMoveRecorded', async () => {
      const destEl = createDropTargetElement('archive');
      createdElements.push(destEl);
      document.elementFromPoint = vi.fn(() => destEl);

      const selectedPaths = new Set([
        'src',
        'src/child.ts', // descendant of 'src' — should be skipped
        'readme.md',
      ]);

      const options = createBaseOptions({ selectedPaths });
      const { result } = renderHook(() => useFileTreeDragAndDrop(options));

      act(() => {
        result.current.beginPointerDrag(createFilePayload('readme.md'), {
          button: 0,
          clientX: 10,
          clientY: 10,
        } as ReactPointerEvent);
      });

      act(() => {
        fireEvent.pointerMove(window, { clientX: 40, clientY: 60 });
      });

      expect(result.current.dropTargetPath).toBe('archive');
      expect(result.current.dragOverlay).toEqual({
        payload: createFilePayload('readme.md'),
        x: 40,
        y: 60,
        itemCount: 2,
      });

      act(() => {
        fireEvent.pointerUp(window, { clientX: 40, clientY: 60 });
      });

      await waitFor(() => {
        expect(fileTreeApi.moveItem).toHaveBeenCalledTimes(2);
      });

      expect(fileTreeApi.moveItem).toHaveBeenNthCalledWith(
        1,
        '/repo/src',
        '/repo/archive/src'
      );
      expect(fileTreeApi.moveItem).toHaveBeenNthCalledWith(
        2,
        '/repo/readme.md',
        '/repo/archive/readme.md'
      );

      expect(options.onMoveRecorded).toHaveBeenCalledTimes(2);
      expect(options.onMoveRecorded).toHaveBeenNthCalledWith(
        1,
        'src',
        'archive/src'
      );
      expect(options.onMoveRecorded).toHaveBeenNthCalledWith(
        2,
        'readme.md',
        'archive/readme.md'
      );
      expect(options.onRefreshFiles).toHaveBeenCalledTimes(1);
    });
  });

  describe('edge auto-scroll', () => {
    it('scrolls the container when dragging near top or bottom edges and stops on pointerup', () => {
      const rafCallbacks: FrameRequestCallback[] = [];
      const rafSpy = vi
        .spyOn(window, 'requestAnimationFrame')
        .mockImplementation((cb) => {
          rafCallbacks.push(cb);
          return rafCallbacks.length;
        });
      const cancelRafSpy = vi
        .spyOn(window, 'cancelAnimationFrame')
        .mockImplementation(() => {});

      const scrollContainer = document.createElement('div');
      scrollContainer.scrollTop = 100;
      scrollContainer.getBoundingClientRect = () =>
        ({
          top: 100,
          bottom: 300,
          left: 0,
          right: 200,
          width: 200,
          height: 200,
          x: 0,
          y: 100,
          toJSON: () => ({}),
        }) as DOMRect;
      document.body.appendChild(scrollContainer);
      createdElements.push(scrollContainer);
      document.elementFromPoint = vi.fn(() => scrollContainer);

      const scrollContainerRef: RefObject<HTMLElement | null> = {
        current: scrollContainer,
      };
      const options = createBaseOptions({ scrollContainerRef });
      const { result } = renderHook(() => useFileTreeDragAndDrop(options));

      act(() => {
        result.current.beginPointerDrag(createFilePayload('readme.md'), {
          button: 0,
          clientX: 20,
          clientY: 200,
        } as ReactPointerEvent);
      });

      // Move near bottom edge (within 36px of bottom = 300)
      act(() => {
        fireEvent.pointerMove(window, { clientX: 20, clientY: 290 });
      });

      expect(rafSpy).toHaveBeenCalled();
      act(() => {
        rafCallbacks.shift()?.(16);
      });
      expect(scrollContainer.scrollTop).toBeGreaterThan(100);

      // Move to middle — stops auto-scroll
      act(() => {
        fireEvent.pointerMove(window, { clientX: 20, clientY: 200 });
      });
      expect(cancelRafSpy).toHaveBeenCalled();

      // Move near top edge (within 36px of top = 100)
      const prevTop = scrollContainer.scrollTop;
      act(() => {
        fireEvent.pointerMove(window, { clientX: 20, clientY: 105 });
      });
      act(() => {
        rafCallbacks.shift()?.(32);
      });
      expect(scrollContainer.scrollTop).toBeLessThan(prevTop);

      act(() => {
        fireEvent.pointerUp(window, { clientX: 20, clientY: 105 });
      });

      rafSpy.mockRestore();
      cancelRafSpy.mockRestore();
    });
  });
});
