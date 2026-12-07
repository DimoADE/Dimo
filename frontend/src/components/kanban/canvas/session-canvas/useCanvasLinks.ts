import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type MutableRefObject,
} from 'react';
import type { CanvasConnectingState } from '../CanvasLinksLayer';
import { isOverflowHidden, nodeById, worldRect } from '../canvasGrouping';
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
  const [connectingState, setConnectingState] =
    useState<CanvasConnectingState | null>(null);
  const connectingRef = useRef(connectingState);
  connectingRef.current = connectingState;

  useEffect(() => {
    setConnectingState(null);
  }, [activeCanvasId]);

  const autoSessionLinks = useMemo(
    () =>
      sameSessionLinks(nodes.filter((node) => !isOverflowHidden(nodes, node))),
    [nodes]
  );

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
      setConnectingState({
        sourceId: nodeId,
        sourceHandle: side,
        currentFlowPoint: flowPoint,
        hoveredTarget: null,
      });
    },
    [screenToFlowPosition]
  );

  const hoverHandleTarget = useCallback(
    (targetId: string | null, targetSide: CanvasHandleSide | null) => {
      setConnectingState((prev) =>
        prev
          ? {
              ...prev,
              hoveredTarget:
                targetId && targetSide
                  ? { nodeId: targetId, side: targetSide }
                  : null,
            }
          : null
      );
    },
    []
  );

  const completeHandleConnect = useCallback(
    (targetNodeId: string, targetSide: CanvasHandleSide) => {
      const active = connectingRef.current;
      connectingRef.current = null;
      setConnectingState(null);
      if (!active || active.sourceId === targetNodeId) return;
      addLinkToDocument(
        active.sourceId,
        targetNodeId,
        active.sourceHandle,
        targetSide
      );
    },
    [addLinkToDocument]
  );

  const isConnecting = connectingState != null;
  useEffect(() => {
    if (!isConnecting) return;
    const onPointerMove = (event: PointerEvent) => {
      const flowPoint = screenToFlowPosition({
        x: event.clientX,
        y: event.clientY,
      });
      setConnectingState((prev) =>
        prev ? { ...prev, currentFlowPoint: flowPoint } : null
      );
    };
    const onPointerUp = (event: PointerEvent) => {
      const active = connectingRef.current;
      connectingRef.current = null;
      setConnectingState(null);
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
      window.removeEventListener('pointermove', onPointerMove);
      window.removeEventListener('pointerup', onPointerUp);
    };
  }, [addLinkToDocument, documentRef, isConnecting, screenToFlowPosition]);

  return {
    connectingState,
    isConnecting,
    sessionLinks,
    addLinkToDocument,
    disconnectLink,
    beginHandleConnect,
    hoverHandleTarget,
    completeHandleConnect,
  };
}
