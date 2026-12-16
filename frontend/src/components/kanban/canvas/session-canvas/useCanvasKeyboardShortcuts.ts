import {
  useEffect,
  useRef,
  type MutableRefObject,
  type RefObject,
} from 'react';
import { isGroupNode } from '../canvasGrouping';
import type { SessionCanvasDocument } from '../canvasStorage';
import {
  isCanvasShortcutBlockedByTarget,
  isCanvasSurfaceVisible,
} from './flowHelpers';
import type { CanvasHistoryStack } from './types';

interface UseCanvasKeyboardShortcutsOptions {
  surfaceRef: RefObject<HTMLDivElement | null>;
  documentRef: MutableRefObject<SessionCanvasDocument>;
  selectedIds: ReadonlySet<string>;
  getCurrentHistory: () => CanvasHistoryStack;
  deleteSelection: () => void;
  undoCanvas: () => void;
  redoCanvas: () => void;
  expandCard: (instanceId: string) => void;
  collapseCard: (instanceId: string) => void;
}

export function useCanvasKeyboardShortcuts({
  surfaceRef,
  documentRef,
  selectedIds,
  getCurrentHistory,
  deleteSelection,
  undoCanvas,
  redoCanvas,
  expandCard,
  collapseCard,
}: UseCanvasKeyboardShortcutsOptions) {
  const selectedIdsRef = useRef(selectedIds);
  selectedIdsRef.current = selectedIds;

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      const surface = surfaceRef.current;
      if (!surface || !isCanvasSurfaceVisible(surface)) return;

      const target =
        event.target instanceof HTMLElement
          ? event.target
          : event.target instanceof Node
            ? event.target.parentElement
            : null;
      if (!target || !surface.contains(target)) return;
      if (isCanvasShortcutBlockedByTarget(target)) {
        return;
      }

      const currentSelectedIds = selectedIdsRef.current;
      if (event.key === 'Delete' || event.key === 'Backspace') {
        if (currentSelectedIds.size === 0) return;
        event.preventDefault();
        deleteSelection();
        return;
      }

      const withMeta = event.metaKey || event.ctrlKey;
      const lowerKey = event.key.toLowerCase();
      if (withMeta && lowerKey === 'z' && !event.shiftKey) {
        if (getCurrentHistory().past.length === 0) return;
        event.preventDefault();
        undoCanvas();
        return;
      }
      if (
        withMeta &&
        (lowerKey === 'y' || (lowerKey === 'z' && event.shiftKey))
      ) {
        if (getCurrentHistory().future.length === 0) return;
        event.preventDefault();
        redoCanvas();
        return;
      }
      if (event.key === 'Enter' && currentSelectedIds.size === 1) {
        const instanceId = [...currentSelectedIds][0];
        const current = documentRef.current.nodes.find(
          (node) => node.id === instanceId
        );
        if (!current || isGroupNode(current) || !instanceId) return;
        event.preventDefault();
        if (current.expanded) collapseCard(instanceId);
        else expandCard(instanceId);
      }
    };
    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  }, [
    collapseCard,
    deleteSelection,
    documentRef,
    expandCard,
    getCurrentHistory,
    redoCanvas,
    surfaceRef,
    undoCanvas,
  ]);
}
