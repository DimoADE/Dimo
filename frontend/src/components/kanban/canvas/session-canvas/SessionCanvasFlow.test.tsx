import { memo, type ReactNode } from 'react';
import { act, render } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { HotkeysProvider } from 'react-hotkeys-hook';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Node, Viewport } from '@xyflow/react';
import { TooltipProvider } from '@/components/ui/tooltip';
import type { KanbanProjectSessionRecord } from '@/hooks/useKanbanProjectSessions';
import {
  createCanvasNode,
  createCanvasPanelNode,
  expandNode,
  type SessionCanvasNode,
} from '../canvasModel';
import {
  useSessionCanvasView,
  type SessionCanvasViewContextValue,
} from '../CanvasViewContext';
import {
  CANVAS_LOW_ZOOM_LOD_ENTER_THRESHOLD,
  CANVAS_LOW_ZOOM_LOD_EXIT_THRESHOLD,
  CANVAS_OFFSCREEN_CULL_MARGIN_PX,
  CANVAS_OFFSCREEN_LEAVE_MARGIN_PX,
  isLiveCanvasNode,
  markOffscreenNonLiveFlowNodes,
  SessionCanvasFlow,
} from './SessionCanvasFlow';
import { SessionCanvasCardNode } from '../SessionCanvasCardNode';
import { SessionCanvasDetailNode } from '../SessionCanvasDetailNode';

const originalGetBoundingClientRect =
  HTMLElement.prototype.getBoundingClientRect;

const fitView = vi.fn();
const setCenter = vi.fn();
const getViewport = vi.fn<() => Viewport>(() => ({ x: 0, y: 0, zoom: 1 }));
const setViewport = vi.fn();
const screenToFlowPosition = vi.fn(() => ({ x: 40, y: 40 }));

let latestFlowNodes: Node[] = [];
let latestOnlyRenderVisibleElements: boolean | undefined;
let latestOnMoveStart:
  | ((event: unknown, viewport: Viewport) => void)
  | undefined;
let latestOnMove: ((event: unknown, viewport: Viewport) => void) | undefined;
let latestOnMoveEnd: ((event: unknown, viewport: Viewport) => void) | undefined;

let importDialogRenderCount = 0;

vi.mock('../ImportRecentSessionsDialog', () => ({
  ImportRecentSessionsDialog: (props: { open: boolean; mode?: string }) => {
    importDialogRenderCount += 1;
    return (
      <div
        data-testid="mock-import-recent-dialog"
        data-open={String(props.open)}
        data-mode={props.mode ?? ''}
      />
    );
  },
}));

vi.mock('@xyflow/react', () => ({
  ReactFlowProvider: ({ children }: { children: ReactNode }) => children,
  ReactFlow: ({
    children,
    nodes,
    onlyRenderVisibleElements,
    onMoveStart,
    onMove,
    onMoveEnd,
  }: {
    children: ReactNode;
    nodes?: Node[];
    onlyRenderVisibleElements?: boolean;
    onMoveStart?: (event: unknown, viewport: Viewport) => void;
    onMove?: (event: unknown, viewport: Viewport) => void;
    onMoveEnd?: (event: unknown, viewport: Viewport) => void;
  }) => {
    latestFlowNodes = nodes ?? [];
    latestOnlyRenderVisibleElements = onlyRenderVisibleElements;
    latestOnMoveStart = onMoveStart;
    latestOnMove = onMove;
    latestOnMoveEnd = onMoveEnd;
    return <div data-testid="react-flow">{children}</div>;
  },
  Background: () => null,
  BackgroundVariant: { Dots: 'dots' },
  MiniMap: () => null,
  Panel: ({ children }: { children: ReactNode }) => <div>{children}</div>,
  ViewportPortal: ({ children }: { children: ReactNode }) => children,
  SelectionMode: { Partial: 'partial' },
  ConnectionMode: { Loose: 'loose' },
  useReactFlow: () => ({
    fitView,
    setCenter,
    screenToFlowPosition,
    getViewport,
    setViewport,
  }),
  useStore: (
    selector: (state: {
      transform: number[];
      minZoom: number;
      maxZoom: number;
    }) => unknown
  ) => selector({ transform: [0, 0, 1], minZoom: 0.1, maxZoom: 2 }),
  useStoreApi: () => ({
    getState: () => ({
      nodes: [],
      nodeLookup: new Map(),
      setNodes: vi.fn(),
    }),
  }),
  NodeResizer: () => null,
}));

function makeSession(
  id: string,
  options: { isRunning?: boolean; status?: 'todo' | 'done' | 'inprogress' } = {}
): KanbanProjectSessionRecord {
  const now = new Date().toISOString();
  return {
    id,
    updatedAt: now,
    createdAt: now,
    status: options.status ?? 'done',
    isRunning: Boolean(options.isRunning),
    isCompleted: options.status !== 'inprogress' && !options.isRunning,
    isErrored: false,
    fullName: id,
    shortName: id,
    workspace: { id: `ws-${id}` },
    placement: { sessionId: id, workspaceId: `ws-${id}` },
  } as KanbanProjectSessionRecord;
}

function renderFlow(ui: ReactNode) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  const wrap = (node: ReactNode) => (
    <QueryClientProvider client={queryClient}>
      <HotkeysProvider initiallyActiveScopes={['dialog', 'kanban', 'projects']}>
        <TooltipProvider>{node}</TooltipProvider>
      </HotkeysProvider>
    </QueryClientProvider>
  );
  const result = render(wrap(ui));
  return {
    ...result,
    rerender: (nextUi: ReactNode) => result.rerender(wrap(nextUi)),
  };
}

describe('SessionCanvasFlow off-screen non-live virtualization', () => {
  beforeEach(() => {
    window.localStorage.clear();
    importDialogRenderCount = 0;
    latestFlowNodes = [];
    latestOnlyRenderVisibleElements = undefined;
    latestOnMoveStart = undefined;
    latestOnMove = undefined;
    latestOnMoveEnd = undefined;
    getViewport.mockReturnValue({ x: 0, y: 0, zoom: 1 });
    Object.defineProperty(HTMLElement.prototype, 'getBoundingClientRect', {
      configurable: true,
      value: () => ({
        x: 0,
        y: 0,
        left: 0,
        top: 0,
        right: 1000,
        bottom: 800,
        width: 1000,
        height: 800,
        toJSON: () => ({}),
      }),
    });
  });

  afterEach(() => {
    Object.defineProperty(HTMLElement.prototype, 'getBoundingClientRect', {
      configurable: true,
      value: originalGetBoundingClientRect,
    });
  });

  it('classifies live running sessions and expanded live panels separately from idle/completed cards', () => {
    const idleCollapsed = createCanvasNode('s-idle', { x: 0, y: 0 }, 'n-idle');
    const idleExpanded = expandNode(
      createCanvasNode('s-done', { x: 0, y: 0 }, 'n-done')
    );
    const runningCollapsed = createCanvasNode('s-run', { x: 0, y: 0 }, 'n-run');
    const expandedTerminal = createCanvasPanelNode({
      id: 'n-term',
      panelId: 'terminal-1',
      panelComponent: 'terminal',
      panelTitle: 'Terminal',
      position: { x: 0, y: 0 },
      expanded: true,
    });
    const runningSet = new Set(['s-run']);

    expect(isLiveCanvasNode(idleCollapsed, runningSet)).toBe(false);
    expect(isLiveCanvasNode(idleExpanded, runningSet)).toBe(false);
    expect(isLiveCanvasNode(runningCollapsed, runningSet)).toBe(true);
    expect(isLiveCanvasNode(expandedTerminal, runningSet)).toBe(true);
  });

  it('retains all nodes in ReactFlow for MiniMap/fitView while marking off-screen idle cards as offscreen and keeping live nodes active', () => {
    const onScreenIdle = createCanvasNode('s-vis', { x: 100, y: 100 }, 'vis');
    const offScreenIdle = createCanvasNode(
      's-off-idle',
      { x: 4000, y: 100 },
      'off-idle'
    );
    const offScreenIdleExpanded = expandNode(
      createCanvasNode('s-off-done', { x: 5000, y: 100 }, 'off-done')
    );
    const offScreenRunning = expandNode(
      createCanvasNode('s-off-run', { x: 6000, y: 100 }, 'off-run')
    );
    const offScreenTerminal = createCanvasPanelNode({
      id: 'off-term',
      panelId: 'terminal-1',
      panelComponent: 'terminal',
      panelTitle: 'Terminal',
      position: { x: 7000, y: 100 },
      expanded: true,
    });

    const layoutNodes: SessionCanvasNode[] = [
      onScreenIdle,
      offScreenIdle,
      offScreenIdleExpanded,
      offScreenRunning,
      offScreenTerminal,
    ];
    const flowNodes: Node[] = layoutNodes.map((n) => ({
      id: `session-${n.id}`,
      position: { x: n.x, y: n.y },
      data: {},
    }));

    const marked = markOffscreenNonLiveFlowNodes({
      flowNodes,
      layoutNodes,
      runningSessionIds: new Set(['s-off-run']),
      selectedIds: new Set(),
      viewport: { x: 0, y: 0, zoom: 1 },
      surfaceSize: { width: 1000, height: 800 },
    });

    // All 5 nodes remain in ReactFlow so MiniMap, fitView, and zoomToCard preserve full board geometry.
    expect(marked.map((n) => n.id)).toEqual([
      'session-vis',
      'session-off-idle',
      'session-off-done',
      'session-off-run',
      'session-off-term',
    ]);
    const byId = Object.fromEntries(
      marked.map((n) => [n.id, Boolean(n.data?.offscreen)])
    );
    expect(byId).toEqual({
      'session-vis': false,
      'session-off-idle': true,
      'session-off-done': true,
      'session-off-run': false,
      'session-off-term': false,
    });
  });

  it('renders lightweight placeholders for off-screen idle cards and detail nodes without mounting heavy subtrees', () => {
    const { container: cardContainer } = render(
      <SessionCanvasCardNode
        id="session-n-off"
        type="sessionCard"
        data={{
          sessionId: 's-off',
          instanceId: 'n-off',
          offscreen: true,
        }}
        selected={false}
        dragging={false}
        draggable
        selectable
        deletable
        zIndex={1}
        isConnectable={false}
        positionAbsoluteX={4000}
        positionAbsoluteY={80}
      />
    );
    expect(
      cardContainer.querySelector('[data-canvas-offscreen="true"]')
    ).not.toBeNull();

    const { container: detailContainer } = render(
      <SessionCanvasDetailNode
        id="session-n-detail-off"
        type="sessionDetail"
        data={{
          sessionId: 's-off',
          instanceId: 'n-detail-off',
          offscreen: true,
        }}
        selected={false}
        dragging={false}
        draggable
        selectable
        deletable
        zIndex={1}
        isConnectable={false}
        positionAbsoluteX={5000}
        positionAbsoluteY={80}
      />
    );
    expect(
      detailContainer.querySelector('[data-canvas-offscreen="true"]')
    ).not.toBeNull();
  });

  it('keeps all nodes in ReactFlow and toggles data.offscreen as viewport pans', () => {
    const projectId = 'proj-virt';
    const onScreenIdle = createCanvasNode('s-vis', { x: 80, y: 80 }, 'n-vis');
    const offScreenIdle = createCanvasNode(
      's-idle-far',
      { x: 3500, y: 80 },
      'n-idle-far'
    );
    const offScreenRunning = expandNode(
      createCanvasNode('s-run-far', { x: 4200, y: 80 }, 'n-run-far')
    );
    const offScreenTerminal = createCanvasPanelNode({
      id: 'n-term-far',
      panelId: 'terminal-live',
      panelComponent: 'terminal',
      panelTitle: 'Terminal',
      position: { x: 5400, y: 80 },
      expanded: true,
    });

    window.localStorage.setItem(
      `dimo:kanban-canvas:${projectId}`,
      JSON.stringify({
        version: 2,
        nodes: [
          onScreenIdle,
          offScreenIdle,
          offScreenRunning,
          offScreenTerminal,
        ],
        links: [],
        viewport: { x: 0, y: 0, zoom: 1 },
        minimapVisible: true,
      })
    );

    renderFlow(
      <SessionCanvasFlow
        projectId={projectId}
        sessions={[
          makeSession('s-vis', { isRunning: false, status: 'done' }),
          makeSession('s-idle-far', { isRunning: false, status: 'done' }),
          makeSession('s-run-far', { isRunning: true, status: 'inprogress' }),
        ]}
        sessionsReady
        listWidth={280}
        list={<div>list</div>}
        registerWorkspaceController={false}
      />
    );

    // ReactFlow always keeps onlyRenderVisibleElements=false and retains ALL 4 nodes for MiniMap/fitView/zoomToCard.
    expect(latestOnlyRenderVisibleElements).toBe(false);
    expect(latestFlowNodes).toHaveLength(4);
    const offscreenMap = () =>
      Object.fromEntries(
        latestFlowNodes.map((n) => [n.id, Boolean(n.data?.offscreen)])
      );
    expect(offscreenMap()).toEqual({
      'session-n-vis': false,
      'session-n-idle-far': true,
      'session-n-run-far': false,
      'session-n-term-far': false,
    });

    // Active onMove frames must NOT re-cull/remount nodes mid-pan or churn handler identity.
    const moveBefore = latestOnMove;
    const moveEndBefore = latestOnMoveEnd;
    act(() => {
      latestOnMove?.({}, { x: -3200, y: 0, zoom: 1 });
    });
    expect(latestOnMove).toBe(moveBefore);
    expect(latestOnMoveEnd).toBe(moveEndBefore);
    expect(offscreenMap()).toEqual({
      'session-n-vis': false,
      'session-n-idle-far': true,
      'session-n-run-far': false,
      'session-n-term-far': false,
    });

    // Panning viewport over to x=3500 wakes `session-n-idle-far` and marks `session-n-vis` offscreen on moveEnd while retaining all 4 nodes.
    act(() => {
      latestOnMoveEnd?.({}, { x: -3200, y: 0, zoom: 1 });
    });

    expect(latestFlowNodes).toHaveLength(4);
    expect(offscreenMap()).toEqual({
      'session-n-vis': true,
      'session-n-idle-far': false,
      'session-n-run-far': false,
      'session-n-term-far': false,
    });
  });

  it('preserves offscreen placeholders and node references during dragActive instead of mass-mounting offscreen cards', () => {
    const onScreenIdle = createCanvasNode('s-vis', { x: 100, y: 100 }, 'vis');
    const offScreenIdle = createCanvasNode(
      's-off-idle',
      { x: 4000, y: 100 },
      'off-idle'
    );
    const layoutNodes: SessionCanvasNode[] = [onScreenIdle, offScreenIdle];
    const flowNodes: Node[] = layoutNodes.map((n) => ({
      id: `session-${n.id}`,
      position: { x: n.x, y: n.y },
      data: {},
    }));

    const initial = markOffscreenNonLiveFlowNodes({
      flowNodes,
      layoutNodes,
      runningSessionIds: new Set(),
      selectedIds: new Set(),
      viewport: { x: 0, y: 0, zoom: 1 },
      surfaceSize: { width: 1000, height: 800 },
    });
    const prevMap = new Map(initial.map((n) => [n.id, n]));

    const duringDrag = markOffscreenNonLiveFlowNodes({
      flowNodes,
      layoutNodes,
      runningSessionIds: new Set(),
      selectedIds: new Set(['vis']),
      viewport: { x: 0, y: 0, zoom: 1 },
      surfaceSize: { width: 1000, height: 800 },
      dragActive: true,
      previousMarkedById: prevMap,
    });

    expect(duringDrag[0].data?.offscreen).toBeFalsy();
    expect(duringDrag[1].data?.offscreen).toBe(true);
    expect(duringDrag[1]).toBe(initial[1]);
  });

  it('applies enter/leave hysteresis culling between 480px and 840px margins', () => {
    expect(CANVAS_OFFSCREEN_CULL_MARGIN_PX).toBe(480);
    expect(CANVAS_OFFSCREEN_LEAVE_MARGIN_PX).toBe(840);

    // Viewport is 1000x800 at zoom=1, x=0 => right edge is x=1000.
    // Enter band right edge: 1000 + 480 = 1480.
    // Leave band right edge: 1000 + 840 = 1840.
    const cardA = createCanvasNode('s-a', { x: 100, y: 100 }, 'card-a');
    const cardB = createCanvasNode('s-b', { x: 2500, y: 100 }, 'card-b');
    const buildFlowNodes = (nodes: SessionCanvasNode[]): Node[] =>
      nodes.map((n) => ({
        id: `session-${n.id}`,
        position: { x: n.x, y: n.y },
        data: {},
      }));

    // Step 1: initial mount -> cardA is visible (offscreen: false), cardB is far offscreen (offscreen: true).
    const initialNodes = [cardA, cardB];
    const step1 = markOffscreenNonLiveFlowNodes({
      flowNodes: buildFlowNodes(initialNodes),
      layoutNodes: initialNodes,
      runningSessionIds: new Set(),
      selectedIds: new Set(),
      viewport: { x: 0, y: 0, zoom: 1 },
      surfaceSize: { width: 1000, height: 800 },
    });
    expect(Boolean(step1[0].data?.offscreen)).toBe(false);
    expect(Boolean(step1[1].data?.offscreen)).toBe(true);

    // Step 2: move BOTH cards into the hysteresis band (x=1600, which is 600px outside right edge: >480px and <840px).
    const step2Layout = [
      { ...cardA, x: 1600 },
      { ...cardB, x: 1600 },
    ];
    const step2 = markOffscreenNonLiveFlowNodes({
      flowNodes: buildFlowNodes(step2Layout),
      layoutNodes: step2Layout,
      runningSessionIds: new Set(),
      selectedIds: new Set(),
      viewport: { x: 0, y: 0, zoom: 1 },
      surfaceSize: { width: 1000, height: 800 },
      previousMarkedById: new Map(step1.map((n) => [n.id, n])),
    });
    // Previously visible cardA stays mounted inside the 480..840px band; previously offscreen cardB stays culled.
    expect(Boolean(step2[0].data?.offscreen)).toBe(false);
    expect(Boolean(step2[1].data?.offscreen)).toBe(true);

    // Step 3: push cardA past 840px (x=1900) and bring cardB inside 480px (x=1400).
    const step3Layout = [
      { ...cardA, x: 1900 },
      { ...cardB, x: 1400 },
    ];
    const step3 = markOffscreenNonLiveFlowNodes({
      flowNodes: buildFlowNodes(step3Layout),
      layoutNodes: step3Layout,
      runningSessionIds: new Set(),
      selectedIds: new Set(),
      viewport: { x: 0, y: 0, zoom: 1 },
      surfaceSize: { width: 1000, height: 800 },
      previousMarkedById: new Map(step2.map((n) => [n.id, n])),
    });
    expect(Boolean(step3[0].data?.offscreen)).toBe(true);
    expect(Boolean(step3[1].data?.offscreen)).toBe(false);
  });

  it('keeps far offscreen live expanded nodes mounted (offscreen=false) with contentHidden=true until selected or panned into view', () => {
    const runningExpanded = expandNode(
      createCanvasNode('s-run', { x: 6000, y: 100 }, 'live-run')
    );
    const expandedTerminal = createCanvasPanelNode({
      id: 'live-term',
      panelId: 'terminal-1',
      panelComponent: 'terminal',
      panelTitle: 'Terminal',
      position: { x: 9000, y: 100 },
      expanded: true,
    });
    const layoutNodes: SessionCanvasNode[] = [
      runningExpanded,
      expandedTerminal,
    ];
    const flowNodes: Node[] = layoutNodes.map((n) => ({
      id: `session-${n.id}`,
      position: { x: n.x, y: n.y },
      data: {},
    }));
    const runningIds = new Set(['s-run']);

    // Initial far-offscreen state: stay mounted (offscreen: false) with contentHidden: true.
    const initial = markOffscreenNonLiveFlowNodes({
      flowNodes,
      layoutNodes,
      runningSessionIds: runningIds,
      selectedIds: new Set(),
      viewport: { x: 0, y: 0, zoom: 1 },
      surfaceSize: { width: 1000, height: 800 },
    });
    expect(Boolean(initial[0].data?.offscreen)).toBe(false);
    expect(Boolean(initial[0].data?.contentHidden)).toBe(true);
    expect(Boolean(initial[1].data?.offscreen)).toBe(false);
    expect(Boolean(initial[1].data?.contentHidden)).toBe(true);

    // Selecting the running node clears its contentHidden while keeping the unselected terminal contentHidden.
    const selected = markOffscreenNonLiveFlowNodes({
      flowNodes,
      layoutNodes,
      runningSessionIds: runningIds,
      selectedIds: new Set(['live-run']),
      viewport: { x: 0, y: 0, zoom: 1 },
      surfaceSize: { width: 1000, height: 800 },
      previousMarkedById: new Map(initial.map((n) => [n.id, n])),
    });
    expect(Boolean(selected[0].data?.offscreen)).toBe(false);
    expect(Boolean(selected[0].data?.contentHidden)).toBe(false);
    expect(Boolean(selected[1].data?.offscreen)).toBe(false);
    expect(Boolean(selected[1].data?.contentHidden)).toBe(true);

    // Panning viewport over to x=9000 brings the expanded terminal into view and clears contentHidden
    // while keeping runningExpanded (6000..6960) far offscreen (> 840px away) with contentHidden=true.
    const panned = markOffscreenNonLiveFlowNodes({
      flowNodes,
      layoutNodes,
      runningSessionIds: runningIds,
      selectedIds: new Set(),
      viewport: { x: -8800, y: 0, zoom: 1 },
      surfaceSize: { width: 1000, height: 800 },
      previousMarkedById: new Map(initial.map((n) => [n.id, n])),
    });
    expect(Boolean(panned[1].data?.offscreen)).toBe(false);
    expect(Boolean(panned[1].data?.contentHidden)).toBe(false);
    expect(Boolean(panned[0].data?.offscreen)).toBe(false);
    expect(Boolean(panned[0].data?.contentHidden)).toBe(true);
  });

  it('mounts .canvas-pan-shield as a direct child of .canvas-surface and wires onMoveStart to ReactFlow', () => {
    const { container } = renderFlow(
      <SessionCanvasFlow
        projectId="proj-pan-shield"
        sessions={[makeSession('s-1')]}
        sessionsReady
        listWidth={280}
        list={<div>list</div>}
        registerWorkspaceController={false}
      />
    );

    const surface = container.querySelector('.canvas-surface');
    expect(surface).not.toBeNull();
    const directShield = surface?.querySelector(':scope > .canvas-pan-shield');
    expect(directShield).not.toBeNull();
    expect(directShield?.getAttribute('aria-hidden')).toBe('true');
    expect(typeof latestOnMoveStart).toBe('function');

    // Triggering onMoveStart marks the surface as panning without crashing.
    act(() => {
      latestOnMoveStart?.({}, { x: 0, y: 0, zoom: 1 });
    });
    expect(surface?.hasAttribute('data-canvas-panning')).toBe(true);
  });

  it('preserves viewContext identity across parent rerenders with fresh inline callback props', async () => {
    const observedContexts: SessionCanvasViewContextValue[] = [];
    let probeRenderCount = 0;

    const ViewContextProbe = memo(function ViewContextProbe() {
      const ctx = useSessionCanvasView();
      probeRenderCount += 1;
      observedContexts.push(ctx);
      return <div data-testid="view-context-probe" />;
    });

    const stableList = <ViewContextProbe />;
    const sessions = [makeSession('s-stable')];
    const rename1 = vi.fn(async () => {});
    const archive1 = vi.fn();
    const remove1 = vi.fn();
    const create1 = vi.fn();
    const createExec1 = vi.fn();

    const { rerender } = renderFlow(
      <SessionCanvasFlow
        projectId="proj-stable-ctx"
        sessions={sessions}
        sessionsReady
        listWidth={280}
        list={stableList}
        registerWorkspaceController={false}
        onRenameSession={rename1}
        onArchiveSession={archive1}
        onDeleteSession={remove1}
        onCreateSession={create1}
        onCreateSessionWithExecutor={createExec1}
      />
    );

    const initialRenderCount = probeRenderCount;
    const initialContext = observedContexts[observedContexts.length - 1];
    expect(initialContext).toBeDefined();
    expect(initialContext?.isConnectingLink).toBeUndefined();

    // Rerender with brand-new inline callback identities for every callback prop.
    const rename2 = vi.fn<
      (
        session: KanbanProjectSessionRecord,
        name: string | null
      ) => Promise<void>
    >(async () => {});
    const archive2 = vi.fn<(session: KanbanProjectSessionRecord) => void>();
    const remove2 = vi.fn<(session: KanbanProjectSessionRecord) => void>();
    const create2 = vi.fn<() => void>();
    const createExec2 = vi.fn<(executor: string) => void>();

    rerender(
      <SessionCanvasFlow
        projectId="proj-stable-ctx"
        sessions={sessions}
        sessionsReady
        listWidth={280}
        list={stableList}
        registerWorkspaceController={false}
        onRenameSession={(s, name) => rename2(s, name)}
        onArchiveSession={(s) => archive2(s)}
        onDeleteSession={(s) => remove2(s)}
        onCreateSession={() => create2()}
        onCreateSessionWithExecutor={(exec) => createExec2(exec)}
      />
    );

    expect(probeRenderCount).toBe(initialRenderCount);
    expect(observedContexts[observedContexts.length - 1]).toBe(initialContext);

    // Invoking the stable context callbacks forwards to the latest prop implementations.
    await initialContext?.onRenameSession?.(sessions[0], 'Renamed');
    initialContext?.onArchiveSession?.(sessions[0]);
    initialContext?.onDeleteSession?.(sessions[0]);
    initialContext?.onNewSession?.();
    initialContext?.onCreateSessionWithExecutor?.('CLAUDE_CODE');

    expect(rename1).not.toHaveBeenCalled();
    expect(rename2).toHaveBeenCalledWith(sessions[0], 'Renamed');
    expect(archive1).not.toHaveBeenCalled();
    expect(archive2).toHaveBeenCalledWith(sessions[0]);
    expect(remove1).not.toHaveBeenCalled();
    expect(remove2).toHaveBeenCalledWith(sessions[0]);
    expect(create1).not.toHaveBeenCalled();
    expect(create2).toHaveBeenCalledTimes(1);
    expect(createExec1).not.toHaveBeenCalled();
    expect(createExec2).toHaveBeenCalledWith('CLAUDE_CODE');
  });

  it('keeps visible sibling session windows mounted when mutating a node after panning instead of reverting to a stale viewport', () => {
    vi.useFakeTimers();
    try {
      const projectId = 'proj-stale-viewport';
      const nodeA = expandNode(
        createCanvasNode('s-a', { x: 3400, y: 100 }, 'n-a')
      );
      const nodeB = expandNode(
        createCanvasNode('s-b', { x: 4000, y: 100 }, 'n-b')
      );
      const nodeC = expandNode(
        createCanvasNode('s-c', { x: 4600, y: 100 }, 'n-c')
      );

      window.localStorage.setItem(
        `dimo:kanban-canvas:${projectId}`,
        JSON.stringify({
          version: 2,
          nodes: [nodeA, nodeB, nodeC],
          links: [],
          viewport: { x: 0, y: 0, zoom: 1 },
          minimapVisible: true,
        })
      );

      let capturedCtx: SessionCanvasViewContextValue | null = null;
      const CaptureCtx = () => {
        capturedCtx = useSessionCanvasView();
        return null;
      };

      renderFlow(
        <SessionCanvasFlow
          projectId={projectId}
          sessions={[
            makeSession('s-a', { isRunning: false, status: 'done' }),
            makeSession('s-b', { isRunning: false, status: 'done' }),
            makeSession('s-c', { isRunning: false, status: 'done' }),
          ]}
          sessionsReady
          listWidth={280}
          list={<CaptureCtx />}
          registerWorkspaceController={false}
        />
      );

      // First pan to an intermediate viewport and let silent viewport persistence write it into documentRef.
      act(() => {
        latestOnMoveEnd?.({}, { x: -1200, y: 0, zoom: 1 });
      });
      act(() => {
        vi.advanceTimersByTime(600);
      });

      // Second pan brings A, B, C into view; before silent save flushes, mutate C (e.g. resetCardSize).
      act(() => {
        latestOnMoveEnd?.({}, { x: -3400, y: 0, zoom: 1 });
      });

      const offscreenMap = () =>
        Object.fromEntries(
          latestFlowNodes.map((n) => [n.id, Boolean(n.data?.offscreen)])
        );

      expect(offscreenMap()).toEqual({
        'session-n-a': false,
        'session-n-b': false,
        'session-n-c': false,
      });

      act(() => {
        capturedCtx?.resizeCard('n-c', {
          x: 4600,
          y: 100,
          width: 680,
          height: 520,
        });
      });

      // Sibling nodes A and B must remain mounted (offscreen=false) — mutating C must never revert viewportState to -1200.
      expect(offscreenMap()).toEqual({
        'session-n-a': false,
        'session-n-b': false,
        'session-n-c': false,
      });
    } finally {
      vi.useRealTimers();
    }
  });

  it('returns the exact same Node[] reference from markOffscreenNonLiveFlowNodes when viewport settles without state changes', () => {
    const visibleIdle = createCanvasNode('s-vis', { x: 100, y: 100 }, 'n-vis');
    const offscreenIdle = createCanvasNode(
      's-off',
      { x: 4000, y: 100 },
      'n-off'
    );
    const expandedLive = expandNode(
      createCanvasNode('s-run', { x: 6000, y: 100 }, 'n-run')
    );
    const layoutNodes: SessionCanvasNode[] = [
      visibleIdle,
      offscreenIdle,
      expandedLive,
    ];
    const flowNodes: Node[] = layoutNodes.map((n) => ({
      id: `session-${n.id}`,
      type: n.expanded ? 'sessionDetail' : 'sessionCard',
      position: { x: n.x, y: n.y },
      data: { instanceId: n.id, sessionId: n.sessionId },
    }));

    const first = markOffscreenNonLiveFlowNodes({
      flowNodes,
      layoutNodes,
      runningSessionIds: new Set(['s-run']),
      selectedIds: new Set(),
      viewport: { x: 0, y: 0, zoom: 1 },
      surfaceSize: { width: 1000, height: 800 },
    });
    expect(Boolean(first[1].data?.offscreen)).toBe(true);
    expect(Boolean(first[2].data?.contentHidden)).toBe(true);

    const prevMap = new Map(first.map((n) => [n.id, n]));
    const second = markOffscreenNonLiveFlowNodes({
      flowNodes,
      layoutNodes,
      runningSessionIds: new Set(['s-run']),
      selectedIds: new Set(),
      viewport: { x: -20, y: -10, zoom: 1 },
      surfaceSize: { width: 1000, height: 800 },
      previousMarkedById: prevMap,
      previousResult: first,
    });

    expect(second).toBe(first);
  });

  it('applies lowZoomLod hysteresis only to non-selected expanded windows and keeps selected windows live', () => {
    expect(CANVAS_LOW_ZOOM_LOD_ENTER_THRESHOLD).toBe(0.35);
    expect(CANVAS_LOW_ZOOM_LOD_EXIT_THRESHOLD).toBe(0.38);

    const expandedA = expandNode(
      createCanvasNode('s-a', { x: 100, y: 100 }, 'n-a')
    );
    const expandedB = expandNode(
      createCanvasNode('s-b', { x: 900, y: 100 }, 'n-b')
    );
    const collapsedC = createCanvasNode('s-c', { x: 100, y: 900 }, 'n-c');
    const layoutNodes: SessionCanvasNode[] = [expandedA, expandedB, collapsedC];
    const flowNodes: Node[] = layoutNodes.map((n) => ({
      id: `session-${n.id}`,
      type: n.expanded ? 'sessionDetail' : 'sessionCard',
      position: { x: n.x, y: n.y },
      data: { instanceId: n.id, sessionId: n.sessionId },
    }));

    // Zoom below 0.35: non-selected expanded window enters lowZoomLod; selected window and collapsed card stay false.
    const zoomedOut = markOffscreenNonLiveFlowNodes({
      flowNodes,
      layoutNodes,
      runningSessionIds: new Set(),
      selectedIds: new Set(['n-b']),
      viewport: { x: 0, y: 0, zoom: 0.3 },
      surfaceSize: { width: 1000, height: 800 },
    });
    expect(Boolean(zoomedOut[0].data?.lowZoomLod)).toBe(true);
    expect(Boolean(zoomedOut[1].data?.lowZoomLod)).toBe(false);
    expect(Boolean(zoomedOut[2].data?.lowZoomLod)).toBe(false);

    // Zoom into hysteresis band (0.36): previously lowZoomLod window stays true (no flicker) and array ref is preserved.
    const hysteresisStay = markOffscreenNonLiveFlowNodes({
      flowNodes,
      layoutNodes,
      runningSessionIds: new Set(),
      selectedIds: new Set(['n-b']),
      viewport: { x: 0, y: 0, zoom: 0.36 },
      surfaceSize: { width: 1000, height: 800 },
      previousResult: zoomedOut,
    });
    expect(Boolean(hysteresisStay[0].data?.lowZoomLod)).toBe(true);
    expect(hysteresisStay).toBe(zoomedOut);

    // Zoom to >= 0.38: exits lowZoomLod.
    const zoomedIn = markOffscreenNonLiveFlowNodes({
      flowNodes,
      layoutNodes,
      runningSessionIds: new Set(),
      selectedIds: new Set(['n-b']),
      viewport: { x: 0, y: 0, zoom: 0.38 },
      surfaceSize: { width: 1000, height: 800 },
      previousResult: hysteresisStay,
    });
    expect(Boolean(zoomedIn[0].data?.lowZoomLod)).toBe(false);
    expect(Boolean(zoomedIn[1].data?.lowZoomLod)).toBe(false);
  });

  it('does not mount ImportRecentSessionsDialog when importMode is closed', () => {
    const { queryByTestId } = renderFlow(
      <SessionCanvasFlow
        projectId="proj-import-closed"
        sessions={[makeSession('s-1'), makeSession('s-2')]}
        sessionsReady
        listWidth={280}
        list={<div>list</div>}
        registerWorkspaceController={false}
      />
    );

    expect(queryByTestId('mock-import-recent-dialog')).toBeNull();
    expect(importDialogRenderCount).toBe(0);
  });

  it('protects a focused unselected canvas node from offscreen, contentHidden, and lowZoomLod culling', () => {
    const offscreenIdle = expandNode(
      createCanvasNode('s-a', { x: 9000, y: 100 }, 'n-a')
    );
    const offscreenRunning = expandNode(
      createCanvasNode('s-b', { x: 10000, y: 100 }, 'n-b')
    );
    const layoutNodes: SessionCanvasNode[] = [offscreenIdle, offscreenRunning];
    const flowNodes: Node[] = layoutNodes.map((n) => ({
      id: `session-${n.id}`,
      type: 'sessionDetail',
      position: { x: n.x, y: n.y },
      data: { instanceId: n.id, sessionId: n.sessionId },
    }));

    const marked = markOffscreenNonLiveFlowNodes({
      flowNodes,
      layoutNodes,
      runningSessionIds: new Set(['s-b']),
      selectedIds: new Set(),
      focusedIds: new Set(['n-a']),
      viewport: { x: 0, y: 0, zoom: 0.25 },
      surfaceSize: { width: 1000, height: 800 },
    });

    // Focused unselected node A stays fully mounted and interactive.
    expect(Boolean(marked[0].data?.offscreen)).toBe(false);
    expect(Boolean(marked[0].data?.contentHidden)).toBe(false);
    expect(Boolean(marked[0].data?.lowZoomLod)).toBe(false);

    // Unfocused offscreen running node B still gets contentHidden and lowZoomLod.
    expect(Boolean(marked[1].data?.contentHidden)).toBe(true);
    expect(Boolean(marked[1].data?.lowZoomLod)).toBe(true);
  });
});
