import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type Dispatch,
  type MutableRefObject,
  type RefObject,
  type SetStateAction,
} from 'react';
import { useSurfaceVisible } from '@/contexts/SurfaceVisibilityContext';
import { useStoreApi, type Node, type NodeChange } from '@xyflow/react';
import {
  notifyCanvasBrowserViewportChange,
  setCanvasBrowserInteracting,
} from '@/features/host-browser/electronBrowserSurfaceStore';
import type {
  CanvasDragOverlayMap,
  CanvasDragOverlayStore,
} from '../CanvasLinksLayer';
import {
  applyAlignmentDeltaToOverlay,
  applyDragOverlayToCanvasNodes,
  applyDropHint,
  buildCanvasFlowData,
  computeDropHint,
  dragOverlayFromPositionChanges,
  dropHintsEqual,
  excludeSelectedGroupChildren,
  expandSelectionToGroups,
  flowLookupsFromData,
  flowPositionToWorld,
  isGroupNode,
  nodeById,
  orderCanvasNodes,
  previewCanvasDrop,
  visualDropHint,
  type CanvasDropHint,
} from '../canvasGrouping';
import {
  alignGuidesEqual,
  applyDragOverlayToFlowNode,
  BOARD_DOT_GAP,
  buildCanvasWindowSlotMap,
  CARD_HEIGHT,
  CARD_WIDTH,
  computeAlignment,
  parseCanvasNodeId,
  reuseUnchangedFlowNode,
  sizeForNode,
  type AlignmentGuide,
  type CanvasRect,
  type SessionCanvasNode,
} from '../canvasModel';
import type { SessionCanvasDocument } from '../canvasStorage';
import {
  dropHintStructureKey,
  publishCanvasDragPositions,
  toFlowNode,
} from './flowHelpers';
import { ALIGN_TOLERANCE_PX } from './types';
import type { UpdateCanvasNodesFn } from './useCanvasWorkspaceState';

export interface CanvasAlignGuidesStore {
  getSnapshot: () => readonly AlignmentGuide[];
  subscribe: (listener: () => void) => () => void;
}

export type AlignGuidesStore = CanvasAlignGuidesStore;

const EMPTY_ALIGN_GUIDES: readonly AlignmentGuide[] = [];

interface UseCanvasDragAndFlowNodesOptions {
  surfaceRef: RefObject<HTMLDivElement | null>;
  documentRef: MutableRefObject<SessionCanvasDocument>;
  flowNodeCacheRef: MutableRefObject<Map<string, Node>>;
  zoomRef: MutableRefObject<number>;
  marqueeSelectingRef?: MutableRefObject<boolean>;
  onMarqueeSelectionEnd?: () => void;
  onDragActiveChange?: (active: boolean) => void;
  nodes: readonly SessionCanvasNode[];
  allPlacedSessionIds: readonly string[];
  runningSessionIds: ReadonlySet<string>;
  reviewSessionIds: ReadonlySet<string>;
  selectedIds: ReadonlySet<string>;
  setSelectedIds: Dispatch<SetStateAction<ReadonlySet<string>>>;
  updateNodes: UpdateCanvasNodesFn;
  expandCard: (instanceId: string) => void;
  resetPanState: (includeMinimap?: boolean) => void;
}

export function useCanvasDragAndFlowNodes({
  surfaceRef,
  documentRef,
  flowNodeCacheRef,
  zoomRef,
  marqueeSelectingRef: externalMarqueeSelectingRef,
  onMarqueeSelectionEnd,
  onDragActiveChange,
  nodes,
  allPlacedSessionIds,
  runningSessionIds,
  reviewSessionIds,
  selectedIds,
  setSelectedIds,
  updateNodes,
  expandCard,
  resetPanState,
}: UseCanvasDragAndFlowNodesOptions) {
  const flowStore = useStoreApi();
  const flowStoreRef = useRef(flowStore);
  flowStoreRef.current = flowStore;

  const [dropHint, setDropHint] = useState<CanvasDropHint | null>(null);
  const [draggedId, setDraggedId] = useState<string | null>(null);

  const alignGuidesRef = useRef<readonly AlignmentGuide[]>(EMPTY_ALIGN_GUIDES);
  const alignGuidesListenersRef = useRef(new Set<() => void>());
  const updateAlignGuides = useCallback(
    (next: readonly AlignmentGuide[]) => {
      if (alignGuidesEqual(alignGuidesRef.current, next)) return;
      alignGuidesRef.current = next;
      for (const listener of alignGuidesListenersRef.current) {
        listener();
      }
    },
    []
  );

  const alignGuidesStore = useMemo<CanvasAlignGuidesStore>(
    () => ({
      getSnapshot: () => alignGuidesRef.current,
      subscribe: (listener) => {
        alignGuidesListenersRef.current.add(listener);
        return () => {
          alignGuidesListenersRef.current.delete(listener);
        };
      },
    }),
    []
  );

  const dragOverlayRef = useRef<CanvasDragOverlayMap>(new Map());
  const dragOverlayListenersRef = useRef(new Set<() => void>());
  const updateDragOverlay = useCallback((next: CanvasDragOverlayMap) => {
    if (next === dragOverlayRef.current) return;
    dragOverlayRef.current = next;
    for (const listener of dragOverlayListenersRef.current) {
      listener();
    }
  }, []);

  const dragOverlayStore = useMemo<CanvasDragOverlayStore>(
    () => ({
      getSnapshot: () => dragOverlayRef.current,
      subscribe: (listener) => {
        dragOverlayListenersRef.current.add(listener);
        return () => {
          dragOverlayListenersRef.current.delete(listener);
        };
      },
    }),
    []
  );

  const draggedIdRef = useRef<string | null>(null);
  const stableFlowNodesRef = useRef<Node[] | null>(null);
  const dragFreezeKeyRef = useRef<string | null>(null);
  const localMarqueeSelectingRef = useRef(false);
  const marqueeSelectingRef =
    externalMarqueeSelectingRef ?? localMarqueeSelectingRef;
  const onMarqueeSelectionEndRef = useRef(onMarqueeSelectionEnd);
  onMarqueeSelectionEndRef.current = onMarqueeSelectionEnd;
  const onDragActiveChangeRef = useRef(onDragActiveChange);
  onDragActiveChangeRef.current = onDragActiveChange;
  const dragNotifiedActiveRef = useRef(false);
  const notifyDragActive = useCallback((active: boolean) => {
    if (dragNotifiedActiveRef.current === active) return;
    dragNotifiedActiveRef.current = active;
    onDragActiveChangeRef.current?.(active);
  }, []);
  const altHeldRef = useRef(false);
  const alignCandidatesRef = useRef<CanvasRect[]>([]);
  const alignPrimaryRef = useRef<{
    id: string;
    width: number;
    height: number;
  } | null>(null);
  const dragFrameRef = useRef<number | null>(null);
  const pendingDragHintRef = useRef<{
    instanceId: string;
    position: { x: number; y: number };
  } | null>(null);
  const pendingDragOverlayRef = useRef<CanvasDragOverlayMap | null>(null);
  const pendingPublishOverlayRef = useRef(false);
  const pendingAlignPositionRef = useRef<{ x: number; y: number } | null>(null);

  const cancelPendingDragFrame = useCallback(() => {
    if (dragFrameRef.current !== null) {
      window.cancelAnimationFrame(dragFrameRef.current);
      dragFrameRef.current = null;
    }
    pendingDragHintRef.current = null;
    pendingDragOverlayRef.current = null;
    pendingPublishOverlayRef.current = false;
    pendingAlignPositionRef.current = null;
  }, []);

  const flushDragFrame = useCallback(() => {
    dragFrameRef.current = null;

    if (pendingPublishOverlayRef.current) {
      pendingPublishOverlayRef.current = false;
      const pendingOverlay = pendingDragOverlayRef.current;
      pendingDragOverlayRef.current = null;
      if (pendingOverlay && pendingOverlay !== dragOverlayRef.current) {
        updateDragOverlay(pendingOverlay);
      }
      publishCanvasDragPositions(flowStoreRef.current, dragOverlayRef.current);
    }

    const alignPos = pendingAlignPositionRef.current;
    pendingAlignPositionRef.current = null;
    const primary = alignPrimaryRef.current;
    if (primary && !altHeldRef.current && alignPos) {
      const alignment = computeAlignment(
        {
          id: primary.id,
          x: alignPos.x,
          y: alignPos.y,
          width: primary.width,
          height: primary.height,
        },
        alignCandidatesRef.current,
        ALIGN_TOLERANCE_PX / Math.max(zoomRef.current, 0.01)
      );
      updateAlignGuides(alignment.guides);
    } else if (primary && altHeldRef.current) {
      updateAlignGuides(EMPTY_ALIGN_GUIDES);
    }

    const pendingHint = pendingDragHintRef.current;
    pendingDragHintRef.current = null;
    if (pendingHint) {
      const items = documentRef.current.nodes;
      const model = nodeById(items, pendingHint.instanceId);
      if (model) {
        const world = flowPositionToWorld(items, model, pendingHint.position);
        const hint = visualDropHint(
          computeDropHint(items, pendingHint.instanceId, world)
        );
        setDropHint((current) =>
          dropHintsEqual(current, hint) ? current : hint
        );
      }
    }
  }, [documentRef, updateAlignGuides, updateDragOverlay, zoomRef]);

  const scheduleDragFrame = useCallback(() => {
    if (dragFrameRef.current !== null) return;
    dragFrameRef.current = window.requestAnimationFrame(flushDragFrame);
  }, [flushDragFrame]);

  useEffect(
    () => () => {
      cancelPendingDragFrame();
      notifyDragActive(false);
    },
    [cancelPendingDragFrame, notifyDragActive]
  );

  const isDragActive = useCallback(
    () =>
      Boolean(
        draggedIdRef.current ||
          dragOverlayRef.current.size > 0 ||
          (pendingDragOverlayRef.current?.size ?? 0) > 0
      ),
    []
  );

  const resetDragState = useCallback(() => {
    cancelPendingDragFrame();
    marqueeSelectingRef.current = false;
    alignPrimaryRef.current = null;
    alignCandidatesRef.current = [];
    resetPanState(true);
    notifyCanvasBrowserViewportChange(zoomRef.current);
    setDropHint(null);
    setDraggedId(null);
    updateDragOverlay(new Map());
    draggedIdRef.current = null;
    dragFreezeKeyRef.current = null;
    stableFlowNodesRef.current = null;
    surfaceRef.current?.removeAttribute('data-canvas-dragging');
    notifyDragActive(false);
    updateAlignGuides(EMPTY_ALIGN_GUIDES);
  }, [
    cancelPendingDragFrame,
    notifyDragActive,
    marqueeSelectingRef,
    resetPanState,
    zoomRef,
    surfaceRef,
    updateAlignGuides,
    updateDragOverlay,
  ]);

  const surfaceVisible = useSurfaceVisible();
  const wasVisible = useRef(surfaceVisible);
  useEffect(() => {
    if (wasVisible.current && !surfaceVisible) resetDragState();
    wasVisible.current = surfaceVisible;
  }, [surfaceVisible, resetDragState]);

  useEffect(() => {
    const sync = (event: KeyboardEvent) => {
      altHeldRef.current = event.altKey;
    };
    const clear = () => {
      altHeldRef.current = false;
      resetDragState();
    };
    const onVisibility = () => {
      if (document.hidden) clear();
    };
    window.addEventListener('keydown', sync);
    window.addEventListener('keyup', sync);
    window.addEventListener('blur', clear);
    window.addEventListener('pointercancel', clear, true);
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      window.removeEventListener('keydown', sync);
      window.removeEventListener('keyup', sync);
      window.removeEventListener('blur', clear);
      window.removeEventListener('pointercancel', clear, true);
      document.removeEventListener('visibilitychange', onVisibility);
    };
  }, [resetDragState]);

  const layoutNodes = useMemo(
    () => previewCanvasDrop(nodes, draggedId, dropHint),
    [draggedId, dropHint, nodes]
  );

  const flowData = useMemo(
    () => buildCanvasFlowData(layoutNodes, runningSessionIds, reviewSessionIds),
    [layoutNodes, runningSessionIds, reviewSessionIds]
  );

  const windowSlotMap = useMemo(
    () => buildCanvasWindowSlotMap(allPlacedSessionIds),
    [allPlacedSessionIds]
  );

  const structuralRfNodes = useMemo(() => {
    const cache = flowNodeCacheRef.current;
    const nextCache = new Map<string, Node>();
    const nodeLookup = flowStoreRef.current.getState()?.nodeLookup;
    const lookups = flowLookupsFromData(flowData, draggedId, selectedIds);
    const result = orderCanvasNodes(layoutNodes).map((node) => {
      const built = toFlowNode(
        node,
        layoutNodes,
        lookups,
        selectedIds,
        dropHint,
        windowSlotMap,
        runningSessionIds
      );
      // Preserve React Flow's measured box across selection/zIndex rebuilds.
      // Replacing a node without `measured` causes @xyflow/system's
      // `adoptUserNodes` to wipe `measured` and `internals.handleBounds`,
      // which makes `getNodesInside` force-select the node mid-marquee and
      // triggers an infinite selection/ResizeObserver oscillation loop.
      const existingInternal = nodeLookup?.get(built.id);
      const builtWithMeasured =
        existingInternal &&
        existingInternal.type === built.type &&
        existingInternal.width === built.width &&
        existingInternal.height === built.height &&
        existingInternal.measured?.width !== undefined &&
        existingInternal.measured?.height !== undefined
          ? { ...built, measured: existingInternal.measured }
          : built;
      const reused = reuseUnchangedFlowNode(
        cache.get(built.id),
        builtWithMeasured
      );
      nextCache.set(reused.id, reused);
      return reused;
    });
    flowNodeCacheRef.current = nextCache;
    return result;
  }, [
    draggedId,
    dropHint,
    flowData,
    flowNodeCacheRef,
    layoutNodes,
    runningSessionIds,
    selectedIds,
    windowSlotMap,
  ]);

  const dragStructureKey = draggedId
    ? `${draggedId}|${dropHintStructureKey(dropHint)}|${[...selectedIds].sort().join(',')}`
    : '';
  if (!draggedId) {
    dragFreezeKeyRef.current = null;
    stableFlowNodesRef.current = null;
  } else if (dragFreezeKeyRef.current !== dragStructureKey) {
    dragFreezeKeyRef.current = dragStructureKey;
    const overlay = pendingDragOverlayRef.current ?? dragOverlayRef.current;
    stableFlowNodesRef.current =
      overlay.size === 0
        ? structuralRfNodes
        : structuralRfNodes.map((node) =>
            applyDragOverlayToFlowNode(node, overlay)
          );
  }

  const flowNodes =
    draggedId && stableFlowNodesRef.current
      ? stableFlowNodesRef.current
      : structuralRfNodes;

  const handleNodesChange = useCallback(
    (changes: NodeChange[]) => {
      const geometryChanges = changes.flatMap((change) =>
        (change.type === 'position' || change.type === 'dimensions') &&
        change.id
          ? [
              {
                id: change.id,
                type: change.type,
                position:
                  change.type === 'position' ? change.position : undefined,
                dimensions:
                  change.type === 'dimensions' ? change.dimensions : undefined,
                dragging:
                  change.type === 'position' ? change.dragging : undefined,
              },
            ]
          : []
      );
      const primary = alignPrimaryRef.current;
      if (primary && !altHeldRef.current) {
        const lead = geometryChanges.find(
          (change) =>
            change.type === 'position' &&
            parseCanvasNodeId(change.id) === primary.id &&
            change.dragging === true
        );
        if (lead?.position) {
          pendingAlignPositionRef.current = lead.position;
          scheduleDragFrame();
        }
      } else if (primary && altHeldRef.current) {
        pendingAlignPositionRef.current = null;
        scheduleDragFrame();
      }
      const baseOverlay =
        pendingDragOverlayRef.current ?? dragOverlayRef.current;
      const nextOverlay = dragOverlayFromPositionChanges(
        documentRef.current.nodes,
        geometryChanges,
        baseOverlay
      );
      if (nextOverlay !== baseOverlay) {
        pendingDragOverlayRef.current = nextOverlay;
        pendingPublishOverlayRef.current = true;
        scheduleDragFrame();
      }
      let hasSelectChange = false;
      for (const change of changes) {
        if (change.type === 'select') {
          hasSelectChange = true;
          break;
        }
      }
      if (hasSelectChange) {
        setSelectedIds((current) => {
          let changed = false;
          let next: Set<string> | null = null;
          for (const change of changes) {
            if (change.type !== 'select') continue;
            const instanceId = parseCanvasNodeId(change.id);
            if (!instanceId) continue;
            if (change.selected) {
              if (!(next ?? current).has(instanceId)) {
                next ??= new Set(current);
                next.add(instanceId);
                changed = true;
              }
            } else if ((next ?? current).has(instanceId)) {
              next ??= new Set(current);
              next.delete(instanceId);
              changed = true;
            }
          }
          if (!changed || !next) return current;
          const resolved = marqueeSelectingRef.current
            ? expandSelectionToGroups(documentRef.current.nodes, next)
            : excludeSelectedGroupChildren(documentRef.current.nodes, next);
          if (
            resolved.size === current.size &&
            [...resolved].every((id) => current.has(id))
          ) {
            return current;
          }
          return resolved;
        });
      }
    },
    [documentRef, marqueeSelectingRef, scheduleDragFrame, setSelectedIds]
  );

  const handleNodeDragStart = useCallback(
    (_event: unknown, dragged: Node) => {
      const instanceId = parseCanvasNodeId(dragged.id);
      if (!instanceId) return;
      draggedIdRef.current = instanceId;
      surfaceRef.current?.setAttribute('data-canvas-dragging', '');
      setCanvasBrowserInteracting(true);
      notifyDragActive(true);
      setDraggedId(instanceId);
      const items = documentRef.current.nodes;
      const model = nodeById(items, instanceId);
      const moving = new Set<string>([instanceId]);
      alignCandidatesRef.current = items
        .filter(
          (node) => !moving.has(node.id) && (!node.parentId || node.expanded)
        )
        .map((node) => {
          const origin = flowPositionToWorld(items, node, {
            x: node.x,
            y: node.y,
          });
          const size = sizeForNode(node);
          return {
            id: node.id,
            x: origin.x,
            y: origin.y,
            width: size.width,
            height: size.height,
          };
        });
      alignPrimaryRef.current =
        model && !(model.parentId && !model.expanded)
          ? {
              id: instanceId,
              width: dragged.measured?.width ?? dragged.width ?? CARD_WIDTH,
              height: dragged.measured?.height ?? dragged.height ?? CARD_HEIGHT,
            }
          : null;
      setSelectedIds((current) => {
        if (
          model &&
          (isGroupNode(model) || model.parentId) &&
          current.size > 0
        ) {
          return new Set([instanceId]);
        }
        if (current.has(instanceId) && current.size > 1) {
          const mixed = [...current].some((id) => {
            const node = nodeById(documentRef.current.nodes, id);
            return Boolean(node && (isGroupNode(node) || node.parentId));
          });
          if (!mixed) return current;
        }
        return new Set([instanceId]);
      });
    },
    [documentRef, notifyDragActive, setSelectedIds, surfaceRef]
  );

  const handleNodeDrag = useCallback(
    (_event: unknown, dragged: Node) => {
      const instanceId = parseCanvasNodeId(dragged.id);
      if (!instanceId) return;
      pendingDragHintRef.current = {
        instanceId,
        position: dragged.position,
      };
      scheduleDragFrame();
    },
    [scheduleDragFrame]
  );

  const handleNodeDragStop = useCallback(
    (_event: unknown, dragged: Node) => {
      const overlay = pendingDragOverlayRef.current ?? dragOverlayRef.current;
      cancelPendingDragFrame();
      const instanceId = parseCanvasNodeId(dragged.id);
      const primary = alignPrimaryRef.current;
      let commitSnap = { dx: 0, dy: 0 };
      if (instanceId && primary && !altHeldRef.current) {
        const live = overlay.get(instanceId) ?? {
          x: dragged.position.x,
          y: dragged.position.y,
        };
        const model = nodeById(documentRef.current.nodes, instanceId);
        const size = model ? sizeForNode(model) : { width: 0, height: 0 };
        commitSnap = computeAlignment(
          {
            id: instanceId,
            x: live.x,
            y: live.y,
            width: primary?.width ?? size.width,
            height: primary?.height ?? size.height,
          },
          alignCandidatesRef.current,
          ALIGN_TOLERANCE_PX / Math.max(zoomRef.current, 0.01),
          BOARD_DOT_GAP
        );
      }
      alignPrimaryRef.current = null;
      alignCandidatesRef.current = [];
      draggedIdRef.current = null;
      dragFreezeKeyRef.current = null;
      stableFlowNodesRef.current = null;
      surfaceRef.current?.removeAttribute('data-canvas-dragging');
      setCanvasBrowserInteracting(false);
      notifyDragActive(false);
      notifyCanvasBrowserViewportChange(zoomRef.current);
      updateAlignGuides(EMPTY_ALIGN_GUIDES);
      setDropHint(null);
      setDraggedId(null);
      updateDragOverlay(new Map());
      if (!instanceId) return;
      const committed = applyAlignmentDeltaToOverlay(overlay, commitSnap);
      updateNodes((items) => {
        const snapped = applyDragOverlayToCanvasNodes(items, committed);
        const current = nodeById(snapped, instanceId);
        if (!current) return snapped;
        if (current.expanded) return snapped;
        const world = flowPositionToWorld(snapped, current, {
          x: current.x,
          y: current.y,
        });
        return applyDropHint(
          snapped,
          instanceId,
          computeDropHint(snapped, instanceId, world)
        );
      });
    },
    [
      cancelPendingDragFrame,
      documentRef,
      notifyDragActive,
      surfaceRef,
      updateAlignGuides,
      updateDragOverlay,
      updateNodes,
      zoomRef,
    ]
  );

  const handleNodeDoubleClick = useCallback(
    (_event: unknown, node: Node) => {
      const instanceId = parseCanvasNodeId(node.id);
      if (!instanceId) return;
      const current = documentRef.current.nodes.find(
        (item) => item.id === instanceId
      );
      if (!current || isGroupNode(current)) return;
      if (current.expanded) return;
      expandCard(instanceId);
    },
    [documentRef, expandCard]
  );

  const handleSelectionStart = useCallback(() => {
    marqueeSelectingRef.current = true;
    setCanvasBrowserInteracting(true);
  }, [marqueeSelectingRef]);

  const handleSelectionEnd = useCallback(() => {
    setCanvasBrowserInteracting(false);
    setSelectedIds((current) =>
      expandSelectionToGroups(documentRef.current.nodes, current)
    );
    window.setTimeout(() => {
      marqueeSelectingRef.current = false;
      onMarqueeSelectionEndRef.current?.();
    }, 0);
  }, [documentRef, marqueeSelectingRef, setSelectedIds]);

  const preventFlowContextMenu = useCallback(
    (event: { preventDefault: () => void }) => {
      event.preventDefault();
    },
    []
  );

  return {
    dragOverlayStore,
    alignGuidesStore,
    dropHint,
    alignGuides: EMPTY_ALIGN_GUIDES,
    layoutNodes,
    flowNodes,
    isDragActive,
    resetDragState,
    handleNodesChange,
    handleNodeDragStart,
    handleNodeDrag,
    handleNodeDragStop,
    handleNodeDoubleClick,
    handleSelectionStart,
    handleSelectionEnd,
    preventFlowContextMenu,
  };
}
