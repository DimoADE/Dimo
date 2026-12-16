import type { ReactNode } from 'react';
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { HotkeysProvider } from 'react-hotkeys-hook';
import { TooltipProvider } from '@/components/ui/tooltip';
import { useElectronBrowserSurfaceStore } from '@/features/host-browser/electronBrowserSurfaceStore';
import { sessionsApi } from '@/lib/api';
import type { KanbanProjectSessionRecord } from '@/hooks/useKanbanProjectSessions';
import { emptyGroupFootprint } from './canvasGrouping';
import { DETAIL_CARD_HEIGHT, DETAIL_CARD_WIDTH } from './canvasModel';
import { getCanvasWorkspaceController } from './canvasWorkspaceBridge';
import { SessionCanvasView, type SessionCanvasApi } from './SessionCanvasView';

const fitView = vi.fn();
const setCenter = vi.fn();
const getViewport = vi.fn(() => ({ x: 0, y: 0, zoom: 1 }));
const setViewport = vi.fn();
const screenToFlowPosition = vi.fn(() => ({ x: 40, y: 40 }));

let latestOnNodesChange: ((changes: unknown[]) => void) | undefined;
let latestOnSelectionStart: (() => void) | undefined;
let latestOnSelectionEnd: (() => void) | undefined;
let latestFlowNodes: Array<{
  id: string;
  type?: string;
  selected?: boolean;
  width?: number;
  height?: number;
  measured?: { width?: number; height?: number };
}> = [];
let latestOnlyRenderVisibleElements: boolean | undefined;
const mockNodeLookup = new Map<
  string,
  {
    id: string;
    type?: string;
    width?: number;
    height?: number;
    measured?: { width?: number; height?: number };
  }
>();

vi.mock('@xyflow/react', () => ({
  ReactFlowProvider: ({ children }: { children: ReactNode }) => children,
  ReactFlow: ({
    children,
    nodes,
    onNodesChange,
    onSelectionStart,
    onSelectionEnd,
    onlyRenderVisibleElements,
  }: {
    children: ReactNode;
    nodes?: typeof latestFlowNodes;
    onNodesChange?: (changes: unknown[]) => void;
    onSelectionStart?: () => void;
    onSelectionEnd?: () => void;
    onlyRenderVisibleElements?: boolean;
  }) => {
    latestFlowNodes = nodes ?? [];
    latestOnNodesChange = onNodesChange;
    latestOnSelectionStart = onSelectionStart;
    latestOnSelectionEnd = onSelectionEnd;
    latestOnlyRenderVisibleElements = onlyRenderVisibleElements;
    return <div data-testid="react-flow">{children}</div>;
  },
  Background: () => <div data-testid="canvas-background" />,
  BackgroundVariant: { Dots: 'dots' },
  MiniMap: () => <div data-testid="canvas-minimap" />,
  Panel: ({ children }: { children: ReactNode }) => <div>{children}</div>,
  ViewportPortal: ({ children }: { children: React.ReactNode }) => children,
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
      nodes: [] as Array<{ id: string; position: { x: number; y: number } }>,
      nodeLookup: mockNodeLookup,
      setNodes: vi.fn(),
    }),
  }),
  NodeResizer: () => null,
}));

vi.mock('@/lib/api', async () => {
  const actual = await vi.importActual<typeof import('@/lib/api')>('@/lib/api');
  return {
    ...actual,
    sessionsApi: {
      ...actual.sessionsApi,
      markViewed: vi.fn().mockResolvedValue({}),
    },
  };
});

function renderCanvas(ui: ReactNode) {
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
    rerender: (node: ReactNode) => result.rerender(wrap(node)),
  };
}

function session(id: string, updatedAt: string): KanbanProjectSessionRecord {
  return {
    id,
    updatedAt,
    status: 'todo',
    fullName: id,
    workspace: { id: 'ws' },
  } as KanbanProjectSessionRecord;
}

describe('SessionCanvasView', () => {
  beforeEach(() => {
    localStorage.clear();
    mockNodeLookup.clear();
    latestFlowNodes = [];
    latestOnSelectionStart = undefined;
    latestOnSelectionEnd = undefined;
    fitView.mockReset();
    setCenter.mockReset();
    getViewport.mockReset();
    setViewport.mockReset();
    getViewport.mockReturnValue({ x: 0, y: 0, zoom: 1 });
    vi.mocked(sessionsApi.markViewed).mockClear();
  });

  it('releases browser input when a project changes during marquee selection', () => {
    const view = (id: string) => (
      <SessionCanvasView
        projectId={id}
        sessions={[]}
        listWidth={280}
        list={null}
      />
    );
    const { rerender } = renderCanvas(view('a'));
    act(() => latestOnSelectionStart?.());
    expect(useElectronBrowserSurfaceStore.getState().canvasInteracting).toBe(
      true
    );
    rerender(view('b'));
    expect(useElectronBrowserSurfaceStore.getState().canvasInteracting).toBe(
      false
    );
  });

  it('shows the minimap by default', () => {
    renderCanvas(
      <SessionCanvasView
        projectId="p1"
        sessions={[session('fresh', new Date().toISOString())]}
        listWidth={280}
        list={<div>list</div>}
      />
    );

    expect(screen.getByTestId('canvas-minimap')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '后退' })).toBeDisabled();
    expect(screen.getByRole('button', { name: '前进' })).toBeDisabled();
  });

  it('offers importing recent sessions on an empty board', async () => {
    const user = userEvent.setup();
    renderCanvas(
      <SessionCanvasView
        projectId="p1"
        sessions={[session('fresh', new Date().toISOString())]}
        listWidth={280}
        list={<div>list</div>}
      />
    );

    expect(screen.getByText('画布是空的')).toBeInTheDocument();
    await user.click(screen.getByText('导入最近的会话'));
    expect(screen.getByText(/将导入/)).toBeInTheDocument();
  });

  it('shows the create form to the right of the session list', () => {
    renderCanvas(
      <SessionCanvasView
        projectId="p1"
        sessions={[session('fresh', new Date().toISOString())]}
        listWidth={280}
        list={<div>list</div>}
        createPanel={<div>create form</div>}
      />
    );

    expect(screen.getByText('create form')).toBeInTheDocument();
    expect(screen.getByText('create form').parentElement).toHaveClass(
      'pointer-events-auto'
    );
  });

  it('creates a two-by-two blank group from the dock plus menu', async () => {
    const user = userEvent.setup();
    renderCanvas(
      <SessionCanvasView
        projectId="p1"
        sessions={[session('fresh', new Date().toISOString())]}
        listWidth={280}
        list={<div>list</div>}
      />
    );

    await user.click(screen.getByRole('button', { name: '新建' }));
    await user.click(await screen.findByRole('menuitem', { name: '新建分组' }));
    const raw = window.localStorage.getItem('dimo:kanban-canvas:p1');
    expect(raw).toBeTruthy();
    const saved = JSON.parse(raw ?? '{}') as {
      nodes: Array<{
        kind: string;
        name: string;
        width: number;
        height: number;
      }>;
    };
    const group = saved.nodes.find((node) => node.kind === 'group');
    const footprint = emptyGroupFootprint();
    expect(group?.name).toBe('分组');
    expect(group?.width).toBe(footprint.width);
    expect(group?.height).toBe(footprint.height);
    await waitFor(() => {
      expect(setCenter).toHaveBeenCalledWith(
        expect.any(Number),
        expect.any(Number),
        expect.objectContaining({ zoom: 1, duration: 280 })
      );
    });
    expect(fitView).not.toHaveBeenCalled();
  });

  it('places a created session as a collapsed card and focuses it at the current zoom', async () => {
    let api: SessionCanvasApi | null = null;
    getViewport.mockReturnValue({ x: 12, y: 8, zoom: 0.35 });
    renderCanvas(
      <SessionCanvasView
        projectId="p1"
        sessions={[]}
        sessionsReady
        listWidth={280}
        list={<div>list</div>}
        onApiReady={(next) => {
          api = next;
        }}
      />
    );

    act(() => {
      api?.addSession('created-1');
    });

    const saved = JSON.parse(
      window.localStorage.getItem('dimo:kanban-canvas:p1') ?? '{}'
    ) as { nodes: Array<{ sessionId: string; expanded: boolean }> };
    expect(
      saved.nodes.some(
        (node) => node.sessionId === 'created-1' && node.expanded === false
      )
    ).toBe(true);

    await waitFor(() => {
      expect(setCenter).toHaveBeenCalledWith(
        expect.any(Number),
        expect.any(Number),
        expect.objectContaining({ zoom: 0.35, duration: 280 })
      );
    });
    expect(fitView).not.toHaveBeenCalled();
  });

  it('keeps a created session when the catalog flickers without it', () => {
    let api: SessionCanvasApi | null = null;
    const view = (sessions: KanbanProjectSessionRecord[]) => (
      <SessionCanvasView
        projectId="p1"
        sessions={sessions}
        sessionsReady
        listWidth={280}
        list={<div>list</div>}
        onApiReady={(next) => {
          api = next;
        }}
      />
    );
    const { rerender } = renderCanvas(
      view([session('live', new Date().toISOString())])
    );

    act(() => {
      api?.addSession('created');
    });

    rerender(view([session('live', new Date().toISOString())]));

    const saved = JSON.parse(
      window.localStorage.getItem('dimo:kanban-canvas:p1') ?? '{}'
    ) as { nodes: Array<{ sessionId: string }> };
    expect(saved.nodes.some((node) => node.sessionId === 'created')).toBe(true);
  });

  it('marks a session viewed when focusing it from the session list', async () => {
    let api: SessionCanvasApi | null = null;
    const record = {
      ...session('review-1', new Date().toISOString()),
      status: 'inreview' as const,
    };
    renderCanvas(
      <SessionCanvasView
        projectId="p1"
        sessions={[record]}
        listWidth={280}
        list={<div>list</div>}
        onApiReady={(next) => {
          api = next;
        }}
      />
    );

    act(() => {
      api?.addOrFocus(record);
    });

    await waitFor(() => {
      expect(sessionsApi.markViewed).toHaveBeenCalledWith('review-1');
    });
    await waitFor(() => {
      expect(setCenter).toHaveBeenCalledWith(
        expect.any(Number),
        expect.any(Number),
        expect.objectContaining({ zoom: 1, duration: 280 })
      );
    });
  });

  it('auto-marks a selected running canvas session viewed when it finishes in foreground, and defers while unfocused', async () => {
    let focused = false;
    const hasFocusSpy = vi
      .spyOn(document, 'hasFocus')
      .mockImplementation(() => focused);

    try {
      let api: SessionCanvasApi | null = null;
      const runningRecord: KanbanProjectSessionRecord = {
        ...session('watch-1', new Date().toISOString()),
        status: 'inprogress',
        isRunning: true,
      };
      const finishedRecord: KanbanProjectSessionRecord = {
        ...runningRecord,
        status: 'inreview',
        isRunning: false,
      };
      const view = (records: KanbanProjectSessionRecord[]) => (
        <SessionCanvasView
          projectId="p1"
          sessions={records}
          listWidth={280}
          list={<div>list</div>}
          onApiReady={(next) => {
            api = next;
          }}
        />
      );
      const { rerender } = renderCanvas(view([runningRecord]));

      act(() => {
        api?.addOrFocus(runningRecord);
      });
      expect(sessionsApi.markViewed).not.toHaveBeenCalled();

      // Turn finishes while window is unfocused: stays inreview.
      rerender(view([finishedRecord]));
      expect(sessionsApi.markViewed).not.toHaveBeenCalled();

      // Returning focus to the window immediately marks the selected session viewed.
      focused = true;
      act(() => {
        window.dispatchEvent(new Event('focus'));
      });

      await waitFor(() => {
        expect(sessionsApi.markViewed).toHaveBeenCalledWith('watch-1');
      });
    } finally {
      hasFocusSpy.mockRestore();
    }
  });

  it('keeps the workspace execution session when the catalog refreshes', () => {
    const onSelectedSessionChange = vi.fn();
    const current = session('alpha', '2026-10-15T00:00:00.000Z');
    current.placement = { sessionId: 'alpha', workspaceId: 'ws' };
    let api: SessionCanvasApi | null = null;
    const view = (sessions: KanbanProjectSessionRecord[]) => (
      <SessionCanvasView
        projectId="p1"
        sessions={sessions}
        sessionsReady
        listWidth={280}
        list={<div>list</div>}
        onApiReady={(next) => {
          api = next;
        }}
        onSelectedSessionChange={onSelectedSessionChange}
      />
    );

    const { rerender } = renderCanvas(view([current]));
    act(() => {
      api?.addOrFocus(current);
    });

    expect(onSelectedSessionChange).toHaveBeenCalledTimes(1);
    expect(onSelectedSessionChange).toHaveBeenCalledWith({
      sessionId: 'alpha',
      workspaceId: 'ws',
    });
    onSelectedSessionChange.mockClear();

    rerender(
      view([
        {
          ...current,
          updatedAt: '2026-10-15T00:00:01.000Z',
        },
      ])
    );

    expect(onSelectedSessionChange).not.toHaveBeenCalled();

    const next = session('beta', '2026-10-15T00:00:02.000Z');
    next.placement = { sessionId: 'beta', workspaceId: 'ws' };
    rerender(view([current, next]));
    act(() => {
      api?.addOrFocus(next);
    });

    expect(onSelectedSessionChange).toHaveBeenCalledTimes(1);
    expect(onSelectedSessionChange).toHaveBeenCalledWith({
      sessionId: 'beta',
      workspaceId: 'ws',
    });
  });

  it('binds execution once when a selected session arrives in the catalog', () => {
    const onSelectedSessionChange = vi.fn();
    let api: SessionCanvasApi | null = null;
    const view = (sessions: KanbanProjectSessionRecord[]) => (
      <SessionCanvasView
        projectId="p1"
        sessions={sessions}
        sessionsReady
        listWidth={280}
        list={<div>list</div>}
        onApiReady={(next) => {
          api = next;
        }}
        onSelectedSessionChange={onSelectedSessionChange}
      />
    );

    const { rerender } = renderCanvas(view([]));
    act(() => {
      api?.addSession('late');
    });
    expect(onSelectedSessionChange).not.toHaveBeenCalled();

    const arrived = session('late', '2026-10-15T00:00:00.000Z');
    arrived.placement = { sessionId: 'late', workspaceId: 'ws' };
    rerender(view([arrived]));
    expect(onSelectedSessionChange).toHaveBeenCalledTimes(1);
    expect(onSelectedSessionChange).toHaveBeenCalledWith({
      sessionId: 'late',
      workspaceId: 'ws',
    });

    onSelectedSessionChange.mockClear();
    rerender(
      view([
        {
          ...arrived,
          updatedAt: '2026-10-15T00:00:01.000Z',
        },
      ])
    );
    expect(onSelectedSessionChange).not.toHaveBeenCalled();
  });

  it('opens the same create-session flow from the dock plus menu', async () => {
    const user = userEvent.setup();
    const onCreateSession = vi.fn();
    renderCanvas(
      <SessionCanvasView
        projectId="p1"
        sessions={[session('fresh', new Date().toISOString())]}
        listWidth={280}
        list={<div>list</div>}
        onCreateSession={onCreateSession}
      />
    );

    await user.click(screen.getByRole('button', { name: '新建' }));
    await user.click(await screen.findByRole('menuitem', { name: '新建会话' }));
    expect(onCreateSession).toHaveBeenCalledTimes(1);
  });

  it('undoes and redoes canvas edits from the history dock', async () => {
    const user = userEvent.setup();
    renderCanvas(
      <SessionCanvasView
        projectId="p1"
        sessions={[session('fresh', new Date().toISOString())]}
        listWidth={280}
        list={<div>list</div>}
      />
    );

    await user.click(screen.getByRole('button', { name: '新建' }));
    await user.click(await screen.findByRole('menuitem', { name: '新建分组' }));
    expect(
      JSON.parse(
        window.localStorage.getItem('dimo:kanban-canvas:p1') ?? '{}'
      ).nodes.some((node: { kind: string }) => node.kind === 'group')
    ).toBe(true);

    await user.click(screen.getByRole('button', { name: '后退' }));
    expect(
      JSON.parse(window.localStorage.getItem('dimo:kanban-canvas:p1') ?? '{}')
        .nodes
    ).toEqual([]);

    await user.click(screen.getByRole('button', { name: '前进' }));
    expect(
      JSON.parse(
        window.localStorage.getItem('dimo:kanban-canvas:p1') ?? '{}'
      ).nodes.some((node: { kind: string }) => node.kind === 'group')
    ).toBe(true);
  });

  it('opens a group-or-remove menu on middle-click after a selection', async () => {
    const user = userEvent.setup();
    const { container } = renderCanvas(
      <SessionCanvasView
        projectId="p1"
        sessions={[session('fresh', new Date().toISOString())]}
        listWidth={280}
        list={<div>list</div>}
      />
    );

    await user.click(screen.getByRole('button', { name: '新建' }));
    await user.click(await screen.findByRole('menuitem', { name: '新建分组' }));
    const overlay = document.createElement('div');
    overlay.className = 'react-flow__nodesselection';
    container.querySelector('.canvas-surface')!.appendChild(overlay);
    fireEvent(
      overlay,
      new PointerEvent('pointerdown', {
        bubbles: true,
        cancelable: true,
        button: 1,
        clientX: 24,
        clientY: 24,
      })
    );
    fireEvent(
      overlay,
      new PointerEvent('pointerup', {
        bubbles: true,
        cancelable: true,
        button: 1,
        clientX: 24,
        clientY: 24,
      })
    );
    expect(screen.getByRole('menuitem', { name: '组成分组' })).toBeDisabled();
    expect(
      screen.getByRole('menuitem', { name: '移除节点' })
    ).toBeInTheDocument();
  });

  it('updates dashed session connection lines in real time while dragging a session node or parent group', () => {
    window.localStorage.setItem(
      'dimo:kanban-canvas:p1',
      JSON.stringify({
        version: 4,
        viewport: { x: 0, y: 0, zoom: 1 },
        nodes: [
          {
            id: 'group-1',
            kind: 'group',
            sessionId: '',
            parentId: null,
            name: '分组',
            createdAt: 1,
            showAll: false,
            x: 10,
            y: 20,
            width: 608,
            height: 156,
            expanded: false,
          },
          {
            id: 'card-1',
            kind: 'session',
            sessionId: 'alpha',
            parentId: 'group-1',
            name: '',
            createdAt: 2,
            showAll: false,
            x: 12,
            y: 44,
            width: 286,
            height: 44,
            expanded: false,
          },
          {
            id: 'win-1',
            kind: 'session',
            sessionId: 'alpha',
            parentId: null,
            openedFromId: 'card-1',
            name: '',
            createdAt: 3,
            showAll: false,
            x: 700,
            y: 100,
            width: 760,
            height: 620,
            expanded: true,
          },
        ],
      })
    );

    const rafQueue: FrameRequestCallback[] = [];
    const rafSpy = vi
      .spyOn(window, 'requestAnimationFrame')
      .mockImplementation((cb) => {
        rafQueue.push(cb);
        return rafQueue.length;
      });
    const cancelSpy = vi
      .spyOn(window, 'cancelAnimationFrame')
      .mockImplementation(() => {});
    const flushRaf = () => {
      while (rafQueue.length > 0) {
        const cb = rafQueue.shift();
        cb?.(performance.now());
      }
    };

    try {
      const { container } = renderCanvas(
        <SessionCanvasView
          projectId="p1"
          sessions={[session('alpha', new Date().toISOString())]}
          listWidth={280}
          list={<div>list</div>}
        />
      );

      const getLineCoords = () => {
        const line = container.querySelector('line.canvas-session-link');
        expect(line).not.toBeNull();
        return {
          x1: Number(line?.getAttribute('x1')),
          y1: Number(line?.getAttribute('y1')),
          x2: Number(line?.getAttribute('x2')),
          y2: Number(line?.getAttribute('y2')),
        };
      };

      const initial = getLineCoords();
      expect(initial.x2).toBe(700 + 760 / 2);

      act(() => {
        latestOnNodesChange?.([
          {
            id: 'session-win-1',
            type: 'position',
            dragging: true,
            position: { x: 920, y: 260 },
          },
        ]);
        flushRaf();
      });

      expect(getLineCoords()).toEqual({
        x1: initial.x1,
        y1: initial.y1,
        x2: initial.x2 + (920 - 700),
        y2: initial.y2 + (260 - 100),
      });

      act(() => {
        latestOnNodesChange?.([
          {
            id: 'session-group-1',
            type: 'position',
            dragging: true,
            position: { x: 110, y: 140 },
          },
        ]);
        flushRaf();
      });

      expect(getLineCoords()).toEqual({
        x1: initial.x1 + (110 - 10),
        y1: initial.y1 + (140 - 20),
        x2: initial.x2 + (920 - 700),
        y2: initial.y2 + (260 - 100),
      });
    } finally {
      rafSpy.mockRestore();
      cancelSpy.mockRestore();
    }
  });

  it('creates panel nodes from the dock + menu, links child nodes to parent nodes, and disconnects links via the centered X button', async () => {
    const user = userEvent.setup();
    let api: SessionCanvasApi | undefined;
    const { container } = renderCanvas(
      <SessionCanvasView
        projectId="p1"
        sessions={[session('alpha', new Date().toISOString())]}
        listWidth={280}
        list={<div>list</div>}
        onApiReady={(ready) => {
          api = ready;
        }}
      />
    );

    await user.click(screen.getByRole('button', { name: '新建' }));
    await user.click(await screen.findByRole('menuitem', { name: '笔记' }));

    const storedAfterNote = JSON.parse(
      window.localStorage.getItem('dimo:kanban-canvas:p1') ?? '{}'
    );
    expect(storedAfterNote.nodes).toHaveLength(1);
    expect(storedAfterNote.nodes[0]).toMatchObject({
      panelId: 'notes',
      panelComponent: 'notes',
      panelTitle: '笔记',
      expanded: true,
    });

    const parentId = storedAfterNote.nodes[0].id as string;
    let childId = '';
    act(() => {
      childId =
        api?.openOrFocusPanel({
          id: 'diffs',
          component: 'diffs',
          title: '审阅',
          expanded: true,
          parentNodeId: parentId,
        }) ?? '';
    });

    expect(childId).toBeTruthy();
    const lines = container.querySelectorAll('line.canvas-session-link');
    expect(lines.length).toBeGreaterThanOrEqual(1);

    const disconnectBtn = screen.getAllByRole('button', {
      name: '断开连接',
    })[0];
    expect(disconnectBtn).toBeInTheDocument();

    fireEvent.click(disconnectBtn);

    await waitFor(() => {
      const afterDisconnect = JSON.parse(
        window.localStorage.getItem('dimo:kanban-canvas:p1') ?? '{}'
      );
      expect(afterDisconnect.links ?? []).toHaveLength(0);
    });
  });

  it('opens a detached full panel node linked to a grouped minimized panel node when expanded', () => {
    window.localStorage.setItem(
      'dimo:kanban-canvas:p1',
      JSON.stringify({
        version: 4,
        viewport: { x: 0, y: 0, zoom: 1 },
        nodes: [
          {
            id: 'group-1',
            kind: 'group',
            sessionId: '',
            parentId: null,
            name: '分组',
            createdAt: 1,
            showAll: false,
            x: 10,
            y: 20,
            width: 440,
            height: 140,
            expanded: false,
          },
          {
            id: 'term-card-1',
            kind: 'session',
            sessionId: '',
            parentId: 'group-1',
            name: 'Terminal',
            panelId: 'terminal-1',
            panelComponent: 'terminal',
            panelTitle: 'pwsh',
            createdAt: 2,
            showAll: false,
            x: 12,
            y: 44,
            width: 196,
            height: 72,
            expanded: false,
          },
        ],
      })
    );

    const { container } = renderCanvas(
      <SessionCanvasView
        projectId="p1"
        sessions={[]}
        listWidth={280}
        list={<div>list</div>}
      />
    );

    act(() => {
      latestOnNodesChange?.([
        {
          id: 'session-term-card-1',
          type: 'select',
          selected: true,
        },
      ]);
    });

    const expandButton = screen.getByRole('button', { name: '展开会话' });
    fireEvent.click(expandButton);

    const stored = JSON.parse(
      window.localStorage.getItem('dimo:kanban-canvas:p1') ?? '{}'
    );
    const detached = stored.nodes.find(
      (node: { id: string; openedFromId?: string }) =>
        node.openedFromId === 'term-card-1'
    );
    expect(detached).toBeDefined();
    expect(detached).toMatchObject({
      panelComponent: 'terminal',
      panelTitle: 'pwsh',
      expanded: true,
      parentId: null,
    });
    expect(container.querySelector('line.canvas-session-link')).not.toBeNull();
  });

  it('registers dropSessionAt for minimized session cards and dropPanelAt for expanded 4:3 panel nodes', () => {
    screenToFlowPosition.mockReturnValue({ x: 300, y: 240 });
    renderCanvas(
      <SessionCanvasView
        projectId="p1"
        sessions={[session('sess-drop-1', new Date().toISOString())]}
        listWidth={280}
        list={<div>list</div>}
      />
    );

    const controller = getCanvasWorkspaceController();
    expect(controller).not.toBeNull();

    act(() => {
      controller?.dropSessionAt('sess-drop-1', { x: 400, y: 300 }, 240);
      controller?.dropPanelAt(
        {
          id: 'file:/repo/App.tsx',
          component: 'preview',
          title: 'App.tsx',
          params: { filePath: '/repo/App.tsx' },
          expanded: true,
        },
        { x: 640, y: 420 }
      );
    });

    const stored = JSON.parse(
      window.localStorage.getItem('dimo:kanban-canvas:p1') ?? '{}'
    );
    const droppedSession = stored.nodes.find(
      (node: { sessionId?: string }) => node.sessionId === 'sess-drop-1'
    );
    expect(droppedSession).toMatchObject({
      sessionId: 'sess-drop-1',
      expanded: false,
      width: 240,
    });

    const droppedPanel = stored.nodes.find(
      (node: { panelId?: string }) => node.panelId === 'file:/repo/App.tsx'
    );
    expect(droppedPanel).toMatchObject({
      panelId: 'file:/repo/App.tsx',
      panelComponent: 'preview',
      panelTitle: 'App.tsx',
      expanded: true,
      width: DETAIL_CARD_WIDTH,
      height: DETAIL_CARD_HEIGHT,
    });
  });

  it('syncs sibling SessionCanvasView instances and does not overwrite edits when a stale instance unmounts', () => {
    const kanbanApi: { current: SessionCanvasApi | null } = { current: null };
    const workspaceApi: { current: SessionCanvasApi | null } = {
      current: null,
    };
    const kanban = renderCanvas(
      <SessionCanvasView
        projectId="p1"
        sessions={[session('s1', new Date().toISOString())]}
        sessionsReady
        listWidth={280}
        list={<div>kanban-list</div>}
        registerWorkspaceController={false}
        onApiReady={(next) => {
          kanbanApi.current = next;
        }}
      />
    );
    const workspace = renderCanvas(
      <SessionCanvasView
        projectId="p1"
        sessions={[session('s1', new Date().toISOString())]}
        sessionsReady
        listWidth={280}
        list={<div>workspace-list</div>}
        onApiReady={(next) => {
          workspaceApi.current = next;
        }}
      />
    );

    act(() => {
      workspaceApi.current?.addSession('s1');
    });

    expect(kanbanApi.current?.presentSessionIds().has('s1')).toBe(true);

    // Unmount the hidden Kanban instance (simulating KeepAliveSurface expiry)
    kanban.unmount();

    const storedAfterUnmount = JSON.parse(
      window.localStorage.getItem('dimo:kanban-canvas:p1') ?? '{}'
    ) as { nodes?: Array<{ sessionId?: string }> };
    expect(
      storedAfterUnmount.nodes?.some((node) => node.sessionId === 's1')
    ).toBe(true);

    workspace.unmount();
  });

  it('pans imperatively via translate3d during right-drag without per-frame setViewport or minimap unmount, then commits once on release', () => {
    const rafQueue: FrameRequestCallback[] = [];
    const rafSpy = vi
      .spyOn(window, 'requestAnimationFrame')
      .mockImplementation((cb) => {
        rafQueue.push(cb);
        return rafQueue.length;
      });
    const cancelSpy = vi
      .spyOn(window, 'cancelAnimationFrame')
      .mockImplementation(() => {});

    try {
      getViewport.mockReturnValue({ x: 10, y: 20, zoom: 1.25 });
      const { container } = renderCanvas(
        <SessionCanvasView
          projectId="p1"
          sessions={[session('s1', new Date().toISOString())]}
          sessionsReady
          listWidth={280}
          list={<div>list</div>}
        />
      );

      // Normal-sized board disables mid-pan node virtualization.
      expect(latestOnlyRenderVisibleElements).toBe(false);
      expect(screen.getByTestId('canvas-minimap')).toBeInTheDocument();

      const surface = container.querySelector('.canvas-surface') as HTMLElement;
      const viewportEl = document.createElement('div');
      viewportEl.className = 'react-flow__viewport';
      const selectionEl = document.createElement('div');
      selectionEl.className = 'react-flow__nodesselection';
      surface.appendChild(viewportEl);
      surface.appendChild(selectionEl);

      surface.dispatchEvent(
        new PointerEvent('pointerdown', {
          bubbles: true,
          cancelable: true,
          pointerId: 1,
          button: 2,
          clientX: 100,
          clientY: 100,
        })
      );
      window.dispatchEvent(
        new PointerEvent('pointermove', {
          bubbles: true,
          cancelable: true,
          pointerId: 1,
          buttons: 2,
          clientX: 160,
          clientY: 140,
        })
      );
      rafQueue.shift()?.(16);

      expect(viewportEl.style.transform).toBe(
        'translate3d(70px, 60px, 0) scale(1.25)'
      );
      expect(selectionEl.style.transform).toBe(
        'translate3d(70px, 60px, 0) scale(1.25)'
      );
      // Zero store/d3-zoom churn during active pan and MiniMap remains mounted
      expect(setViewport).not.toHaveBeenCalled();
      expect(screen.getByTestId('canvas-minimap')).toBeInTheDocument();

      window.dispatchEvent(
        new PointerEvent('pointermove', {
          bubbles: true,
          cancelable: true,
          pointerId: 1,
          buttons: 2,
          clientX: 220,
          clientY: 190,
        })
      );
      rafQueue.shift()?.(32);

      expect(viewportEl.style.transform).toBe(
        'translate3d(130px, 110px, 0) scale(1.25)'
      );
      expect(setViewport).not.toHaveBeenCalled();

      window.dispatchEvent(
        new PointerEvent('pointerup', {
          bubbles: true,
          cancelable: true,
          pointerId: 1,
          button: 2,
          clientX: 220,
          clientY: 190,
        })
      );

      expect(setViewport).toHaveBeenCalledTimes(1);
      expect(setViewport).toHaveBeenCalledWith({
        x: 130,
        y: 110,
        zoom: 1.25,
      });
    } finally {
      rafSpy.mockRestore();
      cancelSpy.mockRestore();
    }
  });

  it('does not hijack Backspace/Undo/Enter when hidden in KeepAliveSurface, targeting outside canvas, or inside interactive controls', async () => {
    const { KeepAliveSurface } = await import(
      '@/components/layout/KeepAliveSurface'
    );
    let api: SessionCanvasApi | null = null;
    const { container, rerender } = renderCanvas(
      <div>
        <div data-testid="outside-page" tabIndex={0}>
          Other Page
        </div>
        <KeepAliveSurface active>
          <SessionCanvasView
            projectId="p1"
            sessions={[session('s1', new Date().toISOString())]}
            sessionsReady
            listWidth={280}
            list={<div>list</div>}
            onApiReady={(next) => {
              api = next;
            }}
          />
        </KeepAliveSurface>
      </div>
    );

    act(() => {
      api?.addSession('s1');
    });

    const savedBefore = JSON.parse(
      window.localStorage.getItem('dimo:kanban-canvas:p1') ?? '{}'
    ) as { nodes: Array<{ id: string; sessionId: string }> };
    const nodeId = savedBefore.nodes.find((n) => n.sessionId === 's1')?.id;
    expect(nodeId).toBeTruthy();

    // Select the node via ReactFlow onNodesChange
    act(() => {
      latestOnNodesChange?.([{ type: 'select', id: nodeId, selected: true }]);
    });

    // 1. Target outside canvas surface must NOT be prevented or delete the node
    const outside = screen.getByTestId('outside-page');
    const outsideDelete = new KeyboardEvent('keydown', {
      key: 'Backspace',
      bubbles: true,
      cancelable: true,
    });
    outside.dispatchEvent(outsideDelete);
    expect(outsideDelete.defaultPrevented).toBe(false);

    const outsideUndo = new KeyboardEvent('keydown', {
      key: 'z',
      metaKey: true,
      bubbles: true,
      cancelable: true,
    });
    outside.dispatchEvent(outsideUndo);
    expect(outsideUndo.defaultPrevented).toBe(false);

    // 2. Target inside an expanded panel window or button inside canvas must NOT be hijacked
    const surface = container.querySelector('.canvas-surface') as HTMLElement;
    const expandedPanel = document.createElement('div');
    expandedPanel.className = 'canvas-session-window';
    const panelInner = document.createElement('div');
    expandedPanel.appendChild(panelInner);
    surface.appendChild(expandedPanel);

    const panelDelete = new KeyboardEvent('keydown', {
      key: 'Backspace',
      bubbles: true,
      cancelable: true,
    });
    panelInner.dispatchEvent(panelDelete);
    expect(panelDelete.defaultPrevented).toBe(false);

    const panelUndo = new KeyboardEvent('keydown', {
      key: 'z',
      ctrlKey: true,
      bubbles: true,
      cancelable: true,
    });
    panelInner.dispatchEvent(panelUndo);
    expect(panelUndo.defaultPrevented).toBe(false);
    expandedPanel.remove();

    const buttonEl = document.createElement('button');
    surface.appendChild(buttonEl);
    const buttonEnter = new KeyboardEvent('keydown', {
      key: 'Enter',
      bubbles: true,
      cancelable: true,
    });
    buttonEl.dispatchEvent(buttonEnter);
    expect(buttonEnter.defaultPrevented).toBe(false);
    buttonEl.remove();

    // 3. When hidden inside KeepAliveSurface (active={false}), even an event on surface must NOT fire
    rerender(
      <div>
        <div data-testid="outside-page" tabIndex={0}>
          Other Page
        </div>
        <KeepAliveSurface active={false}>
          <SessionCanvasView
            projectId="p1"
            sessions={[session('s1', new Date().toISOString())]}
            sessionsReady
            listWidth={280}
            list={<div>list</div>}
            onApiReady={(next) => {
              api = next;
            }}
          />
        </KeepAliveSurface>
      </div>
    );

    const hiddenDelete = new KeyboardEvent('keydown', {
      key: 'Delete',
      bubbles: true,
      cancelable: true,
    });
    surface.dispatchEvent(hiddenDelete);
    expect(hiddenDelete.defaultPrevented).toBe(false);

    const stillSaved = JSON.parse(
      window.localStorage.getItem('dimo:kanban-canvas:p1') ?? '{}'
    ) as { nodes: Array<{ id: string }> };
    expect(stillSaved.nodes.some((n) => n.id === nodeId)).toBe(true);

    // 4. When visible and focused directly on canvas surface, Delete deletes selection & Undo restores it
    rerender(
      <div>
        <div data-testid="outside-page" tabIndex={0}>
          Other Page
        </div>
        <KeepAliveSurface active>
          <SessionCanvasView
            projectId="p1"
            sessions={[session('s1', new Date().toISOString())]}
            sessionsReady
            listWidth={280}
            list={<div>list</div>}
            onApiReady={(next) => {
              api = next;
            }}
          />
        </KeepAliveSurface>
      </div>
    );

    const activeDelete = new KeyboardEvent('keydown', {
      key: 'Delete',
      bubbles: true,
      cancelable: true,
    });
    act(() => {
      surface.dispatchEvent(activeDelete);
    });
    expect(activeDelete.defaultPrevented).toBe(true);

    const afterDelete = JSON.parse(
      window.localStorage.getItem('dimo:kanban-canvas:p1') ?? '{}'
    ) as { nodes: Array<{ id: string }> };
    expect(afterDelete.nodes.some((n) => n.id === nodeId)).toBe(false);

    // With empty selection, Delete must NOT call preventDefault
    const noOpDelete = new KeyboardEvent('keydown', {
      key: 'Delete',
      bubbles: true,
      cancelable: true,
    });
    act(() => {
      surface.dispatchEvent(noOpDelete);
    });
    expect(noOpDelete.defaultPrevented).toBe(false);

    // Undo restores the deleted node and calls preventDefault
    const activeUndo = new KeyboardEvent('keydown', {
      key: 'z',
      metaKey: true,
      bubbles: true,
      cancelable: true,
    });
    act(() => {
      surface.dispatchEvent(activeUndo);
    });
    expect(activeUndo.defaultPrevented).toBe(true);
    const afterUndo = JSON.parse(
      window.localStorage.getItem('dimo:kanban-canvas:p1') ?? '{}'
    ) as { nodes: Array<{ id: string }> };
    expect(afterUndo.nodes.some((n) => n.id === nodeId)).toBe(true);
  });

  it('preserves measured dimensions and defers onSelectedSessionChange while marquee-selecting multiple nodes', async () => {
    let api: SessionCanvasApi | null = null;
    const onSelectedSessionChange = vi.fn();
    const now = new Date().toISOString();
    const s1 = {
      ...session('s1', now),
      placement: { sessionId: 's1', workspaceId: 'ws' },
    } as KanbanProjectSessionRecord;
    const s2 = {
      ...session('s2', now),
      placement: { sessionId: 's2', workspaceId: 'ws' },
    } as KanbanProjectSessionRecord;

    renderCanvas(
      <SessionCanvasView
        projectId="p-marquee"
        sessions={[s1, s2]}
        sessionsReady
        listWidth={280}
        list={<div>list</div>}
        onApiReady={(next) => {
          api = next;
        }}
        onSelectedSessionChange={onSelectedSessionChange}
      />
    );

    act(() => {
      api?.addSession('s1');
      api?.addSession('s2');
    });

    expect(latestFlowNodes).toHaveLength(2);
    // Clear initial selection from addSession so marquee selects both nodes fresh.
    act(() => {
      latestOnNodesChange?.(
        latestFlowNodes.map((node) => ({
          type: 'select',
          id: node.id,
          selected: false,
        }))
      );
    });
    for (const node of latestFlowNodes) {
      mockNodeLookup.set(node.id, {
        id: node.id,
        type: node.type,
        width: node.width,
        height: node.height,
        measured: { width: node.width ?? 220, height: node.height ?? 112 },
      });
    }
    onSelectedSessionChange.mockClear();

    const [firstNode, secondNode] = latestFlowNodes;
    act(() => {
      latestOnSelectionStart?.();
      latestOnNodesChange?.([
        { type: 'select', id: firstNode.id, selected: true },
        { type: 'select', id: secondNode.id, selected: true },
      ]);
    });

    expect(latestFlowNodes.every((node) => node.selected)).toBe(true);
    expect(
      latestFlowNodes.every(
        (node) =>
          node.measured?.width !== undefined &&
          node.measured?.height !== undefined
      )
    ).toBe(true);
    expect(onSelectedSessionChange).not.toHaveBeenCalled();

    act(() => {
      latestOnSelectionEnd?.();
    });
    await waitFor(() => {
      expect(onSelectedSessionChange).toHaveBeenCalledTimes(1);
    });
  });

  it('deletes selected canvas cards and group nodes on Backspace even when card surface or group title button has focus, while preserving inner inputs and buttons', () => {
    let api: SessionCanvasApi | null = null;
    const { container } = renderCanvas(
      <SessionCanvasView
        projectId="p1"
        sessions={[session('s1', new Date().toISOString())]}
        sessionsReady
        listWidth={280}
        list={<div>list</div>}
        onApiReady={(next) => {
          api = next;
        }}
      />
    );

    act(() => {
      api?.addSession('s1');
    });

    const savedBefore = JSON.parse(
      window.localStorage.getItem('dimo:kanban-canvas:p1') ?? '{}'
    ) as { nodes: Array<{ id: string; sessionId: string }> };
    const nodeId = savedBefore.nodes.find((n) => n.sessionId === 's1')?.id;
    expect(nodeId).toBeTruthy();

    act(() => {
      latestOnNodesChange?.([{ type: 'select', id: nodeId, selected: true }]);
    });

    const surface = container.querySelector('.canvas-surface') as HTMLElement;

    // 1. Inner rename input or action button inside a card must STILL block Backspace
    const cardWrapper = document.createElement('div');
    cardWrapper.className = 'canvas-session-card';
    const cardSurface = document.createElement('div');
    cardSurface.className = 'session-hub-card';
    cardSurface.setAttribute('role', 'button');
    cardSurface.tabIndex = 0;
    const innerInput = document.createElement('input');
    const innerAction = document.createElement('button');
    cardSurface.appendChild(innerInput);
    cardSurface.appendChild(innerAction);
    cardWrapper.appendChild(cardSurface);
    surface.appendChild(cardWrapper);

    const inputBackspace = new KeyboardEvent('keydown', {
      key: 'Backspace',
      bubbles: true,
      cancelable: true,
    });
    innerInput.dispatchEvent(inputBackspace);
    expect(inputBackspace.defaultPrevented).toBe(false);

    const actionBackspace = new KeyboardEvent('keydown', {
      key: 'Backspace',
      bubbles: true,
      cancelable: true,
    });
    innerAction.dispatchEvent(actionBackspace);
    expect(actionBackspace.defaultPrevented).toBe(false);

    // Floating list .session-hub-card (outside .canvas-session-card) must STILL block Backspace
    const floatingPanel = document.createElement('div');
    floatingPanel.className = 'session-canvas-floating-panel';
    const listCard = document.createElement('div');
    listCard.className = 'session-hub-card';
    listCard.setAttribute('role', 'button');
    floatingPanel.appendChild(listCard);
    surface.appendChild(floatingPanel);

    const listBackspace = new KeyboardEvent('keydown', {
      key: 'Backspace',
      bubbles: true,
      cancelable: true,
    });
    listCard.dispatchEvent(listBackspace);
    expect(listBackspace.defaultPrevented).toBe(false);
    floatingPanel.remove();

    // 2. Focused collapsed card surface (.canvas-session-card .session-hub-card[role="button"]) MUST delete on Backspace
    const cardBackspace = new KeyboardEvent('keydown', {
      key: 'Backspace',
      bubbles: true,
      cancelable: true,
    });
    act(() => {
      cardSurface.dispatchEvent(cardBackspace);
    });
    expect(cardBackspace.defaultPrevented).toBe(true);
    cardWrapper.remove();

    const afterCardDelete = JSON.parse(
      window.localStorage.getItem('dimo:kanban-canvas:p1') ?? '{}'
    ) as { nodes: Array<{ id: string }> };
    expect(afterCardDelete.nodes.some((n) => n.id === nodeId)).toBe(false);

    // 3. Re-add node, select it, and verify Backspace from a group header title button also deletes selection
    act(() => {
      api?.addSession('s1');
    });
    const savedAgain = JSON.parse(
      window.localStorage.getItem('dimo:kanban-canvas:p1') ?? '{}'
    ) as { nodes: Array<{ id: string; sessionId: string }> };
    const secondId = savedAgain.nodes.find((n) => n.sessionId === 's1')?.id;
    expect(secondId).toBeTruthy();

    act(() => {
      latestOnNodesChange?.([{ type: 'select', id: secondId, selected: true }]);
    });

    const groupEl = document.createElement('div');
    groupEl.className = 'canvas-session-group';
    const groupHeader = document.createElement('div');
    groupHeader.className = 'canvas-card-drag-handle';
    const groupTitleBtn = document.createElement('button');
    groupHeader.appendChild(groupTitleBtn);
    groupEl.appendChild(groupHeader);
    surface.appendChild(groupEl);

    const groupBackspace = new KeyboardEvent('keydown', {
      key: 'Backspace',
      bubbles: true,
      cancelable: true,
    });
    act(() => {
      groupTitleBtn.dispatchEvent(groupBackspace);
    });
    expect(groupBackspace.defaultPrevented).toBe(true);
    groupEl.remove();

    const afterGroupDelete = JSON.parse(
      window.localStorage.getItem('dimo:kanban-canvas:p1') ?? '{}'
    ) as { nodes: Array<{ id: string }> };
    expect(afterGroupDelete.nodes.some((n) => n.id === secondId)).toBe(false);
  });
});
