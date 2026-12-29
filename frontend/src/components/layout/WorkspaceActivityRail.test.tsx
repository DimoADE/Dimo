import { fireEvent, render, screen } from '@testing-library/react';
import { kanbanViewRegistry } from '@dimoai/plugin-sdk';
import { useSyncExternalStore } from 'react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { PANEL_IDS } from '@/stores/useLayoutStore';
import {
  getDefaultActivityRailPanelId,
  resetActivityRailOrder,
} from '@/lib/activityRailOrder';
import { ShellNavPanelDragHandle } from './ShellNavPanelDragHandle';
import { WorkspaceActivityRail } from './WorkspaceActivityRail';

const mocks = vi.hoisted(() => {
  let activeKanbanViewId = 'builtin:pulse';
  const listeners = new Set<() => void>();
  const setActiveKanbanViewIdSpy = vi.fn((nextId: string) => {
    activeKanbanViewId = nextId;
    for (const listener of listeners) {
      listener();
    }
  });
  return {
    toggleFileTree: vi.fn(),
    toggleGitPanel: vi.fn(),
    toggleSearchPanel: vi.fn(),
    toggleSessionList: vi.fn(),
    toggleBotsPanel: vi.fn(),
    toggleWorkspaceSidebarSide: vi.fn(),
    getWorkspaceSidebarSide: vi.fn(() => 'left'),
    placeLeftDockPanel: vi.fn(),
    swapLeftDockPanels: vi.fn(),
    resolveShellNavDropTarget: vi.fn(),
    measureShellNavPanels: vi.fn(),
    persistFrontendPreference: vi.fn(),
    setActiveKanbanViewId: setActiveKanbanViewIdSpy,
    getActiveKanbanViewId: () => activeKanbanViewId,
    resetActiveKanbanViewId: (nextId = 'builtin:pulse') => {
      activeKanbanViewId = nextId;
      for (const listener of listeners) {
        listener();
      }
    },
    subscribeKanbanViewId: (listener: () => void) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
  };
});

vi.mock('@/lib/frontendPreferences', () => ({
  persistFrontendPreference: mocks.persistFrontendPreference,
}));

vi.mock('@/contexts/KanbanSessionContext', () => ({
  useOptionalKanbanSessionContext: () => {
    const activeViewId = useSyncExternalStore(
      mocks.subscribeKanbanViewId,
      mocks.getActiveKanbanViewId
    );
    return {
      activeViewId,
      setActiveViewId: mocks.setActiveKanbanViewId,
    };
  },
}));

vi.mock('@/contexts/PanelActionsContext', () => ({
  usePanelActionsContext: () => ({
    toggleFileTree: mocks.toggleFileTree,
    toggleGitPanel: mocks.toggleGitPanel,
    toggleSearchPanel: mocks.toggleSearchPanel,
    toggleSessionList: mocks.toggleSessionList,
    toggleBotsPanel: mocks.toggleBotsPanel,
    toggleWorkspaceSidebarSide: mocks.toggleWorkspaceSidebarSide,
    getWorkspaceSidebarSide: mocks.getWorkspaceSidebarSide,
    placeLeftDockPanel: mocks.placeLeftDockPanel,
    swapLeftDockPanels: mocks.swapLeftDockPanels,
    resolveShellNavDropTarget: mocks.resolveShellNavDropTarget,
    measureShellNavPanels: mocks.measureShellNavPanels,
    measureLeftDock: () => null,
    isLeftDockSplit: () => false,
    unsplitLeftDock: vi.fn(),
    isPanelOpen: (panelId: string) => panelId === PANEL_IDS.FILE_TREE,
  }),
}));

describe('WorkspaceActivityRail', () => {
  beforeEach(() => {
    resetActivityRailOrder();
    mocks.toggleFileTree.mockReset();
    mocks.toggleGitPanel.mockReset();
    mocks.toggleSearchPanel.mockReset();
    mocks.toggleSessionList.mockReset();
    mocks.toggleBotsPanel.mockReset();
    mocks.toggleWorkspaceSidebarSide.mockReset();
    mocks.getWorkspaceSidebarSide.mockReturnValue('left');
    mocks.placeLeftDockPanel.mockReset();
    mocks.swapLeftDockPanels.mockReset();
    mocks.resolveShellNavDropTarget.mockReset();
    mocks.measureShellNavPanels.mockReset();
    mocks.measureShellNavPanels.mockReturnValue([]);
    mocks.resolveShellNavDropTarget.mockReturnValue(null);
    mocks.persistFrontendPreference.mockReset();
    mocks.resetActiveKanbanViewId('builtin:pulse');
    mocks.setActiveKanbanViewId.mockClear();
  });

  it('renders the workspace panels in default order', () => {
    render(
      <WorkspaceActivityRail isEditorAreaVisible onToggleEditorArea={vi.fn()} />
    );

    expect(screen.getByRole('navigation')).toHaveClass('workspace-chrome');
    expect(
      screen
        .getAllByRole('button')
        .filter((button) => button.getAttribute('aria-label'))
        .map((button) => button.getAttribute('aria-label'))
    ).toEqual(['会话列表', 'Bot 助手', '文件', 'Git', '将侧边栏移到右侧']);
    const sideToggle = screen.getByTestId('workspace-sidebar-side-toggle');
    expect(sideToggle).toHaveClass('mt-auto');
    expect(screen.getByRole('button', { name: '会话列表' })).toHaveAttribute(
      'data-basic-guide',
      'rail-session-list'
    );
    expect(screen.getByRole('button', { name: 'Bot 助手' })).toHaveAttribute(
      'data-basic-guide',
      'rail-bots'
    );
    expect(screen.getByRole('button', { name: '文件' })).toHaveAttribute(
      'data-basic-guide',
      'rail-file-tree'
    );
    expect(screen.getByRole('button', { name: 'Git' })).toHaveAttribute(
      'data-basic-guide',
      'rail-git'
    );
    expect(
      screen.queryByRole('button', { name: '取消分割' })
    ).not.toBeInTheDocument();
  });

  it('opens a panel on click without requiring a drag', () => {
    render(
      <WorkspaceActivityRail isEditorAreaVisible onToggleEditorArea={vi.fn()} />
    );

    fireEvent.click(screen.getByRole('button', { name: '会话列表' }));
    expect(mocks.toggleSessionList).toHaveBeenCalledOnce();
  });

  it('toggles sidebar side from the bottom rail button and updates its label', () => {
    const { rerender } = render(
      <WorkspaceActivityRail isEditorAreaVisible onToggleEditorArea={vi.fn()} />
    );

    const toggleButton = screen.getByTestId('workspace-sidebar-side-toggle');
    expect(toggleButton).toHaveAttribute('aria-label', '将侧边栏移到右侧');
    expect(toggleButton).toHaveClass('mt-auto');

    fireEvent.click(toggleButton);
    expect(mocks.toggleWorkspaceSidebarSide).toHaveBeenCalledOnce();

    mocks.getWorkspaceSidebarSide.mockReturnValue('right');
    rerender(
      <WorkspaceActivityRail isEditorAreaVisible onToggleEditorArea={vi.fn()} />
    );
    expect(screen.getByTestId('workspace-sidebar-side-toggle')).toHaveAttribute(
      'aria-label',
      '将侧边栏移到左侧'
    );
  });

  it('nudges an icon with Alt+Arrow and makes it the default panel', () => {
    render(
      <WorkspaceActivityRail isEditorAreaVisible onToggleEditorArea={vi.fn()} />
    );

    fireEvent.keyDown(screen.getByRole('button', { name: '文件' }), {
      key: 'ArrowUp',
      altKey: true,
    });
    fireEvent.keyDown(screen.getByRole('button', { name: '文件' }), {
      key: 'ArrowUp',
      altKey: true,
    });

    expect(
      screen
        .getAllByRole('button')
        .filter((button) => button.getAttribute('aria-label'))
        .map((button) => button.getAttribute('aria-label'))
    ).toEqual(['文件', '会话列表', 'Bot 助手', 'Git', '将侧边栏移到右侧']);
    expect(getDefaultActivityRailPanelId()).toBe(PANEL_IDS.FILE_TREE);
  });

  it('renders only usage and automation tasks views when mode is kanban (no workflow studio rail entry) and switches zh-CN <-> en cleanly', async () => {
    const i18n = (await import('@/i18n')).default;
    const { act } = await import('@testing-library/react');
    try {
      await act(async () => {
        await i18n.changeLanguage('zh-CN');
      });
      const { rerender } = render(
        <WorkspaceActivityRail
          isEditorAreaVisible={false}
          onToggleEditorArea={vi.fn()}
          mode="kanban"
        />
      );

      expect(
        screen
          .getAllByRole('button')
          .filter((button) => button.getAttribute('aria-label'))
          .map((button) => button.getAttribute('aria-label'))
      ).toEqual(['计量统计', '自动化任务', '将侧边栏移到右侧']);
      expect(
        screen.queryByTestId('kanban-rail-builtin:workflows')
      ).not.toBeInTheDocument();

      await act(async () => {
        await i18n.changeLanguage('en');
      });
      rerender(
        <WorkspaceActivityRail
          isEditorAreaVisible={false}
          onToggleEditorArea={vi.fn()}
          mode="kanban"
        />
      );

      expect(
        screen
          .getAllByRole('button')
          .filter((button) => button.getAttribute('aria-label'))
          .map((button) => button.getAttribute('aria-label'))
      ).toEqual(['Usage', 'Automation Tasks', 'Move sidebar right']);
    } finally {
      await act(async () => {
        await i18n.changeLanguage('zh-CN');
      });
    }
  });

  it('switches independent kanban pages and plugin kanban views via left sidebar buttons', () => {
    const disposePluginView = kanbanViewRegistry.register(
      {
        pluginId: 'acme.demo',
        id: 'roadmap',
        title: 'Roadmap',
        icon: 'flag',
        hidesBottomDock: true,
      },
      'acme.demo'
    );

    try {
      render(
        <WorkspaceActivityRail
          isEditorAreaVisible={false}
          onToggleEditorArea={vi.fn()}
          mode="kanban"
        />
      );

      const usageButton = screen.getByTestId('kanban-rail-builtin:usage');
      const pulseButton = screen.getByTestId('kanban-rail-builtin:pulse');
      const pluginButton = screen.getByTestId(
        'kanban-rail-plugin:acme.demo/roadmap'
      );

      expect(pulseButton).toHaveAttribute('aria-pressed', 'true');
      expect(pulseButton).toHaveClass('is-active');
      expect(usageButton).toHaveAttribute('aria-pressed', 'false');
      expect(usageButton).toHaveAttribute(
        'data-basic-guide',
        'kanban-next-page'
      );

      fireEvent.click(usageButton);
      expect(mocks.setActiveKanbanViewId).toHaveBeenCalledWith('builtin:usage');
      expect(usageButton).toHaveAttribute('aria-pressed', 'true');
      expect(usageButton).toHaveClass('is-active');
      expect(pulseButton).toHaveAttribute('aria-pressed', 'false');

      fireEvent.click(pluginButton);
      expect(mocks.setActiveKanbanViewId).toHaveBeenCalledWith(
        'plugin:acme.demo/roadmap'
      );
      expect(pluginButton).toHaveAttribute('aria-pressed', 'true');
      expect(pluginButton).toHaveClass('is-active');
      expect(usageButton).toHaveAttribute('aria-pressed', 'false');
      expect(pulseButton).toHaveAttribute('aria-pressed', 'false');
    } finally {
      disposePluginView();
    }
  });

  it('renders only the free drag handle in the panel header without the side toggle button', () => {
    render(<ShellNavPanelDragHandle panelId={PANEL_IDS.BOTS} />);

    const dragHandle = screen.getByTestId(
      `shell-nav-drag-handle-${PANEL_IDS.BOTS}`
    );
    expect(dragHandle).toHaveClass('h-5', 'w-5');
    expect(
      screen.queryByTestId(`shell-nav-side-toggle-${PANEL_IDS.BOTS}`)
    ).not.toBeInTheDocument();
  });

  it('places a sidebar panel via resolveShellNavDropTarget when dragged by its handle', () => {
    mocks.resolveShellNavDropTarget.mockReturnValue({
      side: 'left',
      zone: 'bottom',
      targetPanelId: PANEL_IDS.FILE_TREE,
      containerBox: { x: 0, y: 0, width: 260, height: 600 },
      ghostBox: { x: 0, y: 300, width: 260, height: 300 },
    });

    render(<ShellNavPanelDragHandle panelId={PANEL_IDS.BOTS} />);
    const dragHandle = screen.getByTestId(
      `shell-nav-drag-handle-${PANEL_IDS.BOTS}`
    );

    fireEvent.pointerDown(dragHandle, {
      button: 0,
      pointerId: 1,
      clientX: 40,
      clientY: 40,
    });
    fireEvent.pointerMove(window, {
      pointerId: 1,
      clientX: 40,
      clientY: 180,
    });
    fireEvent.pointerUp(window, {
      pointerId: 1,
      clientX: 40,
      clientY: 180,
    });

    expect(mocks.resolveShellNavDropTarget).toHaveBeenCalled();
    expect(mocks.placeLeftDockPanel).toHaveBeenCalledWith(
      PANEL_IDS.BOTS,
      'bottom',
      {
        side: 'left',
        targetPanelId: PANEL_IDS.FILE_TREE,
      }
    );
  });

  it('guards the layout row during drag and commits opposite-side drops even after swapping past a same-side sibling', () => {
    mocks.measureShellNavPanels.mockReturnValue([
      {
        panelId: PANEL_IDS.FILE_TREE,
        side: 'left',
        box: { x: 36, y: 44, width: 200, height: 600 },
      },
      {
        panelId: PANEL_IDS.SESSION_LIST,
        side: 'left',
        box: { x: 236, y: 44, width: 200, height: 600 },
      },
      {
        panelId: PANEL_IDS.GIT,
        side: 'right',
        box: { x: 1000, y: 44, width: 240, height: 600 },
      },
    ]);
    mocks.swapLeftDockPanels.mockReturnValue(true);
    mocks.resolveShellNavDropTarget.mockImplementation(
      (point: { x: number; y: number }) =>
        point.x >= 1000
          ? {
              side: 'right',
              zone: 'bottom',
              targetPanelId: PANEL_IDS.GIT,
              containerBox: { x: 1000, y: 44, width: 240, height: 600 },
              ghostBox: { x: 1000, y: 344, width: 240, height: 300 },
            }
          : null
    );

    render(
      <div className="workspace-layout-row">
        <ShellNavPanelDragHandle panelId={PANEL_IDS.FILE_TREE} />
      </div>
    );
    const layoutRow = document.querySelector(
      '.workspace-layout-row'
    ) as HTMLElement;
    const dragHandle = screen.getByTestId(
      `shell-nav-drag-handle-${PANEL_IDS.FILE_TREE}`
    );

    fireEvent.pointerDown(dragHandle, {
      button: 0,
      pointerId: 1,
      clientX: 180,
      clientY: 60,
    });
    // Cross the same-side sibling first (triggers live auto-swap).
    fireEvent.pointerMove(window, {
      pointerId: 1,
      clientX: 380,
      clientY: 60,
    });
    expect(layoutRow).toHaveAttribute('data-shell-nav-dragging', 'true');
    expect(mocks.swapLeftDockPanels).toHaveBeenCalledWith(
      PANEL_IDS.FILE_TREE,
      PANEL_IDS.SESSION_LIST
    );

    // Continue across the stage onto an existing right-side panel.
    fireEvent.pointerMove(window, {
      pointerId: 1,
      clientX: 1120,
      clientY: 500,
    });
    expect(mocks.swapLeftDockPanels).toHaveBeenCalledTimes(1);

    fireEvent.pointerUp(window, {
      pointerId: 1,
      clientX: 1120,
      clientY: 500,
    });

    expect(layoutRow).not.toHaveAttribute('data-shell-nav-dragging');
    expect(mocks.placeLeftDockPanel).toHaveBeenCalledWith(
      PANEL_IDS.FILE_TREE,
      'bottom',
      {
        side: 'right',
        targetPanelId: PANEL_IDS.GIT,
      }
    );
  });
});
