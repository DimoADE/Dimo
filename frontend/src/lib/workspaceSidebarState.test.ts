import { useLayoutEffect } from 'react';
import { act, renderHook } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { useWorkspaceSidebarControllerState } from '@/components/layout/useWorkspaceSidebarControllerState';
import { Orientation, type SerializedDockview } from 'dockview-core';
import {
  DEFAULT_WORKSPACE_SIDEBAR_STATE,
  readWorkspaceSidebarState,
  writeWorkspaceSidebarState,
  extractSidebarLayout,
  removeSidebarPanels,
} from './workspaceSidebarState';

const layout: SerializedDockview = {
  grid: {
    orientation: Orientation.HORIZONTAL,
    width: 1000,
    height: 700,
    root: {
      type: 'branch',
      data: [
        {
          type: 'leaf',
          data: {
            id: 'group-left',
            views: ['file-tree'],
            activeView: 'file-tree',
          },
          size: 220,
        },
        {
          type: 'leaf',
          data: {
            id: 'group-editor-1',
            views: ['welcome'],
            activeView: 'welcome',
          },
          size: 780,
        },
      ],
    },
  },
  panels: {
    'file-tree': {
      id: 'file-tree',
      contentComponent: 'file-tree',
      title: 'Files',
    },
    welcome: { id: 'welcome', contentComponent: 'welcome', title: 'Welcome' },
  },
  activeGroup: 'group-editor-1',
};

describe('workspace sidebar layout state', () => {
  it('uses the destination sidebar before children initialize and ignores late updates', () => {
    const left = extractSidebarLayout(layout);
    writeWorkspaceSidebarState('left-project', {
      ...DEFAULT_WORKSPACE_SIDEBAR_STATE,
      layout: left,
    });
    writeWorkspaceSidebarState('right-project', {
      ...DEFAULT_WORKSPACE_SIDEBAR_STATE,
      side: 'right',
    });
    const seen: Array<[string, string, SerializedDockview | null]> = [];
    const options = {
      hasProject: true,
      isFileTreeVisible: true,
      serializedLayout: null,
      readyDockviewApi: null,
      setFileTreeVisible: vi.fn(),
      setSerializedLayout: vi.fn(),
      setSidebarDockviewApi: vi.fn(),
      setWorkspaceSidebarController: vi.fn(),
    };
    const { result, rerender, unmount } = renderHook(
      (projectKey: string) => {
        const sidebar = useWorkspaceSidebarControllerState({
          ...options,
          projectKey,
        });
        useLayoutEffect(() => {
          seen.push([
            projectKey,
            sidebar.workspaceSidebarStateRef.current.side,
            sidebar.sidebarInitialLayout,
          ]);
        }, [projectKey, sidebar]);
        return sidebar.handleSidebarLayoutChange;
      },
      { initialProps: 'left-project' }
    );
    const staleCallback = result.current;
    rerender('right-project');
    expect(seen[1]).toEqual(['right-project', 'right', null]);
    act(() => staleCallback(left));
    expect(readWorkspaceSidebarState('left-project').side).toBe('left');
    expect(readWorkspaceSidebarState('right-project').layout).toBeNull();
    expect(seen.at(-1)).toEqual(['right-project', 'right', null]);
    unmount();
  });

  it('keeps sidebar and workspace serialized layouts independent', () => {
    expect(extractSidebarLayout(layout)?.panels).toEqual({
      'file-tree': layout.panels['file-tree'],
    });
    expect(removeSidebarPanels(layout)?.panels).toEqual({
      welcome: layout.panels.welcome,
    });
    expect(removeSidebarPanels(layout)?.grid.root.type).toBe('branch');
    expect(extractSidebarLayout(layout)?.grid.root.type).toBe('branch');
  });
});
