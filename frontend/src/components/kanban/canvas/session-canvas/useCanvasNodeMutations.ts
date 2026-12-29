import {
  useCallback,
  useEffect,
  useRef,
  type Dispatch,
  type MutableRefObject,
  type SetStateAction,
} from 'react';
import { useStoreApi } from '@xyflow/react';
import type { TFunction } from 'i18next';
import { sessionSlotHue } from '@/components/kanban/session-hub/utils';
import type { KanbanProjectSessionRecord } from '@/hooks/useKanbanProjectSessions';
import {
  closeSessionWindow,
  collectSelectionForRemoval,
  computeOverflowHiddenIds,
  createEmptyGroup,
  emptyGroupFootprint,
  findEmptyCanvasPlacement,
  importSessionsAsGroup,
  inferGroupResizeAxis,
  isGroupNode,
  isSessionNode,
  nodeById,
  openSessionWindow,
  planSessionGrid,
  previewGroupFrame,
  renameGroup as renameCanvasGroup,
  resizeGroupFrame,
  toggleGroupCollapsed,
  toggleGroupShowAll as toggleCanvasGroupShowAll,
  worldRect,
  type GroupResizeOrigin,
} from '../canvasGrouping';
import {
  applyMoves,
  canvasNodeId,
  canvasWindowSlotIndex,
  CARD_HEIGHT,
  CARD_WIDTH,
  createCanvasNode,
  createCanvasPanelNode,
  flowNodeBox,
  isPanelCanvasNode,
  packLayout,
  parseCanvasNodeId,
  placedCanvasSessionIds,
  removeCanvasNode,
  resetNodeSize,
  resizeNode,
  sizeForNode,
  type CanvasHandleSide,
  type CanvasNodeGeometry,
  type SessionCanvasNode,
} from '../canvasModel';
import type { CanvasMorphStore } from '../canvasMorphStore';
import type { SessionCanvasDocument } from '../canvasStorage';
import { childPlacementNearParent, sortCanvasNodesList } from './flowHelpers';
import type { UpdateCanvasNodesFn } from './useCanvasWorkspaceState';

export interface UseCanvasNodeMutationsOptions {
  sessionsByIdRef: MutableRefObject<
    ReadonlyMap<string, KanbanProjectSessionRecord>
  >;
  documentRef: MutableRefObject<SessionCanvasDocument>;
  morphStore?: CanvasMorphStore;
  selectedIds: ReadonlySet<string>;
  setSelectedIds: Dispatch<SetStateAction<ReadonlySet<string>>>;
  updateNodes: UpdateCanvasNodesFn;
  addLinkToDocument: (
    sourceId: string,
    targetId: string,
    sourceHandle?: CanvasHandleSide,
    targetHandle?: CanvasHandleSide
  ) => void;
  canvasFlowCenter: () => { x: number; y: number };
  currentCanvasZoom: () => number;
  focusCanvasNode: (node: SessionCanvasNode) => void;
  fitView: (options?: {
    nodes?: Array<{ id: string }>;
    padding?: number;
    duration?: number;
    maxZoom?: number;
  }) => Promise<boolean> | boolean;
  setCenter: (
    x: number,
    y: number,
    options?: { duration?: number; zoom?: number }
  ) => Promise<boolean> | boolean;
  t: TFunction<readonly ['tasks', 'common'], undefined>;
}

export function useCanvasNodeMutations({
  sessionsByIdRef,
  documentRef,
  morphStore,
  selectedIds,
  setSelectedIds,
  updateNodes,
  addLinkToDocument,
  canvasFlowCenter,
  currentCanvasZoom,
  focusCanvasNode,
  fitView,
  setCenter,
  t,
}: UseCanvasNodeMutationsOptions) {
  const flowStore = useStoreApi();
  const flowStoreRef = useRef(flowStore);
  flowStoreRef.current = flowStore;
  const selectedIdsRef = useRef(selectedIds);
  selectedIdsRef.current = selectedIds;

  const groupResizeOriginRef = useRef<
    (GroupResizeOrigin & { id: string }) | null
  >(null);
  const resizePreviewRafRef = useRef<number | null>(null);
  const pendingResizePreviewRef = useRef<{
    kind: 'card' | 'group';
    id: string;
    geometry: CanvasNodeGeometry;
    origin?: GroupResizeOrigin;
  } | null>(null);

  const cancelPendingResizePreview = useCallback(() => {
    if (resizePreviewRafRef.current !== null) {
      window.cancelAnimationFrame(resizePreviewRafRef.current);
      resizePreviewRafRef.current = null;
    }
    pendingResizePreviewRef.current = null;
  }, []);

  const flushResizePreview = useCallback(() => {
    resizePreviewRafRef.current = null;
    const pending = pendingResizePreviewRef.current;
    pendingResizePreviewRef.current = null;
    if (!pending) return;

    const state = flowStoreRef.current.getState();
    if (!state?.setNodes || !state.nodes || state.nodes.length === 0) return;

    if (pending.kind === 'card') {
      const { id, geometry } = pending;
      const target = nodeById(documentRef.current.nodes, id);
      if (!target || !target.expanded) return;
      const resized = resizeNode(target, geometry);
      const nextSize = sizeForNode(resized);
      const targetFlowId = canvasNodeId(id);
      let changed = false;
      const nextFlowNodes = state.nodes.map((node) => {
        if (node.id !== targetFlowId) return node;
        if (
          node.position.x === resized.x &&
          node.position.y === resized.y &&
          node.width === nextSize.width &&
          node.height === nextSize.height
        ) {
          return node;
        }
        changed = true;
        return {
          ...node,
          position: { x: resized.x, y: resized.y },
          ...flowNodeBox(nextSize),
        };
      });
      if (changed) state.setNodes(nextFlowNodes);
      return;
    }

    const { id, geometry, origin } = pending;
    const previewNodes = previewGroupFrame(
      documentRef.current.nodes,
      id,
      geometry,
      origin
    );
    const previewById = new Map<string, SessionCanvasNode>();
    for (const item of previewNodes) {
      previewById.set(item.id, item);
    }
    const hiddenIds = computeOverflowHiddenIds(previewNodes);

    let changed = false;
    const nextFlowNodes = state.nodes.map((flowNode) => {
      const instanceId = parseCanvasNodeId(flowNode.id);
      if (!instanceId) return flowNode;
      const model = previewById.get(instanceId);
      if (!model) return flowNode;
      const size = sizeForNode(model);
      const isGroup = isGroupNode(model);
      const nextHidden = isGroup ? flowNode.hidden : hiddenIds.has(model.id);
      let nextOverflow: number | undefined;
      let overflowUnchanged = true;
      if (isGroup) {
        const count =
          typeof flowNode.data?.count === 'number' ? flowNode.data.count : 0;
        nextOverflow = planSessionGrid(count, model).overflow;
        overflowUnchanged = flowNode.data?.overflow === nextOverflow;
      }
      const posUnchanged =
        flowNode.position.x === model.x && flowNode.position.y === model.y;
      const sizeUnchanged =
        flowNode.width === size.width && flowNode.height === size.height;
      const hiddenUnchanged = flowNode.hidden === nextHidden;

      if (
        posUnchanged &&
        sizeUnchanged &&
        hiddenUnchanged &&
        overflowUnchanged
      ) {
        return flowNode;
      }
      changed = true;
      return {
        ...flowNode,
        ...(posUnchanged ? {} : { position: { x: model.x, y: model.y } }),
        ...(sizeUnchanged ? {} : flowNodeBox(size)),
        ...(hiddenUnchanged ? {} : { hidden: nextHidden }),
        ...(overflowUnchanged
          ? {}
          : { data: { ...flowNode.data, overflow: nextOverflow } }),
      };
    });
    if (changed) state.setNodes(nextFlowNodes);
  }, [documentRef]);

  const scheduleResizePreview = useCallback(() => {
    if (resizePreviewRafRef.current !== null) return;
    resizePreviewRafRef.current =
      window.requestAnimationFrame(flushResizePreview);
  }, [flushResizePreview]);

  useEffect(() => cancelPendingResizePreview, [cancelPendingResizePreview]);

  const recordExpandMorph = useCallback(
    (
      before: readonly SessionCanvasNode[],
      after: readonly SessionCanvasNode[],
      sourceId: string
    ) => {
      if (!morphStore || before === after) return;
      const source = nodeById(before, sourceId);
      if (!source || source.expanded) return;
      const from = worldRect(before, source);
      const target =
        after.find((node) => node.id === sourceId && node.expanded) ??
        after.find(
          (node) =>
            node.expanded &&
            node.openedFromId === sourceId &&
            !before.some((prev) => prev.id === node.id)
        );
      if (!target) return;
      morphStore.recordExpand(target.id, from, worldRect(after, target));
    },
    [morphStore]
  );

  const recordCollapseMorph = useCallback(
    (
      before: readonly SessionCanvasNode[],
      after: readonly SessionCanvasNode[],
      sourceId: string
    ) => {
      if (!morphStore || before === after) return;
      const source = nodeById(before, sourceId);
      if (!source || !source.expanded) return;
      const from = worldRect(before, source);
      const targetId = source.openedFromId ?? sourceId;
      const target = nodeById(after, targetId);
      const to = target
        ? worldRect(after, target)
        : {
            x: from.x,
            y: from.y,
            width: CARD_WIDTH,
            height: CARD_HEIGHT,
          };
      const slotIndex = source.sessionId
        ? canvasWindowSlotIndex(
            source.sessionId,
            placedCanvasSessionIds(before)
          )
        : null;
      const slotHue =
        typeof slotIndex === 'number' ? sessionSlotHue(slotIndex) : null;
      morphStore.recordCollapse({
        ghostId: sourceId,
        targetInstanceId: target?.id ?? null,
        from,
        to,
        slotHue,
      });
    },
    [morphStore]
  );

  const expandCard = useCallback(
    (instanceId: string) => {
      updateNodes((items) => {
        const next = openSessionWindow(items, instanceId);
        recordExpandMorph(items, next, instanceId);
        return next;
      });
    },
    [recordExpandMorph, updateNodes]
  );

  const collapseCard = useCallback(
    (instanceId: string) => {
      updateNodes((items) => {
        const next = closeSessionWindow(items, instanceId);
        recordCollapseMorph(items, next, instanceId);
        return next;
      });
    },
    [recordCollapseMorph, updateNodes]
  );

  const removeCard = useCallback(
    (instanceId: string) => {
      updateNodes((items) => removeCanvasNode(items, instanceId));
      setSelectedIds((current) => {
        if (!current.has(instanceId)) return current;
        const next = new Set(current);
        next.delete(instanceId);
        return next;
      });
    },
    [setSelectedIds, updateNodes]
  );

  const duplicateCanvasNode = useCallback(
    (instanceId: string): string | null => {
      const current = documentRef.current.nodes;
      const source = nodeById(current, instanceId);
      if (!source || isGroupNode(source)) return null;
      const size = sizeForNode(source);
      const point = childPlacementNearParent(current, source, size);
      let copy: SessionCanvasNode;
      if (isPanelCanvasNode(source)) {
        const component = source.panelComponent ?? 'panel';
        const suffix = `${Date.now().toString(36)}-${Math.random()
          .toString(36)
          .slice(2, 5)}`;
        const nextPanelId =
          component === 'terminal'
            ? `terminal-${suffix}`
            : `${source.panelId ?? component}-${suffix}`;
        copy = createCanvasPanelNode({
          panelId: nextPanelId,
          panelComponent: component,
          panelTitle: source.panelTitle ?? component,
          panelParams: source.panelParams ? { ...source.panelParams } : {},
          position: point,
          expanded: source.expanded,
          size,
        });
      } else {
        copy = {
          ...createCanvasNode(source.sessionId, point, undefined, size),
          expanded: source.expanded,
        };
      }
      updateNodes((items) => [...items, copy]);
      addLinkToDocument(source.id, copy.id, 'right', 'left');
      setSelectedIds(new Set([copy.id]));
      window.setTimeout(() => {
        const placed = documentRef.current.nodes.find(
          (node) => node.id === copy.id
        );
        if (placed) focusCanvasNode(placed);
      }, 40);
      return copy.id;
    },
    [
      addLinkToDocument,
      documentRef,
      focusCanvasNode,
      setSelectedIds,
      updateNodes,
    ]
  );

  const closeOtherCanvasNodes = useCallback(
    (keepInstanceId: string) => {
      const current = documentRef.current.nodes;
      const keepNode = nodeById(current, keepInstanceId);
      if (!keepNode) return;
      const keepIds = new Set<string>([keepInstanceId]);
      if (keepNode.parentId) {
        keepIds.add(keepNode.parentId);
      }
      updateNodes((items) => items.filter((node) => keepIds.has(node.id)));
      setSelectedIds(new Set([keepInstanceId]));
    },
    [documentRef, setSelectedIds, updateNodes]
  );

  const closeAllCanvasNodes = useCallback(() => {
    updateNodes(() => []);
    setSelectedIds(new Set());
  }, [setSelectedIds, updateNodes]);

  const sortCanvasNodes = useCallback(
    (by: 'type' | 'name' | 'ActiveTime' = 'name') => {
      updateNodes((items) => {
        const sorted = sortCanvasNodesList(items, by, sessionsByIdRef.current);
        const moves = packLayout(sorted);
        return applyMoves(sorted, moves);
      });
    },
    [sessionsByIdRef, updateNodes]
  );

  const removeSession = useCallback(
    (sessionId: string) => {
      const removedIds = documentRef.current.nodes.flatMap((node) =>
        isSessionNode(node) && node.sessionId === sessionId ? [node.id] : []
      );
      if (removedIds.length === 0) return;
      const removed = new Set(removedIds);
      updateNodes((items) => items.filter((node) => !removed.has(node.id)));
      setSelectedIds((current) => {
        let changed = false;
        const next = new Set(current);
        for (const id of removed) {
          changed = next.delete(id) || changed;
        }
        return changed ? next : current;
      });
    },
    [documentRef, setSelectedIds, updateNodes]
  );

  const focusNodeById = useCallback(
    (instanceId: string) => {
      const node = documentRef.current.nodes.find(
        (item) => item.id === instanceId
      );
      if (!node) return;
      setSelectedIds(new Set([node.id]));
      focusCanvasNode(node);
    },
    [documentRef, focusCanvasNode, setSelectedIds]
  );

  const autoArrange = useCallback(() => {
    const moves = packLayout(documentRef.current.nodes);
    updateNodes((items) => applyMoves(items, moves));
    window.setTimeout(() => void fitView({ padding: 0.2, duration: 300 }), 40);
  }, [documentRef, fitView, updateNodes]);

  const zoomToCard = useCallback(
    (instanceId: string) => {
      void fitView({
        nodes: [{ id: canvasNodeId(instanceId) }],
        padding: 0.2,
        duration: 280,
        maxZoom: 1.2,
      });
    },
    [fitView]
  );

  const previewResize = useCallback(
    (instanceId: string, geometry: CanvasNodeGeometry) => {
      pendingResizePreviewRef.current = {
        kind: 'card',
        id: instanceId,
        geometry,
      };
      scheduleResizePreview();
    },
    [scheduleResizePreview]
  );

  const resizeCard = useCallback(
    (instanceId: string, geometry: CanvasNodeGeometry) => {
      cancelPendingResizePreview();
      updateNodes((items) =>
        items.map((node) =>
          node.id === instanceId ? resizeNode(node, geometry) : node
        )
      );
    },
    [cancelPendingResizePreview, updateNodes]
  );

  const resetCardSize = useCallback(
    (instanceId: string) => {
      updateNodes((items) =>
        items.map((node) =>
          node.id === instanceId ? resetNodeSize(node) : node
        )
      );
    },
    [updateNodes]
  );

  const renameGroup = useCallback(
    (groupId: string, name: string) => {
      updateNodes((items) => renameCanvasGroup(items, groupId, name));
    },
    [updateNodes]
  );

  const toggleGroupShowAll = useCallback(
    (groupId: string) => {
      updateNodes((items) => toggleCanvasGroupShowAll(items, groupId));
    },
    [updateNodes]
  );

  const beginGroupResize = useCallback(
    (groupId: string) => {
      const group = nodeById(documentRef.current.nodes, groupId);
      if (!group || !isGroupNode(group)) return;
      groupResizeOriginRef.current = {
        id: groupId,
        width: group.width,
        height: group.height,
      } satisfies GroupResizeOrigin & { id: string };
    },
    [documentRef]
  );

  const originForGroupResize = useCallback(
    (
      groupId: string,
      geometry?: CanvasNodeGeometry
    ): GroupResizeOrigin | undefined => {
      const stored = groupResizeOriginRef.current;
      const base =
        stored?.id === groupId
          ? stored
          : (() => {
              const group = nodeById(documentRef.current.nodes, groupId);
              if (!group || !isGroupNode(group)) return null;
              const next: GroupResizeOrigin & { id: string } = {
                id: groupId,
                width: group.width,
                height: group.height,
              };
              groupResizeOriginRef.current = next;
              return next;
            })();
      if (!base) return undefined;
      if (!geometry) {
        return { width: base.width, height: base.height, axis: base.axis };
      }
      const axis = inferGroupResizeAxis(base, geometry);
      if (axis && base.axis !== axis) {
        groupResizeOriginRef.current = { ...base, axis };
      }
      return {
        width: base.width,
        height: base.height,
        axis: axis ?? base.axis,
      };
    },
    [documentRef]
  );

  const previewGroupResize = useCallback(
    (groupId: string, geometry: CanvasNodeGeometry) => {
      const origin = originForGroupResize(groupId, geometry);
      pendingResizePreviewRef.current = {
        kind: 'group',
        id: groupId,
        geometry,
        origin,
      };
      scheduleResizePreview();
    },
    [originForGroupResize, scheduleResizePreview]
  );

  const resizeGroup = useCallback(
    (groupId: string, geometry: CanvasNodeGeometry) => {
      cancelPendingResizePreview();
      const origin = originForGroupResize(groupId, geometry);
      groupResizeOriginRef.current = null;
      updateNodes((items) =>
        resizeGroupFrame(items, groupId, geometry, origin)
      );
    },
    [cancelPendingResizePreview, originForGroupResize, updateNodes]
  );

  const collapseGroup = useCallback(
    (groupId: string) => {
      updateNodes((items) => toggleGroupCollapsed(items, groupId));
    },
    [updateNodes]
  );

  const importSessions = useCallback(
    (sessionIds: string[], groupName: string) => {
      const origin = canvasFlowCenter();
      updateNodes((items) => {
        const next = importSessionsAsGroup(
          items,
          sessionIds,
          groupName,
          origin
        );
        return next.length === items.length ? items : next;
      });
      window.setTimeout(
        () => void fitView({ padding: 0.2, duration: 400 }),
        80
      );
    },
    [canvasFlowCenter, fitView, updateNodes]
  );

  const createGroupAtView = useCallback(() => {
    const center = canvasFlowCenter();
    const footprint = emptyGroupFootprint();
    const preferred = {
      x: center.x - footprint.width / 2,
      y: center.y - footprint.height / 2,
    };
    let createdId: string | null = null;
    let focusX = 0;
    let focusY = 0;
    updateNodes((items) => {
      const origin = findEmptyCanvasPlacement(items, footprint, preferred);
      const next = createEmptyGroup(
        items,
        origin,
        t('settings:kanbanUi.defaultGroupName')
      );
      const created = next.find(
        (node) =>
          isGroupNode(node) && !items.some((item) => item.id === node.id)
      );
      if (created) {
        createdId = created.id;
        const size = sizeForNode(created);
        focusX = created.x + size.width / 2;
        focusY = created.y + size.height / 2;
      }
      return next;
    });
    if (createdId) {
      setSelectedIds(new Set([createdId]));
      window.setTimeout(() => {
        void setCenter(focusX, focusY, {
          duration: 280,
          zoom: currentCanvasZoom(),
        });
      }, 40);
    }
  }, [
    canvasFlowCenter,
    currentCanvasZoom,
    setCenter,
    setSelectedIds,
    t,
    updateNodes,
  ]);

  const deleteSelection = useCallback(() => {
    const selected = selectedIdsRef.current;
    if (selected.size === 0) return;
    updateNodes((items) => {
      const ids = collectSelectionForRemoval(items, selected);
      return items.filter((node) => !ids.has(node.id));
    });
    setSelectedIds(new Set());
  }, [setSelectedIds, updateNodes]);

  const expandSelection = useCallback(() => {
    const selected = selectedIdsRef.current;
    if (selected.size === 0) return;
    updateNodes((items) => {
      let next = items;
      for (const id of selected) {
        const node = nodeById(next, id);
        if (!node || isGroupNode(node) || node.expanded) continue;
        const prev = next;
        next = openSessionWindow(next, id);
        recordExpandMorph(prev, next, id);
      }
      return next;
    });
  }, [recordExpandMorph, updateNodes]);

  const collapseSelection = useCallback(() => {
    const selected = selectedIdsRef.current;
    if (selected.size === 0) return;
    updateNodes((items) => {
      let next = items;
      for (const id of selected) {
        const prev = next;
        next = closeSessionWindow(next, id);
        recordCollapseMorph(prev, next, id);
      }
      return next;
    });
  }, [recordCollapseMorph, updateNodes]);

  return {
    expandCard,
    collapseCard,
    removeCard,
    duplicateCanvasNode,
    closeOtherCanvasNodes,
    closeAllCanvasNodes,
    sortCanvasNodes,
    removeSession,
    focusNodeById,
    autoArrange,
    zoomToCard,
    previewResize,
    resizeCard,
    resetCardSize,
    renameGroup,
    toggleGroupShowAll,
    beginGroupResize,
    previewGroupResize,
    resizeGroup,
    collapseGroup,
    importSessions,
    createGroupAtView,
    deleteSelection,
    expandSelection,
    collapseSelection,
  };
}
