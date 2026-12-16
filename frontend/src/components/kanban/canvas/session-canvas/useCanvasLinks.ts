import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type MutableRefObject,
} from 'react';
import type {
  CanvasConnectingState,
  CanvasConnectingStateStore,
} from '../CanvasLinksLayer';
import {
  computeOverflowHiddenIds,
  nodeById,
  worldRect,
} from '../canvasGrouping';
import {
  sameSessionLinks,
  type CanvasHandleSide,
  type SessionCanvasLink,
  type SessionCanvasNode,
} from '../canvasModel';
import type { SessionCanvasDocument } from '../canvasStorage';
import { nearestHandleSide } from './flowHelpers';

interface UseCanvasLinksOptions {
  activeCanvasId: string;
  nodes: readonly SessionCanvasNode[];
  documentState: SessionCanvasDocument;
  documentRef: MutableRefObject<SessionCanvasDocument>;
  persist: (next: SessionCanvasDocument) => void;
  screenToFlowPosition: (position: { x: number; y: number }) => {
    x: number;
    y: number;
  };
}

export function useCanvasLinks({
  activeCanvasId,
  nodes,
  documentState,
  documentRef,
  persist,
  screenToFlowPosition,
}: UseCanvasLinksOptions) {
  const [isConnecting, setIsConnecting] = useState(false);
  const connectingRef = useRef<CanvasConnectingState | null>(null);
  const connectingListenersRef = useRef(new Set<() => void>());

  const updateConnectingState = useCallback(
    (next: CanvasConnectingState | null) => {
      if (next === connectingRef.current) return;
      connectingRef.current = next;
      for (const listener of connectingListenersRef.current) {
        listener();
      }
      const nextActive = next != null;
      setIsConnecting((prev) => (prev === nextActive ? prev : nextActive));
    },
    []
  );

  const connectingStore = useMemo<CanvasConnectingStateStore>(
    () => ({
      getSnapshot: () => connectingRef.current,
      subscribe: (listener) => {
        connectingListenersRef.current.add(listener);
        return () => {
          connectingListenersRef.current.delete(listener);
        };
      },
    }),
    []
  );

  useEffect(() => {
    updateConnectingState(null);
  }, [activeCanvasId, updateConnectingState]);

  const autoSessionLinks = useMemo(() => {
    const hiddenIds = computeOverflowHiddenIds(nodes);
    if (hiddenIds.size === 0) {
      return sameSessionLinks(nodes);
    }
    return sameSessionLinks(nodes.filter((node) => !hiddenIds.has(node.id)));
  }, [nodes]);

  const sessionLinks = useMemo(() => {
    const dismissed = new Set(documentState.dismissedAutoLinks ?? []);
    const custom = documentState.links ?? [];
    const merged = new Map<string, SessionCanvasLink>();
    for (const link of autoSessionLinks) {
      if (!dismissed.has(link.id)) {
        merged.set(link.id, link);
      }
    }
    for (const link of custom) {
      merged.set(link.id, link);
    }
    return [...merged.values()];
  }, [autoSessionLinks, documentState.dismissedAutoLinks, documentState.links]);

  const addLinkToDocument = useCallback(
    (
      sourceId: string,
      targetId: string,
      sourceHandle?: CanvasHandleSide,
      targetHandle?: CanvasHandleSide
    ) => {
      if (!sourceId || !targetId || sourceId === targetId) return;
      const id =
        sourceHandle || targetHandle
          ? `link:${sourceId}:${sourceHandle ?? 'center'}:${targetId}:${targetHandle ?? 'center'}`
          : `link:${sourceId}:${targetId}`;
      const current = documentRef.current;
      const existingLinks = current.links ?? [];
      const dismissed = (current.dismissedAutoLinks ?? []).filter(
        (item) => item !== id && item !== `link:${sourceId}:${targetId}`
      );
      const alreadyExists = existingLinks.some((item) => item.id === id);
      const nextLinks = alreadyExists
        ? existingLinks
        : [
            ...existingLinks,
            {
              id,
              sourceId,
              targetId,
              ...(sourceHandle ? { sourceHandle } : {}),
              ...(targetHandle ? { targetHandle } : {}),
            },
          ];
      persist({
        ...current,
        links: nextLinks,
        dismissedAutoLinks: dismissed,
      });
    },
    [documentRef, persist]
  );

  const disconnectLink = useCallback(
    (link: SessionCanvasLink) => {
      const current = documentRef.current;
      const nextLinks = (current.links ?? []).filter(
        (item) => item.id !== link.id
      );
      const dismissedSet = new Set(current.dismissedAutoLinks ?? []);
      if (autoSessionLinks.some((item) => item.id === link.id)) {
        dismissedSet.add(link.id);
      }
      persist({
        ...current,
        links: nextLinks,
        dismissedAutoLinks: [...dismissedSet],
      });
    },
    [autoSessionLinks, documentRef, persist]
  );

  const beginHandleConnect = useCallback(
    (
      nodeId: string,
      side: CanvasHandleSide,
      clientX: number,
      clientY: number
    ) => {
      const flowPoint = screenToFlowPosition({ x: clientX, y: clientY });
      updateConnectingState({
        sourceId: nodeId,
        sourceHandle: side,
        currentFlowPoint: flowPoint,
        hoveredTarget: null,
      });
    },
    [screenToFlowPosition, updateConnectingState]
  );

  const hoverHandleTarget = useCallback(
    (targetId: string | null, targetSide: CanvasHandleSide | null) => {
      const prev = connectingRef.current;
      if (!prev) return;
      const nextTarget =
        targetId && targetSide ? { nodeId: targetId, side: targetSide } : null;
      if (
        prev.hoveredTarget?.nodeId === nextTarget?.nodeId &&
        prev.hoveredTarget?.side === nextTarget?.side
      ) {
        return;
      }
      updateConnectingState({
        ...prev,
        hoveredTarget: nextTarget,
      });
    },
    [updateConnectingState]
  );

  const completeHandleConnect = useCallback(
    (targetNodeId: string, targetSide: CanvasHandleSide) => {
      const active = connectingRef.current;
      updateConnectingState(null);
      if (!active || active.sourceId === targetNodeId) return;
      addLinkToDocument(
        active.sourceId,
        targetNodeId,
        active.sourceHandle,
        targetSide
      );
    },
    [addLinkToDocument, updateConnectingState]
  );

  useEffect(() => {
    if (!isConnecting) return;
    let moveRafId: number | null = null;
    let pendingClientPoint: { x: number; y: number } | null = null;

    const flushPointerMove = () => {
      moveRafId = null;
      const point = pendingClientPoint;
      pendingClientPoint = null;
      if (!point) return;
      const current = connectingRef.current;
      if (!current) return;
      const flowPoint = screenToFlowPosition(point);
      if (
        current.currentFlowPoint.x === flowPoint.x &&
        current.currentFlowPoint.y === flowPoint.y
      ) {
        return;
      }
      updateConnectingState({ ...current, currentFlowPoint: flowPoint });
    };

    const cancelPendingMove = () => {
      if (moveRafId !== null) {
        window.cancelAnimationFrame(moveRafId);
        moveRafId = null;
      }
      pendingClientPoint = null;
    };

    const onPointerMove = (event: PointerEvent) => {
      pendingClientPoint = { x: event.clientX, y: event.clientY };
      if (moveRafId === null) {
        moveRafId = window.requestAnimationFrame(flushPointerMove);
      }
    };
    const onPointerUp = (event: PointerEvent) => {
      cancelPendingMove();
      const active = connectingRef.current;
      updateConnectingState(null);
      if (!active) return;
      if (
        active.hoveredTarget &&
        active.hoveredTarget.nodeId !== active.sourceId
      ) {
        addLinkToDocument(
          active.sourceId,
          active.hoveredTarget.nodeId,
          active.sourceHandle,
          active.hoveredTarget.side
        );
        return;
      }
      const hitElement =
        typeof document.elementFromPoint === 'function'
          ? document.elementFromPoint(event.clientX, event.clientY)
          : (event.target as Element | null);
      const handleEl = hitElement?.closest?.('[data-canvas-handle-side]');
      if (handleEl) {
        const targetNodeId = handleEl.getAttribute('data-canvas-node-id');
        const targetSide = handleEl.getAttribute(
          'data-canvas-handle-side'
        ) as CanvasHandleSide | null;
        if (targetNodeId && targetSide && targetNodeId !== active.sourceId) {
          addLinkToDocument(
            active.sourceId,
            targetNodeId,
            active.sourceHandle,
            targetSide
          );
          return;
        }
      }
      const nodeEl = hitElement?.closest?.('[data-canvas-instance-id]');
      if (nodeEl) {
        const targetNodeId = nodeEl.getAttribute('data-canvas-instance-id');
        if (targetNodeId && targetNodeId !== active.sourceId) {
          const targetNode = nodeById(documentRef.current.nodes, targetNodeId);
          if (targetNode) {
            const flowPoint = screenToFlowPosition({
              x: event.clientX,
              y: event.clientY,
            });
            const targetSide = nearestHandleSide(
              worldRect(documentRef.current.nodes, targetNode),
              flowPoint
            );
            addLinkToDocument(
              active.sourceId,
              targetNodeId,
              active.sourceHandle,
              targetSide
            );
          }
        }
      }
    };
    window.addEventListener('pointermove', onPointerMove);
    window.addEventListener('pointerup', onPointerUp, { once: true });
    return () => {
      cancelPendingMove();
      window.removeEventListener('pointermove', onPointerMove);
      window.removeEventListener('pointerup', onPointerUp);
    };
  }, [
    addLinkToDocument,
    documentRef,
    isConnecting,
    screenToFlowPosition,
    updateConnectingState,
  ]);

  return {
    connectingState: isConnecting ? connectingRef.current : null,
    connectingStore,
    isConnecting,
    sessionLinks,
    addLinkToDocument,
    disconnectLink,
    beginHandleConnect,
    hoverHandleTarget,
    completeHandleConnect,
  };
}
