import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router-dom';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { useWindowProjectsStore } from '@/stores/useWindowProjectsStore';
import {
  BackgroundProjectStatusStrip,
  selectBackgroundActiveProjects,
} from './BackgroundProjectStatusStrip';

const switchProject = vi.hoisted(() => vi.fn());
const backendCallMock = vi.hoisted(() => vi.fn());

vi.mock('@/lib/backendTransport', () => ({
  backendCall: backendCallMock,
}));

const mockProjectsState = vi.hoisted(() => ({
  activeProjectId: 'proj-current' as string | undefined,
  projects: [
    {
      id: 'proj-current',
      name: 'Current Workspace',
      root_path: 'C:\\Users\\dev\\acme\\current',
      is_git: true,
      is_home: false,
      parent_project_id: null,
    },
    {
      id: 'proj-idle',
      name: 'Idle Project',
      root_path: 'C:\\Users\\dev\\acme\\idle',
      is_git: true,
      is_home: false,
      parent_project_id: null,
    },
    {
      id: 'proj-done',
      name: 'Finished Service',
      root_path: 'C:\\Users\\dev\\acme\\finished-service',
      is_git: true,
      is_home: false,
      parent_project_id: null,
    },
    {
      id: 'proj-running',
      name: 'Dimo Core',
      root_path: 'C:\\Users\\dev\\dimo\\core',
      is_git: true,
      is_home: false,
      parent_project_id: null,
    },
    {
      id: 'proj-blocked',
      name: 'Payment API',
      root_path: 'C:\\Users\\dev\\acme\\payment-api',
      is_git: true,
      is_home: false,
      parent_project_id: null,
    },
    {
      id: 'proj-extra-1',
      name: 'Docs Portal',
      root_path: 'C:\\Users\\dev\\acme\\docs-portal',
      is_git: true,
      is_home: false,
      parent_project_id: null,
    },
    {
      id: 'proj-extra-2',
      name: 'Mobile App',
      root_path: 'C:\\Users\\dev\\acme\\mobile-app',
      is_git: true,
      is_home: false,
      parent_project_id: null,
    },
  ],
}));

vi.mock('@/contexts/ProjectContext', () => ({
  useOptionalProject: () => {
    const active = mockProjectsState.projects.find(
      (item) => item.id === mockProjectsState.activeProjectId
    );
    return {
      projectId: mockProjectsState.activeProjectId,
      project: active,
      isLoading: false,
      error: null,
      isError: false,
    };
  },
}));

vi.mock('@/hooks/useProjects', () => ({
  useProjects: () => ({
    projects: mockProjectsState.projects,
    projectsById: Object.fromEntries(
      mockProjectsState.projects.map((item) => [item.id, item])
    ),
    isLoading: false,
  }),
}));

vi.mock('@/hooks/useProjectSwitcher', () => ({
  useProjectSwitcher: () => switchProject,
}));

function renderStrip(initialEntry = '/local-projects/proj-current/sessions') {
  return render(
    <MemoryRouter initialEntries={[initialEntry]}>
      <BackgroundProjectStatusStrip />
    </MemoryRouter>
  );
}

describe('BackgroundProjectStatusStrip', () => {
  beforeEach(() => {
    switchProject.mockReset();
    backendCallMock.mockReset();
    backendCallMock.mockResolvedValue([]);
    mockProjectsState.activeProjectId = 'proj-current';
    useWindowProjectsStore.getState().resetProjectWindowState();
  });

  it('renders nothing when background projects are idle, transiently loading, or only the current project is running', () => {
    const store = useWindowProjectsStore.getState();

    // Active current project running should not appear in background strip
    store.setProjectSnapshot('proj-current', {
      isLoading: false,
      hasRunning: true,
      runningCount: 2,
      hasError: false,
      hasSessions: true,
      recentSessions: [],
    });

    // Transient initial query loading without running sessions should not flash a pill
    store.setProjectSnapshot('proj-idle', {
      isLoading: true,
      hasRunning: false,
      runningCount: 0,
      hasError: false,
      hasSessions: true,
      recentSessions: [],
    });

    // Already-read alert should not appear
    store.setProjectAlert({
      projectId: 'proj-done',
      workspaceId: 'ws-1',
      sessionId: 'sess-1',
      taskId: null,
      kind: 'success',
      unread: false,
      createdAt: '2026-04-18T10:00:00Z',
      title: 'Done',
      description: 'Finished',
    });

    const { container } = renderStrip();
    expect(container).toBeEmptyDOMElement();
  });

  it('orders pills by attention priority (error-unread -> running -> success-unread) and displays multi-session running counts', () => {
    const store = useWindowProjectsStore.getState();

    store.setProjectAlert({
      projectId: 'proj-done',
      workspaceId: 'ws-done',
      sessionId: 'sess-done',
      taskId: null,
      kind: 'success',
      unread: true,
      createdAt: '2026-04-18T10:00:00Z',
      title: '已完成',
      description: 'Auth refactor completed',
    });

    store.setProjectSnapshot('proj-running', {
      isLoading: false,
      hasRunning: true,
      runningCount: 3,
      hasError: false,
      hasSessions: true,
      recentSessions: [],
    });

    store.setProjectAlert({
      projectId: 'proj-blocked',
      workspaceId: 'ws-blocked',
      sessionId: 'sess-blocked',
      taskId: null,
      kind: 'error',
      unread: true,
      createdAt: '2026-04-18T10:01:00Z',
      title: '等待权限批准',
      description: 'Needs Bash approval',
    });

    renderStrip();

    const strip = screen.getByTestId('background-project-status-strip');
    const pills = strip.querySelectorAll(
      'button[data-testid^="background-project-pill-"]'
    );
    expect(
      Array.from(pills).map((node) => node.getAttribute('data-testid'))
    ).toEqual([
      'background-project-pill-proj-blocked',
      'background-project-pill-proj-running',
      'background-project-pill-proj-done',
    ]);

    expect(screen.getByTestId('background-project-dock')).toBeInTheDocument();
    expect(
      screen.getByTestId('background-project-spinner-proj-running')
    ).toBeInTheDocument();
    expect(
      screen.getByTestId('background-project-running-count-proj-running')
    ).toHaveTextContent('3');
    expect(
      screen.getByTestId('background-project-dot-proj-blocked')
    ).toHaveClass('text-destructive');
    expect(screen.getByTestId('background-project-dot-proj-done')).toHaveClass(
      'text-[var(--status-success-text)]'
    );
    expect(
      screen
        .getByTestId('background-project-pill-proj-done')
        .closest('.background-project-seg')
    ).toHaveClass('background-project-seg--done');
  });

  it('dismisses an unread completed project without switching when clicking its dismiss button', async () => {
    const user = userEvent.setup();
    const store = useWindowProjectsStore.getState();

    store.setProjectAlert({
      projectId: 'proj-done',
      workspaceId: 'ws-done',
      sessionId: 'sess-done',
      taskId: null,
      kind: 'success',
      unread: true,
      createdAt: '2026-04-18T10:00:00Z',
      title: '已完成',
      description: 'Finished all sessions',
    });

    renderStrip();

    const dismissBtn = screen.getByTestId(
      'background-project-dismiss-proj-done'
    );
    await user.click(dismissBtn);

    expect(switchProject).not.toHaveBeenCalled();
    expect(
      useWindowProjectsStore.getState().projectAlerts['proj-done']?.unread
    ).toBe(false);
    expect(
      screen.queryByTestId('background-project-pill-proj-done')
    ).toBeNull();
  });

  it('previews recent sessions and alert details on hover, and switches + clears unread state on click', async () => {
    const user = userEvent.setup();
    const store = useWindowProjectsStore.getState();

    store.setProjectSnapshot('proj-blocked', {
      isLoading: false,
      hasRunning: false,
      runningCount: 0,
      hasError: true,
      hasSessions: true,
      recentSessions: [
        {
          sessionId: 'sess-42',
          workspaceId: 'ws-42',
          taskId: 'task-42',
          title: 'Fix Stripe webhook signature verification',
          subtitle: 'feat/stripe-webhook',
          statusLabel: '执行中',
          visualState: 'error',
          updatedAt: '2026-04-18T10:05:00Z',
        },
      ],
    });

    store.setProjectAlert({
      projectId: 'proj-blocked',
      workspaceId: 'ws-42',
      sessionId: 'sess-42',
      taskId: 'task-42',
      kind: 'error',
      unread: true,
      createdAt: '2026-04-18T10:05:00Z',
      title: '等待权限批准',
      description: 'Allow cargo test in payment-api',
    });

    renderStrip();

    const pill = screen.getByTestId('background-project-pill-proj-blocked');
    fireEvent.mouseEnter(pill);

    const preview = screen.getByTestId(
      'background-project-preview-proj-blocked'
    );
    expect(preview).toHaveTextContent('~/acme/payment-api');
    expect(preview).toHaveTextContent('Allow cargo test in payment-api');
    expect(preview).toHaveTextContent('Fix Stripe webhook s...');
    expect(preview).toHaveTextContent('feat/stripe-webhook');

    await user.click(pill);

    expect(switchProject).toHaveBeenCalledWith('proj-blocked');
    expect(
      useWindowProjectsStore.getState().projectAlerts['proj-blocked']?.unread
    ).toBe(false);
    expect(
      useWindowProjectsStore.getState().consumeProjectFocus('proj-blocked')
    ).toMatchObject({
      workspaceId: 'ws-42',
      sessionId: 'sess-42',
    });
  });

  it('collapses more than 4 active background projects into a +N overflow popover and switches from it', async () => {
    const user = userEvent.setup();
    const store = useWindowProjectsStore.getState();

    for (const id of [
      'proj-blocked',
      'proj-running',
      'proj-done',
      'proj-extra-1',
      'proj-extra-2',
    ]) {
      store.setProjectSnapshot(id, {
        isLoading: false,
        hasRunning: true,
        runningCount: 1,
        hasError: false,
        hasSessions: true,
        recentSessions: [],
      });
    }

    renderStrip();

    expect(screen.getAllByTestId(/^background-project-pill-/)).toHaveLength(4);

    const overflowTrigger = screen.getByTestId(
      'background-project-overflow-trigger'
    );
    expect(overflowTrigger).toHaveTextContent('+1');

    await user.click(overflowTrigger);

    const overflowItem = await screen.findByTestId(
      'background-project-overflow-item-proj-extra-2'
    );
    expect(overflowItem).toHaveTextContent('Mobile App');

    await user.click(overflowItem);
    expect(switchProject).toHaveBeenCalledWith('proj-extra-2');
  });

  it('hides on /settings routes and excludes removed projects', () => {
    const store = useWindowProjectsStore.getState();
    store.setProjectSnapshot('proj-running', {
      isLoading: false,
      hasRunning: true,
      runningCount: 1,
      hasError: false,
      hasSessions: true,
      recentSessions: [],
    });

    const { container } = renderStrip('/settings/general');
    expect(container).toBeEmptyDOMElement();

    const items = selectBackgroundActiveProjects({
      projects: mockProjectsState.projects,
      currentProjectId: 'proj-current',
      openProjectIds: [],
      projectSnapshots: useWindowProjectsStore.getState().projectSnapshots,
      projectAlerts: {},
      removedProjectIds: { 'proj-running': true },
      resolveProjectName: (project) => project.name,
    });
    expect(items).toEqual([]);
  });

  it('lazy-fetches recent sessions on hover when aggregated summary snapshot has empty recentSessions', async () => {
    const store = useWindowProjectsStore.getState();
    store.setProjectSnapshot('proj-running', {
      isLoading: false,
      hasRunning: true,
      runningCount: 2,
      hasError: false,
      hasSessions: true,
      recentSessions: [],
    });

    backendCallMock.mockResolvedValueOnce([
      {
        id: 'conv-1',
        workspace_id: 'ws-1',
        task_id: null,
        title: 'Refactor auth middleware',
        title_locked: false,
        status: 'inprogress',
        agent_id: 'claude-code',
        provider_instance_id: null,
        model: 'claude-sonnet-4',
        external_session_id: null,
        message_count: BigInt(12),
        pinned_at: null,
        parent_session_id: null,
        parent_tool_use_id: null,
        delegation_call_id: null,
        created_at: '2026-04-18T10:00:00Z',
        updated_at: '2026-04-18T10:06:00Z',
      },
    ]);

    renderStrip();

    const pill = screen.getByTestId('background-project-pill-proj-running');
    fireEvent.mouseEnter(pill);

    await waitFor(() => {
      const preview = screen.getByTestId(
        'background-project-preview-proj-running'
      );
      expect(preview).toHaveTextContent('Refactor auth middle...');
      expect(preview).toHaveTextContent('claude-sonnet-4');
    });

    expect(backendCallMock).toHaveBeenCalledWith('conversation_list_recent', {
      projectId: 'proj-running',
      limit: 20,
    });
  });

  it('refreshes stale pre-existing recentSessions on first hover and prioritizes running and newest sessions over older pinned ones', async () => {
    const store = useWindowProjectsStore.getState();
    store.setProjectSnapshot('proj-running', {
      isLoading: false,
      hasRunning: true,
      runningCount: 1,
      hasError: false,
      hasSessions: true,
      recentSessions: [
        {
          sessionId: 'sess-ancient',
          workspaceId: 'ws-old',
          taskId: null,
          title: '你好',
          subtitle: 'Dimo · master · master',
          statusLabel: '已完成',
          visualState: 'success',
          updatedAt: '2025-01-01T00:00:00Z',
        },
      ],
    });

    backendCallMock.mockResolvedValueOnce([
      {
        id: 'conv-pinned-old',
        workspace_id: 'ws-1',
        task_id: null,
        title: 'Old pinned chat',
        title_locked: false,
        status: 'done',
        agent_id: 'claude-code',
        provider_instance_id: null,
        model: 'claude-sonnet-4',
        external_session_id: null,
        message_count: BigInt(4),
        pinned_at: '2026-04-01T00:00:00Z',
        parent_session_id: null,
        parent_tool_use_id: null,
        delegation_call_id: null,
        created_at: '2026-04-01T00:00:00Z',
        updated_at: '2026-04-16T08:00:00Z',
      },
      {
        id: 'conv-newer-done',
        workspace_id: 'ws-1',
        task_id: null,
        title: 'Newest finished task',
        title_locked: false,
        status: 'done',
        agent_id: 'codex',
        provider_instance_id: null,
        model: 'gpt-5',
        external_session_id: null,
        message_count: BigInt(8),
        pinned_at: null,
        parent_session_id: null,
        parent_tool_use_id: null,
        delegation_call_id: null,
        created_at: '2026-04-18T09:00:00Z',
        updated_at: '2026-04-18T10:05:00Z',
      },
      {
        id: 'conv-running',
        workspace_id: 'ws-1',
        task_id: null,
        title: 'Live running session',
        title_locked: false,
        status: 'inprogress',
        agent_id: 'claude-code',
        provider_instance_id: null,
        model: 'claude-opus-4',
        external_session_id: null,
        message_count: BigInt(2),
        pinned_at: null,
        parent_session_id: null,
        parent_tool_use_id: null,
        delegation_call_id: null,
        created_at: '2026-04-18T10:00:00Z',
        updated_at: '2026-04-18T10:04:00Z',
      },
    ]);

    renderStrip();

    const pill = screen.getByTestId('background-project-pill-proj-running');
    fireEvent.mouseEnter(pill);

    await waitFor(() => {
      const preview = screen.getByTestId(
        'background-project-preview-proj-running'
      );
      expect(preview).toHaveTextContent('Live running session');
      expect(preview).toHaveTextContent('Newest finished task');
      expect(preview).not.toHaveTextContent('你好');
    });

    const refreshed =
      useWindowProjectsStore.getState().projectSnapshots['proj-running']
        ?.recentSessions ?? [];
    expect(refreshed.map((session) => session.sessionId)).toEqual([
      'conv-running',
      'conv-newer-done',
      'conv-pinned-old',
    ]);
  });

  it('re-fetches immediately when project activity changes while deduplicating hovers within TTL for unchanged activity', async () => {
    const store = useWindowProjectsStore.getState();
    store.setProjectSnapshot('proj-running', {
      isLoading: false,
      hasRunning: true,
      runningCount: 1,
      hasError: false,
      hasSessions: true,
      recentSessions: [],
    });

    backendCallMock
      .mockResolvedValueOnce([
        {
          id: 'conv-first',
          workspace_id: 'ws-1',
          task_id: null,
          title: 'First live run',
          title_locked: false,
          status: 'inprogress',
          agent_id: 'claude-code',
          provider_instance_id: null,
          model: 'claude-sonnet-4',
          external_session_id: null,
          message_count: BigInt(1),
          pinned_at: null,
          parent_session_id: null,
          parent_tool_use_id: null,
          delegation_call_id: null,
          created_at: '2026-04-18T10:00:00Z',
          updated_at: '2026-04-18T10:01:00Z',
        },
      ])
      .mockResolvedValueOnce([
        {
          id: 'conv-second',
          workspace_id: 'ws-1',
          task_id: null,
          title: 'Second live run',
          title_locked: false,
          status: 'inprogress',
          agent_id: 'claude-code',
          provider_instance_id: null,
          model: 'claude-sonnet-4',
          external_session_id: null,
          message_count: BigInt(1),
          pinned_at: null,
          parent_session_id: null,
          parent_tool_use_id: null,
          delegation_call_id: null,
          created_at: '2026-04-18T10:02:00Z',
          updated_at: '2026-04-18T10:03:00Z',
        },
      ]);

    renderStrip();

    const pill = screen.getByTestId('background-project-pill-proj-running');
    fireEvent.mouseEnter(pill);

    await waitFor(() => {
      expect(
        screen.getByTestId('background-project-preview-proj-running')
      ).toHaveTextContent('First live run');
    });
    expect(backendCallMock).toHaveBeenCalledTimes(1);

    // Leaving and re-entering within TTL with unchanged activity should reuse cache.
    fireEvent.mouseLeave(pill);
    fireEvent.mouseEnter(pill);
    expect(backendCallMock).toHaveBeenCalledTimes(1);

    // Updating runningCount invalidates the hover cache immediately.
    act(() => {
      store.setProjectSnapshot('proj-running', {
        ...useWindowProjectsStore.getState().projectSnapshots['proj-running'],
        runningCount: 2,
      });
    });

    await waitFor(() => {
      expect(
        screen.getByTestId('background-project-preview-proj-running')
      ).toHaveTextContent('Second live run');
    });
    expect(backendCallMock).toHaveBeenCalledTimes(2);
  });

  it('does not lock out subsequent hovers when an earlier hover fetch was cancelled on mouse leave', async () => {
    const store = useWindowProjectsStore.getState();
    store.setProjectSnapshot('proj-running', {
      isLoading: false,
      hasRunning: true,
      runningCount: 1,
      hasError: false,
      hasSessions: true,
      recentSessions: [],
    });

    let resolveFirst: ((value: unknown) => void) | undefined;
    backendCallMock
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveFirst = resolve;
          })
      )
      .mockResolvedValueOnce([
        {
          id: 'conv-after-cancel',
          workspace_id: 'ws-1',
          task_id: null,
          title: 'Recovered recent session',
          title_locked: false,
          status: 'inprogress',
          agent_id: 'claude-code',
          provider_instance_id: null,
          model: 'claude-sonnet-4',
          external_session_id: null,
          message_count: BigInt(1),
          pinned_at: null,
          parent_session_id: null,
          parent_tool_use_id: null,
          delegation_call_id: null,
          created_at: '2026-04-18T10:05:00Z',
          updated_at: '2026-04-18T10:06:00Z',
        },
      ]);

    renderStrip();

    const pill = screen.getByTestId('background-project-pill-proj-running');
    fireEvent.mouseEnter(pill);
    fireEvent.mouseLeave(pill);

    // Late resolution of the cancelled first request must be ignored and must
    // not populate the TTL cache.
    await act(async () => {
      resolveFirst?.([]);
      await Promise.resolve();
    });

    fireEvent.mouseEnter(pill);
    await waitFor(() => {
      expect(
        screen.getByTestId('background-project-preview-proj-running')
      ).toHaveTextContent('Recovered recent ses...');
    });
    expect(backendCallMock).toHaveBeenCalledTimes(2);
  });
});
