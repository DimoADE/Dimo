import { useLayoutEffect, useMemo, useRef, useState } from 'react';
import {
  ConnectionMode,
  Panel,
  ReactFlow,
  SelectionMode,
  useReactFlow,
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
} from '../canvasGrouping';
import {
  BOARD_DOT_GAP,
  canvasHasLiveSurfaces,
  CANVAS_MAX_ZOOM,
  CANVAS_MIN_ZOOM,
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

  const empty = sessionSync.nodes.length === 0;
  const onlyRenderVisibleElements =
    !canvasHasLiveSurfaces(sessionSync.nodes) &&
    sessionSync.nodes.length > CANVAS_VIRTUALIZATION_NODE_THRESHOLD;
  onlyRenderVisibleRef.current = onlyRenderVisibleElements;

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
            nodes={drag.flowNodes}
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
            onMove={viewportPan.handleMove}
            onMoveEnd={viewportPan.handleMoveEnd}
            onInit={viewportPan.handleFlowInit}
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
