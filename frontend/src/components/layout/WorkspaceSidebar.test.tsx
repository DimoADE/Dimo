import { fireEvent, render, screen } from '@testing-library/react';
import type { DockviewApi, DockviewReadyEvent } from 'dockview-react';
import type { SerializedDockview } from 'dockview-core';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { WorkspaceSidebar, WorkspaceSidebarSash } from './WorkspaceSidebar';

const mocks = vi.hoisted(() => {
  let layoutChangeListener: (() => void) | null = null;
  let mockApi: DockviewApi | null = null;
  return {
    reset: () => {
      layoutChangeListener = null;
      mockApi = null;
    },
    setMockApi: (api: DockviewApi) => {
      mockApi = api;
    },
    setLayoutChangeListener: (listener: (() => void) | null) => {
      layoutChangeListener = listener;
    },
    triggerLayoutChange: () => {
      layoutChangeListener?.();
    },
    getMockApi: () => mockApi,
  };
});

vi.mock('dockview-react', () => ({
  DockviewReact: ({
    onReady,
  }: {
    onReady?: (event: DockviewReadyEvent) => void;
  }) => {
    const initialized = mocks.getMockApi();
    if (!initialized && onReady) {
      const group = {
        id: 'group-sidebar',
        header: { hidden: false },
        panels: [{ id: 'file-tree' }],
        element: document.createElement('div'),
        api: {
          isVisible: true,
          width: 240,
          setConstraints: vi.fn(),
        },
      };
      const serialized = {
        grid: {
          root: {
            type: 'leaf',
            data: { id: 'group-sidebar', views: ['file-tree'] },
          },
          width: 240,
          height: 600,
          orientation: 'HORIZONTAL',
        },
        panels: { 'file-tree': { id: 'file-tree' } },
      } as unknown as SerializedDockview;

      const api = {
        groups: [group],
        panels: [{ id: 'file-tree' }],
        fromJSON: vi.fn(),
        addGroup: vi.fn(() => group),
        addPanel: vi.fn(),
        toJSON: vi.fn(() => serialized),
        onDidAddGroup: vi.fn(() => ({ dispose: vi.fn() })),
        onDidLayoutChange: vi.fn((cb: () => void) => {
          mocks.setLayoutChangeListener(cb);
          return { dispose: vi.fn() };
        }),
      } as unknown as DockviewApi;

      mocks.setMockApi(api);
      onReady({ api } as DockviewReadyEvent);
    }
    return <div data-testid="mock-sidebar-dockview" />;
  },
}));

vi.mock('@/components/layout/WorkspaceActivityRail', () => ({
  WorkspaceActivityRail: ({ mode }: { mode?: 'workspace' | 'kanban' }) => (
    <div data-testid="mock-activity-rail" data-mode={mode ?? 'workspace'} />
  ),
}));

vi.mock('@/components/layout/panels/PanelRegistry', () => ({
  WorkspaceDockviewTab: () => null,
  panelComponents: {},
}));

vi.mock('@/utils/dockviewPointerTabDnd', () => ({
  installDockviewPointerTabDnd: () => ({ dispose: vi.fn() }),
}));

describe('WorkspaceSidebar', () => {
  beforeEach(() => {
    mocks.reset();
  });

  it('hides the workspace sidebar panel in kanban mode and restores it when returning to workspace', () => {
    const onReady = vi.fn();
    const onDispose = vi.fn();
    const onLayoutChange = vi.fn();

    const { rerender } = render(
      <WorkspaceSidebar
        side="left"
        width={280}
        visible={true}
        mode="workspace"
        isEditorAreaVisible={true}
        initialLayout={null}
        onToggleEditorArea={vi.fn()}
        onReady={onReady}
        onDispose={onDispose}
        onLayoutChange={onLayoutChange}
      />
    );

    const aside = screen.getByTestId('workspace-sidebar');
    const panel = screen.getByTestId('workspace-sidebar-panel');
    const rail = screen.getByTestId('mock-activity-rail');

    expect(aside).toHaveAttribute(
      'data-workspace-sidebar-panel-visible',
      'true'
    );
    expect(aside).not.toHaveClass('is-panel-hidden');
    expect(aside).toHaveStyle({ width: '280px' });
    expect(panel).toHaveClass('flex-1');
    expect(panel).not.toHaveClass('is-hidden');
    expect(panel).toHaveAttribute('aria-hidden', 'false');
    expect(panel).not.toHaveAttribute('inert');
    expect(rail).toHaveAttribute('data-mode', 'workspace');
    expect(onLayoutChange).toHaveBeenCalledTimes(1);

    // Switch to Kanban: even if visible prop were true, panel must stay hidden
    // while keeping the Kanban activity rail mounted.
    rerender(
      <WorkspaceSidebar
        side="left"
        width={280}
        visible={true}
        mode="kanban"
        isEditorAreaVisible={true}
        initialLayout={null}
        onToggleEditorArea={vi.fn()}
        onReady={onReady}
        onDispose={onDispose}
        onLayoutChange={onLayoutChange}
      />
    );

    expect(aside).toHaveAttribute(
      'data-workspace-sidebar-panel-visible',
      'false'
    );
    expect(aside).toHaveClass('is-panel-hidden');
    expect(aside.style.width).toBe('');
    expect(panel).toHaveClass('is-hidden');
    expect(panel).toHaveAttribute('aria-hidden', 'true');
    expect(panel).toHaveAttribute('inert');
    expect(rail).toHaveAttribute('data-mode', 'kanban');

    // Collapsed Dockview resize notifications in Kanban mode must not overwrite
    // the persisted workspace sidebar layout.
    onLayoutChange.mockClear();
    mocks.triggerLayoutChange();
    expect(onLayoutChange).not.toHaveBeenCalled();

    // Returning to workspace restores the panel cleanly without remounting.
    rerender(
      <WorkspaceSidebar
        side="left"
        width={280}
        visible={true}
        mode="workspace"
        isEditorAreaVisible={true}
        initialLayout={null}
        onToggleEditorArea={vi.fn()}
        onReady={onReady}
        onDispose={onDispose}
        onLayoutChange={onLayoutChange}
      />
    );

    expect(aside).toHaveAttribute(
      'data-workspace-sidebar-panel-visible',
      'true'
    );
    expect(aside).not.toHaveClass('is-panel-hidden');
    expect(aside).toHaveStyle({ width: '280px' });
    expect(panel).toHaveClass('flex-1');
    expect(panel).not.toHaveClass('is-hidden');
    expect(panel).toHaveAttribute('aria-hidden', 'false');
    expect(panel).not.toHaveAttribute('inert');
    expect(rail).toHaveAttribute('data-mode', 'workspace');

    mocks.triggerLayoutChange();
    expect(onLayoutChange).toHaveBeenCalledTimes(1);
  });

  it('does not persist layout on initial ready when mounted in kanban mode', () => {
    const onLayoutChange = vi.fn();

    render(
      <WorkspaceSidebar
        side="left"
        width={260}
        visible={false}
        mode="kanban"
        isEditorAreaVisible={true}
        initialLayout={null}
        onToggleEditorArea={vi.fn()}
        onReady={vi.fn()}
        onDispose={vi.fn()}
        onLayoutChange={onLayoutChange}
      />
    );

    expect(onLayoutChange).not.toHaveBeenCalled();
    expect(screen.getByTestId('workspace-sidebar')).toHaveAttribute(
      'data-workspace-sidebar-panel-visible',
      'false'
    );
  });

  it('suppresses layout persistence notifications while sash resize is active', () => {
    const onLayoutChange = vi.fn();
    const suppressLayoutPersistRef = { current: true };

    render(
      <WorkspaceSidebar
        side="left"
        width={280}
        visible={true}
        mode="workspace"
        isEditorAreaVisible={true}
        initialLayout={null}
        suppressLayoutPersistRef={suppressLayoutPersistRef}
        onToggleEditorArea={vi.fn()}
        onReady={vi.fn()}
        onDispose={vi.fn()}
        onLayoutChange={onLayoutChange}
      />
    );

    onLayoutChange.mockClear();
    mocks.triggerLayoutChange();
    expect(onLayoutChange).not.toHaveBeenCalled();

    suppressLayoutPersistRef.current = false;
    mocks.triggerLayoutChange();
    expect(onLayoutChange).toHaveBeenCalledTimes(1);
  });

  it('keeps mounted panels without calling fromJSON when switching projects with structurally equal sidebar layouts', () => {
    const onLayoutChange = vi.fn();
    const sharedLayout = {
      grid: {
        root: {
          type: 'leaf',
          data: {
            id: 'group-sidebar',
            views: ['file-tree'],
            activeView: 'file-tree',
          },
        },
        width: 240,
        height: 600,
        orientation: 'HORIZONTAL',
      },
      panels: { 'file-tree': { id: 'file-tree' } },
    } as unknown as SerializedDockview;

    const { rerender } = render(
      <WorkspaceSidebar
        projectKey="project-a"
        side="left"
        width={280}
        visible={true}
        mode="workspace"
        isEditorAreaVisible={true}
        initialLayout={sharedLayout}
        onToggleEditorArea={vi.fn()}
        onReady={vi.fn()}
        onDispose={vi.fn()}
        onLayoutChange={onLayoutChange}
      />
    );

    const api = mocks.getMockApi()!;
    vi.mocked(api.fromJSON).mockClear();
    onLayoutChange.mockClear();

    rerender(
      <WorkspaceSidebar
        projectKey="project-b"
        side="left"
        width={280}
        visible={true}
        mode="workspace"
        isEditorAreaVisible={true}
        initialLayout={sharedLayout}
        onToggleEditorArea={vi.fn()}
        onReady={vi.fn()}
        onDispose={vi.fn()}
        onLayoutChange={onLayoutChange}
      />
    );

    expect(api.fromJSON).not.toHaveBeenCalled();
    expect(onLayoutChange).not.toHaveBeenCalled();
  });

  it('applies a different sidebar layout synchronously on project switch without triggering persistence', () => {
    const onLayoutChange = vi.fn();
    const layoutA = {
      grid: {
        root: {
          type: 'leaf',
          data: {
            id: 'group-sidebar',
            views: ['file-tree'],
            activeView: 'file-tree',
          },
        },
        width: 240,
        height: 600,
        orientation: 'HORIZONTAL',
      },
      panels: { 'file-tree': { id: 'file-tree' } },
    } as unknown as SerializedDockview;
    const layoutB = {
      grid: {
        root: {
          type: 'leaf',
          data: {
            id: 'group-sidebar',
            views: ['bots', 'session-list'],
            activeView: 'bots',
          },
        },
        width: 240,
        height: 600,
        orientation: 'HORIZONTAL',
      },
      panels: {
        bots: { id: 'bots' },
        'session-list': { id: 'session-list' },
      },
    } as unknown as SerializedDockview;

    const { rerender } = render(
      <WorkspaceSidebar
        projectKey="project-a"
        side="left"
        width={280}
        visible={true}
        mode="workspace"
        isEditorAreaVisible={true}
        initialLayout={layoutA}
        onToggleEditorArea={vi.fn()}
        onReady={vi.fn()}
        onDispose={vi.fn()}
        onLayoutChange={onLayoutChange}
      />
    );

    const api = mocks.getMockApi()!;
    vi.mocked(api.fromJSON).mockImplementation(() => {
      mocks.triggerLayoutChange();
    });
    vi.mocked(api.fromJSON).mockClear();
    onLayoutChange.mockClear();

    rerender(
      <WorkspaceSidebar
        projectKey="project-b"
        side="left"
        width={280}
        visible={true}
        mode="workspace"
        isEditorAreaVisible={true}
        initialLayout={layoutB}
        onToggleEditorArea={vi.fn()}
        onReady={vi.fn()}
        onDispose={vi.fn()}
        onLayoutChange={onLayoutChange}
      />
    );

    expect(api.fromJSON).toHaveBeenCalledTimes(1);
    expect(api.fromJSON).toHaveBeenCalledWith(layoutB);
    expect(onLayoutChange).not.toHaveBeenCalled();
  });
});

describe('WorkspaceSidebarSash', () => {
  it('hides and ignores pointer resize when visible is false', () => {
    const onWidthChange = vi.fn();

    render(
      <WorkspaceSidebarSash
        side="left"
        width={260}
        visible={false}
        onWidthChange={onWidthChange}
      />
    );

    const sash = screen.getByTestId('workspace-sidebar-sash');
    expect(sash).toHaveAttribute('data-workspace-sidebar-visible', 'false');

    fireEvent.pointerDown(sash, { clientX: 260 });
    fireEvent.pointerMove(window, { clientX: 320 });
    fireEvent.pointerUp(window);

    expect(onWidthChange).not.toHaveBeenCalled();
  });

  it('tracks drag state without flickering and emits resize start, move, and end cleanly', () => {
    const onResizeStart = vi.fn();
    const onWidthChange = vi.fn();
    const onResizeEnd = vi.fn();

    render(
      <div className="workspace-layout-row">
        <WorkspaceSidebarSash
          side="left"
          width={280}
          visible={true}
          onResizeStart={onResizeStart}
          onWidthChange={onWidthChange}
          onResizeEnd={onResizeEnd}
        />
      </div>
    );

    const row = document.querySelector('.workspace-layout-row') as HTMLElement;
    const sash = screen.getByTestId('workspace-sidebar-sash');

    fireEvent.pointerDown(sash, { clientX: 280, button: 0, pointerId: 1 });
    expect(onResizeStart).toHaveBeenCalledTimes(1);
    expect(sash).toHaveAttribute('data-dragging', 'true');
    expect(row).toHaveAttribute('data-sidebar-resizing', 'true');

    fireEvent.pointerMove(window, { clientX: 340, pointerId: 1 });
    expect(onWidthChange).toHaveBeenCalledWith(340);

    fireEvent.pointerUp(window, { pointerId: 1 });
    expect(sash).not.toHaveAttribute('data-dragging');
    expect(row).not.toHaveAttribute('data-sidebar-resizing');
    expect(onResizeEnd).toHaveBeenCalledWith(340);
  });
});
