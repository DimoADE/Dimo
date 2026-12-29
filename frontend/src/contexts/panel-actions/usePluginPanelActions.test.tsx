import { act, renderHook } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { DockviewApi } from 'dockview-core';

import {
  registerCanvasWorkspaceController,
  type CanvasWorkspaceController,
} from '@/components/kanban/canvas/canvasWorkspaceBridge';
import {
  requestBrowserTabOpen,
  setBrowserTabOpenHandler,
} from '@/features/host-browser/openBrowserTab';
import { getProjectScopeKey } from '@/lib/projectScope';
import { setWorkspaceStageStyle } from '@/lib/workspaceStageStyle';
import { useLayoutStore } from '@/stores/useLayoutStore';
import { usePluginPanelActions } from './usePluginPanelActions';

const backendListen = vi.hoisted(() => {
  const fn = vi.fn(
    async (_event: string, handler: (payload: unknown) => void) => {
      fn.handlers.push(handler);
      return () => {
        const index = fn.handlers.indexOf(handler);
        if (index !== -1) fn.handlers.splice(index, 1);
      };
    }
  ) as ReturnType<typeof vi.fn> & {
    handlers: Array<(payload: unknown) => void>;
  };
  fn.handlers = [];
  return fn;
});

const mockProjectContext = vi.hoisted(() => ({
  current: null as {
    projectId: string | undefined;
    project: { id: string; name: string } | undefined;
    projectsById: Record<string, { id: string; name: string }>;
    isLoading: boolean;
    error: Error | null;
    isError: boolean;
  } | null,
}));

vi.mock('@/contexts/ProjectContext', () => ({
  useOptionalProject: () => mockProjectContext.current,
}));

vi.mock('@/lib/backendTransport', () => ({
  backendListen,
  backendCall: vi.fn(),
}));

vi.mock('@/lib/transport', () => ({
  useBackendTransport: () => ({ environment: 'desktop' }),
}));

vi.mock('@/hooks/usePluginHostContributions', () => ({
  usePluginHostContributions: () => [],
  contributionMetadata: () => ({ icon: 'globe', multiInstance: true }),
}));

function makeDockviewApi() {
  const panels: Array<{ id: string; params?: Record<string, unknown> }> = [];
  const addPanel = vi.fn(
    (options: { id: string; params?: Record<string, unknown> }) => {
      const panel = {
        id: options.id,
        params: options.params ?? {},
        api: {
          setActive: vi.fn(),
          setTitle: vi.fn(),
          updateParameters: vi.fn(),
        },
        group: { api: { setVisible: vi.fn() } },
      };
      panels.push(panel);
      return panel;
    }
  );
  return {
    panels,
    getPanel: (id: string) => panels.find((panel) => panel.id === id),
    addPanel,
  } as unknown as DockviewApi;
}

describe('usePluginPanelActions project-scoped browser routing', () => {
  beforeEach(() => {
    backendListen.handlers = [];
    mockProjectContext.current = null;
    setBrowserTabOpenHandler(null);
    registerCanvasWorkspaceController(null);
    setWorkspaceStageStyle('tabs');
    useLayoutStore.setState({
      currentProjectKey: getProjectScopeKey('project-b'),
    });
  });

  it('queues Project A browser opens while user is on Project B and opens them in Project A in tabs mode', () => {
    const addPanelToActiveEditorGroup = vi.fn((options) => ({
      id: options.id,
      params: options.params,
      api: { setActive: vi.fn() },
    }));
    const apiRef = { current: makeDockviewApi() as DockviewApi | null };

    const { rerender } = renderHook(
      ({ epoch }) =>
        usePluginPanelActions({
          apiRef,
          dockviewEpoch: epoch,
          addPanelToActiveEditorGroup,
        } as unknown as Parameters<typeof usePluginPanelActions>[0]),
      { initialProps: { epoch: 1 } }
    );

    act(() => {
      requestBrowserTabOpen({
        url: 'https://github.com/DimoADE/Dimo',
        nativeTabId: 'tab-proj-a',
        projectId: 'project-a',
        conversationId: 'conv-a',
      });
    });

    // Must NOT open in Project B while Project B is focused.
    expect(addPanelToActiveEditorGroup).not.toHaveBeenCalled();

    // Simulate switching projects: Dockview unmounts (apiRef -> null), scope becomes Project A,
    // then Project A's Dockview mounts (dockviewEpoch increments).
    act(() => {
      apiRef.current = null;
      useLayoutStore.setState({
        currentProjectKey: getProjectScopeKey('project-a'),
      });
    });
    rerender({ epoch: 1 });
    expect(addPanelToActiveEditorGroup).not.toHaveBeenCalled();

    act(() => {
      apiRef.current = makeDockviewApi();
    });
    rerender({ epoch: 2 });

    expect(addPanelToActiveEditorGroup).toHaveBeenCalledTimes(1);
    expect(addPanelToActiveEditorGroup).toHaveBeenCalledWith(
      expect.objectContaining({
        component: 'plugin-panel',
        params: expect.objectContaining({
          requestedUrl: 'https://github.com/DimoADE/Dimo',
          nativeTabId: 'tab-proj-a',
        }),
      })
    );
  });

  it('queues Project A browser opens in canvas mode, attaches parentNodeId, and skips closed tabs', () => {
    setWorkspaceStageStyle('canvas');
    const openInProjectB = vi.fn();
    const openInProjectA = vi.fn();

    const canvasB: CanvasWorkspaceController = {
      projectId: 'project-b',
      openOrFocusPanel: openInProjectB,
      openOrFocusSession: vi.fn(() => ''),
      dropSessionAt: vi.fn(),
      dropPanelAt: vi.fn(() => ''),
      closeNode: vi.fn(),
      closeOtherNodes: vi.fn(),
      closeAllNodes: vi.fn(),
      duplicateNode: vi.fn(() => null),
      findSessionNodeId: () => null,
      hasNativeBrowserTab: () => false,
    };
    const canvasA: CanvasWorkspaceController = {
      projectId: 'project-a',
      openOrFocusPanel: openInProjectA,
      openOrFocusSession: vi.fn(() => ''),
      dropSessionAt: vi.fn(),
      dropPanelAt: vi.fn(() => ''),
      closeNode: vi.fn(),
      closeOtherNodes: vi.fn(),
      closeAllNodes: vi.fn(),
      duplicateNode: vi.fn(() => null),
      findSessionNodeId: (sessionId) =>
        sessionId === 'conv-a' ? 'session-node-a' : null,
      hasNativeBrowserTab: () => false,
    };
    registerCanvasWorkspaceController(canvasB);

    const apiRef = { current: null as DockviewApi | null };
    renderHook(() =>
      usePluginPanelActions({
        apiRef,
        dockviewEpoch: 0,
        addPanelToActiveEditorGroup: vi.fn(),
      } as unknown as Parameters<typeof usePluginPanelActions>[0])
    );

    act(() => {
      requestBrowserTabOpen({
        url: 'https://example.com/live',
        nativeTabId: 'tab-live',
        projectId: 'project-a',
        conversationId: 'conv-a',
      });
      requestBrowserTabOpen({
        url: 'https://example.com/closed',
        nativeTabId: 'tab-closed',
        projectId: 'project-a',
        conversationId: 'conv-a',
      });
    });

    expect(openInProjectB).not.toHaveBeenCalled();
    expect(openInProjectA).not.toHaveBeenCalled();

    // Closing tab-closed before visiting Project A prunes it from Project A's pending queue.
    act(() => {
      for (const handler of backendListen.handlers) {
        handler({ kind: 'tab.closed', tabId: 'tab-closed' });
      }
    });

    // Switch to Project A and register Project A's canvas controller.
    act(() => {
      useLayoutStore.setState({
        currentProjectKey: getProjectScopeKey('project-a'),
      });
      registerCanvasWorkspaceController(canvasA);
    });

    expect(openInProjectB).not.toHaveBeenCalled();
    expect(openInProjectA).toHaveBeenCalledTimes(1);
    expect(openInProjectA).toHaveBeenCalledWith(
      expect.objectContaining({
        component: 'plugin-panel',
        parentNodeId: 'session-node-a',
        params: expect.objectContaining({
          requestedUrl: 'https://example.com/live',
          nativeTabId: 'tab-live',
        }),
      })
    );
  });

  it('opens unscoped bot browser tabs immediately in the active workspace', () => {
    const addPanelToActiveEditorGroup = vi.fn((options) => ({
      id: options.id,
      params: options.params,
      api: { setActive: vi.fn() },
    }));
    const apiRef = { current: makeDockviewApi() as DockviewApi | null };

    renderHook(() =>
      usePluginPanelActions({
        apiRef,
        dockviewEpoch: 1,
        addPanelToActiveEditorGroup,
      } as unknown as Parameters<typeof usePluginPanelActions>[0])
    );

    act(() => {
      requestBrowserTabOpen({
        url: 'https://mp.weixin.qq.com/',
        nativeTabId: 'tab-bot-unscoped',
        conversationId: 'bot-conv-1',
      });
    });

    expect(addPanelToActiveEditorGroup).toHaveBeenCalledTimes(1);
    expect(addPanelToActiveEditorGroup).toHaveBeenCalledWith(
      expect.objectContaining({
        component: 'plugin-panel',
        params: expect.objectContaining({
          requestedUrl: 'https://mp.weixin.qq.com/',
          nativeTabId: 'tab-bot-unscoped',
        }),
      })
    );
  });

  it('falls back to the active workspace when projectId refers to a hidden or non-visible project', () => {
    mockProjectContext.current = {
      projectId: 'project-b',
      project: { id: 'project-b', name: 'Project B' },
      projectsById: {
        'project-a': { id: 'project-a', name: 'Project A' },
        'project-b': { id: 'project-b', name: 'Project B' },
      },
      isLoading: false,
      error: null,
      isError: false,
    };
    const addPanelToActiveEditorGroup = vi.fn((options) => ({
      id: options.id,
      params: options.params,
      api: { setActive: vi.fn() },
    }));
    const apiRef = { current: makeDockviewApi() as DockviewApi | null };

    renderHook(() =>
      usePluginPanelActions({
        apiRef,
        dockviewEpoch: 1,
        addPanelToActiveEditorGroup,
      } as unknown as Parameters<typeof usePluginPanelActions>[0])
    );

    act(() => {
      requestBrowserTabOpen({
        url: 'https://mp.weixin.qq.com/',
        nativeTabId: 'tab-hidden-bot-home',
        projectId: 'hidden-bot-home-project',
        conversationId: 'bot-conv-1',
      });
    });

    expect(addPanelToActiveEditorGroup).toHaveBeenCalledTimes(1);
    expect(addPanelToActiveEditorGroup).toHaveBeenCalledWith(
      expect.objectContaining({
        component: 'plugin-panel',
        params: expect.objectContaining({
          requestedUrl: 'https://mp.weixin.qq.com/',
          nativeTabId: 'tab-hidden-bot-home',
        }),
      })
    );
  });
});
