import { useCallback, useEffect, useRef, useState } from 'react';
import type {
  DragEvent as ReactDragEvent,
  PointerEvent as ReactPointerEvent,
  RefObject,
} from 'react';
import { useTranslation } from 'react-i18next';
import { toast } from '@/components/ui/toast';
import { getCanvasWorkspaceController } from '@/components/kanban/canvas/canvasWorkspaceBridge';
import {
  hitElementFromPoint,
  isPointOverCanvasDrop,
} from '@/components/kanban/session-hub/sessionListDrag';
import { fileToBase64 } from '@/lib/api/misc';
import { PANEL_IDS } from '@/stores/useLayoutStore';
import { fileTreeApi } from '../../../lib/api';
import type { FileReferencePayload } from '../../../utils/fileReferences';
import {
  clearCurrentDraggedFileReference,
  getFileReferenceDragState,
  setCurrentDraggedFileReference,
  subscribeFileReferenceDrag,
  updateFileReferenceDragPointer,
} from '../../../utils/fileReferenceDrag';
import {
  resolveFileTreeAbsolutePath,
  type FileTreeLazyListing,
} from '../file-tree-utils';
import {
  buildMoveDestinationRelativePath,
  canDropFileReferenceIntoDirectory,
  collectAncestorDirectoryPaths,
  getParentDirectoryPath,
  remapLazyListingPaths,
  remapPathSet,
} from './fileTreePathHelpers';
import type { LoadLazyDirectoryChildrenResult } from './useFileTreeLazyLoading';

const HOVER_AUTO_EXPAND_DELAY_MS = 500;
const EDGE_SCROLL_THRESHOLD_PX = 36;
const EDGE_SCROLL_MAX_SPEED_PX_PER_FRAME = 14;

export interface FileTreeDragOverlayState {
  payload: FileReferencePayload;
  x: number;
  y: number;
  itemCount?: number;
}

export interface UseFileTreeDragAndDropOptions {
  workspacePath: string;
  resolvePath: (relativePath: string) => string;
  setExpandedFolders: (
    update: Set<string> | ((previous: Set<string>) => Set<string>)
  ) => void;
  setLazyListing: (
    update:
      | FileTreeLazyListing
      | ((previous: FileTreeLazyListing) => FileTreeLazyListing)
  ) => void;
  setSelectedNodePath: (path: string | null) => void;
  setSelectedNodeType: (type: 'file' | 'folder' | null) => void;
  closePreview: () => void;
  loadLazyDirectoryChildren: (
    path: string,
    options?: { force?: boolean }
  ) => Promise<LoadLazyDirectoryChildrenResult>;
  onRenamePath?: (oldPath: string, newPath: string) => void;
  onRefreshFiles?: () => void;
  selectedPaths?: ReadonlySet<string>;
  expandedFolders?: ReadonlySet<string>;
  scrollContainerRef?: RefObject<HTMLElement | null>;
  onMoveRecorded?: (
    sourceRelativePath: string,
    nextRelativePath: string
  ) => void;
}

interface WebkitFileSystemEntry {
  isFile: boolean;
  isDirectory: boolean;
  name: string;
}

interface WebkitFileSystemFileEntry extends WebkitFileSystemEntry {
  isFile: true;
  isDirectory: false;
  file: (
    successCallback: (file: File) => void,
    errorCallback?: (error: DOMException) => void
  ) => void;
}

interface WebkitFileSystemDirectoryReader {
  readEntries: (
    successCallback: (entries: WebkitFileSystemEntry[]) => void,
    errorCallback?: (error: DOMException) => void
  ) => void;
}

interface WebkitFileSystemDirectoryEntry extends WebkitFileSystemEntry {
  isFile: false;
  isDirectory: true;
  createReader: () => WebkitFileSystemDirectoryReader;
}

interface ExtractedDroppedFile {
  relativePath: string;
  file: File;
}

interface ExtractedDroppedItems {
  files: ExtractedDroppedFile[];
  directories: string[];
}

function resolveDropTargetPathFromPoint(x: number, y: number): string | null {
  if (typeof document === 'undefined') {
    return null;
  }
  const element = document.elementFromPoint(x, y);
  if (!(element instanceof HTMLElement)) {
    return null;
  }
  const dropTarget = element.closest('[data-file-tree-drop-path]');
  if (!(dropTarget instanceof HTMLElement)) {
    return null;
  }
  return dropTarget.getAttribute('data-file-tree-drop-path');
}

function dispatchDropToExternalZone(x: number, y: number): boolean {
  if (typeof document === 'undefined') {
    return false;
  }
  const state = getFileReferenceDragState();
  if (!state.payload) {
    return false;
  }
  const element = document.elementFromPoint(x, y);
  if (!(element instanceof HTMLElement)) {
    return false;
  }
  const dropZone = element.closest('[data-file-reference-drop-zone]');
  if (!(dropZone instanceof HTMLElement)) {
    return false;
  }
  dropZone.dispatchEvent(
    new CustomEvent('vibe-file-reference-drop', {
      detail: state.payload,
      bubbles: false,
    })
  );
  return true;
}

function collectTopLevelSelectedPaths(
  selectedPaths: ReadonlySet<string>
): string[] {
  const nonEmpty = Array.from(selectedPaths).filter((path) => path.length > 0);
  const pathSet = new Set(nonEmpty);
  return nonEmpty.filter((path) => {
    let slashIndex = path.lastIndexOf('/');
    while (slashIndex > 0) {
      const ancestor = path.slice(0, slashIndex);
      if (pathSet.has(ancestor)) {
        return false;
      }
      slashIndex = ancestor.lastIndexOf('/');
    }
    return true;
  });
}

function canDropPathIntoDirectory(
  sourcePath: string,
  targetDirectoryPath: string
): boolean {
  if (!sourcePath) {
    return false;
  }
  if (sourcePath === targetDirectoryPath) {
    return false;
  }
  if (targetDirectoryPath.startsWith(`${sourcePath}/`)) {
    return false;
  }
  if (getParentDirectoryPath(sourcePath) === targetDirectoryPath) {
    return false;
  }
  return true;
}

function canDropDragSelectionIntoDirectory(
  dragged: FileReferencePayload | null,
  batchPaths: readonly string[] | null,
  targetDirectoryPath: string
): boolean {
  if (!dragged) {
    return false;
  }
  if (batchPaths && batchPaths.length > 0) {
    if (
      batchPaths.some(
        (path) =>
          path === targetDirectoryPath ||
          targetDirectoryPath.startsWith(`${path}/`)
      )
    ) {
      return false;
    }
    return batchPaths.some((path) =>
      canDropPathIntoDirectory(path, targetDirectoryPath)
    );
  }
  return (
    canDropFileReferenceIntoDirectory(dragged, targetDirectoryPath) &&
    getParentDirectoryPath(dragged.relativePath) !== targetDirectoryPath
  );
}

function isHoveredPathWithinDraggedSelection(
  hoveredPath: string,
  dragged: FileReferencePayload,
  batchPaths: readonly string[] | null
): boolean {
  const paths =
    batchPaths && batchPaths.length > 0 ? batchPaths : [dragged.relativePath];
  return paths.some(
    (path) =>
      path.length > 0 &&
      (hoveredPath === path || hoveredPath.startsWith(`${path}/`))
  );
}

function hasFileTransfer(
  dataTransfer: DataTransfer | null | undefined
): boolean {
  if (!dataTransfer?.types) {
    return false;
  }
  return Array.from(dataTransfer.types).includes('Files');
}

function sanitizeImportedRelativePath(rawPath: string): string | null {
  const normalized = rawPath
    .replace(/\\/g, '/')
    .replace(/^\/+/, '')
    .replace(/\/+$/, '');
  if (!normalized) {
    return null;
  }
  const segments = normalized.split('/').filter(Boolean);
  if (
    segments.length === 0 ||
    segments.some(
      (segment) => segment === '.' || segment === '..' || segment.includes('\0')
    )
  ) {
    return null;
  }
  return segments.join('/');
}

function isFileEntry(
  entry: WebkitFileSystemEntry
): entry is WebkitFileSystemFileEntry {
  return (
    entry.isFile &&
    typeof (entry as WebkitFileSystemFileEntry).file === 'function'
  );
}

function isDirectoryEntry(
  entry: WebkitFileSystemEntry
): entry is WebkitFileSystemDirectoryEntry {
  return (
    entry.isDirectory &&
    typeof (entry as WebkitFileSystemDirectoryEntry).createReader === 'function'
  );
}

function readAllDirectoryEntries(
  directoryEntry: WebkitFileSystemDirectoryEntry
): Promise<WebkitFileSystemEntry[]> {
  const reader = directoryEntry.createReader();
  return new Promise((resolve, reject) => {
    const collected: WebkitFileSystemEntry[] = [];
    const readBatch = () => {
      reader.readEntries(
        (batch) => {
          if (batch.length === 0) {
            resolve(collected);
            return;
          }
          collected.push(...batch);
          readBatch();
        },
        (error) => reject(error)
      );
    };
    readBatch();
  });
}

async function collectEntryItems(
  entry: WebkitFileSystemEntry,
  prefix: string,
  target: ExtractedDroppedItems
): Promise<void> {
  const entryPath = prefix ? `${prefix}/${entry.name}` : entry.name;
  const sanitizedPath = sanitizeImportedRelativePath(entryPath);
  if (!sanitizedPath) {
    return;
  }

  if (isFileEntry(entry)) {
    const file = await new Promise<File>((resolve, reject) => {
      entry.file(resolve, reject);
    });
    target.files.push({ relativePath: sanitizedPath, file });
    return;
  }

  if (isDirectoryEntry(entry)) {
    target.directories.push(sanitizedPath);
    const children = await readAllDirectoryEntries(entry);
    for (const child of children) {
      await collectEntryItems(child, sanitizedPath, target);
    }
  }
}

function snapshotDroppedDataTransfer(dataTransfer: DataTransfer): {
  entries: WebkitFileSystemEntry[];
  fallbackFiles: File[];
} {
  const entries: WebkitFileSystemEntry[] = [];
  if (dataTransfer.items) {
    for (const item of Array.from(dataTransfer.items)) {
      if (typeof item.webkitGetAsEntry === 'function') {
        const entry = item.webkitGetAsEntry() as WebkitFileSystemEntry | null;
        if (entry) {
          entries.push(entry);
        }
      }
    }
  }
  const fallbackFiles = dataTransfer.files
    ? Array.from(dataTransfer.files)
    : [];
  return { entries, fallbackFiles };
}

async function extractDroppedItems(
  entries: readonly WebkitFileSystemEntry[],
  fallbackFiles: readonly File[]
): Promise<ExtractedDroppedItems> {
  const extracted: ExtractedDroppedItems = {
    files: [],
    directories: [],
  };

  if (entries.length > 0) {
    for (const entry of entries) {
      await collectEntryItems(entry, '', extracted);
    }
    return extracted;
  }

  for (const file of fallbackFiles) {
    const rawPath =
      file.webkitRelativePath && file.webkitRelativePath.length > 0
        ? file.webkitRelativePath
        : file.name;
    const sanitizedPath = sanitizeImportedRelativePath(rawPath);
    if (sanitizedPath) {
      extracted.files.push({ relativePath: sanitizedPath, file });
    }
  }

  return extracted;
}

async function readFileAsBase64(file: File): Promise<string> {
  if (typeof file.arrayBuffer === 'function') {
    return fileToBase64(file);
  }
  return new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const result = typeof reader.result === 'string' ? reader.result : '';
      const commaIndex = result.indexOf(',');
      resolve(commaIndex >= 0 ? result.slice(commaIndex + 1) : result);
    };
    reader.onerror = () => {
      reject(reader.error ?? new Error('Failed to read dropped file'));
    };
    reader.readAsDataURL(file);
  });
}

export function useFileTreeDragAndDrop({
  workspacePath,
  resolvePath,
  setExpandedFolders,
  setLazyListing,
  setSelectedNodePath,
  setSelectedNodeType,
  closePreview,
  loadLazyDirectoryChildren,
  onRenamePath,
  onRefreshFiles,
  selectedPaths,
  expandedFolders,
  scrollContainerRef,
  onMoveRecorded,
}: UseFileTreeDragAndDropOptions) {
  const { t } = useTranslation(['panels', 'common']);

  const [dropTargetPath, setDropTargetPath] = useState<string | null>(null);
  const [dragOverlay, setDragOverlay] =
    useState<FileTreeDragOverlayState | null>(null);
  const [nativeDropTargetPath, setNativeDropTargetPath] = useState<
    string | null
  >(null);
  const [isExternalDragActive, setIsExternalDragActive] = useState(false);

  const selectedPathsRef = useRef<ReadonlySet<string> | undefined>(
    selectedPaths
  );
  selectedPathsRef.current = selectedPaths;

  const expandedFoldersRef = useRef<ReadonlySet<string> | undefined>(
    expandedFolders
  );
  expandedFoldersRef.current = expandedFolders;

  const scrollContainerRefRef = useRef<
    RefObject<HTMLElement | null> | undefined
  >(scrollContainerRef);
  scrollContainerRefRef.current = scrollContainerRef;

  const dragCandidateRef = useRef<{
    payload: FileReferencePayload;
    batchPaths: string[] | null;
    startX: number;
    startY: number;
  } | null>(null);
  const activeBatchPathsRef = useRef<string[] | null>(null);
  // Abort controller for the active custom drag's window listeners, so they are
  // removed if the panel unmounts mid-drag (pointerup would never fire).
  const dragAbortRef = useRef<AbortController | null>(null);
  const suppressClickPathRef = useRef<string | null>(null);

  const hoverExpandTimerRef = useRef<ReturnType<typeof setTimeout> | null>(
    null
  );
  const hoverExpandTargetRef = useRef<string | null>(null);

  const edgeScrollRafRef = useRef<number | null>(null);
  const edgeScrollVelocityRef = useRef<number>(0);

  const clearHoverExpandTimer = useCallback(() => {
    if (hoverExpandTimerRef.current !== null) {
      clearTimeout(hoverExpandTimerRef.current);
      hoverExpandTimerRef.current = null;
    }
    hoverExpandTargetRef.current = null;
  }, []);

  const scheduleHoverExpand = useCallback(
    (hoveredPath: string | null) => {
      if (!hoveredPath || expandedFoldersRef.current?.has(hoveredPath)) {
        clearHoverExpandTimer();
        return;
      }

      if (hoverExpandTargetRef.current === hoveredPath) {
        return;
      }

      clearHoverExpandTimer();
      hoverExpandTargetRef.current = hoveredPath;
      hoverExpandTimerRef.current = setTimeout(() => {
        hoverExpandTimerRef.current = null;
        const target = hoverExpandTargetRef.current;
        hoverExpandTargetRef.current = null;
        if (!target || expandedFoldersRef.current?.has(target)) {
          return;
        }
        setExpandedFolders((prev) => {
          if (prev.has(target)) {
            return prev;
          }
          const next = new Set(prev);
          next.add(target);
          return next;
        });
        void loadLazyDirectoryChildren(target);
      }, HOVER_AUTO_EXPAND_DELAY_MS);
    },
    [clearHoverExpandTimer, loadLazyDirectoryChildren, setExpandedFolders]
  );

  const stopEdgeAutoScroll = useCallback(() => {
    edgeScrollVelocityRef.current = 0;
    if (edgeScrollRafRef.current !== null) {
      cancelAnimationFrame(edgeScrollRafRef.current);
      edgeScrollRafRef.current = null;
    }
  }, []);

  const updateEdgeAutoScroll = useCallback(
    (clientY: number) => {
      const container = scrollContainerRefRef.current?.current ?? null;
      if (!container) {
        stopEdgeAutoScroll();
        return;
      }

      const rect = container.getBoundingClientRect();
      if (rect.height <= 0) {
        stopEdgeAutoScroll();
        return;
      }

      const distanceFromTop = clientY - rect.top;
      const distanceFromBottom = rect.bottom - clientY;

      let velocity = 0;
      if (distanceFromTop >= 0 && distanceFromTop < EDGE_SCROLL_THRESHOLD_PX) {
        const ratio =
          (EDGE_SCROLL_THRESHOLD_PX - distanceFromTop) /
          EDGE_SCROLL_THRESHOLD_PX;
        velocity = -Math.max(1, ratio * EDGE_SCROLL_MAX_SPEED_PX_PER_FRAME);
      } else if (
        distanceFromBottom >= 0 &&
        distanceFromBottom < EDGE_SCROLL_THRESHOLD_PX
      ) {
        const ratio =
          (EDGE_SCROLL_THRESHOLD_PX - distanceFromBottom) /
          EDGE_SCROLL_THRESHOLD_PX;
        velocity = Math.max(1, ratio * EDGE_SCROLL_MAX_SPEED_PX_PER_FRAME);
      }

      if (velocity === 0) {
        stopEdgeAutoScroll();
        return;
      }

      edgeScrollVelocityRef.current = velocity;
      if (edgeScrollRafRef.current !== null) {
        return;
      }

      const step = () => {
        const activeContainer = scrollContainerRefRef.current?.current ?? null;
        const activeVelocity = edgeScrollVelocityRef.current;
        if (!activeContainer || activeVelocity === 0) {
          edgeScrollRafRef.current = null;
          return;
        }
        activeContainer.scrollTop += activeVelocity;
        edgeScrollRafRef.current = requestAnimationFrame(step);
      };

      edgeScrollRafRef.current = requestAnimationFrame(step);
    },
    [stopEdgeAutoScroll]
  );

  useEffect(() => {
    setDropTargetPath(null);
    setDragOverlay(null);
    setNativeDropTargetPath(null);
    setIsExternalDragActive(false);
    dragCandidateRef.current = null;
    activeBatchPathsRef.current = null;
    suppressClickPathRef.current = null;
    clearHoverExpandTimer();
    stopEdgeAutoScroll();
  }, [clearHoverExpandTimer, stopEdgeAutoScroll, workspacePath]);

  useEffect(() => {
    return subscribeFileReferenceDrag((state) => {
      if (!state.isDragging || !state.payload || !state.pointer) {
        setDragOverlay(null);
        return;
      }
      const batchCount = activeBatchPathsRef.current?.length ?? 0;
      setDragOverlay({
        payload: state.payload,
        x: state.pointer.x,
        y: state.pointer.y,
        ...(batchCount > 1 ? { itemCount: batchCount } : {}),
      });
    });
  }, []);

  // Belt-and-suspenders: if the panel unmounts mid-drag, drop the window
  // listeners, hover timer, and edge scroll loop cleanly.
  useEffect(
    () => () => {
      dragAbortRef.current?.abort();
      clearHoverExpandTimer();
      stopEdgeAutoScroll();
    },
    [clearHoverExpandTimer, stopEdgeAutoScroll]
  );

  const moveDraggedItems = useCallback(
    async (
      dragged: FileReferencePayload,
      batchPaths: readonly string[] | null,
      targetDirectoryPath: string
    ) => {
      if (
        !canDropDragSelectionIntoDirectory(
          dragged,
          batchPaths,
          targetDirectoryPath
        )
      ) {
        clearCurrentDraggedFileReference();
        activeBatchPathsRef.current = null;
        setDropTargetPath(null);
        return;
      }

      const sourcePaths =
        batchPaths && batchPaths.length > 0
          ? batchPaths.filter((path) =>
              canDropPathIntoDirectory(path, targetDirectoryPath)
            )
          : [dragged.relativePath];

      const primarySourceNodeType =
        dragged.kind === 'directory' ? 'folder' : 'file';
      const directoriesToRefresh = new Set<string>();
      let lastMovedPath: string | null = null;
      let lastMovedIsPrimary = false;
      let hadError = false;

      try {
        for (const sourcePath of sourcePaths) {
          const sourceParent = getParentDirectoryPath(sourcePath);
          const nextRelativePath = buildMoveDestinationRelativePath(
            sourcePath,
            targetDirectoryPath
          );
          try {
            await fileTreeApi.moveItem(
              resolvePath(sourcePath),
              resolvePath(nextRelativePath)
            );
            setLazyListing((current) =>
              remapLazyListingPaths(current, sourcePath, nextRelativePath)
            );
            setExpandedFolders((prev) =>
              remapPathSet(prev, sourcePath, nextRelativePath)
            );
            onRenamePath?.(sourcePath, nextRelativePath);
            onMoveRecorded?.(sourcePath, nextRelativePath);
            directoriesToRefresh.add(sourceParent);
            lastMovedPath = nextRelativePath;
            lastMovedIsPrimary = sourcePath === dragged.relativePath;
          } catch (error) {
            hadError = true;
            console.error('Failed to move item:', error);
          }
        }

        if (lastMovedPath !== null) {
          if (targetDirectoryPath) {
            setExpandedFolders((prev) => {
              if (prev.has(targetDirectoryPath)) {
                return prev;
              }
              const next = new Set(prev);
              next.add(targetDirectoryPath);
              return next;
            });
          }
          setSelectedNodePath(lastMovedPath);
          if (lastMovedIsPrimary || sourcePaths.length === 1) {
            setSelectedNodeType(primarySourceNodeType);
          }
          closePreview();
          directoriesToRefresh.add(targetDirectoryPath);
          for (const directory of directoriesToRefresh) {
            void loadLazyDirectoryChildren(directory, { force: true });
          }
          onRefreshFiles?.();
        }

        if (hadError) {
          toast.error('Failed to move item');
        }
      } finally {
        clearCurrentDraggedFileReference();
        activeBatchPathsRef.current = null;
        setDropTargetPath(null);
      }
    },
    [
      closePreview,
      loadLazyDirectoryChildren,
      onMoveRecorded,
      onRefreshFiles,
      onRenamePath,
      resolvePath,
      setExpandedFolders,
      setLazyListing,
      setSelectedNodePath,
      setSelectedNodeType,
    ]
  );

  const endCustomDrag = useCallback(
    (clientX: number, clientY: number) => {
      clearHoverExpandTimer();
      stopEdgeAutoScroll();

      const dragState = getFileReferenceDragState();
      const payload = dragState.payload;
      const batchPaths = activeBatchPathsRef.current;

      if (!payload) {
        clearCurrentDraggedFileReference();
        activeBatchPathsRef.current = null;
        setDropTargetPath(null);
        return;
      }

      const targetPath = resolveDropTargetPathFromPoint(clientX, clientY);
      if (
        targetPath !== null &&
        canDropDragSelectionIntoDirectory(payload, batchPaths, targetPath)
      ) {
        void moveDraggedItems(payload, batchPaths, targetPath);
        return;
      }

      if (dispatchDropToExternalZone(clientX, clientY)) {
        clearCurrentDraggedFileReference();
        activeBatchPathsRef.current = null;
        setDropTargetPath(null);
        return;
      }

      if (payload.kind === 'file') {
        const canvasController = getCanvasWorkspaceController();
        if (canvasController) {
          const hit = hitElementFromPoint(clientX, clientY);
          if (isPointOverCanvasDrop(hit)) {
            const absolutePath = workspacePath
              ? resolveFileTreeAbsolutePath(workspacePath, payload.relativePath)
              : payload.relativePath;
            const title =
              payload.fileName ||
              absolutePath.split(/[/\\]/).pop() ||
              absolutePath;
            canvasController.dropPanelAt(
              {
                id: `file:${absolutePath}`,
                component: PANEL_IDS.PREVIEW,
                title,
                params: { filePath: absolutePath },
                expanded: true,
              },
              { x: clientX, y: clientY }
            );
            clearCurrentDraggedFileReference();
            activeBatchPathsRef.current = null;
            setDropTargetPath(null);
            return;
          }
        }
      }

      clearCurrentDraggedFileReference();
      activeBatchPathsRef.current = null;
      setDropTargetPath(null);
    },
    [clearHoverExpandTimer, moveDraggedItems, stopEdgeAutoScroll, workspacePath]
  );

  const beginPointerDrag = useCallback(
    (payload: FileReferencePayload, event: ReactPointerEvent) => {
      if (event.button !== 0) {
        return;
      }

      const currentSelected = selectedPathsRef.current;
      const batchPaths =
        currentSelected &&
        currentSelected.size > 1 &&
        currentSelected.has(payload.relativePath)
          ? collectTopLevelSelectedPaths(currentSelected)
          : null;

      dragCandidateRef.current = {
        payload,
        batchPaths,
        startX: event.clientX,
        startY: event.clientY,
      };

      const handlePointerMove = (moveEvent: PointerEvent) => {
        const candidate = dragCandidateRef.current;
        if (!candidate) {
          return;
        }

        const dragState = getFileReferenceDragState();
        const deltaX = moveEvent.clientX - candidate.startX;
        const deltaY = moveEvent.clientY - candidate.startY;
        const distance = Math.hypot(deltaX, deltaY);

        if (!dragState.isDragging && distance < 6) {
          return;
        }

        if (!dragState.isDragging) {
          activeBatchPathsRef.current = candidate.batchPaths;
          setCurrentDraggedFileReference(candidate.payload);
          suppressClickPathRef.current = candidate.payload.relativePath;
        }

        updateFileReferenceDragPointer({
          x: moveEvent.clientX,
          y: moveEvent.clientY,
        });

        updateEdgeAutoScroll(moveEvent.clientY);

        const hoveredPath = resolveDropTargetPathFromPoint(
          moveEvent.clientX,
          moveEvent.clientY
        );
        if (
          hoveredPath !== null &&
          canDropDragSelectionIntoDirectory(
            candidate.payload,
            candidate.batchPaths,
            hoveredPath
          )
        ) {
          setDropTargetPath(hoveredPath);
        } else {
          setDropTargetPath(null);
        }

        if (
          hoveredPath &&
          !isHoveredPathWithinDraggedSelection(
            hoveredPath,
            candidate.payload,
            candidate.batchPaths
          )
        ) {
          scheduleHoverExpand(hoveredPath);
        } else {
          clearHoverExpandTimer();
        }
      };

      const handlePointerUp = (upEvent: PointerEvent) => {
        dragAbortRef.current?.abort();
        dragAbortRef.current = null;

        const wasDragging = getFileReferenceDragState().isDragging;
        dragCandidateRef.current = null;
        clearHoverExpandTimer();
        stopEdgeAutoScroll();

        if (!wasDragging) {
          activeBatchPathsRef.current = null;
          return;
        }

        endCustomDrag(upEvent.clientX, upEvent.clientY);
      };

      // Clean up any prior drag, then bind this drag's listeners to a fresh
      // AbortController so the unmount effect can remove them too.
      dragAbortRef.current?.abort();
      const dragController = new AbortController();
      dragAbortRef.current = dragController;
      const { signal } = dragController;
      window.addEventListener('pointermove', handlePointerMove, { signal });
      window.addEventListener('pointerup', handlePointerUp, { signal });
      window.addEventListener('pointercancel', handlePointerUp, { signal });
    },
    [
      clearHoverExpandTimer,
      endCustomDrag,
      scheduleHoverExpand,
      stopEdgeAutoScroll,
      updateEdgeAutoScroll,
    ]
  );

  const importDroppedItems = useCallback(
    async (
      entries: readonly WebkitFileSystemEntry[],
      fallbackFiles: readonly File[],
      destDir: string
    ) => {
      const createdDirs = new Set<string>();
      const dirsWithFiles = new Set<string>();
      let importedFileCount = 0;

      const ensureDirectory = async (relativeDirPath: string) => {
        const fullRelDir = destDir
          ? `${destDir}/${relativeDirPath}`
          : relativeDirPath;
        if (createdDirs.has(fullRelDir)) {
          return;
        }
        await fileTreeApi.createDirectory(resolvePath(fullRelDir));
        createdDirs.add(fullRelDir);
      };

      try {
        const extracted = await extractDroppedItems(entries, fallbackFiles);
        if (
          extracted.files.length === 0 &&
          extracted.directories.length === 0
        ) {
          return;
        }

        const sortedDirs = [...new Set(extracted.directories)].sort(
          (a, b) => a.split('/').length - b.split('/').length
        );
        for (const dir of sortedDirs) {
          for (const ancestor of collectAncestorDirectoryPaths(dir)) {
            await ensureDirectory(ancestor);
          }
          await ensureDirectory(dir);
        }

        for (const item of extracted.files) {
          const ancestors = collectAncestorDirectoryPaths(item.relativePath);
          for (const ancestor of ancestors) {
            dirsWithFiles.add(ancestor);
            await ensureDirectory(ancestor);
          }
          const targetRelPath = destDir
            ? `${destDir}/${item.relativePath}`
            : item.relativePath;
          const base64 = await readFileAsBase64(item.file);
          await fileTreeApi.saveFile(resolvePath(targetRelPath), base64, {
            encoding: 'base64',
          });
          importedFileCount += 1;
        }

        const emptyDirCount = sortedDirs.filter(
          (dir) =>
            !dirsWithFiles.has(dir) &&
            !sortedDirs.some((other) => other.startsWith(`${dir}/`))
        ).length;
        const totalImported = importedFileCount + emptyDirCount;

        if (totalImported > 0) {
          if (destDir) {
            setExpandedFolders((prev) => {
              if (prev.has(destDir)) {
                return prev;
              }
              const next = new Set(prev);
              next.add(destDir);
              return next;
            });
          }
          void loadLazyDirectoryChildren(destDir, { force: true });
          onRefreshFiles?.();
          toast.success(
            t('fileTreeMenu.importedFiles', { count: totalImported })
          );
        }
      } catch (error) {
        console.error('Failed to import dropped files:', error);
        if (importedFileCount > 0 || createdDirs.size > 0) {
          void loadLazyDirectoryChildren(destDir, { force: true });
          onRefreshFiles?.();
        }
        toast.error(t('fileTreeMenu.importFailed'));
      }
    },
    [
      loadLazyDirectoryChildren,
      onRefreshFiles,
      resolvePath,
      setExpandedFolders,
      t,
    ]
  );

  const handleNativeDragOver = useCallback(
    (event: ReactDragEvent<HTMLElement>) => {
      if (!hasFileTransfer(event.dataTransfer)) {
        return;
      }
      event.preventDefault();
      if (event.dataTransfer) {
        event.dataTransfer.dropEffect = 'copy';
      }

      const hoveredPath = resolveDropTargetPathFromPoint(
        event.clientX,
        event.clientY
      );
      const targetDir = hoveredPath ?? '';
      setIsExternalDragActive(true);
      setNativeDropTargetPath(targetDir);
      scheduleHoverExpand(hoveredPath);
      updateEdgeAutoScroll(event.clientY);
    },
    [scheduleHoverExpand, updateEdgeAutoScroll]
  );

  const handleNativeDragLeave = useCallback(
    (event: ReactDragEvent<HTMLElement>) => {
      const relatedTarget = event.relatedTarget;
      if (
        relatedTarget instanceof Node &&
        event.currentTarget.contains(relatedTarget)
      ) {
        return;
      }
      setIsExternalDragActive(false);
      setNativeDropTargetPath(null);
      clearHoverExpandTimer();
      stopEdgeAutoScroll();
    },
    [clearHoverExpandTimer, stopEdgeAutoScroll]
  );

  const handleNativeDrop = useCallback(
    (event: ReactDragEvent<HTMLElement>) => {
      const dataTransfer = event.dataTransfer;
      const hasFiles =
        hasFileTransfer(dataTransfer) ||
        (dataTransfer?.files?.length ?? 0) > 0 ||
        (dataTransfer?.items?.length ?? 0) > 0;

      setIsExternalDragActive(false);
      setNativeDropTargetPath(null);
      clearHoverExpandTimer();
      stopEdgeAutoScroll();

      if (!hasFiles || !dataTransfer) {
        return;
      }

      event.preventDefault();
      const destDir =
        resolveDropTargetPathFromPoint(event.clientX, event.clientY) ?? '';
      const { entries, fallbackFiles } =
        snapshotDroppedDataTransfer(dataTransfer);
      void importDroppedItems(entries, fallbackFiles, destDir);
    },
    [clearHoverExpandTimer, importDroppedItems, stopEdgeAutoScroll]
  );

  const consumeSuppressedClick = useCallback((path: string): boolean => {
    if (suppressClickPathRef.current === path) {
      suppressClickPathRef.current = null;
      return true;
    }
    return false;
  }, []);

  return {
    dropTargetPath,
    dragOverlay,
    nativeDropTargetPath,
    isExternalDragActive,
    beginPointerDrag,
    consumeSuppressedClick,
    handleNativeDragOver,
    handleNativeDragLeave,
    handleNativeDrop,
  };
}
