import { fireEvent, render, waitFor } from '@testing-library/react';
import {
  DockviewReact,
  type DockviewApi,
  type DockviewReadyEvent,
} from 'dockview-react';
import { describe, expect, it, vi } from 'vitest';
import {
  MAX_SIDEBAR_WIDTH,
  MIN_SIDEBAR_PANEL_HEIGHT,
  MIN_SIDEBAR_PANEL_WIDTH,
  WORKSPACE_ACTIVITY_RAIL_WIDTH,
} from '@/lib/workspaceSidebarState';
import {
  computeSidebarHorizontalSashResize,
  installSidebarHorizontalSashResize,
} from './workspaceSidebarHorizontalSash';

describe('computeSidebarHorizontalSashResize', () => {
  const maxDockWidth = MAX_SIDEBAR_WIDTH - WORKSPACE_ACTIVITY_RAIL_WIDTH;

  it('expands the outer left sidebar when dragging right with both columns at minimum width', () => {
    const result = computeSidebarHorizontalSashResize({
      side: 'left',
      columnWidths: [MIN_SIDEBAR_PANEL_WIDTH, MIN_SIDEBAR_PANEL_WIDTH],
      sashIndex: 0,
      deltaX: 80,
      minColumnWidth: MIN_SIDEBAR_PANEL_WIDTH,
      maxDockWidth,
    });

    expect(result).toEqual({
      columnWidths: [MIN_SIDEBAR_PANEL_WIDTH + 80, MIN_SIDEBAR_PANEL_WIDTH],
      dockWidth: MIN_SIDEBAR_PANEL_WIDTH * 2 + 80,
    });
  });

  it('shrinks the right sibling first and only expands the outer left sidebar once the sibling hits minimum', () => {
    const withinSlack = computeSidebarHorizontalSashResize({
      side: 'left',
      columnWidths: [200, 260],
      sashIndex: 0,
      deltaX: 40,
      minColumnWidth: 200,
      maxDockWidth,
    });
    expect(withinSlack).toEqual({
      columnWidths: [240, 220],
      dockWidth: 460,
    });

    const pastSlack = computeSidebarHorizontalSashResize({
      side: 'left',
      columnWidths: [200, 260],
      sashIndex: 0,
      deltaX: 100,
      minColumnWidth: 200,
      maxDockWidth,
    });
    expect(pastSlack).toEqual({
      columnWidths: [300, 200],
      dockWidth: 500,
    });
  });

  it('caps outer sidebar expansion at maxDockWidth', () => {
    const result = computeSidebarHorizontalSashResize({
      side: 'left',
      columnWidths: [200, 200],
      sashIndex: 0,
      deltaX: 500,
      minColumnWidth: 200,
      maxDockWidth,
    });

    expect(result).toEqual({
      columnWidths: [maxDockWidth - 200, 200],
      dockWidth: maxDockWidth,
    });
  });

  it('expands a right-side sidebar leftward when dragging left with both columns at minimum width', () => {
    const result = computeSidebarHorizontalSashResize({
      side: 'right',
      columnWidths: [200, 200],
      sashIndex: 0,
      deltaX: -75,
      minColumnWidth: 200,
      maxDockWidth,
    });

    expect(result).toEqual({
      columnWidths: [200, 275],
      dockWidth: 475,
    });
  });

  it('does not grow past the anchored window edge when dragging toward the window boundary', () => {
    const leftEdgeBlocked = computeSidebarHorizontalSashResize({
      side: 'left',
      columnWidths: [200, 200],
      sashIndex: 0,
      deltaX: -60,
      minColumnWidth: 200,
      maxDockWidth,
    });
    expect(leftEdgeBlocked).toEqual({
      columnWidths: [200, 200],
      dockWidth: 400,
    });

    const rightEdgeBlocked = computeSidebarHorizontalSashResize({
      side: 'right',
      columnWidths: [200, 200],
      sashIndex: 0,
      deltaX: 60,
      minColumnWidth: 200,
      maxDockWidth,
    });
    expect(rightEdgeBlocked).toEqual({
      columnWidths: [200, 200],
      dockWidth: 400,
    });
  });
});

describe('installSidebarHorizontalSashResize (real Dockview integration)', () => {
  it('drags the sash between two minimum-width left sidebar panels rightward to widen the left panel and grow the sidebar', async () => {
    let dockApi: DockviewApi | null = null;
    const components = {
      bots: () => <div data-testid="bots-panel">Bots</div>,
      'session-list': () => <div data-testid="sessions-panel">Sessions</div>,
    };

    const handleReady = (event: DockviewReadyEvent) => {
      dockApi = event.api;
      event.api.layout(MIN_SIDEBAR_PANEL_WIDTH * 2, 600);
      const botsPanel = event.api.addPanel({
        id: 'bots',
        component: 'bots',
        title: 'Bots',
      });
      botsPanel.group.api.setConstraints({
        minimumWidth: MIN_SIDEBAR_PANEL_WIDTH,
        minimumHeight: MIN_SIDEBAR_PANEL_HEIGHT,
      });
      const sessionsPanel = event.api.addPanel({
        id: 'session-list',
        component: 'session-list',
        title: 'Sessions',
        position: { referencePanel: botsPanel, direction: 'right' },
      });
      sessionsPanel.group.api.setConstraints({
        minimumWidth: MIN_SIDEBAR_PANEL_WIDTH,
        minimumHeight: MIN_SIDEBAR_PANEL_HEIGHT,
      });
      event.api.layout(MIN_SIDEBAR_PANEL_WIDTH * 2, 600);
      botsPanel.group.api.setSize({ width: MIN_SIDEBAR_PANEL_WIDTH });
    };

    const { container } = render(
      <div className="workspace-layout-row">
        <aside className="workspace-sidebar">
          <div
            className="workspace-sidebar-dockview"
            style={{ width: MIN_SIDEBAR_PANEL_WIDTH * 2, height: 600 }}
          >
            <DockviewReact components={components} onReady={handleReady} />
          </div>
        </aside>
      </div>
    );

    await waitFor(() => {
      expect(dockApi).not.toBeNull();
      expect(dockApi!.groups).toHaveLength(2);
    });

    const dockviewRoot = container.querySelector(
      '.workspace-sidebar-dockview'
    ) as HTMLElement;
    const layoutRow = container.querySelector(
      '.workspace-layout-row'
    ) as HTMLElement;
    const sash = dockviewRoot.querySelector(
      '.dv-split-view-container.dv-horizontal > .dv-sash-container > .dv-sash'
    ) as HTMLElement;
    expect(sash).not.toBeNull();

    // Both panels start at minimum width, so Dockview marks the internal sash disabled.
    expect(sash.classList.contains('dv-disabled')).toBe(true);

    const onResizeStart = vi.fn();
    const onWidthChange = vi.fn();
    const onResizeEnd = vi.fn();
    const disposable = installSidebarHorizontalSashResize({
      rootElement: dockviewRoot,
      getApi: () => dockApi,
      getSide: () => 'left',
      onResizeStart,
      onWidthChange,
      onResizeEnd,
    });

    try {
      fireEvent.pointerDown(sash, { button: 0, clientX: 200, pointerId: 1 });
      expect(onResizeStart).toHaveBeenCalledTimes(1);
      expect(sash).toHaveAttribute('data-dragging', 'true');
      expect(layoutRow).toHaveAttribute('data-sidebar-resizing', 'true');

      // Drag right by +90px: Bots widens from 200 -> 290, Sessions stays 200,
      // and the outer sidebar grows from 436 -> 526.
      fireEvent.pointerMove(window, { clientX: 290, pointerId: 1 });

      const expectedDockWidth = MIN_SIDEBAR_PANEL_WIDTH * 2 + 90;
      const expectedSidebarWidth =
        WORKSPACE_ACTIVITY_RAIL_WIDTH + expectedDockWidth;
      expect(onWidthChange).toHaveBeenLastCalledWith(expectedSidebarWidth);
      expect(Math.round(dockApi!.width)).toBe(expectedDockWidth);
      expect(Math.round(dockApi!.getPanel('bots')!.group.api.width)).toBe(
        MIN_SIDEBAR_PANEL_WIDTH + 90
      );
      expect(
        Math.round(dockApi!.getPanel('session-list')!.group.api.width)
      ).toBe(MIN_SIDEBAR_PANEL_WIDTH);

      fireEvent.pointerUp(window, { pointerId: 1 });
      expect(sash).not.toHaveAttribute('data-dragging');
      expect(layoutRow).not.toHaveAttribute('data-sidebar-resizing');
      expect(onResizeEnd).toHaveBeenCalledWith(expectedSidebarWidth);
    } finally {
      disposable.dispose();
    }
  });
});
