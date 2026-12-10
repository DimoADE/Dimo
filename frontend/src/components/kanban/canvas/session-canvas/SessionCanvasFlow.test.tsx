import type { ReactNode } from 'react';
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
  cullOffscreenNonLiveFlowNodes,
  isLiveCanvasNode,
  SessionCanvasFlow,
  shouldUseReactFlowOnlyVisible,
} from './SessionCanvasFlow';

const originalGetBoundingClientRect =
  HTMLElement.prototype.getBoundingClientRect;

const fitView = vi.fn();
const setCenter = vi.fn();
const getViewport = vi.fn<() => Viewport>(() => ({ x: 0, y: 0, zoom: 1 }));
const setViewport = vi.fn();
const screenToFlowPosition = vi.fn(() => ({ x: 40, y: 40 }));

let latestFlowNodes: Node[] = [];
let latestOnlyRenderVisibleElements: boolean | undefined;
let latestOnMoveEnd: ((event: unknown, viewport: Viewport) => void) | undefined;

vi.mock('@xyflow/react', () => ({
  ReactFlowProvider: ({ children }: { children: ReactNode }) => children,
  ReactFlow: ({
    children,
    nodes,
    onlyRenderVisibleElements,
    onMoveEnd,
  }: {
    children: ReactNode;
    nodes?: Node[];
    onlyRenderVisibleElements?: boolean;
    onMoveEnd?: (event: unknown, viewport: Viewport) => void;
  }) => {
    latestFlowNodes = nodes ?? [];
    latestOnlyRenderVisibleElements = onlyRenderVisibleElements;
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
  return render(
    <QueryClientProvider client={queryClient}>
      <HotkeysProvider initiallyActiveScopes={['dialog', 'kanban', 'projects']}>
        <TooltipProvider>{ui}</TooltipProvider>
      </HotkeysProvider>
    </QueryClientProvider>
  );
}

describe('SessionCanvasFlow off-screen non-live virtualization', () => {
  beforeEach(() => {
    window.localStorage.clear();
    latestFlowNodes = [];
    latestOnlyRenderVisibleElements = undefined;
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
    const runningCollapsed = createCanvasNode(
      's-run',
      { x: 0, y: 0 },
      'n-run'
    );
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

    const manyIdle = Array.from({ length: 160 }, (_, idx) =>
      createCanvasNode(`s-${idx}`, { x: idx * 250, y: 0 }, `n-${idx}`)
    );
    expect(shouldUseReactFlowOnlyVisible(manyIdle, new Set())).toBe(true);
    expect(
      shouldUseReactFlowOnlyVisible([...manyIdle, runningCollapsed], runningSet)
    ).toBe(false);
    expect(
      shouldUseReactFlowOnlyVisible(
        [...manyIdle, expandedTerminal],
        new Set()
      )
    ).toBe(false);
  });

  it('culls off-screen idle cards while keeping off-screen running/streaming cards and live terminals mounted', () => {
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

    const kept = cullOffscreenNonLiveFlowNodes({
      flowNodes,
      layoutNodes,
      runningSessionIds: new Set(['s-off-run']),
      selectedIds: new Set(),
      viewport: { x: 0, y: 0, zoom: 1 },
      surfaceSize: { width: 1000, height: 800 },
    });

    expect(kept.map((n) => n.id)).toEqual([
      'session-vis',
      'session-off-run',
      'session-off-term',
    ]);
  });

  it('renders SessionCanvasFlow with off-screen idle cards virtualized and mounts them once panned into view', () => {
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
        minimapVisible: false,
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

    // Because live nodes exist, React Flow's blanket onlyRenderVisibleElements stays false,
    // while our selective culling omits only the off-screen idle card (`session-n-idle-far`).
    expect(latestOnlyRenderVisibleElements).toBe(false);
    expect(latestFlowNodes.map((n) => n.id)).toContain('session-n-vis');
    expect(latestFlowNodes.map((n) => n.id)).toContain('session-n-run-far');
    expect(latestFlowNodes.map((n) => n.id)).toContain('session-n-term-far');
    expect(latestFlowNodes.map((n) => n.id)).not.toContain('session-n-idle-far');

    // Panning viewport over to x=3500 mounts the previously virtualized idle card while keeping live nodes mounted.
    act(() => {
      latestOnMoveEnd?.({}, { x: -3200, y: 0, zoom: 1 });
    });

    expect(latestFlowNodes.map((n) => n.id)).toContain('session-n-idle-far');
    expect(latestFlowNodes.map((n) => n.id)).toContain('session-n-run-far');
    expect(latestFlowNodes.map((n) => n.id)).toContain('session-n-term-far');
    expect(latestFlowNodes.map((n) => n.id)).not.toContain('session-n-vis');
  });
});
