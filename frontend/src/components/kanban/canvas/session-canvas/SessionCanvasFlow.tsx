import {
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
  CANVAS_VIRTUALIZATION_NODE_THRESHOLD,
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

export const CANVAS_OFFSCREEN_CULL_MARGIN_PX = 320;
const VIEWPORT_UPDATE_QUANTUM_PX = 48;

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

export function shouldUseReactFlowOnlyVisible(
  nodes: readonly SessionCanvasNode[],
  runningSessionIds: ReadonlySet<string>
): boolean {
  if (nodes.length <= CANVAS_VIRTUALIZATION_NODE_THRESHOLD) {
    return false;
  }
  return !nodes.some((node) => isLiveCanvasNode(node, runningSessionIds));
}

export interface CullOffscreenNodesInput {
  flowNodes: Node[];
  layoutNodes: readonly SessionCanvasNode[];
  runningSessionIds: ReadonlySet<string>;
  selectedIds: ReadonlySet<string>;
  viewport: Viewport | null;
  surfaceSize: { width: number; height: number };
  marginPx?: number;
  dragActive?: boolean;
}

/**
 * Virtualizes off-screen non-live (idle/completed) canvas cards while keeping
 * every live/running/streaming session card and expanded interactive panel
 * mounted so streaming output and PTY/WebView state are never interrupted.
 */
export function cullOffscreenNonLiveFlowNodes({
  flowNodes,
  layoutNodes,
  runningSessionIds,
  selectedIds,
  viewport,
  surfaceSize,
  marginPx = CANVAS_OFFSCREEN_CULL_MARGIN_PX,
  dragActive = false,
}: CullOffscreenNodesInput): Node[] {
  if (
    dragActive ||
    !viewport ||
    !(viewport.zoom > 0) ||
    !(surfaceSize.width > 0) ||
    !(surfaceSize.height > 0) ||
    flowNodes.length === 0
  ) {
    return flowNodes;
  }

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

  const keptIds = new Set<string>();
  const keptParentGroupIds = new Set<string>();

  for (const model of layoutNodes) {
    if (isGroupNode(model)) {
      continue;
    }
    const keep =
      isLiveCanvasNode(model, runningSessionIds) ||
      selectedIds.has(model.id) ||
      intersects(worldRect(layoutNodes, model));
    if (keep) {
      keptIds.add(model.id);
      if (model.parentId && !model.expanded) {
        keptParentGroupIds.add(model.parentId);
      }
    }
  }

  for (const model of layoutNodes) {
    if (!isGroupNode(model)) {
      continue;
    }
    if (
      selectedIds.has(model.id) ||
      keptParentGroupIds.has(model.id) ||
      intersects(worldRect(layoutNodes, model))
    ) {
      keptIds.add(model.id);
    }
  }

  const filtered = flowNodes.filter((node) => {
    const instanceId = parseCanvasNodeId(node.id);
    if (!instanceId) {
      return true;
    }
    return keptIds.has(instanceId);
  });

  return filtered.length === flowNodes.length ? flowNodes : filtered;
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
      sessionStore: sessionSync.sessionStoreRef.current,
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

  const [viewportState, setViewportState] = useState<Viewport | null>(
    () => workspace.documentState.viewport ?? null
  );
  const lastAppliedViewportRef = useRef<Viewport | null>(viewportState);
  lastAppliedViewportRef.current = viewportState;

  useLayoutEffect(() => {
    if (workspace.documentState.viewport) {
      setViewportState(workspace.documentState.viewport);
    }
  }, [workspace.documentState.viewport]);

  const handleFlowInit = useCallback(
    (instance: { getZoom: () => number; getViewport?: () => Viewport }) => {
      viewportPan.handleFlowInit(instance);
      const next =
        typeof instance.getViewport === 'function'
          ? instance.getViewport()
          : getViewport();
      setViewportState(next);
    },
    [getViewport, viewportPan]
  );

  const handleFlowMove = useCallback(
    (event: unknown, viewport: Viewport) => {
      viewportPan.handleMove(event, viewport);
      const prev = lastAppliedViewportRef.current;
      if (
        !prev ||
        Math.abs(prev.x - viewport.x) >= VIEWPORT_UPDATE_QUANTUM_PX ||
        Math.abs(prev.y - viewport.y) >= VIEWPORT_UPDATE_QUANTUM_PX ||
        Math.abs(prev.zoom - viewport.zoom) >= 0.05
      ) {
        setViewportState(viewport);
      }
    },
    [viewportPan]
  );

  const handleFlowMoveEnd = useCallback(
    (event: unknown, viewport: Viewport) => {
      viewportPan.handleMoveEnd(event, viewport);
      setViewportState(viewport);
    },
    [viewportPan]
  );

  const empty = sessionSync.nodes.length === 0;
  const onlyRenderVisibleElements = shouldUseReactFlowOnlyVisible(
    sessionSync.nodes,
    sessionSync.runningSessionIds
  );
  const effectiveViewport =
    viewportState ??
    (surfaceSize.width > 0 && surfaceSize.height > 0 ? getViewport() : null);
  const renderedFlowNodes = useMemo(
    () =>
      cullOffscreenNonLiveFlowNodes({
        flowNodes: drag.flowNodes,
        layoutNodes: drag.layoutNodes,
        runningSessionIds: sessionSync.runningSessionIds,
        selectedIds,
        viewport: effectiveViewport,
        surfaceSize,
        dragActive: drag.isDragActive(),
      }),
    [
      drag,
      effectiveViewport,
      selectedIds,
      sessionSync.runningSessionIds,
      surfaceSize,
    ]
  );
  onlyRenderVisibleRef.current =
    onlyRenderVisibleElements ||
    renderedFlowNodes.length < drag.flowNodes.length;

  const selectedNodes = sessionSync.nodes.filter((node) =>
    selectedIds.has(node.id)
  );
  const selectedCards = selectedNodes.filter((node) => !isGroupNode(node));
  const selectedExpanded =
    selectedCards.length > 0 && selectedCards.every((node) => node.expanded);
  const canGroup = canGroupSelection(sessionSync.nodes, selectedIds);

  const { updateNodes } = workspace;
  const { deleteSelection } = actions;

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

  const sharedDockProps = {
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
    onCreatePanelNode: (options: Parameters<typeof actions.openOrFocusPanelNode>[0]) => {
      actions.openOrFocusPanelNode(options);
    },
    onSelectImportMode: setImportMode,
    onFitView: () => void fitView({ padding: 0.2, duration: 300 }),
    onAutoArrange: actions.autoArrange,
    onExpandSelection: actions.expandSelection,
    onCollapseSelection: actions.collapseSelection,
    onDeleteSelection: actions.deleteSelection,
  };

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
            onlyRenderVisibleElements={onlyRenderVisibleElements}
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
