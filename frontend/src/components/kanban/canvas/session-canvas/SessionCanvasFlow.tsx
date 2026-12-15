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
  viewport: Viewport | null;
  surfaceSize: { width: number; height: number };
  marginPx?: number;
  dragActive?: boolean;
  previousMarkedById?: ReadonlyMap<string, Node>;
}

/**
 * Marks off-screen non-live (idle/completed) canvas cards with `data.offscreen = true`
 * while keeping EVERY node in the ReactFlow `nodes` array so `<MiniMap />`,
 * `fitView()`, `zoomToCard()`, and `autoArrange()` retain complete board geometry.
 * Live/running sessions, selected nodes, groups, and expanded interactive panels
 * stay mounted without off-screen placeholders.
 *
 * When `dragActive` is true, existing off-screen state is preserved instead of
 * mass-mounting every off-screen card on drag start (selected/dragged cards are
 * already kept live via `selectedIds`).
 */
export function markOffscreenNonLiveFlowNodes({
  flowNodes,
  layoutNodes,
  runningSessionIds,
  selectedIds,
  viewport,
  surfaceSize,
  marginPx = CANVAS_OFFSCREEN_CULL_MARGIN_PX,
  dragActive = false,
  previousMarkedById,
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
      if (!node.data?.offscreen) {
        return node;
      }
      anyChanged = true;
      return {
        ...node,
        data: {
          ...node.data,
          offscreen: false,
        },
      };
    });
    return anyChanged ? cleared : flowNodes;
  }

  const offscreenIds = new Set<string>();

  if (dragActive && previousMarkedById) {
    for (const model of layoutNodes) {
      if (isGroupNode(model)) {
        continue;
      }
      if (
        isLiveCanvasNode(model, runningSessionIds) ||
        selectedIds.has(model.id)
      ) {
        continue;
      }
      const prevNode = previousMarkedById.get(`session-${model.id}`);
      if (prevNode?.data?.offscreen) {
        offscreenIds.add(model.id);
      }
    }
  } else {
    const minX = (-viewport.x - marginPx) / viewport.zoom;
    const minY = (-viewport.y - marginPx) / viewport.zoom;
    const maxX = (surfaceSize.width - viewport.x + marginPx) / viewport.zoom;
    const maxY = (surfaceSize.height - viewport.y + marginPx) / viewport.zoom;

    const intersects = (rect: {
      x: number;
      y: number;
      width: number;
      height: number;
    }) =>
      rect.x + rect.width >= minX &&
      rect.x <= maxX &&
      rect.y + rect.height >= minY &&
      rect.y <= maxY;

    for (const model of layoutNodes) {
      if (isGroupNode(model)) {
        continue;
      }
      const keepLive =
        isLiveCanvasNode(model, runningSessionIds) ||
        selectedIds.has(model.id) ||
        intersects(worldRect(layoutNodes, model));
      if (!keepLive) {
        offscreenIds.add(model.id);
      }
    }
  }

  let anyChanged = false;
  const nextNodes = flowNodes.map((node) => {
    const instanceId = parseCanvasNodeId(node.id);
    const nextOffscreen = instanceId ? offscreenIds.has(instanceId) : false;
    if (Boolean(node.data?.offscreen) === nextOffscreen) {
      return node;
    }
    const prevMarked = previousMarkedById?.get(node.id);
    if (
      prevMarked &&
      Boolean(prevMarked.data?.offscreen) === nextOffscreen &&
      prevMarked.position.x === node.position.x &&
      prevMarked.position.y === node.position.y &&
      prevMarked.width === node.width &&
      prevMarked.height === node.height &&
      prevMarked.selected === node.selected &&
      prevMarked.zIndex === node.zIndex &&
      prevMarked.hidden === node.hidden &&
      prevMarked.type === node.type &&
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
      },
    };
  });

  return anyChanged ? nextNodes : flowNodes;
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

  useLayoutEffect(() => {
    if (workspace.documentState.viewport) {
      setViewportState(workspace.documentState.viewport);
    }
  }, [workspace.documentState.viewport]);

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
    onApiReady,
    onCreateSession,
    t,
  });

  const drag = useCanvasDragAndFlowNodes({
    surfaceRef,
    documentRef: workspace.documentRef,
    flowNodeCacheRef: workspace.flowNodeCacheRef,
    zoomRef: workspace.zoomRef,
    marqueeSelectingRef,
    onMarqueeSelectionEnd: sessionSync.syncSelectedSession,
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
      onRenameSession,
      onArchiveSession,
      onDeleteSession,
      beginHandleConnect: links.beginHandleConnect,
      completeHandleConnect: links.completeHandleConnect,
      hoverHandleTarget: links.hoverHandleTarget,
      isConnectingLink: links.isConnecting,
      openOrFocusPanelNode: actions.openOrFocusPanelNode,
      openOrFocusSessionNode: actions.openOrFocusSessionNode,
      duplicateCanvasNode: actions.duplicateCanvasNode,
      closeOtherCanvasNodes: actions.closeOtherCanvasNodes,
      sortCanvasNodes: actions.sortCanvasNodes,
      onCreateSessionWithExecutor,
      onNewSession: onCreateSession,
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
      links.isConnecting,
      onArchiveSession,
      onCreateSession,
      onCreateSessionWithExecutor,
      onDeleteSession,
      onRenameSession,
      sessionSync.sessionStoreRef,
      sessionsReady,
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
  const renderedFlowNodes = useMemo(() => {
    const marked = markOffscreenNonLiveFlowNodes({
      flowNodes: dragFlowNodes,
      layoutNodes: dragLayoutNodes,
      runningSessionIds: sessionSync.runningSessionIds,
      selectedIds,
      viewport: effectiveViewport,
      surfaceSize,
      dragActive: dragActiveNow,
      previousMarkedById: previousMarkedNodesRef.current,
    });
    const nextMap = new Map<string, Node>();
    for (const node of marked) {
      nextMap.set(node.id, node);
    }
    previousMarkedNodesRef.current = nextMap;
    return marked;
  }, [
    dragActiveNow,
    dragFlowNodes,
    dragLayoutNodes,
    effectiveViewport,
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
      onCreateSession,
      onCreateSessionWithExecutor,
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
      onCreateSession,
      onCreateSessionWithExecutor,
      selectedExpanded,
      selectedIds.size,
      selectedNodes,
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
            />
            <CanvasDotBackground
              ref={dotBackgroundRef}
              gap={BOARD_DOT_GAP}
              size={1.5}
              className="canvas-dots"
            />
            <CanvasAlignGuidesPortal
              alignGuides={drag.alignGuides}
              zoom={workspace.zoomRef.current}
            />
            {links.sessionLinks.length > 0 || links.connectingState ? (
              <CanvasLinksLayer
                activeCanvasId={workspace.workspaceState.activeCanvasId}
                layoutNodes={drag.layoutNodes}
                dragOverlayStore={drag.dragOverlayStore}
                sessionLinks={links.sessionLinks}
                connectingState={links.connectingState}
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

        <ImportRecentSessionsDialog
          open={importMode != null}
          mode={importMode ?? 'recent'}
          projectName={projectName}
          sessions={sessions}
          presentSessionIds={sessionSync.presentSessionIds()}
          onOpenChange={(open) => {
            if (!open) setImportMode(null);
          }}
          onImport={actions.importSessions}
        />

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
