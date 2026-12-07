import { useCallback, useEffect, useRef, useState } from 'react';
import type { PointerEvent as ReactPointerEvent } from 'react';
import { toast } from '@/components/ui/toast';
import { getCanvasWorkspaceController } from '@/components/kanban/canvas/canvasWorkspaceBridge';
import {
  hitElementFromPoint,
  isPointOverCanvasDrop,
} from '@/components/kanban/session-hub/sessionListDrag';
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
  getParentDirectoryPath,
  remapLazyListingPaths,
  remapPathSet,
} from './fileTreePathHelpers';
import type { LoadLazyDirectoryChildrenResult } from './useFileTreeLazyLoading';

export interface FileTreeDragOverlayState {
  payload: FileReferencePayload;
  x: number;
  y: number;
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
}: UseFileTreeDragAndDropOptions) {
  const [dropTargetPath, setDropTargetPath] = useState<string | null>(null);
  const [dragOverlay, setDragOverlay] =
    useState<FileTreeDragOverlayState | null>(null);

  const dragCandidateRef = useRef<{
    payload: FileReferencePayload;
    startX: number;
    startY: number;
  } | null>(null);
  // Abort controller for the active custom drag's window listeners, so they are
  // removed if the panel unmounts mid-drag (pointerup would never fire).
  const dragAbortRef = useRef<AbortController | null>(null);
  const suppressClickPathRef = useRef<string | null>(null);

  useEffect(() => {
    setDropTargetPath(null);
    setDragOverlay(null);
    dragCandidateRef.current = null;
    suppressClickPathRef.current = null;
  }, [workspacePath]);

  useEffect(() => {
    return subscribeFileReferenceDrag((state) => {
      if (!state.isDragging || !state.payload || !state.pointer) {
        setDragOverlay(null);
        return;
      }
      setDragOverlay({
        payload: state.payload,
        x: state.pointer.x,
        y: state.pointer.y,
      });
    });
  }, []);

  // Belt-and-suspenders: if the panel unmounts mid-drag, drop the window
  // listeners that pointerup would otherwise have removed.
  useEffect(() => () => dragAbortRef.current?.abort(), []);

  const moveDraggedNode = useCallback(
    async (dragged: FileReferencePayload, targetDirectoryPath: string) => {
      if (!canDropFileReferenceIntoDirectory(dragged, targetDirectoryPath)) {
        return;
      }

      const sourcePath = dragged.relativePath;
      const sourceNodeType = dragged.kind === 'directory' ? 'folder' : 'file';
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
        setExpandedFolders((prev) => {
          const next = remapPathSet(prev, sourcePath, nextRelativePath);
          if (targetDirectoryPath) {
            next.add(targetDirectoryPath);
          }
          return next;
        });
        setSelectedNodePath(nextRelativePath);
        setSelectedNodeType(sourceNodeType);
        closePreview();
        onRenamePath?.(sourcePath, nextRelativePath);
        void loadLazyDirectoryChildren(sourceParent, { force: true });
        if (targetDirectoryPath !== sourceParent) {
          void loadLazyDirectoryChildren(targetDirectoryPath, { force: true });
        }
        onRefreshFiles?.();
      } catch (error) {
        console.error('Failed to move item:', error);
        toast.error('Failed to move item');
      } finally {
        clearCurrentDraggedFileReference();
        setDropTargetPath(null);
      }
    },
    [
      closePreview,
      loadLazyDirectoryChildren,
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
      const dragState = getFileReferenceDragState();
      const payload = dragState.payload;
      if (!payload) {
        clearCurrentDraggedFileReference();
        setDropTargetPath(null);
        return;
      }

      const targetPath = resolveDropTargetPathFromPoint(clientX, clientY);
      if (
        targetPath !== null &&
        canDropFileReferenceIntoDirectory(payload, targetPath)
      ) {
        void moveDraggedNode(payload, targetPath);
        return;
      }

      if (dispatchDropToExternalZone(clientX, clientY)) {
        clearCurrentDraggedFileReference();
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
            setDropTargetPath(null);
            return;
          }
        }
      }

      clearCurrentDraggedFileReference();
      setDropTargetPath(null);
    },
    [moveDraggedNode, workspacePath]
  );

  const beginPointerDrag = useCallback(
    (payload: FileReferencePayload, event: ReactPointerEvent) => {
      if (event.button !== 0) {
        return;
      }

      dragCandidateRef.current = {
        payload,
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
          setCurrentDraggedFileReference(candidate.payload);
          suppressClickPathRef.current = candidate.payload.relativePath;
        }

        updateFileReferenceDragPointer({
          x: moveEvent.clientX,
          y: moveEvent.clientY,
        });

        const hoveredPath = resolveDropTargetPathFromPoint(
          moveEvent.clientX,
          moveEvent.clientY
        );
        if (
          hoveredPath !== null &&
          canDropFileReferenceIntoDirectory(candidate.payload, hoveredPath)
        ) {
          setDropTargetPath(hoveredPath);
        } else {
          setDropTargetPath(null);
        }
      };

      const handlePointerUp = (upEvent: PointerEvent) => {
        dragAbortRef.current?.abort();
        dragAbortRef.current = null;

        const wasDragging = getFileReferenceDragState().isDragging;
        dragCandidateRef.current = null;

        if (!wasDragging) {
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
    [endCustomDrag]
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
    beginPointerDrag,
    consumeSuppressedClick,
  };
}
