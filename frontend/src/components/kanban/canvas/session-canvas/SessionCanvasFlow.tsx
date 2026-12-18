import {
  startTransition,
  useCallback,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import {
  ConnectionMode,
  Panel,
  ReactFlow,
  SelectionMode,
  useReactFlow,
  type Node,
  type Viewport,
} from '@xyflow/react';
import { useTranslation } from 'react-i18next';
import { ProductContextMenu } from '@/components/context-menu/ProductContextMenu';
import type { ProductContextMenuItem } from '@/components/context-menu/contextMenuTypes';
import { useKanbanCanvasListVisible } from '@/lib/kanbanCanvasListVisible';
import {
  useCanvasDockPosition,
  useCanvasViewportPosition,
} from '@/lib/workspaceStageStyle';
import { registerCanvasCreationHost } from '../canvasCreationHost';
import {
  CanvasDotBackground,
  type CanvasDotBackgroundHandle,
} from '../CanvasDotBackground';
import { CanvasLinksLayer } from '../CanvasLinksLayer';
import { CanvasModifierWheelZoom } from '../CanvasModifierWheelZoom';
import {
  canGroupSelection,
  groupSelection,
  isGroupNode,
  worldRect,
} from '../canvasGrouping';
import {
  BOARD_DOT_GAP,
  CANVAS_MAX_ZOOM,
  CANVAS_MIN_ZOOM,
  isPanelCanvasNode,
  parseCanvasNodeId,
  type SessionCanvasNode,
} from '../canvasModel';
import {
  SessionCanvasViewProvider,
  type SessionCanvasViewContextValue,
} from '../CanvasViewContext';
import { FloatingSessionList } from '../FloatingSessionList';
import { ImportRecentSessionsDialog } from '../ImportRecentSessionsDialog';
import { SessionCanvasViewportPanel } from '../SessionCanvasViewportPanel';
import {
  CanvasAlignGuidesPortal,
  CanvasCreationPanelHost,
  CanvasDockControls,
  CanvasEmptyState,
  CanvasMergeDropHintPortal,
  CanvasSideDockOverlay,
} from './CanvasOverlays';
import {
  CANVAS_FIT_VIEW_OPTIONS,
  CANVAS_MULTI_SELECTION_KEYS,
  CANVAS_PAN_ON_DRAG,
  CANVAS_PRO_OPTIONS,
  EMPTY_FLOW_EDGES,
  NODE_TYPES,
  type CanvasBoardLifecycleHandlers,
  type CanvasImportMode,
  type CanvasSelectionMenuState,
  type SessionCanvasViewProps,
} from './types';
import { useCanvasDragAndFlowNodes } from './useCanvasDragAndFlowNodes';
import { useCanvasKeyboardShortcuts } from './useCanvasKeyboardShortcuts';
import { useCanvasLinks } from './useCanvasLinks';
import { useCanvasNodeActions } from './useCanvasNodeActions';
import { useCanvasSessionSync } from './useCanvasSessionSync';
import { useCanvasViewportPan } from './useCanvasViewportPan';
import { useCanvasWorkspaceState } from './useCanvasWorkspaceState';

export const CANVAS_OFFSCREEN_CULL_MARGIN_PX = 480;
export const CANVAS_OFFSCREEN_LEAVE_MARGIN_PX = 840;
export const CANVAS_LOW_ZOOM_LOD_ENTER_THRESHOLD = 0.35;
export const CANVAS_LOW_ZOOM_LOD_EXIT_THRESHOLD = 0.38;

function arraysShallowEqualNodes(
  a: readonly Node[],
  b: readonly Node[]
): boolean {
  if (a === b) return true;
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}

export function isLiveCanvasNode(
  node: SessionCanvasNode,
  runningSessionIds: ReadonlySet<string>
): boolean {
  if (node.kind === 'group') {
    return false;
  }
  if (node.sessionId && runningSessionIds.has(node.sessionId)) {
    return true;
  }
  if (node.expanded && isPanelCanvasNode(node)) {
    return true;
  }
  return false;
}

export interface MarkOffscreenNodesInput {
  flowNodes: Node[];
  layoutNodes: readonly SessionCanvasNode[];
  runningSessionIds: ReadonlySet<string>;
  selectedIds: ReadonlySet<string>;
  focusedIds?: ReadonlySet<string>;
  viewport: Viewport | null;
  surfaceSize: { width: number; height: number };
  marginPx?: number;
  leaveMarginPx?: number;
  dragActive?: boolean;
  previousMarkedById?: ReadonlyMap<string, Node>;
  previousResult?: Node[];
}

const EMPTY_FOCUSED_IDS: ReadonlySet<string> = new Set();

function extractCanvasNodeId(target: EventTarget | null): string | null {
  if (!(target instanceof Element)) return null;
  return (
    target
      .closest('[data-canvas-node-id]')
      ?.getAttribute('data-canvas-node-id') ?? null
  );
}

/**
 * Marks off-screen non-live (idle/completed) canvas cards with `data.offscreen = true`
 * while keeping EVERY node in the ReactFlow `nodes` array so `<MiniMap />`,
 * `fitView()`, `zoomToCard()`, and `autoArrange()` retain complete board geometry.
 * Live/running sessions, selected nodes, groups, and expanded interactive panels
 * stay mounted without off-screen placeholders; far off-screen live expanded
 * detail nodes receive `data.contentHidden = true` so the browser can skip paint
 * while preserving live React/terminal/webview state.
 *
 * Non-selected expanded windows also receive `data.lowZoomLod = true` below
 * `CANVAS_LOW_ZOOM_LOD_ENTER_THRESHOLD` (exiting at `>= CANVAS_LOW_ZOOM_LOD_EXIT_THRESHOLD`)
 * so zoomed-out overviews avoid rendering heavy conversation subtrees.
 *
 * Uses enter/leave hysteresis (`marginPx` vs `leaveMarginPx`) so cards near the
 * viewport boundary do not thrash mount/unmount during small pans.
 *
 * When `dragActive` is true, existing off-screen, content-hidden, and low-zoom
 * LOD state is preserved instead of mass-mounting every off-screen card on drag
 * start (selected/dragged cards are already kept live via `selectedIds`).
 */
export function markOffscreenNonLiveFlowNodes({
  flowNodes,
  layoutNodes,
  runningSessionIds,
  selectedIds,
  focusedIds,
  viewport,
  surfaceSize,
  marginPx = CANVAS_OFFSCREEN_CULL_MARGIN_PX,
  leaveMarginPx = Math.max(marginPx, CANVAS_OFFSCREEN_LEAVE_MARGIN_PX),
  dragActive = false,
  previousMarkedById,
  previousResult,
}: MarkOffscreenNodesInput): Node[] {
  if (
    !viewport ||
    !(viewport.zoom > 0) ||
    !(surfaceSize.width > 0) ||
    !(surfaceSize.height > 0) ||
    flowNodes.length === 0
  ) {
    let anyChanged = false;
    const cleared = flowNodes.map((node) => {
      if (
        !node.data?.offscreen &&
        !node.data?.contentHidden &&
        !node.data?.lowZoomLod
      ) {
        return node;
      }
      anyChanged = true;
      return {
        ...node,
        data: {
          ...node.data,
          offscreen: false,
          contentHidden: false,
          lowZoomLod: false,
        },
      };
    });
    const candidate = anyChanged ? cleared : flowNodes;
    if (previousResult && arraysShallowEqualNodes(candidate, previousResult)) {
      return previousResult;
    }
    return candidate;
  }

  const resolvedPreviousById =
    previousMarkedById ??
    (previousResult && previousResult.length > 0
      ? new Map(previousResult.map((node) => [node.id, node]))
      : undefined);

  const offscreenIds = new Set<string>();
  const contentHiddenIds = new Set<string>();
  const lowZoomLodIds = new Set<string>();

  if (dragActive && resolvedPreviousById) {
    for (const model of layoutNodes) {
      if (isGroupNode(model)) {
        continue;
      }
      if (selectedIds.has(model.id) || focusedIds?.has(model.id)) {
        continue;
      }
      const prevNode = resolvedPreviousById.get(`session-${model.id}`);
      if (!prevNode) {
        continue;
      }
      if (model.expanded && prevNode.data?.lowZoomLod) {
        lowZoomLodIds.add(model.id);
      }
      if (isLiveCanvasNode(model, runningSessionIds)) {
        if (model.expanded && prevNode.data?.contentHidden) {
          contentHiddenIds.add(model.id);
        }
        continue;
      }
      if (prevNode.data?.offscreen) {
        offscreenIds.add(model.id);
      }
    }
  } else {
    const resolvedLeaveMarginPx = Math.max(marginPx, leaveMarginPx);

    const enterMinX = (-viewport.x - marginPx) / viewport.zoom;
    const enterMinY = (-viewport.y - marginPx) / viewport.zoom;
    const enterMaxX =
      (surfaceSize.width - viewport.x + marginPx) / viewport.zoom;
    const enterMaxY =
      (surfaceSize.height - viewport.y + marginPx) / viewport.zoom;

    const leaveMinX = (-viewport.x - resolvedLeaveMarginPx) / viewport.zoom;
    const leaveMinY = (-viewport.y - resolvedLeaveMarginPx) / viewport.zoom;
    const leaveMaxX =
      (surfaceSize.width - viewport.x + resolvedLeaveMarginPx) / viewport.zoom;
    const leaveMaxY =
      (surfaceSize.height - viewport.y + resolvedLeaveMarginPx) / viewport.zoom;

    const intersectsEnter = (rect: {
      x: number;
      y: number;
      width: number;
      height: number;
    }) =>
      rect.x + rect.width >= enterMinX &&
      rect.x <= enterMaxX &&
      rect.y + rect.height >= enterMinY &&
      rect.y <= enterMaxY;

    const intersectsLeave = (rect: {
      x: number;
      y: number;
      width: number;
      height: number;
    }) =>
      rect.x + rect.width >= leaveMinX &&
      rect.x <= leaveMaxX &&
      rect.y + rect.height >= leaveMinY &&
      rect.y <= leaveMaxY;

    for (const model of layoutNodes) {
      if (isGroupNode(model)) {
        continue;
      }
      if (selectedIds.has(model.id) || focusedIds?.has(model.id)) {
        continue;
      }

      const prevNode = resolvedPreviousById?.get(`session-${model.id}`);
      if (model.expanded) {
        const wasLowZoomLod = Boolean(prevNode?.data?.lowZoomLod);
        const nextLowZoomLod = wasLowZoomLod
          ? viewport.zoom < CANVAS_LOW_ZOOM_LOD_EXIT_THRESHOLD
          : viewport.zoom < CANVAS_LOW_ZOOM_LOD_ENTER_THRESHOLD;
        if (nextLowZoomLod) {
          lowZoomLodIds.add(model.id);
        }
      }

      if (isLiveCanvasNode(model, runningSessionIds)) {
        if (!model.expanded) {
          continue;
        }
        const rect = worldRect(layoutNodes, model);
        const wasContentHidden = Boolean(prevNode?.data?.contentHidden);
        const nextContentHidden =
          !prevNode || !wasContentHidden
            ? !intersectsLeave(rect)
            : !intersectsEnter(rect);
        if (nextContentHidden) {
          contentHiddenIds.add(model.id);
        }
        continue;
      }

      const rect = worldRect(layoutNodes, model);
      const wasOffscreen = Boolean(prevNode?.data?.offscreen);
      const nextOffscreen =
        prevNode && !wasOffscreen
          ? !intersectsLeave(rect)
          : !intersectsEnter(rect);
      if (nextOffscreen) {
        offscreenIds.add(model.id);
      }
    }
  }

  let anyChanged = false;
  const nextNodes = flowNodes.map((node) => {
    const instanceId = parseCanvasNodeId(node.id);
    const nextOffscreen = instanceId ? offscreenIds.has(instanceId) : false;
    const nextContentHidden = instanceId
      ? contentHiddenIds.has(instanceId)
      : false;
    const nextLowZoomLod = instanceId ? lowZoomLodIds.has(instanceId) : false;
    if (
      Boolean(node.data?.offscreen) === nextOffscreen &&
      Boolean(node.data?.contentHidden) === nextContentHidden &&
      Boolean(node.data?.lowZoomLod) === nextLowZoomLod
    ) {
      return node;
    }
    const prevMarked = resolvedPreviousById?.get(node.id);
    if (
      prevMarked &&
      Boolean(prevMarked.data?.offscreen) === nextOffscreen &&
      Boolean(prevMarked.data?.contentHidden) === nextContentHidden &&
      Boolean(prevMarked.data?.lowZoomLod) === nextLowZoomLod &&
      prevMarked.position.x === node.position.x &&
      prevMarked.position.y === node.position.y &&
      prevMarked.width === node.width &&
      prevMarked.height === node.height &&
      prevMarked.selected === node.selected &&
      prevMarked.zIndex === node.zIndex &&
      prevMarked.hidden === node.hidden &&
      prevMarked.type === node.type &&
      prevMarked.parentId === node.parentId &&
      prevMarked.dragHandle === node.dragHandle &&
      prevMarked.className === node.className &&
      prevMarked.data?.instanceId === node.data?.instanceId &&
      prevMarked.data?.sessionId === node.data?.sessionId &&
      prevMarked.data?.slotIndex === node.data?.slotIndex &&
      prevMarked.data?.isRunning === node.data?.isRunning &&
      prevMarked.data?.panelId === node.data?.panelId &&
      prevMarked.data?.panelComponent === node.data?.panelComponent &&
      prevMarked.data?.panelTitle === node.data?.panelTitle &&
      prevMarked.data?.panelParams === node.data?.panelParams
    ) {
      anyChanged = true;
      return prevMarked;
    }
    anyChanged = true;
    return {
      ...node,
      data: {
        ...node.data,
        offscreen: nextOffscreen,
        contentHidden: nextContentHidden,
        lowZoomLod: nextLowZoomLod,
      },
    };
  });

  const candidate = anyChanged ? nextNodes : flowNodes;
  if (previousResult && arraysShallowEqualNodes(candidate, previousResult)) {
    return previousResult;
  }
  return candidate;
}

export function SessionCanvasFlow({
  projectId,
  sessions,
  sessionsReady = true,
  listWidth,
  list,
  hideSessionList = false,
  registerWorkspaceController = true,
  createPanel = null,
  projectName = '',
  onRenameSession,
  onArchiveSession,
  onDeleteSession,
  onApiReady,
  onPresentIdsChange,
  onWindowSessionIdsChange,
  onCreateSession,
  onCreateSessionWithExecutor,
  onSelectedSessionChange,
}: SessionCanvasViewProps) {
  const { t } = useTranslation(['tasks', 'common']);
  const listVisible = useKanbanCanvasListVisible();
  const { fitView, setCenter, screenToFlowPosition, getViewport, setViewport } =
    useReactFlow();
  const surfaceRef = useRef<HTMLDivElement>(null);
  const dotBackgroundRef = useRef<CanvasDotBackgroundHandle | null>(null);
  const onlyRenderVisibleRef = useRef(false);

  const externalCallbacksRef = useRef({
    onRenameSession,
    onArchiveSession,
    onDeleteSession,
    onCreateSession,
    onCreateSessionWithExecutor,
    onApiReady,
  });
  externalCallbacksRef.current = {
    onRenameSession,
    onArchiveSession,
    onDeleteSession,
    onCreateSession,
    onCreateSessionWithExecutor,
    onApiReady,
  };

  const hasRenameSession = Boolean(onRenameSession);
  const hasArchiveSession = Boolean(onArchiveSession);
  const hasDeleteSession = Boolean(onDeleteSession);
  const hasCreateSession = Boolean(onCreateSession);
  const hasCreateSessionWithExecutor = Boolean(onCreateSessionWithExecutor);
  const hasApiReady = Boolean(onApiReady);

  const stableOnRenameSession = useMemo<
    SessionCanvasViewContextValue['onRenameSession']
  >(
    () =>
      hasRenameSession
        ? (session, name) =>
            externalCallbacksRef.current.onRenameSession?.(session, name) ??
            Promise.resolve()
        : undefined,
    [hasRenameSession]
  );

  const stableOnArchiveSession = useMemo<
    SessionCanvasViewContextValue['onArchiveSession']
  >(
    () =>
      hasArchiveSession
        ? (session) => externalCallbacksRef.current.onArchiveSession?.(session)
        : undefined,
    [hasArchiveSession]
  );

  const stableOnDeleteSession = useMemo<
    SessionCanvasViewContextValue['onDeleteSession']
  >(
    () =>
      hasDeleteSession
        ? (session) => externalCallbacksRef.current.onDeleteSession?.(session)
        : undefined,
    [hasDeleteSession]
  );

  const stableOnCreateSession = useMemo<(() => void) | undefined>(
    () =>
      hasCreateSession
        ? () => {
            externalCallbacksRef.current.onCreateSession?.();
          }
        : undefined,
    [hasCreateSession]
  );

  const stableOnCreateSessionWithExecutor = useMemo<
    SessionCanvasViewProps['onCreateSessionWithExecutor']
  >(
    () =>
      hasCreateSessionWithExecutor
        ? (executor) => {
            externalCallbacksRef.current.onCreateSessionWithExecutor?.(
              executor
            );
          }
        : undefined,
    [hasCreateSessionWithExecutor]
  );

  const stableOnApiReady = useMemo<SessionCanvasViewProps['onApiReady']>(
    () =>
      hasApiReady
        ? (api) => {
            externalCallbacksRef.current.onApiReady?.(api);
          }
        : undefined,
    [hasApiReady]
  );

  const [creationHost, setCreationHost] = useState<HTMLDivElement | null>(null);
  useLayoutEffect(
    () => (creationHost ? registerCanvasCreationHost(creationHost) : undefined),
    [creationHost]
  );

  const dockPosition = useCanvasDockPosition();
  const viewportPosition = useCanvasViewportPosition();

  const [importMode, setImportMode] = useState<CanvasImportMode>(null);
  const [selectionMenu, setSelectionMenu] =
    useState<CanvasSelectionMenuState | null>(null);
  const [selectedIds, setSelectedIds] = useState<ReadonlySet<string>>(
    () => new Set()
  );
  const selectedIdsRef = useRef(selectedIds);
  selectedIdsRef.current = selectedIds;
  const marqueeSelectingRef = useRef(false);

  const boardLifecycleRef = useRef<CanvasBoardLifecycleHandlers>({
    isDragActive: () => false,
    onBoardSwitched: () => {},
  });

  const workspace = useCanvasWorkspaceState({
    projectId,
    t,
    fitView,
    setViewport,
    setSelectedIds,
    setSelectionMenu,
    boardLifecycleRef,
  });

  const sessionSync = useCanvasSessionSync({
    projectId,
    sessions,
    sessionsReady,
    documentState: workspace.documentState,
    documentRef: workspace.documentRef,
    selectedIds,
    marqueeSelectingRef,
    persist: workspace.persist,
    onPresentIdsChange,
    onWindowSessionIdsChange,
    onSelectedSessionChange,
  });

  const [viewportState, setViewportState] = useState<Viewport | null>(
    () => workspace.documentState.viewport ?? null
  );
  const previousMarkedNodesRef = useRef<Map<string, Node>>(new Map());
  const previousMarkedResultRef = useRef<Node[] | undefined>(undefined);
  const appliedViewportSyncEpochRef = useRef(workspace.viewportSyncEpoch);

  useLayoutEffect(() => {
    if (appliedViewportSyncEpochRef.current === workspace.viewportSyncEpoch) {
      return;
    }
    appliedViewportSyncEpochRef.current = workspace.viewportSyncEpoch;
    if (workspace.documentState.viewport) {
      setViewportState(workspace.documentState.viewport);
    }
  }, [workspace.documentState.viewport, workspace.viewportSyncEpoch]);

  const commitSettledViewport = useCallback((viewport: Viewport) => {
    startTransition(() => {
      setViewportState((prev) =>
        prev &&
        prev.x === viewport.x &&
        prev.y === viewport.y &&
        prev.zoom === viewport.zoom
          ? prev
          : viewport
      );
    });
  }, []);

  const viewportPan = useCanvasViewportPan({
    surfaceRef,
    dotBackgroundRef,
    onlyRenderVisibleRef,
    documentRef: workspace.documentRef,
    zoomRef: workspace.zoomRef,
    pendingViewport: workspace.pendingViewport,
    pendingViewportDirtyRef: workspace.pendingViewportDirtyRef,
    selectedIdsRef,
    setSelectionMenu,
    getViewport,
    setViewport,
    setCenter,
    screenToFlowPosition,
    scheduleViewportSave: workspace.scheduleViewportSave,
    onViewportSettled: commitSettledViewport,
  });

  const links = useCanvasLinks({
    activeCanvasId: workspace.workspaceState.activeCanvasId,
    nodes: sessionSync.nodes,
    documentState: workspace.documentState,
    documentRef: workspace.documentRef,
    persist: workspace.persist,
    screenToFlowPosition,
  });

  const actions = useCanvasNodeActions({
    projectId,
    sessionsReady,
    sessionsById: sessionSync.sessionsById,
    sessionsByIdRef: sessionSync.sessionsByIdRef,
    documentRef: workspace.documentRef,
    selectedIds,
    selectedIdsRef,
    setSelectedIds,
    updateNodes: workspace.updateNodes,
    holdSessionId: sessionSync.holdSessionId,
    presentSessionIds: sessionSync.presentSessionIds,
    addLinkToDocument: links.addLinkToDocument,
    canvasFlowCenter: viewportPan.canvasFlowCenter,
    currentCanvasZoom: viewportPan.currentCanvasZoom,
    focusCanvasNode: viewportPan.focusCanvasNode,
    fitView,
    setCenter,
    screenToFlowPosition,
    registerWorkspaceController,
    onApiReady: stableOnApiReady,
    onCreateSession: stableOnCreateSession,
    t,
  });

  const drag = useCanvasDragAndFlowNodes({
    surfaceRef,
    documentRef: workspace.documentRef,
    flowNodeCacheRef: workspace.flowNodeCacheRef,
    zoomRef: workspace.zoomRef,
    marqueeSelectingRef,
    onMarqueeSelectionEnd: sessionSync.syncSelectedSession,
    onDragActiveChange: viewportPan.setDragMinimapSuspended,
    nodes: sessionSync.nodes,
    allPlacedSessionIds: sessionSync.allPlacedSessionIds,
    runningSessionIds: sessionSync.runningSessionIds,
    reviewSessionIds: sessionSync.reviewSessionIds,
    selectedIds,
    setSelectedIds,
    updateNodes: workspace.updateNodes,
    expandCard: actions.expandCard,
    resetPanState: viewportPan.resetPanState,
  });

  boardLifecycleRef.current = {
    isDragActive: drag.isDragActive,
    onBoardSwitched: () => {
      setSelectedIds(new Set());
      setSelectionMenu(null);
      drag.resetDragState();
    },
  };

  useCanvasKeyboardShortcuts({
    surfaceRef,
    documentRef: workspace.documentRef,
    selectedIds,
    getCurrentHistory: workspace.getCurrentHistory,
    deleteSelection: actions.deleteSelection,
    undoCanvas: workspace.undoCanvas,
    redoCanvas: workspace.redoCanvas,
    expandCard: actions.expandCard,
    collapseCard: actions.collapseCard,
  });

  useLayoutEffect(() => {
    const surface = surfaceRef.current;
    if (!surface) {
      return undefined;
    }
    if (links.isConnecting) {
      surface.setAttribute('data-canvas-connecting', '');
    } else {
      surface.removeAttribute('data-canvas-connecting');
    }
    return () => {
      surface.removeAttribute('data-canvas-connecting');
    };
  }, [links.isConnecting]);

  const viewContext = useMemo<SessionCanvasViewContextValue>(
    () => ({
      sessionStore: sessionSync.sessionStoreRef.current ?? undefined,
      sessionsReady,
      expandCard: actions.expandCard,
      collapseCard: actions.collapseCard,
      removeCard: actions.removeCard,
      zoomToCard: actions.zoomToCard,
      previewResize: actions.previewResize,
      resizeCard: actions.resizeCard,
      resetCardSize: actions.resetCardSize,
      renameGroup: actions.renameGroup,
      toggleGroupShowAll: actions.toggleGroupShowAll,
      beginGroupResize: actions.beginGroupResize,
      previewGroupResize: actions.previewGroupResize,
      resizeGroup: actions.resizeGroup,
      collapseGroup: actions.collapseGroup,
      onRenameSession: stableOnRenameSession,
      onArchiveSession: stableOnArchiveSession,
      onDeleteSession: stableOnDeleteSession,
      beginHandleConnect: links.beginHandleConnect,
      completeHandleConnect: links.completeHandleConnect,
      hoverHandleTarget: links.hoverHandleTarget,
      openOrFocusPanelNode: actions.openOrFocusPanelNode,
      openOrFocusSessionNode: actions.openOrFocusSessionNode,
      duplicateCanvasNode: actions.duplicateCanvasNode,
      closeOtherCanvasNodes: actions.closeOtherCanvasNodes,
      sortCanvasNodes: actions.sortCanvasNodes,
      onCreateSessionWithExecutor: stableOnCreateSessionWithExecutor,
      onNewSession: stableOnCreateSession,
      updatePanelNodeMeta: actions.updatePanelNodeMeta,
    }),
    [
      actions.beginGroupResize,
      actions.closeOtherCanvasNodes,
      actions.collapseCard,
      actions.collapseGroup,
      actions.duplicateCanvasNode,
      actions.expandCard,
      actions.openOrFocusPanelNode,
      actions.openOrFocusSessionNode,
      actions.previewGroupResize,
      actions.previewResize,
      actions.removeCard,
      actions.renameGroup,
      actions.resetCardSize,
      actions.resizeCard,
      actions.resizeGroup,
      actions.sortCanvasNodes,
      actions.toggleGroupShowAll,
      actions.updatePanelNodeMeta,
      actions.zoomToCard,
      links.beginHandleConnect,
      links.completeHandleConnect,
      links.hoverHandleTarget,
      sessionSync.sessionStoreRef,
      sessionsReady,
      stableOnArchiveSession,
      stableOnCreateSession,
      stableOnCreateSessionWithExecutor,
      stableOnDeleteSession,
      stableOnRenameSession,
    ]
  );

  const [surfaceSize, setSurfaceSize] = useState<{
    width: number;
    height: number;
  }>({ width: 0, height: 0 });

  useLayoutEffect(() => {
    const surface = surfaceRef.current;
    if (!surface) {
      return undefined;
    }
    const measure = () => {
      const rect = surface.getBoundingClientRect();
      const width = Math.max(0, Math.round(rect.width));
      const height = Math.max(0, Math.round(rect.height));
      setSurfaceSize((prev) =>
        prev.width === width && prev.height === height
          ? prev
          : { width, height }
      );
    };
    measure();
    if (typeof ResizeObserver === 'undefined') {
      return undefined;
    }
    const observer = new ResizeObserver(measure);
    observer.observe(surface);
    return () => {
      observer.disconnect();
    };
  }, []);

  const {
    handleFlowInit: panHandleFlowInit,
    handleMove: panHandleMove,
    handleMoveEnd: panHandleMoveEnd,
  } = viewportPan;

  const handleFlowInit = useCallback(
    (instance: { getZoom: () => number; getViewport?: () => Viewport }) => {
      panHandleFlowInit(instance);
      const next =
        typeof instance.getViewport === 'function'
          ? instance.getViewport()
          : getViewport();
      setViewportState(next);
    },
    [getViewport, panHandleFlowInit]
  );

  // Never trigger React state updates or off-screen card mounts/unmounts during
  // active pan/zoom frames; reconcile off-screen culling once motion settles.
  const handleFlowMove = useCallback(
    (event: unknown, viewport: Viewport) => {
      panHandleMove(event, viewport);
    },
    [panHandleMove]
  );

  const handleFlowMoveEnd = useCallback(
    (event: unknown, viewport: Viewport) => {
      panHandleMoveEnd(event, viewport);
      commitSettledViewport(viewport);
    },
    [commitSettledViewport, panHandleMoveEnd]
  );

  const {
    flowNodes: dragFlowNodes,
    layoutNodes: dragLayoutNodes,
    isDragActive,
  } = drag;
  const dragActiveNow = isDragActive();

  const empty = sessionSync.nodes.length === 0;
  const effectiveViewport =
    viewportState ??
    (surfaceSize.width > 0 && surfaceSize.height > 0 ? getViewport() : null);
  const [focusedInstanceId, setFocusedInstanceId] = useState<string | null>(
    null
  );
  const focusedIds = useMemo(
    () =>
      focusedInstanceId ? new Set([focusedInstanceId]) : EMPTY_FOCUSED_IDS,
    [focusedInstanceId]
  );
  // Conversation composers inside canvas detail nodes are portaled into the
  // node slot from an ancestor (`KanbanSessionConversationPlacementProvider`).
  // React synthetic `onFocusCapture`/`onBlurCapture` follow the React fiber
  // tree and never fire for portaled children; native capture-phase DOM
  // listeners follow the real DOM tree and catch both direct and portaled focus.
  useLayoutEffect(() => {
    const surface = surfaceRef.current;
    if (!surface) {
      return undefined;
    }

    const syncFocusedNode = () => {
      const active = document.activeElement;
      const nextId =
        active && surface.contains(active) ? extractCanvasNodeId(active) : null;
      setFocusedInstanceId((current) =>
        current === nextId ? current : nextId
      );
    };

    const handleNativeFocusCapture = (event: FocusEvent) => {
      const nextId = extractCanvasNodeId(event.target);
      setFocusedInstanceId((current) =>
        current === nextId ? current : nextId
      );
    };

    const handleNativeBlurCapture = (event: FocusEvent) => {
      const nextId =
        event.relatedTarget instanceof globalThis.Node &&
        surface.contains(event.relatedTarget)
          ? extractCanvasNodeId(event.relatedTarget)
          : null;
      setFocusedInstanceId((current) =>
        current === nextId ? current : nextId
      );
    };

    syncFocusedNode();
    surface.addEventListener('focus', handleNativeFocusCapture, true);
    surface.addEventListener('blur', handleNativeBlurCapture, true);
    return () => {
      surface.removeEventListener('focus', handleNativeFocusCapture, true);
      surface.removeEventListener('blur', handleNativeBlurCapture, true);
    };
  }, []);

  const renderedFlowNodes = useMemo(() => {
    const marked = markOffscreenNonLiveFlowNodes({
      flowNodes: dragFlowNodes,
      layoutNodes: dragLayoutNodes,
      runningSessionIds: sessionSync.runningSessionIds,
      selectedIds,
      focusedIds,
      viewport: effectiveViewport,
      surfaceSize,
      dragActive: dragActiveNow,
      previousMarkedById: previousMarkedNodesRef.current,
      previousResult: previousMarkedResultRef.current,
    });
    if (marked !== previousMarkedResultRef.current) {
      const nextMap = new Map<string, Node>();
      for (const node of marked) {
        nextMap.set(node.id, node);
      }
      previousMarkedNodesRef.current = nextMap;
      previousMarkedResultRef.current = marked;
    }
    return marked;
  }, [
    dragActiveNow,
    dragFlowNodes,
    dragLayoutNodes,
    effectiveViewport,
    focusedIds,
    selectedIds,
    sessionSync.runningSessionIds,
    surfaceSize,
  ]);
  onlyRenderVisibleRef.current = false;

  const selectedNodes = useMemo(
    () => sessionSync.nodes.filter((node) => selectedIds.has(node.id)),
    [selectedIds, sessionSync.nodes]
  );
  const selectedCards = useMemo(
    () => selectedNodes.filter((node) => !isGroupNode(node)),
    [selectedNodes]
  );
  const selectedExpanded =
    selectedCards.length > 0 && selectedCards.every((node) => node.expanded);
  const canGroup = useMemo(
    () => canGroupSelection(sessionSync.nodes, selectedIds),
    [selectedIds, sessionSync.nodes]
  );

  const { updateNodes } = workspace;
  const { deleteSelection, openOrFocusPanelNode } = actions;

  const handleCreatePanelNode = useCallback(
    (options: Parameters<typeof openOrFocusPanelNode>[0]) => {
      openOrFocusPanelNode(options);
    },
    [openOrFocusPanelNode]
  );

  const handleFitView = useCallback(() => {
    void fitView({ padding: 0.2, duration: 300 });
  }, [fitView]);

  const canvasContextMenuItems = useMemo<ProductContextMenuItem[]>(
    () => [
      {
        id: 'group-selection',
        label: t('hubCanvas.groupSelection'),
        disabled: !canGroup,
        onSelect: () => {
          updateNodes((items) =>
            groupSelection(
              items,
              selectedIds,
              t('settings:kanbanUi.defaultGroupName')
            )
          );
        },
      },
      {
        id: 'remove-nodes',
        label: t('hubCanvas.removeNodes'),
        onSelect: () => {
          deleteSelection();
        },
      },
    ],
    [canGroup, deleteSelection, selectedIds, t, updateNodes]
  );

  const sharedDockProps = useMemo(
    () => ({
      canUndo: workspace.canUndo,
      canRedo: workspace.canRedo,
      onUndo: workspace.undoCanvas,
      onRedo: workspace.redoCanvas,
      selectedCount: selectedIds.size,
      selectedExpanded,
      selectedNodes,
      onCollapseGroup: actions.collapseGroup,
      onCreateGroup: actions.createGroupAtView,
      onCreateSession: stableOnCreateSession,
      onCreateSessionWithExecutor: stableOnCreateSessionWithExecutor,
      onCreatePanelNode: handleCreatePanelNode,
      onSelectImportMode: setImportMode,
      onFitView: handleFitView,
      onAutoArrange: actions.autoArrange,
      onExpandSelection: actions.expandSelection,
      onCollapseSelection: actions.collapseSelection,
      onDeleteSelection: actions.deleteSelection,
    }),
    [
      actions.autoArrange,
      actions.collapseGroup,
      actions.collapseSelection,
      actions.createGroupAtView,
      actions.deleteSelection,
      actions.expandSelection,
      handleCreatePanelNode,
      handleFitView,
      selectedExpanded,
      selectedIds.size,
      selectedNodes,
      stableOnCreateSession,
      stableOnCreateSessionWithExecutor,
      workspace.canRedo,
      workspace.canUndo,
      workspace.redoCanvas,
      workspace.undoCanvas,
    ]
  );

  return (
    <SessionCanvasViewProvider value={viewContext}>
      <div
        ref={surfaceRef}
        tabIndex={-1}
        data-canvas-drop="true"
        className="canvas-surface relative h-full w-full outline-none"
        onDragOver={actions.handleNativeDragOver}
        onDrop={actions.handleNativeDrop}
      >
        <div className="h-full w-full" data-context-menu-zone="forbidden">
          <ReactFlow
            nodes={renderedFlowNodes}
            edges={EMPTY_FLOW_EDGES}
            nodeTypes={NODE_TYPES}
            nodesConnectable={false}
            edgesReconnectable={false}
            edgesFocusable={false}
            connectionMode={ConnectionMode.Loose}
            onNodesChange={drag.handleNodesChange}
            onNodeDragStart={drag.handleNodeDragStart}
            onNodeDrag={drag.handleNodeDrag}
            onNodeDragStop={drag.handleNodeDragStop}
            onNodeDoubleClick={drag.handleNodeDoubleClick}
            onSelectionStart={drag.handleSelectionStart}
            onSelectionEnd={drag.handleSelectionEnd}
            onPaneContextMenu={drag.preventFlowContextMenu}
            onNodeContextMenu={drag.preventFlowContextMenu}
            onSelectionContextMenu={drag.preventFlowContextMenu}
            onMoveStart={viewportPan.handleMoveStart}
            onMove={handleFlowMove}
            onMoveEnd={handleFlowMoveEnd}
            onInit={handleFlowInit}
            fitView={workspace.documentState.viewport == null}
            fitViewOptions={CANVAS_FIT_VIEW_OPTIONS}
            defaultViewport={workspace.documentState.viewport ?? undefined}
            minZoom={CANVAS_MIN_ZOOM}
            maxZoom={CANVAS_MAX_ZOOM}
            elevateNodesOnSelect={false}
            onlyRenderVisibleElements={false}
            panOnDrag={CANVAS_PAN_ON_DRAG}
            selectionOnDrag
            selectionMode={SelectionMode.Partial}
            panOnScroll
            selectionKeyCode={null}
            multiSelectionKeyCode={CANVAS_MULTI_SELECTION_KEYS}
            deleteKeyCode={null}
            zoomOnDoubleClick={false}
            proOptions={CANVAS_PRO_OPTIONS}
          >
            <CanvasModifierWheelZoom
              minZoom={CANVAS_MIN_ZOOM}
              maxZoom={CANVAS_MAX_ZOOM}
              getLiveViewport={viewportPan.getLiveViewport}
              onZoomFrame={viewportPan.applyDirectDomZoom}
              onZoomSettle={viewportPan.settleDirectDomZoom}
            />
            <CanvasDotBackground
              ref={dotBackgroundRef}
              gap={BOARD_DOT_GAP}
              size={1.5}
              className="canvas-dots"
            />
            <CanvasAlignGuidesPortal
              alignGuidesStore={drag.alignGuidesStore}
              zoomRef={workspace.zoomRef}
            />
            {links.sessionLinks.length > 0 || links.isConnecting ? (
              <CanvasLinksLayer
                activeCanvasId={workspace.workspaceState.activeCanvasId}
                layoutNodes={drag.layoutNodes}
                dragOverlayStore={drag.dragOverlayStore}
                sessionLinks={links.sessionLinks}
                connectingStore={links.connectingStore}
                disconnectLinkLabel={t('hubCanvas.disconnectLink')}
                onDisconnectLink={links.disconnectLink}
              />
            ) : null}
            <CanvasMergeDropHintPortal dropHint={drag.dropHint} />
            {dockPosition === 'bottom' ? (
              <Panel
                position="bottom-center"
                data-canvas-export-skip=""
                data-dock-position="bottom"
              >
                <div
                  className="flex items-center gap-2"
                  onPointerDown={(event) => event.stopPropagation()}
                  onMouseDown={(event) => event.stopPropagation()}
                >
                  <CanvasDockControls
                    {...sharedDockProps}
                    orientation="horizontal"
                    menuSide="top"
                  />
                </div>
              </Panel>
            ) : null}
            <SessionCanvasViewportPanel
              mapVisible={workspace.documentState.minimapVisible}
              suspendMinimapStore={viewportPan.suspendMinimapStore}
              position={viewportPosition}
              leftOffsetPx={
                !hideSessionList && listVisible ? listWidth + 24 : undefined
              }
              canvases={workspace.workspaceState.canvases}
              activeCanvasId={workspace.workspaceState.activeCanvasId}
              onSelectCanvas={workspace.handleSelectCanvas}
              onCreateCanvas={workspace.handleCreateCanvas}
              onRenameCanvas={workspace.handleRenameCanvas}
              onDeleteCanvas={workspace.handleDeleteCanvas}
              onMapVisibleChange={workspace.handleMapVisibleChange}
            />
          </ReactFlow>
        </div>

        <div className="canvas-pan-shield" aria-hidden="true" />

        {dockPosition !== 'bottom' ? (
          <CanvasSideDockOverlay
            {...sharedDockProps}
            dockPosition={dockPosition}
            hideSessionList={hideSessionList}
            listVisible={listVisible}
            listWidth={listWidth}
          />
        ) : null}

        {!hideSessionList ? (
          <FloatingSessionList collapsed={!listVisible} width={listWidth}>
            {list}
          </FloatingSessionList>
        ) : null}

        <CanvasCreationPanelHost
          setCreationHost={setCreationHost}
          hideSessionList={hideSessionList}
          listVisible={listVisible}
          listWidth={listWidth}
          createPanel={createPanel}
        />

        {empty ? (
          <CanvasEmptyState onImportRecent={() => setImportMode('recent')} />
        ) : null}

        {importMode != null ? (
          <ImportRecentSessionsDialog
            open
            mode={importMode}
            projectName={projectName}
            sessions={sessions}
            presentSessionIds={sessionSync.presentSessionIdsSet}
            onOpenChange={(open) => {
              if (!open) setImportMode(null);
            }}
            onImport={actions.importSessions}
          />
        ) : null}

        {selectionMenu ? (
          <ProductContextMenu
            x={selectionMenu.x}
            y={selectionMenu.y}
            items={canvasContextMenuItems}
            onClose={() => setSelectionMenu(null)}
          />
        ) : null}
      </div>
    </SessionCanvasViewProvider>
  );
}
