import { useSyncExternalStore } from 'react';
import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
import type { IDockviewPanelProps } from 'dockview-react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  getRightPanelHostConsumerCount,
  RightPanelSlotContext,
} from '@/contexts/RightPanelSlotContext';
import { SESSION_WORKSPACE_SWITCHED_DOM_EVENT } from '@/lib/sessionQueryCache';
import { useFileTreeStore } from '@/stores/useFileTreeStore';
import DockviewAIChatPanel, {
  type SessionTabPanelParams,
} from './DockviewAIChatPanel';
import { resetDockviewPanelKeepAliveStore } from './workspaceTabKeepAlive';

type MockProjectSession = {
  id: string;
  name: string | null;
  executor: string | null;
  taskId?: string | null;
};

const {
  projectState,
  kanbanSessionsStore,
  replaceRightSessionMock,
  setActiveWorktreeMock,
  openSessionTabMock,
  conversationRenderSpy,
  branchHeaderRenderSpy,
  getSessionByIdMock,
} = vi.hoisted(() => {
  let sessions: MockProjectSession[] = [];
  const listeners = new Set<() => void>();
  return {
    projectState: {
      projectId: 'project-1',
      project: { id: 'project-1', is_git: true },
    },
    kanbanSessionsStore: {
      getSessions: () => sessions,
      setSessions: (next: MockProjectSession[]) => {
        sessions = next;
        for (const listener of listeners) {
          listener();
        }
      },
      subscribe: (listener: () => void) => {
        listeners.add(listener);
        return () => listeners.delete(listener);
      },
    },
    replaceRightSessionMock: vi.fn(),
    setActiveWorktreeMock: vi.fn(),
    openSessionTabMock: vi.fn(),
    conversationRenderSpy: vi.fn(),
    branchHeaderRenderSpy: vi.fn(),
    getSessionByIdMock: vi.fn(),
  };
});

vi.mock('@/lib/api', () => ({
  sessionsApi: {
    getById: (...args: unknown[]) => getSessionByIdMock(...args),
  },
}));

vi.mock('@/contexts/ProjectContext', () => ({
  useOptionalProject: () => projectState,
}));

vi.mock('@/contexts/KanbanSessionContext', () => ({
  useOptionalKanbanSessionContext: () => ({
    replaceRightSession: replaceRightSessionMock,
  }),
  useOptionalKanbanSessionActions: () => ({
    replaceRightSession: replaceRightSessionMock,
  }),
}));

vi.mock('@/contexts/WorktreeContext', () => ({
  useOptionalWorktree: () => ({
    activeWorktreeId: 'workspace-initial',
    setActiveWorktree: setActiveWorktreeMock,
  }),
  useOptionalWorktreeActions: () => ({
    getActiveWorktreeId: () => 'workspace-initial',
    setActiveWorktree: setActiveWorktreeMock,
  }),
}));

vi.mock('@/contexts/PanelActionsContext', () => ({
  usePanelActionsContext: () => ({
    openSessionTab: openSessionTabMock,
  }),
}));

vi.mock('@/hooks/useKanbanProjectSessions', () => ({
  useKanbanProjectSessions: () => ({
    sessions: useSyncExternalStore(
      kanbanSessionsStore.subscribe,
      kanbanSessionsStore.getSessions
    ),
  }),
}));

vi.mock(
  '@/components/workspace-session-list/workspaceSessionListModel',
  () => ({
    sessionListTitle: (session: { name?: string | null; id: string }) =>
      session.name ?? session.id,
  })
);

vi.mock('@/components/kanban/session-hub/utils', () => ({
  sessionListAgentKey: (session: { executor?: string | null }) =>
    session.executor ?? null,
}));

vi.mock('@/components/layout/BranchInfoHeader', () => ({
  BranchInfoHeader: ({ workspaceId }: { workspaceId?: string }) => {
    branchHeaderRenderSpy(workspaceId);
    return (
      <div
        data-testid={`branch-header-${workspaceId ?? 'default'}`}
        data-workspace-id={workspaceId}
      />
    );
  },
}));

vi.mock('@/components/kanban/KanbanSessionConversationView', () => ({
  KanbanSessionConversationView: (props: {
    sessionId?: string;
    workspaceId: string;
    markViewed?: boolean;
  }) => {
    conversationRenderSpy(props);
    return (
      <div
        data-testid={`conversation-view-${props.sessionId ?? 'unbound'}`}
        data-mark-viewed={String(Boolean(props.markViewed))}
      />
    );
  },
}));

interface MockDockviewTabApi {
  api: IDockviewPanelProps<SessionTabPanelParams>['api'];
  setVisible: (visible: boolean) => void;
  setActive: (active: boolean) => void;
  setGroupActive: (groupActive: boolean) => void;
  setTitleSpy: ReturnType<typeof vi.fn>;
  updateParametersSpy: ReturnType<typeof vi.fn>;
  closeSpy: ReturnType<typeof vi.fn>;
}

function createPanelApi(
  id: string,
  options?: {
    isVisible?: boolean;
    isActive?: boolean;
    isGroupActive?: boolean;
    groupId?: string;
  }
): MockDockviewTabApi {
  let visible = options?.isVisible ?? true;
  let active = options?.isActive ?? visible;
  let groupActive = options?.isGroupActive;
  let title = '';
  let params: SessionTabPanelParams = {};
  const visibilityListeners = new Set<
    (event: { isVisible: boolean }) => void
  >();
  const activeListeners = new Set<(event: { isActive: boolean }) => void>();
  const activeGroupListeners = new Set<
    (event: { isActive: boolean }) => void
  >();
  const setTitleSpy = vi.fn((nextTitle: string) => {
    title = nextTitle;
  });
  const updateParametersSpy = vi.fn((nextParams: SessionTabPanelParams) => {
    params = { ...params, ...nextParams };
  });
  const closeSpy = vi.fn();

  const api = {
    id,
    get isVisible() {
      return visible;
    },
    get isActive() {
      return active;
    },
    get isGroupActive() {
      return groupActive;
    },
    get title() {
      return title;
    },
    group: { id: options?.groupId ?? 'right-group' },
    setTitle: setTitleSpy,
    close: closeSpy,
    getParameters: () => params,
    updateParameters: updateParametersSpy,
    onDidVisibilityChange: (
      listener: (event: { isVisible: boolean }) => void
    ) => {
      visibilityListeners.add(listener);
      return {
        dispose: () => {
          visibilityListeners.delete(listener);
        },
      };
    },
    onDidActiveChange: (listener: (event: { isActive: boolean }) => void) => {
      activeListeners.add(listener);
      return {
        dispose: () => {
          activeListeners.delete(listener);
        },
      };
    },
    onDidActiveGroupChange: (
      listener: (event: { isActive: boolean }) => void
    ) => {
      activeGroupListeners.add(listener);
      return {
        dispose: () => {
          activeGroupListeners.delete(listener);
        },
      };
    },
  } as unknown as IDockviewPanelProps<SessionTabPanelParams>['api'];

  return {
    api,
    setVisible(nextVisible: boolean) {
      visible = nextVisible;
      for (const listener of visibilityListeners) {
        listener({ isVisible: nextVisible });
      }
    },
    setActive(nextActive: boolean) {
      active = nextActive;
      for (const listener of activeListeners) {
        listener({ isActive: nextActive });
      }
    },
    setGroupActive(nextGroupActive: boolean) {
      groupActive = nextGroupActive;
      for (const listener of activeGroupListeners) {
        listener({ isActive: nextGroupActive });
      }
    },
    setTitleSpy,
    updateParametersSpy,
    closeSpy,
  };
}

function renderChatPanel(
  controller: MockDockviewTabApi,
  params: SessionTabPanelParams = {},
  slotValue?: { host: HTMLElement | null; placement: 'workspace' | 'kanban' }
) {
  const element = (
    <DockviewAIChatPanel
      api={controller.api}
      containerApi={
        {} as IDockviewPanelProps<SessionTabPanelParams>['containerApi']
      }
      params={params}
    />
  );

  if (!slotValue) {
    return render(element);
  }

  return render(
    <RightPanelSlotContext.Provider value={slotValue}>
      {element}
    </RightPanelSlotContext.Provider>
  );
}

describe('DockviewAIChatPanel', () => {
  beforeEach(() => {
    resetDockviewPanelKeepAliveStore();
    projectState.project = { id: 'project-1', is_git: true };
    kanbanSessionsStore.setSessions([]);
    replaceRightSessionMock.mockReset();
    setActiveWorktreeMock.mockReset();
    openSessionTabMock.mockReset();
    conversationRenderSpy.mockReset();
    branchHeaderRenderSpy.mockReset();
    getSessionByIdMock.mockReset();
    getSessionByIdMock.mockResolvedValue({
      id: 'session-1',
      executor: 'codex',
    });
  });

  afterEach(() => {
    cleanup();
    resetDockviewPanelKeepAliveStore();
  });

  it('retains the shared RightPanelSlotContext host only for unbound workspace ai-chat panels', () => {
    const host = document.createElement('div');
    host.setAttribute('data-testid', 'shared-session-host');

    const unboundController = createPanelApi('ai-chat');
    const unboundView = renderChatPanel(
      unboundController,
      {},
      { host, placement: 'workspace' }
    );

    expect(getRightPanelHostConsumerCount(host)).toBe(1);
    expect(screen.getByTestId('shared-session-host')).toBeInTheDocument();

    unboundView.unmount();
    expect(getRightPanelHostConsumerCount(host)).toBe(0);

    // Bound session tabs render their own WorkspaceSessionTabContent and NEVER attach `host`.
    const boundController = createPanelApi('ai-chat:session-1');
    const boundView = renderChatPanel(
      boundController,
      { sessionId: 'session-1', workspaceId: 'workspace-1' },
      { host, placement: 'workspace' }
    );

    expect(getRightPanelHostConsumerCount(host)).toBe(0);
    expect(host.isConnected).toBe(false);
    expect(
      screen.getByTestId('conversation-view-session-1')
    ).toBeInTheDocument();
    expect(
      boundView.container.querySelector('.workspace-right-panel')
    ).toHaveClass('relative');

    boundView.unmount();
  });

  it('keeps 5 recent hidden session tabs warm without BranchInfoHeader or markViewed, hibernates older tabs, and wakes immediately', () => {
    const tabs = Array.from({ length: 7 }, (_, index) => {
      const sessionId = `session-${index + 1}`;
      const workspaceId = `workspace-${index + 1}`;
      const controller = createPanelApi(`ai-chat:${sessionId}`, {
        isVisible: true,
        isActive: true,
      });
      return { sessionId, workspaceId, controller };
    });

    // Open tabs 1..7 sequentially so tabs 1..6 become hidden and tab 7 remains visible.
    const views = tabs.map((tab, index) => {
      if (index > 0) {
        act(() => {
          tabs[index - 1].controller.setActive(false);
          tabs[index - 1].controller.setVisible(false);
        });
      }
      return renderChatPanel(tab.controller, {
        sessionId: tab.sessionId,
        workspaceId: tab.workspaceId,
      });
    });

    // Active visible tab (session-7): BranchInfoHeader mounted + conversation mounted with markViewed=true.
    expect(screen.getByTestId('branch-header-workspace-7')).toBeInTheDocument();
    expect(screen.getByTestId('conversation-view-session-7')).toHaveAttribute(
      'data-mark-viewed',
      'true'
    );

    // Warm hidden tabs (session-2..session-6): conversation stays mounted with markViewed=false, BranchInfoHeader unmounted!
    for (let index = 2; index <= 6; index += 1) {
      expect(
        screen.queryByTestId(`branch-header-workspace-${index}`)
      ).not.toBeInTheDocument();
      expect(
        screen.getByTestId(`conversation-view-session-${index}`)
      ).toHaveAttribute('data-mark-viewed', 'false');
    }

    // 6th hidden tab (session-1): hibernated placeholder rendered, heavy conversation unmounted.
    expect(
      screen.queryByTestId('conversation-view-session-1')
    ).not.toBeInTheDocument();
    expect(
      views[0].container.querySelector('[data-testid="hibernated-session-tab"]')
    ).not.toBeNull();

    // Keep lightweight title/agent parameter sync active even while session-1 is hibernated!
    act(() => {
      kanbanSessionsStore.setSessions([
        {
          id: 'session-1',
          name: 'Renamed While Hibernated',
          executor: 'CLAUDE_CODE',
          taskId: 'task-1',
        },
      ]);
    });
    expect(tabs[0].controller.setTitleSpy).toHaveBeenCalledWith(
      'Renamed While Hibernated'
    );
    expect(tabs[0].controller.updateParametersSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        sessionId: 'session-1',
        workspaceId: 'workspace-1',
        agentId: 'CLAUDE_CODE',
      })
    );

    // Clicking hibernated session-1 wakes it immediately with BranchInfoHeader and markViewed=true,
    // and evicts session-2 (now the 6th hidden tab).
    act(() => {
      tabs[6].controller.setActive(false);
      tabs[6].controller.setVisible(false);
      tabs[0].controller.setVisible(true);
      tabs[0].controller.setActive(true);
    });

    expect(screen.getByTestId('branch-header-workspace-1')).toBeInTheDocument();
    expect(screen.getByTestId('conversation-view-session-1')).toHaveAttribute(
      'data-mark-viewed',
      'true'
    );
    expect(
      views[0].container.querySelector('[data-testid="hibernated-session-tab"]')
    ).toBeNull();
    expect(
      screen.queryByTestId('conversation-view-session-2')
    ).not.toBeInTheDocument();
  });

  it('keeps both side-by-side split-column visible tabs mounted without consuming warm hidden slots', () => {
    const splitLeft = createPanelApi('ai-chat:split-left', {
      isVisible: true,
      isActive: true,
      groupId: 'right-group-1',
    });
    const splitRight = createPanelApi('ai-chat:split-right', {
      isVisible: true,
      isActive: true,
      groupId: 'right-group-2',
    });

    renderChatPanel(splitLeft, {
      sessionId: 'split-left',
      workspaceId: 'workspace-left',
    });
    renderChatPanel(splitRight, {
      sessionId: 'split-right',
      workspaceId: 'workspace-right',
    });

    for (let index = 1; index <= 5; index += 1) {
      const hidden = createPanelApi(`ai-chat:warm-${index}`, {
        isVisible: false,
        isActive: false,
      });
      renderChatPanel(hidden, {
        sessionId: `warm-${index}`,
        workspaceId: `workspace-warm-${index}`,
      });
    }

    // Both visible split tabs AND all 5 warm hidden tabs stay mounted simultaneously (7 total).
    expect(screen.getByTestId('conversation-view-split-left')).toHaveAttribute(
      'data-mark-viewed',
      'true'
    );
    expect(screen.getByTestId('conversation-view-split-right')).toHaveAttribute(
      'data-mark-viewed',
      'true'
    );
    expect(
      screen.getByTestId('branch-header-workspace-left')
    ).toBeInTheDocument();
    expect(
      screen.getByTestId('branch-header-workspace-right')
    ).toBeInTheDocument();
    for (let index = 1; index <= 5; index += 1) {
      expect(
        screen.getByTestId(`conversation-view-warm-${index}`)
      ).toHaveAttribute('data-mark-viewed', 'false');
    }
  });

  it('pins actively running hidden session tabs so background streams are never evicted beyond 5 hidden tabs', () => {
    kanbanSessionsStore.setSessions([
      {
        id: 'streaming-session',
        isRunning: true,
        status: 'inprogress',
        pinnedAt: null,
        taskId: null,
      } as never,
    ]);

    const streamingTab = createPanelApi('ai-chat:streaming-session', {
      isVisible: false,
      isActive: false,
    });
    renderChatPanel(streamingTab, {
      sessionId: 'streaming-session',
      workspaceId: 'workspace-stream',
    });

    for (let index = 1; index <= 6; index += 1) {
      const idleHidden = createPanelApi(`ai-chat:idle-${index}`, {
        isVisible: false,
        isActive: false,
      });
      renderChatPanel(idleHidden, {
        sessionId: `idle-${index}`,
        workspaceId: `workspace-idle-${index}`,
      });
    }

    // Streaming tab remains mounted despite 6 newer hidden tabs; oldest idle tab hibernates.
    expect(
      screen.getByTestId('conversation-view-streaming-session')
    ).toBeInTheDocument();
    expect(
      screen.queryByTestId('conversation-view-idle-1')
    ).not.toBeInTheDocument();
  });

  it('follows live session workspace changes and updates panel parameters without reverting', () => {
    kanbanSessionsStore.setSessions([
      {
        id: 'session-switch',
        name: 'Switchable',
        executor: 'codex',
        taskId: 'task-root',
        workspace: { id: 'ws-root' },
      } as never,
    ]);

    const tab = createPanelApi('ai-chat:session-switch', {
      isVisible: true,
      isActive: true,
    });
    renderChatPanel(tab, {
      sessionId: 'session-switch',
      workspaceId: 'ws-root',
    });

    expect(screen.getByTestId('branch-header-ws-root')).toBeInTheDocument();
    setActiveWorktreeMock.mockClear();

    act(() => {
      kanbanSessionsStore.setSessions([
        {
          id: 'session-switch',
          name: 'Switchable',
          executor: 'codex',
          taskId: 'task-wt',
          workspace: { id: 'ws-wt' },
        } as never,
      ]);
    });

    expect(screen.getByTestId('branch-header-ws-wt')).toBeInTheDocument();
    expect(tab.updateParametersSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        sessionId: 'session-switch',
        workspaceId: 'ws-wt',
      })
    );
    expect(setActiveWorktreeMock).toHaveBeenCalledWith('ws-wt', 'task-wt');
    expect(replaceRightSessionMock).toHaveBeenLastCalledWith({
      sessionId: 'session-switch',
      workspaceId: 'ws-wt',
    });
  });

  it('enables markViewed only for the actively focused split group and switches when group focus changes', () => {
    const leftTab = createPanelApi('ai-chat:split-focus-left', {
      isVisible: true,
      isActive: true,
      isGroupActive: true,
      groupId: 'right-group-1',
    });
    const rightTab = createPanelApi('ai-chat:split-focus-right', {
      isVisible: true,
      isActive: true,
      isGroupActive: false,
      groupId: 'right-group-2',
    });

    renderChatPanel(leftTab, {
      sessionId: 'split-focus-left',
      workspaceId: 'workspace-left',
    });
    renderChatPanel(rightTab, {
      sessionId: 'split-focus-right',
      workspaceId: 'workspace-right',
    });

    expect(
      screen.getByTestId('conversation-view-split-focus-left')
    ).toHaveAttribute('data-mark-viewed', 'true');
    expect(
      screen.getByTestId('conversation-view-split-focus-right')
    ).toHaveAttribute('data-mark-viewed', 'false');

    act(() => {
      leftTab.setGroupActive(false);
      rightTab.setGroupActive(true);
    });

    expect(
      screen.getByTestId('conversation-view-split-focus-left')
    ).toHaveAttribute('data-mark-viewed', 'false');
    expect(
      screen.getByTestId('conversation-view-split-focus-right')
    ).toHaveAttribute('data-mark-viewed', 'true');
  });

  it('closes restored workflow run session tabs', async () => {
    getSessionByIdMock.mockResolvedValue({
      id: 'run-1',
      executor: 'workflow',
    });
    const tab = createPanelApi('ai-chat:run-1', {
      isVisible: true,
      isActive: true,
    });

    renderChatPanel(tab, {
      sessionId: 'run-1',
      workspaceId: 'workspace-1',
    });

    await waitFor(() => {
      expect(tab.closeSpy).toHaveBeenCalled();
    });
  });

  it('syncs active tab params, BranchInfoHeader, WorktreeContext, and FileTree on session-workspace-switched', () => {
    useFileTreeStore.setState({
      rootPath: '/repo/dimo',
      selectedFilePath: '/repo/dimo/README.md',
      diffFilePath: '/repo/dimo/README.md',
    });
    const tab = createPanelApi('ai-chat:sess-active-switch', {
      isVisible: true,
      isActive: true,
    });
    kanbanSessionsStore.setSessions([
      {
        id: 'sess-active-switch',
        name: 'Active Switch Session',
        executor: 'codex',
        taskId: 'task-root',
      },
    ]);

    renderChatPanel(tab, {
      sessionId: 'sess-active-switch',
      workspaceId: 'workspace-initial',
    });

    replaceRightSessionMock.mockClear();
    setActiveWorktreeMock.mockClear();
    tab.updateParametersSpy.mockClear();

    act(() => {
      window.dispatchEvent(
        new CustomEvent(SESSION_WORKSPACE_SWITCHED_DOM_EVENT, {
          detail: {
            session_id: 'sess-active-switch',
            project_id: 'project-1',
            from_workspace_id: 'workspace-initial',
            to_workspace_id: 'workspace-wt-2',
            task_id: 'task-wt-2',
            branch: 'feat/wt-2',
            use_worktree: true,
            working_dir: '/repo/.worktrees/feat-wt-2',
          },
        })
      );
    });

    expect(tab.updateParametersSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        sessionId: 'sess-active-switch',
        workspaceId: 'workspace-wt-2',
      })
    );
    expect(screen.getByTestId('branch-header-workspace-wt-2')).toHaveAttribute(
      'data-workspace-id',
      'workspace-wt-2'
    );
    expect(replaceRightSessionMock).toHaveBeenCalledWith({
      sessionId: 'sess-active-switch',
      workspaceId: 'workspace-wt-2',
    });
    expect(setActiveWorktreeMock).toHaveBeenCalledWith(
      'workspace-wt-2',
      'task-wt-2'
    );
    expect(useFileTreeStore.getState().rootPath).toBe(
      '/repo/.worktrees/feat-wt-2'
    );
    expect(useFileTreeStore.getState().selectedFilePath).toBeNull();
  });

  it('updates inactive background tab params without stealing active worktree or FileTree focus', () => {
    useFileTreeStore.setState({
      rootPath: '/repo/dimo',
      selectedFilePath: '/repo/dimo/README.md',
      diffFilePath: '/repo/dimo/README.md',
    });
    const tab = createPanelApi('ai-chat:sess-bg-switch', {
      isVisible: false,
      isActive: false,
    });
    kanbanSessionsStore.setSessions([
      {
        id: 'sess-bg-switch',
        name: 'Background Switch Session',
        executor: 'codex',
        taskId: 'task-root',
      },
    ]);

    renderChatPanel(tab, {
      sessionId: 'sess-bg-switch',
      workspaceId: 'workspace-initial',
    });

    replaceRightSessionMock.mockClear();
    setActiveWorktreeMock.mockClear();
    tab.updateParametersSpy.mockClear();

    act(() => {
      window.dispatchEvent(
        new CustomEvent(SESSION_WORKSPACE_SWITCHED_DOM_EVENT, {
          detail: {
            session_id: 'sess-bg-switch',
            project_id: 'project-1',
            from_workspace_id: 'workspace-initial',
            to_workspace_id: 'workspace-bg-wt',
            task_id: 'task-bg-wt',
            branch: 'feat/bg-wt',
            use_worktree: true,
            working_dir: '/repo/.worktrees/feat-bg-wt',
          },
        })
      );
    });

    expect(tab.updateParametersSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        sessionId: 'sess-bg-switch',
        workspaceId: 'workspace-bg-wt',
      })
    );
    expect(replaceRightSessionMock).not.toHaveBeenCalled();
    expect(setActiveWorktreeMock).not.toHaveBeenCalled();
    expect(useFileTreeStore.getState().rootPath).toBe('/repo/dimo');
    expect(useFileTreeStore.getState().selectedFilePath).toBe(
      '/repo/dimo/README.md'
    );
  });

  it('does not let an inactive split group hijack active worktree, rightSession, or FileTree, and syncs once that group becomes active', () => {
    useFileTreeStore.setState({
      rootPath: '/repo/left',
      selectedFilePath: '/repo/left/a.ts',
      diffFilePath: null,
    });
    const leftTab = createPanelApi('ai-chat:split-a', {
      isVisible: true,
      isActive: true,
      isGroupActive: true,
      groupId: 'right-group-1',
    });
    const rightTab = createPanelApi('ai-chat:split-b', {
      isVisible: true,
      isActive: true,
      isGroupActive: false,
      groupId: 'right-group-2',
    });
    kanbanSessionsStore.setSessions([
      {
        id: 'split-a',
        name: 'Split A',
        executor: 'codex',
        taskId: 'task-a',
        workspace: { id: 'ws-a' },
      } as never,
      {
        id: 'split-b',
        name: 'Split B',
        executor: 'codex',
        taskId: 'task-b',
        workspace: { id: 'ws-b' },
      } as never,
    ]);

    renderChatPanel(leftTab, {
      sessionId: 'split-a',
      workspaceId: 'ws-a',
    });
    renderChatPanel(rightTab, {
      sessionId: 'split-b',
      workspaceId: 'ws-b',
    });

    // Initial mount synced only the focused split group (split-a), not split-b.
    expect(replaceRightSessionMock).toHaveBeenLastCalledWith({
      sessionId: 'split-a',
      workspaceId: 'ws-a',
    });
    expect(setActiveWorktreeMock).toHaveBeenLastCalledWith('ws-a', 'task-a');

    replaceRightSessionMock.mockClear();
    setActiveWorktreeMock.mockClear();

    // Background split group B switches workspace: updates its own params/header
    // without stealing global rightSession, activeWorktree, or FileTree.
    act(() => {
      window.dispatchEvent(
        new CustomEvent(SESSION_WORKSPACE_SWITCHED_DOM_EVENT, {
          detail: {
            session_id: 'split-b',
            project_id: 'project-1',
            from_workspace_id: 'ws-b',
            to_workspace_id: 'ws-b-2',
            task_id: 'task-b-2',
            branch: 'feat/b2',
            use_worktree: true,
            working_dir: '/repo/.worktrees/b2',
          },
        })
      );
    });

    expect(rightTab.updateParametersSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        sessionId: 'split-b',
        workspaceId: 'ws-b-2',
      })
    );
    expect(replaceRightSessionMock).not.toHaveBeenCalled();
    expect(setActiveWorktreeMock).not.toHaveBeenCalled();
    expect(useFileTreeStore.getState().rootPath).toBe('/repo/left');

    // Focusing split group B immediately syncs split-b as the active session/worktree.
    act(() => {
      leftTab.setGroupActive(false);
      rightTab.setGroupActive(true);
    });

    expect(replaceRightSessionMock).toHaveBeenLastCalledWith({
      sessionId: 'split-b',
      workspaceId: 'ws-b-2',
    });
    expect(setActiveWorktreeMock).toHaveBeenLastCalledWith(
      'ws-b-2',
      'task-b-2'
    );
  });

  it('does not re-render sibling session tabs when an unrelated project session updates', () => {
    const tabA = createPanelApi('ai-chat:session-a', {
      isVisible: true,
      isActive: true,
      isGroupActive: true,
    });
    const tabB = createPanelApi('ai-chat:session-b', {
      isVisible: true,
      isActive: true,
      isGroupActive: false,
    });

    kanbanSessionsStore.setSessions([
      {
        id: 'session-a',
        name: 'Session A',
        executor: 'CLAUDE_CODE',
        taskId: 'task-a',
        workspace: { id: 'ws-a' },
      } as never,
      {
        id: 'session-b',
        name: 'Session B',
        executor: 'CODEX',
        taskId: 'task-b',
        workspace: { id: 'ws-b' },
      } as never,
    ]);

    renderChatPanel(tabA, { sessionId: 'session-a', workspaceId: 'ws-a' });
    renderChatPanel(tabB, { sessionId: 'session-b', workspaceId: 'ws-b' });

    conversationRenderSpy.mockClear();
    branchHeaderRenderSpy.mockClear();

    act(() => {
      kanbanSessionsStore.setSessions([
        {
          id: 'session-a',
          name: 'Session A Updated',
          executor: 'CLAUDE_CODE',
          taskId: 'task-a',
          workspace: { id: 'ws-a' },
        } as never,
        {
          id: 'session-b',
          name: 'Session B',
          executor: 'CODEX',
          taskId: 'task-b',
          workspace: { id: 'ws-b' },
        } as never,
      ]);
    });

    expect(tabA.setTitleSpy).toHaveBeenCalledWith('Session A Updated');
    expect(conversationRenderSpy).not.toHaveBeenCalled();
    expect(branchHeaderRenderSpy).not.toHaveBeenCalled();
  });
});
