import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from '@testing-library/react';
import {
  forwardRef,
  StrictMode,
  useImperativeHandle,
  useState,
  type ReactNode,
} from 'react';
import { MemoryRouter } from 'react-router-dom';
import { describe, expect, it, vi } from 'vitest';
import type { Session, Workspace } from 'shared/types';
import { useImagePreviewPresentation } from '@/contexts/ImagePreviewPresentationContext';
import {
  KanbanSessionConversationPlacementProvider,
  KanbanSessionConversationView,
  MAX_INACTIVE_HIDDEN_PORTALS,
  shouldActivateConversationSlot,
} from './KanbanSessionConversationView';

const {
  attemptsGetMock,
  sessionsGetByIdMock,
  sessionsMarkViewedMock,
  useWorkspaceSessionsMock,
  virtualizedListScrollToBottomMock,
  virtualizedListAtBottomHandlers,
  virtualizedListRenderCounts,
  virtualizedListRenderLogsPanel,
} = vi.hoisted(() => ({
  attemptsGetMock: vi.fn(() => new Promise<Workspace>(() => {})),
  sessionsGetByIdMock: vi.fn(() => new Promise<Session>(() => {})),
  sessionsMarkViewedMock: vi.fn().mockResolvedValue({}),
  virtualizedListScrollToBottomMock: vi.fn(),
  virtualizedListAtBottomHandlers: {
    latest: null as ((atBottom: boolean) => void) | null,
  },
  virtualizedListRenderCounts: new Map<string, number>(),
  virtualizedListRenderLogsPanel: { enabled: false },
  useWorkspaceSessionsMock: vi.fn(() => ({
    sessions: [] as Array<Record<string, unknown>>,
    selectedSession: undefined as Session | undefined,
    selectedSessionId: undefined as string | undefined,
    selectSession: vi.fn(),
    selectLatestSession: vi.fn(),
    isLoading: false,
    isNewSessionMode: false,
    isPendingNewSessionMode: false,
    requestNewSession: vi.fn(),
    confirmNewSession: vi.fn(),
    cancelNewSession: vi.fn(),
    startNewSession: vi.fn(),
  })),
}));

vi.mock('@/contexts/ProjectContext', () => ({
  useProject: () => ({ projectId: 'project-1' }),
}));

vi.mock('@/hooks/useWorkspaceSessions', () => ({
  useWorkspaceSessions: useWorkspaceSessionsMock,
  resolveActiveSession: (
    session: Session | undefined,
    sessionState: {
      isNewSessionMode?: boolean;
      selectedSession?: Session | undefined;
      selectedSessionId?: string | undefined;
    }
  ) => {
    if (sessionState.isNewSessionMode) {
      return undefined;
    }

    if (!sessionState.selectedSessionId) {
      return session;
    }

    if (sessionState.selectedSession?.id === sessionState.selectedSessionId) {
      return sessionState.selectedSession;
    }

    if (session?.id === sessionState.selectedSessionId) {
      return session;
    }

    return session;
  },
}));

vi.mock('@/components/logs/VirtualizedList', () => ({
  default: forwardRef(function VirtualizedListMock(
    {
      attempt,
      widthMode,
      onAtBottomChange,
    }: {
      attempt: { id: string; session?: { id?: string } | undefined };
      widthMode?: 'bounded' | 'workspace';
      onAtBottomChange?: (atBottom: boolean) => void;
    },
    ref
  ) {
    virtualizedListAtBottomHandlers.latest = onAtBottomChange ?? null;
    const renderKey = `${attempt.id}:${attempt.session?.id ?? 'none'}`;
    virtualizedListRenderCounts.set(
      renderKey,
      (virtualizedListRenderCounts.get(renderKey) ?? 0) + 1
    );
    useImperativeHandle(
      ref,
      () => ({
        scrollToBottom: (behavior?: ScrollBehavior) => {
          virtualizedListScrollToBottomMock(behavior);
        },
        scrollToIndex: vi.fn(),
        scrollToPreviousUserMessage: vi.fn(),
        scrollToNextUserMessage: vi.fn(),
        scrollToGoal: vi.fn(),
      }),
      []
    );
    const imagePreviewPresentation = useImagePreviewPresentation();
    return (
      <div
        data-testid="virtualized-list"
        data-image-preview-presentation={imagePreviewPresentation}
        data-width-mode={widthMode ?? 'bounded'}
      >
        {attempt.id}:{attempt.session?.id ?? 'none'}
        {virtualizedListRenderLogsPanel.enabled ? (
          <div
            data-panel="conversation-logs"
            ref={(el) => {
              if (!el) return;
              Object.defineProperty(el, 'clientHeight', {
                configurable: true,
                get: () => 400,
              });
              Object.defineProperty(el, 'scrollHeight', {
                configurable: true,
                get: () => 2400,
              });
            }}
          />
        ) : null}
      </div>
    );
  }),
}));

vi.mock('@/components/tasks/TaskFollowUpSection', () => ({
  TaskFollowUpSection: ({
    widthMode,
  }: {
    widthMode?: 'bounded' | 'workspace';
  }) => (
    <div
      data-testid="follow-up-section"
      data-width-mode={widthMode ?? 'bounded'}
    />
  ),
}));

vi.mock('@/contexts/EntriesContext', () => ({
  EntriesProvider: ({
    children,
    runtimeKey,
  }: {
    children: ReactNode;
    runtimeKey?: string;
  }) => (
    <div data-testid="entries-provider" data-runtime-key={runtimeKey}>
      {children}
    </div>
  ),
}));

vi.mock('@/contexts/ExecutionProcessesContext', () => ({
  ExecutionProcessesProvider: ({ children }: { children: ReactNode }) =>
    children,
}));

vi.mock('@/contexts/RetryUiContext', () => ({
  RetryUiProvider: ({ children }: { children: ReactNode }) => children,
}));

vi.mock('@/lib/api', () => ({
  attemptsApi: {
    get: attemptsGetMock,
  },
  sessionsApi: {
    getById: sessionsGetByIdMock,
    markViewed: sessionsMarkViewedMock,
  },
}));

function createWorkspace(id: string): Workspace {
  return {
    id,
    project_id: 'project-1',
    task_id: 'task-1',
    parent_workspace_id: null,
    container_ref: null,
    branch: 'feature/test',
    use_worktree: true,
    agent_working_dir: null,
    setup_completed_at: null,
    created_at: '2026-03-24T00:00:00.000Z',
    updated_at: '2026-03-24T00:00:00.000Z',
    archived: false,
    pinned: false,
    name: 'Workspace One',
  };
}

function createSession(id: string, workspaceId: string): Session {
  return {
    id,
    workspace_id: workspaceId,
    task_id: 'task-1',
    name: 'Session One',
    initial_prompt: null,
    status: 'todo',
    executor: null,
    external_session_id: null,
    agent_id: null,
    provider_instance_id: null,
    parent_session_id: null,
    parent_tool_use_id: null,
    delegation_call_id: null,
    created_at: '2026-03-24T00:00:00.000Z',
    updated_at: '2026-03-24T00:00:00.000Z',
  };
}

describe('shouldActivateConversationSlot', () => {
  function visibleElement() {
    const element = document.createElement('div');
    document.body.appendChild(element);
    return element;
  }

  function hiddenElement() {
    const element = document.createElement('div');
    element.style.display = 'none';
    document.body.appendChild(element);
    return element;
  }

  it('lets a visible slot take over when the active slot is hidden', () => {
    const target = visibleElement();
    const activeTarget = hiddenElement();
    expect(
      shouldActivateConversationSlot({
        activeSlotId: 'hidden',
        slotId: 'visible',
        isNewSlot: false,
        target,
        activeTarget,
      })
    ).toBe(true);
  });

  it('does not steal from another visible slot unless this slot is new', () => {
    const target = visibleElement();
    const activeTarget = visibleElement();
    expect(
      shouldActivateConversationSlot({
        activeSlotId: 'canvas',
        slotId: 'execution',
        isNewSlot: false,
        target,
        activeTarget,
      })
    ).toBe(false);
  });

  it('attaches a new placement record even when the slot is temporarily hidden', () => {
    const target = hiddenElement();
    expect(
      shouldActivateConversationSlot({
        activeSlotId: null,
        slotId: 'execution',
        isNewSlot: true,
        target,
        activeTarget: null,
      })
    ).toBe(true);
  });

  it('does not let a newly mounted slot inside a visibility:hidden, aria-hidden, or inert container steal from a visible canvas slot', () => {
    const canvasSlot = visibleElement();

    const style = document.createElement('style');
    style.textContent = '.canvas-hidden-underlay { visibility: hidden; }';
    document.head.appendChild(style);
    const hiddenUnderlay = document.createElement('div');
    hiddenUnderlay.className = 'canvas-hidden-underlay';
    const underlaySlot = document.createElement('div');
    hiddenUnderlay.appendChild(underlaySlot);
    document.body.appendChild(hiddenUnderlay);

    const ariaHiddenParent = document.createElement('div');
    ariaHiddenParent.setAttribute('aria-hidden', 'true');
    const ariaHiddenSlot = document.createElement('div');
    ariaHiddenParent.appendChild(ariaHiddenSlot);
    document.body.appendChild(ariaHiddenParent);

    const inertParent = document.createElement('div');
    inertParent.setAttribute('inert', '');
    const inertSlot = document.createElement('div');
    inertParent.appendChild(inertSlot);
    document.body.appendChild(inertParent);

    try {
      expect(
        shouldActivateConversationSlot({
          activeSlotId: 'canvas-node',
          slotId: 'right-panel-new',
          isNewSlot: true,
          target: underlaySlot,
          activeTarget: canvasSlot,
        })
      ).toBe(false);

      expect(
        shouldActivateConversationSlot({
          activeSlotId: 'canvas-node',
          slotId: 'aria-hidden-new',
          isNewSlot: true,
          target: ariaHiddenSlot,
          activeTarget: canvasSlot,
        })
      ).toBe(false);

      expect(
        shouldActivateConversationSlot({
          activeSlotId: 'canvas-node',
          slotId: 'inert-new',
          isNewSlot: true,
          target: inertSlot,
          activeTarget: canvasSlot,
        })
      ).toBe(false);
    } finally {
      style.remove();
      hiddenUnderlay.remove();
      ariaHiddenParent.remove();
      inertParent.remove();
      canvasSlot.remove();
    }
  });
});

describe('KanbanSessionConversationView', () => {
  it('carries workspace image-preview presentation and widthMode through the placement surface to both list and composer', () => {
    const workspace = createWorkspace('workspace-preview');
    const session = createSession('session-preview', workspace.id);
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    queryClient.setQueryData(['taskAttempt', workspace.id], workspace);
    queryClient.setQueryData(['session', session.id], session);

    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <KanbanSessionConversationPlacementProvider>
            <KanbanSessionConversationView
              workspaceId={workspace.id}
              sessionId={session.id}
              interactive
              imagePreviewPresentation="workspace-tab"
              conversationWidthMode="workspace"
            />
          </KanbanSessionConversationPlacementProvider>
        </QueryClientProvider>
      </MemoryRouter>
    );

    expect(screen.getByTestId('virtualized-list')).toHaveAttribute(
      'data-image-preview-presentation',
      'workspace-tab'
    );
    expect(screen.getByTestId('virtualized-list')).toHaveAttribute(
      'data-width-mode',
      'workspace'
    );
    expect(screen.getByTestId('follow-up-section')).toHaveAttribute(
      'data-width-mode',
      'workspace'
    );
  });

  it('requests the create-session form when a workspace has no existing sessions', () => {
    const startNewSession = vi.fn();
    const onCreateSessionRequested = vi.fn();
    useWorkspaceSessionsMock.mockReturnValue({
      sessions: [],
      selectedSession: undefined,
      selectedSessionId: undefined,
      selectSession: vi.fn(),
      selectLatestSession: vi.fn(),
      isLoading: false,
      isNewSessionMode: false,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession,
    });

    const queryClient = new QueryClient({
      defaultOptions: {
        queries: {
          retry: false,
        },
      },
    });
    queryClient.setQueryData(['taskAttempt', 'workspace-empty'], {
      ...createWorkspace('workspace-empty'),
      task_id: null,
    });

    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <KanbanSessionConversationView
            workspaceId="workspace-empty"
            interactive={true}
            showSessionSelector={true}
            onCreateSessionRequested={onCreateSessionRequested}
          />
        </QueryClientProvider>
      </MemoryRouter>
    );

    expect(onCreateSessionRequested).toHaveBeenCalledTimes(1);
    expect(startNewSession).not.toHaveBeenCalled();
    expect(screen.queryByTestId('virtualized-list')).not.toBeInTheDocument();
    expect(screen.queryByTestId('follow-up-section')).not.toBeInTheDocument();
  });

  it('does not request the create-session form while workspace sessions are still loading', () => {
    const onCreateSessionRequested = vi.fn();
    useWorkspaceSessionsMock.mockReturnValue({
      sessions: [],
      selectedSession: undefined,
      selectedSessionId: undefined,
      selectSession: vi.fn(),
      selectLatestSession: vi.fn(),
      isLoading: true,
      isNewSessionMode: false,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession: vi.fn(),
    });

    const queryClient = new QueryClient({
      defaultOptions: {
        queries: {
          retry: false,
        },
      },
    });
    queryClient.setQueryData(
      ['taskAttempt', 'workspace-loading'],
      createWorkspace('workspace-loading')
    );

    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <KanbanSessionConversationView
            workspaceId="workspace-loading"
            interactive={true}
            showSessionSelector={true}
            onCreateSessionRequested={onCreateSessionRequested}
          />
        </QueryClientProvider>
      </MemoryRouter>
    );

    expect(onCreateSessionRequested).not.toHaveBeenCalled();
  });

  it('routes new-session URL requests through the overlay callback', async () => {
    const startNewSession = vi.fn();
    const onCreateSessionRequested = vi.fn();
    const workspace = createWorkspace('workspace-empty');
    const session = createSession('session-existing', workspace.id);
    useWorkspaceSessionsMock.mockReturnValue({
      sessions: [session],
      selectedSession: undefined,
      selectedSessionId: undefined,
      selectSession: vi.fn(),
      selectLatestSession: vi.fn(),
      isLoading: false,
      isNewSessionMode: false,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession,
    });

    const queryClient = new QueryClient({
      defaultOptions: {
        queries: {
          retry: false,
        },
      },
    });
    queryClient.setQueryData(['taskAttempt', workspace.id], workspace);

    render(
      <MemoryRouter initialEntries={[`/?newSession=1`]}>
        <QueryClientProvider client={queryClient}>
          <KanbanSessionConversationView
            workspaceId={workspace.id}
            interactive={true}
            showSessionSelector={true}
            onCreateSessionRequested={onCreateSessionRequested}
          />
        </QueryClientProvider>
      </MemoryRouter>
    );

    expect(onCreateSessionRequested).toHaveBeenCalledTimes(1);
    expect(startNewSession).not.toHaveBeenCalled();
  });

  it('handles a parent update triggered by a new-session URL request once', () => {
    const workspace = createWorkspace('workspace-empty');
    const session = createSession('session-existing', workspace.id);
    useWorkspaceSessionsMock.mockReturnValue({
      sessions: [session],
      selectedSession: undefined,
      selectedSessionId: undefined,
      selectSession: vi.fn(),
      selectLatestSession: vi.fn(),
      isLoading: false,
      isNewSessionMode: false,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession: vi.fn(),
    });

    const queryClient = new QueryClient({
      defaultOptions: {
        queries: {
          retry: false,
        },
      },
    });
    queryClient.setQueryData(['taskAttempt', workspace.id], workspace);

    function ParentThatRerendersOnRequest() {
      const [requestCount, setRequestCount] = useState(0);

      return (
        <div data-testid="request-count" data-count={requestCount}>
          <KanbanSessionConversationView
            workspaceId={workspace.id}
            interactive={true}
            showSessionSelector={true}
            onCreateSessionRequested={() => {
              setRequestCount((count) => count + 1);
            }}
          />
        </div>
      );
    }

    render(
      <MemoryRouter initialEntries={[`/?newSession=1`]}>
        <QueryClientProvider client={queryClient}>
          <KanbanSessionConversationPlacementProvider>
            <ParentThatRerendersOnRequest />
          </KanbanSessionConversationPlacementProvider>
        </QueryClientProvider>
      </MemoryRouter>
    );

    expect(screen.getByTestId('request-count')).toHaveAttribute(
      'data-count',
      '1'
    );
  });

  it('does not intercept global newSession=1 URL requests when embedded in a session tab', () => {
    const workspace = createWorkspace('workspace-embedded');
    const session = createSession('session-embedded', workspace.id);
    const onCreateSessionRequested = vi.fn();
    useWorkspaceSessionsMock.mockReturnValue({
      sessions: [session],
      selectedSession: session,
      selectedSessionId: session.id,
      selectSession: vi.fn(),
      selectLatestSession: vi.fn(),
      isLoading: false,
      isNewSessionMode: false,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession: vi.fn(),
    });

    const queryClient = new QueryClient({
      defaultOptions: {
        queries: {
          retry: false,
        },
      },
    });
    queryClient.setQueryData(['taskAttempt', workspace.id], workspace);

    render(
      <MemoryRouter initialEntries={[`/?newSession=1`]}>
        <QueryClientProvider client={queryClient}>
          <KanbanSessionConversationView
            workspaceId={workspace.id}
            sessionId={session.id}
            embedded={true}
            interactive={true}
            showSessionSelector={false}
            onCreateSessionRequested={onCreateSessionRequested}
          />
        </QueryClientProvider>
      </MemoryRouter>
    );

    expect(onCreateSessionRequested).not.toHaveBeenCalled();
  });

  it('does not loop when an interactive session moves from workspace to kanban placement', () => {
    const workspace = createWorkspace('workspace-transition');
    const session = createSession('session-transition', workspace.id);
    const onCreateSessionRequested = vi.fn();
    useWorkspaceSessionsMock.mockImplementation(() => ({
      sessions: [session],
      selectedSession: session,
      selectedSessionId: session.id,
      selectSession: vi.fn(),
      selectLatestSession: vi.fn(),
      isLoading: false,
      isNewSessionMode: false,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession: vi.fn(),
    }));

    const queryClient = new QueryClient({
      defaultOptions: {
        queries: {
          retry: false,
        },
      },
    });
    queryClient.setQueryData(['taskAttempt', workspace.id], workspace);
    queryClient.setQueryData(['session', session.id], session);

    function PlacementHarness({
      placement,
    }: {
      placement: 'workspace' | 'kanban';
    }) {
      return (
        <MemoryRouter>
          <QueryClientProvider client={queryClient}>
            <KanbanSessionConversationPlacementProvider>
              {placement === 'workspace' ? (
                <KanbanSessionConversationView
                  key={placement}
                  workspaceId={workspace.id}
                  sessionId={session.id}
                  interactive={true}
                  showSessionSelector={true}
                  onCreateSessionRequested={onCreateSessionRequested}
                />
              ) : (
                <KanbanSessionConversationView
                  key={placement}
                  workspaceId={workspace.id}
                  sessionId={session.id}
                  interactive={true}
                  showSessionSelector={true}
                  onCreateSessionRequested={onCreateSessionRequested}
                />
              )}
            </KanbanSessionConversationPlacementProvider>
          </QueryClientProvider>
        </MemoryRouter>
      );
    }

    const { rerender } = render(
      <StrictMode>
        <PlacementHarness placement="workspace" />
      </StrictMode>
    );
    expect(screen.getByTestId('virtualized-list')).toBeInTheDocument();

    rerender(
      <StrictMode>
        <PlacementHarness placement="kanban" />
      </StrictMode>
    );

    expect(screen.getByTestId('virtualized-list')).toBeInTheDocument();
  });

  it('renders the existing session shell on workspace routes without an explicit session selection', () => {
    const startNewSession = vi.fn();
    const selectSession = vi.fn();
    useWorkspaceSessionsMock.mockReturnValue({
      sessions: [
        {
          id: 'session-existing',
          workspace_id: 'workspace-empty',
          taskId: 'task-1',
          name: 'Existing Session',
          status: 'todo',
          executor: null,
          created_at: '2026-03-24T00:00:00.000Z',
          updated_at: '2026-03-24T00:00:00.000Z',
          firstPrompt: null,
          isRunning: false,
          queueStatus: null,
          displayName: 'Existing Session',
          workspaceName: 'Workspace Empty',
          workspaceBranch: 'main',
          statusLabel: 'Todo',
          continuityMode: 'new_session',
          continuityLabel: 'New session',
        },
      ],
      selectedSession: undefined,
      selectedSessionId: undefined,
      selectSession,
      selectLatestSession: vi.fn(),
      isLoading: false,
      isNewSessionMode: false,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession,
    });

    const queryClient = new QueryClient({
      defaultOptions: {
        queries: {
          retry: false,
        },
      },
    });
    queryClient.setQueryData(['taskAttempt', 'workspace-empty'], {
      ...createWorkspace('workspace-empty'),
      task_id: null,
    });

    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <KanbanSessionConversationView
            workspaceId="workspace-empty"
            interactive={true}
            showSessionSelector={true}
          />
        </QueryClientProvider>
      </MemoryRouter>
    );

    expect(useWorkspaceSessionsMock).toHaveBeenCalledWith(
      'workspace-empty',
      expect.objectContaining({
        autoSelectFirstSession: true,
      })
    );
    expect(screen.getByTestId('virtualized-list')).toHaveTextContent(
      'workspace-empty:none'
    );
    expect(screen.getByTestId('entries-provider')).toHaveAttribute(
      'data-runtime-key',
      'workspace-empty:no-session'
    );
    expect(screen.getByTestId('follow-up-section')).toBeInTheDocument();
    expect(
      screen.queryByRole('button', { name: '新建会话' })
    ).not.toBeInTheDocument();
    expect(selectSession).not.toHaveBeenCalled();
    expect(startNewSession).not.toHaveBeenCalled();
  });

  it('renders immediately from shared query cache data', () => {
    useWorkspaceSessionsMock.mockReturnValue({
      sessions: [],
      selectedSession: undefined,
      selectedSessionId: undefined,
      selectSession: vi.fn(),
      selectLatestSession: vi.fn(),
      isLoading: false,
      isNewSessionMode: false,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession: vi.fn(),
    });

    const queryClient = new QueryClient({
      defaultOptions: {
        queries: {
          retry: false,
        },
      },
    });

    const workspace = createWorkspace('workspace-1');
    const session = createSession('session-1', workspace.id);
    queryClient.setQueryData(['taskAttempt', workspace.id], workspace);
    queryClient.setQueryData(['session', session.id], session);

    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <KanbanSessionConversationView
            workspaceId={workspace.id}
            sessionId={session.id}
          />
        </QueryClientProvider>
      </MemoryRouter>
    );

    expect(screen.getByTestId('virtualized-list')).toHaveTextContent(
      'workspace-1:session-1'
    );
    expect(screen.getByTestId('conversation-preview-host')).toHaveClass(
      'flex',
      'h-full',
      'min-h-0',
      'flex-col'
    );
    expect(screen.getByTestId('entries-provider')).toHaveAttribute(
      'data-runtime-key',
      'workspace-1:session-1'
    );
    expect(screen.queryByText(/Loading/i)).not.toBeInTheDocument();
  });

  it('pins an embedded session and keeps the composer from auto-selecting another', () => {
    const otherSession = createSession('other-session', 'workspace-other');
    useWorkspaceSessionsMock.mockClear();
    useWorkspaceSessionsMock.mockReturnValue({
      sessions: [otherSession],
      selectedSession: otherSession,
      selectedSessionId: 'other-session',
      selectSession: vi.fn(),
      selectLatestSession: vi.fn(),
      isLoading: false,
      isNewSessionMode: false,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession: vi.fn(),
    });

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    const workspace = createWorkspace('workspace-member');
    const session = createSession('member-session', workspace.id);
    queryClient.setQueryData(['taskAttempt', workspace.id], workspace);
    queryClient.setQueryData(['session', session.id], session);

    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <KanbanSessionConversationView
            workspaceId={workspace.id}
            sessionId={session.id}
            interactive
            embedded
            showSessionSelector={false}
            className="h-full"
          />
        </QueryClientProvider>
      </MemoryRouter>
    );

    expect(useWorkspaceSessionsMock).toHaveBeenCalledWith(
      workspace.id,
      expect.objectContaining({
        initialSessionId: session.id,
        autoSelectFirstSession: false,
      })
    );
    expect(screen.getByTestId('virtualized-list')).toHaveTextContent(
      'workspace-member:member-session'
    );
    expect(screen.getByTestId('follow-up-section')).toBeInTheDocument();
    expect(screen.getByTestId('conversation-preview-host')).toHaveClass(
      'flex',
      'h-full',
      'min-h-0',
      'flex-col'
    );
  });

  it('does not mark an unselected canvas conversation as viewed', async () => {
    sessionsMarkViewedMock.mockClear();
    useWorkspaceSessionsMock.mockReturnValue({
      sessions: [],
      selectedSession: undefined,
      selectedSessionId: undefined,
      selectSession: vi.fn(),
      selectLatestSession: vi.fn(),
      isLoading: false,
      isNewSessionMode: false,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession: vi.fn(),
    });

    const queryClient = new QueryClient({
      defaultOptions: {
        queries: {
          retry: false,
        },
      },
    });
    const workspace = createWorkspace('workspace-1');
    const session = createSession('session-1', workspace.id);
    queryClient.setQueryData(['taskAttempt', workspace.id], workspace);
    queryClient.setQueryData(['session', session.id], session);

    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <KanbanSessionConversationView
            workspaceId={workspace.id}
            sessionId={session.id}
            interactive={true}
            markViewed={false}
          />
        </QueryClientProvider>
      </MemoryRouter>
    );

    expect(screen.getByTestId('virtualized-list')).toBeInTheDocument();
    expect(sessionsMarkViewedMock).not.toHaveBeenCalled();
  });

  it('marks a finished in-review session viewed when the conversation opens', async () => {
    sessionsMarkViewedMock.mockClear();
    useWorkspaceSessionsMock.mockReturnValue({
      sessions: [{ id: 'session-1', status: 'inreview', isRunning: false }],
      selectedSession: undefined,
      selectedSessionId: undefined,
      selectSession: vi.fn(),
      selectLatestSession: vi.fn(),
      isLoading: false,
      isNewSessionMode: false,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession: vi.fn(),
    });

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    const workspace = createWorkspace('workspace-1');
    const session: Session = {
      ...createSession('session-1', workspace.id),
      status: 'inreview',
    };
    queryClient.setQueryData(['taskAttempt', workspace.id], workspace);
    queryClient.setQueryData(['session', session.id], session);

    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <KanbanSessionConversationView
            workspaceId={workspace.id}
            sessionId={session.id}
            interactive
          />
        </QueryClientProvider>
      </MemoryRouter>
    );

    await waitFor(() => {
      expect(sessionsMarkViewedMock).toHaveBeenCalledWith(session.id);
    });
  });

  it('automatically marks a focused running session viewed once its turn finishes in the foreground', async () => {
    sessionsMarkViewedMock.mockClear();
    const workspaceSessions = (
      status: Session['status'],
      isRunning: boolean
    ) => ({
      sessions: [{ id: 'session-1', status, isRunning }],
      selectedSession: undefined,
      selectedSessionId: undefined,
      selectSession: vi.fn(),
      selectLatestSession: vi.fn(),
      isLoading: false,
      isNewSessionMode: false,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession: vi.fn(),
    });
    useWorkspaceSessionsMock.mockReturnValue(
      workspaceSessions('inprogress', true)
    );

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    const workspace = createWorkspace('workspace-1');
    const session: Session = {
      ...createSession('session-1', workspace.id),
      status: 'inprogress',
    };
    queryClient.setQueryData(['taskAttempt', workspace.id], workspace);
    queryClient.setQueryData(['session', session.id], session);

    const renderView = () => (
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <KanbanSessionConversationView
            workspaceId={workspace.id}
            sessionId={session.id}
            interactive
          />
        </QueryClientProvider>
      </MemoryRouter>
    );
    const { rerender } = render(renderView());

    await waitFor(() => {
      expect(screen.getByTestId('virtualized-list')).toBeInTheDocument();
    });
    expect(sessionsMarkViewedMock).not.toHaveBeenCalled();

    useWorkspaceSessionsMock.mockReturnValue(
      workspaceSessions('inreview', false)
    );
    rerender(renderView());

    await waitFor(() => {
      expect(sessionsMarkViewedMock).toHaveBeenCalledWith(session.id);
    });
  });

  it('keeps a session in review when its turn finishes while unfocused, then marks viewed on window focus', async () => {
    sessionsMarkViewedMock.mockClear();
    let focused = false;
    const hasFocusSpy = vi
      .spyOn(document, 'hasFocus')
      .mockImplementation(() => focused);

    try {
      const workspaceSessions = (
        status: Session['status'],
        isRunning: boolean
      ) => ({
        sessions: [{ id: 'session-bg', status, isRunning }],
        selectedSession: undefined,
        selectedSessionId: undefined,
        selectSession: vi.fn(),
        selectLatestSession: vi.fn(),
        isLoading: false,
        isNewSessionMode: false,
        isPendingNewSessionMode: false,
        requestNewSession: vi.fn(),
        confirmNewSession: vi.fn(),
        cancelNewSession: vi.fn(),
        startNewSession: vi.fn(),
      });
      useWorkspaceSessionsMock.mockReturnValue(
        workspaceSessions('inprogress', true)
      );

      const queryClient = new QueryClient({
        defaultOptions: { queries: { retry: false } },
      });
      const workspace = createWorkspace('workspace-1');
      const session: Session = {
        ...createSession('session-bg', workspace.id),
        status: 'inprogress',
      };
      queryClient.setQueryData(['taskAttempt', workspace.id], workspace);
      queryClient.setQueryData(['session', session.id], session);

      const renderView = () => (
        <MemoryRouter>
          <QueryClientProvider client={queryClient}>
            <KanbanSessionConversationView
              workspaceId={workspace.id}
              sessionId={session.id}
              interactive
            />
          </QueryClientProvider>
        </MemoryRouter>
      );
      const { rerender } = render(renderView());

      useWorkspaceSessionsMock.mockReturnValue(
        workspaceSessions('inreview', false)
      );
      rerender(renderView());

      await waitFor(() => {
        expect(screen.getByTestId('virtualized-list')).toBeInTheDocument();
      });
      expect(sessionsMarkViewedMock).not.toHaveBeenCalled();

      focused = true;
      act(() => {
        window.dispatchEvent(new Event('focus'));
      });

      await waitFor(() => {
        expect(sessionsMarkViewedMock).toHaveBeenCalledWith(session.id);
      });
    } finally {
      hasFocusSpy.mockRestore();
    }
  });

  it('does not mark a blocked in-review session viewed while isRunning is true', async () => {
    sessionsMarkViewedMock.mockClear();
    useWorkspaceSessionsMock.mockReturnValue({
      sessions: [
        { id: 'session-blocked', status: 'inreview', isRunning: true },
      ],
      selectedSession: undefined,
      selectedSessionId: undefined,
      selectSession: vi.fn(),
      selectLatestSession: vi.fn(),
      isLoading: false,
      isNewSessionMode: false,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession: vi.fn(),
    });

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    const workspace = createWorkspace('workspace-1');
    const session: Session = {
      ...createSession('session-blocked', workspace.id),
      status: 'inreview',
    };
    queryClient.setQueryData(['taskAttempt', workspace.id], workspace);
    queryClient.setQueryData(['session', session.id], session);

    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <KanbanSessionConversationView
            workspaceId={workspace.id}
            sessionId={session.id}
            interactive
          />
        </QueryClientProvider>
      </MemoryRouter>
    );

    await waitFor(() => {
      expect(screen.getByTestId('virtualized-list')).toBeInTheDocument();
    });
    expect(sessionsMarkViewedMock).not.toHaveBeenCalled();
  });

  it('shows the loader instead of fabricating a conversation before detail queries resolve', () => {
    useWorkspaceSessionsMock.mockReturnValue({
      sessions: [],
      selectedSession: undefined,
      selectedSessionId: undefined,
      selectSession: vi.fn(),
      selectLatestSession: vi.fn(),
      isLoading: false,
      isNewSessionMode: false,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession: vi.fn(),
    });

    const queryClient = new QueryClient({
      defaultOptions: {
        queries: {
          retry: false,
        },
      },
    });

    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <KanbanSessionConversationView
            workspaceId="workspace-2"
            sessionId="session-2"
          />
        </QueryClientProvider>
      </MemoryRouter>
    );

    expect(screen.queryByTestId('virtualized-list')).not.toBeInTheDocument();
    expect(screen.getByText(/加载/)).toBeInTheDocument();
  });

  it('keeps the composer mounted while session details are still loading', () => {
    useWorkspaceSessionsMock.mockReturnValue({
      sessions: [],
      selectedSession: undefined,
      selectedSessionId: undefined,
      selectSession: vi.fn(),
      selectLatestSession: vi.fn(),
      isLoading: false,
      isNewSessionMode: false,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession: vi.fn(),
    });

    const queryClient = new QueryClient({
      defaultOptions: {
        queries: {
          retry: false,
        },
      },
    });
    queryClient.setQueryData(
      ['taskAttempt', 'workspace-2'],
      createWorkspace('workspace-2')
    );

    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <KanbanSessionConversationView
            workspaceId="workspace-2"
            sessionId="session-2"
            interactive={true}
            showSessionSelector={true}
          />
        </QueryClientProvider>
      </MemoryRouter>
    );

    expect(screen.getByTestId('follow-up-section')).toBeInTheDocument();
    expect(screen.queryByText(/加载/)).not.toBeInTheDocument();
  });

  it('does not fabricate a conversation when the requested session was deleted', async () => {
    useWorkspaceSessionsMock.mockReturnValue({
      sessions: [],
      selectedSession: undefined,
      selectedSessionId: undefined,
      selectSession: vi.fn(),
      selectLatestSession: vi.fn(),
      isLoading: false,
      isNewSessionMode: false,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession: vi.fn(),
    });
    sessionsGetByIdMock.mockRejectedValueOnce(new Error('Session not found'));

    const queryClient = new QueryClient({
      defaultOptions: {
        queries: {
          retry: false,
        },
      },
    });
    queryClient.setQueryData(
      ['taskAttempt', 'workspace-2'],
      createWorkspace('workspace-2')
    );

    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <KanbanSessionConversationView
            workspaceId="workspace-2"
            sessionId="deleted-session"
            interactive={true}
          />
        </QueryClientProvider>
      </MemoryRouter>
    );

    expect(
      await screen.findByRole('button', { name: '新建会话' })
    ).toBeInTheDocument();
    expect(screen.queryByTestId('virtualized-list')).not.toBeInTheDocument();
  });

  it('moves a session between placement slots without remounting the conversation tree', () => {
    useWorkspaceSessionsMock.mockReturnValue({
      sessions: [],
      selectedSession: undefined,
      selectedSessionId: undefined,
      selectSession: vi.fn(),
      selectLatestSession: vi.fn(),
      isLoading: false,
      isNewSessionMode: false,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession: vi.fn(),
    });

    const queryClient = new QueryClient({
      defaultOptions: {
        queries: {
          retry: false,
        },
      },
    });
    const workspace = createWorkspace('workspace-1');
    const session = createSession('session-1', workspace.id);
    queryClient.setQueryData(['taskAttempt', workspace.id], workspace);
    queryClient.setQueryData(['session', session.id], session);

    function PlacementHarness({
      placement,
    }: {
      placement: 'monitor' | 'right';
    }) {
      return (
        <MemoryRouter>
          <QueryClientProvider client={queryClient}>
            <KanbanSessionConversationPlacementProvider>
              {placement === 'monitor' ? (
                <div data-testid="monitor-slot">
                  <KanbanSessionConversationView
                    workspaceId={workspace.id}
                    sessionId={session.id}
                  />
                </div>
              ) : (
                <div data-testid="right-slot">
                  <KanbanSessionConversationView
                    workspaceId={workspace.id}
                    sessionId={session.id}
                    interactive={true}
                    showSessionSelector={true}
                  />
                </div>
              )}
            </KanbanSessionConversationPlacementProvider>
          </QueryClientProvider>
        </MemoryRouter>
      );
    }

    const { rerender } = render(<PlacementHarness placement="monitor" />);
    const originalConversationNode = screen.getByTestId('virtualized-list');

    rerender(<PlacementHarness placement="right" />);

    expect(screen.getByTestId('virtualized-list')).toBe(
      originalConversationNode
    );
    expect(screen.getByTestId('right-slot')).toContainElement(
      originalConversationNode
    );
  });

  it('keeps the conversation in the canvas slot after a live session update', () => {
    const workspace = createWorkspace('workspace-1');
    const session = createSession('session-1', workspace.id);

    const sessionState = (isRunning: boolean) => ({
      sessions: [{ ...session, isRunning }],
      selectedSession: { ...session, isRunning },
      selectedSessionId: session.id,
      selectSession: vi.fn(),
      selectLatestSession: vi.fn(),
      isLoading: false,
      isNewSessionMode: false,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession: vi.fn(),
    });
    useWorkspaceSessionsMock.mockReturnValue(sessionState(false));

    const queryClient = new QueryClient({
      defaultOptions: {
        queries: {
          retry: false,
        },
      },
    });
    queryClient.setQueryData(['taskAttempt', workspace.id], workspace);
    queryClient.setQueryData(['session', session.id], session);

    function PlacementHarness({ showCanvas }: { showCanvas: boolean }) {
      return (
        <MemoryRouter>
          <QueryClientProvider client={queryClient}>
            <KanbanSessionConversationPlacementProvider>
              {showCanvas ? (
                <div data-testid="canvas-slot">
                  <KanbanSessionConversationView
                    workspaceId={workspace.id}
                    sessionId={session.id}
                    interactive={true}
                  />
                </div>
              ) : null}
              <div data-testid="right-slot">
                <KanbanSessionConversationView
                  workspaceId={workspace.id}
                  sessionId={session.id}
                  interactive={true}
                  showSessionSelector={true}
                />
              </div>
            </KanbanSessionConversationPlacementProvider>
          </QueryClientProvider>
        </MemoryRouter>
      );
    }

    const { rerender } = render(<PlacementHarness showCanvas={false} />);
    expect(screen.getByTestId('right-slot')).toContainElement(
      screen.getByTestId('virtualized-list')
    );

    rerender(<PlacementHarness showCanvas={true} />);
    const conversation = screen.getByTestId('virtualized-list');
    expect(screen.getByTestId('canvas-slot')).toContainElement(conversation);
    expect(screen.getByTestId('follow-up-section')).toBeInTheDocument();

    useWorkspaceSessionsMock.mockReturnValue(sessionState(true));
    rerender(<PlacementHarness showCanvas={true} />);

    expect(screen.getByTestId('virtualized-list')).toBe(conversation);
    expect(screen.getByTestId('canvas-slot')).toContainElement(
      screen.getByTestId('virtualized-list')
    );
    expect(screen.getByTestId('follow-up-section')).toBeInTheDocument();
  });

  it('gives the conversation to a visible workspace slot while the canvas stay-alive surface is hidden', () => {
    const workspace = createWorkspace('workspace-1');
    const session = createSession('session-1', workspace.id);
    useWorkspaceSessionsMock.mockReturnValue({
      sessions: [session],
      selectedSession: session,
      selectedSessionId: session.id,
      selectSession: vi.fn(),
      selectLatestSession: vi.fn(),
      isLoading: false,
      isNewSessionMode: false,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession: vi.fn(),
    });

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    queryClient.setQueryData(['taskAttempt', workspace.id], workspace);
    queryClient.setQueryData(['session', session.id], session);

    function PlacementHarness({
      surface,
    }: {
      surface: 'canvas' | 'workspace';
    }) {
      return (
        <MemoryRouter>
          <QueryClientProvider client={queryClient}>
            <KanbanSessionConversationPlacementProvider>
              <div
                data-testid="canvas-slot"
                style={surface === 'canvas' ? undefined : { display: 'none' }}
              >
                <KanbanSessionConversationView
                  key="canvas"
                  workspaceId={workspace.id}
                  sessionId={session.id}
                  interactive={true}
                />
              </div>
              {surface === 'workspace' ? (
                <div data-testid="workspace-slot">
                  <KanbanSessionConversationView
                    key="workspace"
                    workspaceId={workspace.id}
                    sessionId={session.id}
                    interactive={true}
                    showSessionSelector={true}
                  />
                </div>
              ) : null}
            </KanbanSessionConversationPlacementProvider>
          </QueryClientProvider>
        </MemoryRouter>
      );
    }

    const { rerender } = render(<PlacementHarness surface="canvas" />);
    const conversation = screen.getByTestId('virtualized-list');
    expect(screen.getByTestId('canvas-slot')).toContainElement(conversation);

    rerender(<PlacementHarness surface="workspace" />);
    expect(screen.getByTestId('virtualized-list')).toBe(conversation);
    expect(screen.getByTestId('workspace-slot')).toContainElement(conversation);
  });

  it('returns the conversation to a visible canvas window instead of a remounted hidden execution slot', () => {
    const workspace = createWorkspace('workspace-1');
    const session = createSession('session-1', workspace.id);
    useWorkspaceSessionsMock.mockReturnValue({
      sessions: [session],
      selectedSession: session,
      selectedSessionId: session.id,
      selectSession: vi.fn(),
      selectLatestSession: vi.fn(),
      isLoading: false,
      isNewSessionMode: false,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession: vi.fn(),
    });

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    queryClient.setQueryData(['taskAttempt', workspace.id], workspace);
    queryClient.setQueryData(['session', session.id], session);

    function PlacementHarness({
      surface,
    }: {
      surface: 'canvas' | 'workspace';
    }) {
      return (
        <MemoryRouter>
          <QueryClientProvider client={queryClient}>
            <KanbanSessionConversationPlacementProvider>
              <div
                data-testid="canvas-slot"
                style={surface === 'canvas' ? undefined : { display: 'none' }}
              >
                <KanbanSessionConversationView
                  key="canvas"
                  workspaceId={workspace.id}
                  sessionId={session.id}
                  interactive={true}
                />
              </div>
              {surface === 'workspace' ? (
                <div data-testid="workspace-slot">
                  <KanbanSessionConversationView
                    key="workspace"
                    workspaceId={workspace.id}
                    sessionId={session.id}
                    interactive={true}
                    showSessionSelector={true}
                  />
                </div>
              ) : (
                <div data-testid="right-slot" style={{ display: 'none' }}>
                  <KanbanSessionConversationView
                    key="execution"
                    workspaceId={workspace.id}
                    sessionId={session.id}
                    interactive={true}
                    showSessionSelector={true}
                  />
                </div>
              )}
            </KanbanSessionConversationPlacementProvider>
          </QueryClientProvider>
        </MemoryRouter>
      );
    }

    const { rerender } = render(<PlacementHarness surface="workspace" />);
    const conversation = screen.getByTestId('virtualized-list');
    expect(screen.getByTestId('workspace-slot')).toContainElement(conversation);

    rerender(<PlacementHarness surface="canvas" />);
    expect(screen.getByTestId('virtualized-list')).toBe(conversation);
    expect(screen.getByTestId('canvas-slot')).toContainElement(conversation);
    expect(screen.getByTestId('right-slot')).not.toContainElement(conversation);
  });

  it('reuses the same conversation tree when a workspace-route session moves into monitor placement', () => {
    const workspace = createWorkspace('workspace-1');
    const session = createSession('session-1', workspace.id);

    useWorkspaceSessionsMock.mockReturnValue({
      sessions: [session],
      selectedSession: session,
      selectedSessionId: session.id,
      selectSession: vi.fn(),
      selectLatestSession: vi.fn(),
      isLoading: false,
      isNewSessionMode: false,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession: vi.fn(),
    });

    const queryClient = new QueryClient({
      defaultOptions: {
        queries: {
          retry: false,
        },
      },
    });
    queryClient.setQueryData(['taskAttempt', workspace.id], workspace);
    queryClient.setQueryData(['session', session.id], session);

    function PlacementHarness({
      placement,
    }: {
      placement: 'workspace-route' | 'monitor';
    }) {
      return (
        <MemoryRouter>
          <QueryClientProvider client={queryClient}>
            <KanbanSessionConversationPlacementProvider>
              {placement === 'workspace-route' ? (
                <div data-testid="right-slot">
                  <KanbanSessionConversationView
                    workspaceId={workspace.id}
                    interactive={true}
                    showSessionSelector={true}
                  />
                </div>
              ) : (
                <div data-testid="monitor-slot">
                  <KanbanSessionConversationView
                    workspaceId={workspace.id}
                    sessionId={session.id}
                  />
                </div>
              )}
            </KanbanSessionConversationPlacementProvider>
          </QueryClientProvider>
        </MemoryRouter>
      );
    }

    const { rerender } = render(
      <PlacementHarness placement="workspace-route" />
    );
    const originalConversationNode = screen.getByTestId('virtualized-list');

    expect(originalConversationNode).toHaveTextContent('workspace-1:session-1');

    rerender(<PlacementHarness placement="monitor" />);

    expect(screen.getByTestId('virtualized-list')).toBe(
      originalConversationNode
    );
    expect(screen.getByTestId('monitor-slot')).toContainElement(
      originalConversationNode
    );
  });

  it('keeps the conversation tree while session details refetch', async () => {
    const workspace = createWorkspace('workspace-1');
    const session = createSession('session-1', workspace.id);
    useWorkspaceSessionsMock.mockReturnValue({
      sessions: [session],
      selectedSession: session,
      selectedSessionId: session.id,
      selectSession: vi.fn(),
      selectLatestSession: vi.fn(),
      isLoading: false,
      isNewSessionMode: false,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession: vi.fn(),
    });

    const queryClient = new QueryClient({
      defaultOptions: {
        queries: {
          retry: false,
        },
      },
    });
    queryClient.setQueryData(['taskAttempt', workspace.id], workspace);
    queryClient.setQueryData(['session', session.id], session);
    sessionsGetByIdMock.mockImplementation(() => new Promise(() => {}));

    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <KanbanSessionConversationView
            workspaceId={workspace.id}
            sessionId={session.id}
            interactive={true}
          />
        </QueryClientProvider>
      </MemoryRouter>
    );

    const conversation = screen.getByTestId('virtualized-list');
    expect(conversation).toHaveTextContent('workspace-1:session-1');
    expect(screen.getByTestId('follow-up-section')).toBeInTheDocument();

    void queryClient.invalidateQueries({
      queryKey: ['session', session.id],
      refetchType: 'none',
    });

    expect(screen.getByTestId('virtualized-list')).toBe(conversation);
    expect(screen.getByTestId('follow-up-section')).toBeInTheDocument();
  });

  it('keeps the composer when the execution slot switches to a newly created session', () => {
    const workspace = createWorkspace('workspace-1');
    const sessionA = createSession('session-a', workspace.id);
    const sessionB = createSession('session-b', workspace.id);

    const sessionStateFor = (session: Session) => ({
      sessions: [sessionA, sessionB],
      selectedSession: session,
      selectedSessionId: session.id,
      selectSession: vi.fn(),
      selectLatestSession: vi.fn(),
      isLoading: false,
      isNewSessionMode: false,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession: vi.fn(),
    });
    useWorkspaceSessionsMock.mockReturnValue(sessionStateFor(sessionA));

    const queryClient = new QueryClient({
      defaultOptions: {
        queries: {
          retry: false,
        },
      },
    });
    queryClient.setQueryData(['taskAttempt', workspace.id], workspace);
    queryClient.setQueryData(['session', sessionA.id], sessionA);
    queryClient.setQueryData(['session', sessionB.id], sessionB);

    function PlacementHarness({ sessionId }: { sessionId: string }) {
      const session = sessionId === sessionA.id ? sessionA : sessionB;
      useWorkspaceSessionsMock.mockReturnValue(sessionStateFor(session));
      return (
        <MemoryRouter>
          <QueryClientProvider client={queryClient}>
            <KanbanSessionConversationPlacementProvider>
              <div data-testid="execution-slot">
                <KanbanSessionConversationView
                  workspaceId={workspace.id}
                  sessionId={sessionId}
                  interactive={true}
                  showSessionSelector={true}
                />
              </div>
            </KanbanSessionConversationPlacementProvider>
          </QueryClientProvider>
        </MemoryRouter>
      );
    }

    const { rerender } = render(<PlacementHarness sessionId={sessionA.id} />);
    expect(screen.getByTestId('follow-up-section')).toBeInTheDocument();
    expect(screen.getByTestId('virtualized-list')).toHaveTextContent(
      'workspace-1:session-a'
    );

    rerender(<PlacementHarness sessionId={sessionB.id} />);
    expect(screen.getByTestId('follow-up-section')).toBeInTheDocument();
    expect(screen.getByTestId('virtualized-list')).toHaveTextContent(
      'workspace-1:session-b'
    );
    expect(screen.getByTestId('execution-slot')).toContainElement(
      screen.getByTestId('virtualized-list')
    );
  });

  it('floats the composer over the message stream, tracks its inset height, and re-pins only when at bottom', () => {
    const workspace = createWorkspace('workspace-floating');
    const session = createSession('session-floating', workspace.id);
    virtualizedListScrollToBottomMock.mockClear();

    let resizeCallbacks: ResizeObserverCallback[] = [];
    const originalResizeObserver = globalThis.ResizeObserver;
    globalThis.ResizeObserver = class MockResizeObserver {
      private callback: ResizeObserverCallback;
      constructor(callback: ResizeObserverCallback) {
        this.callback = callback;
        resizeCallbacks.push(callback);
      }
      observe() {}
      unobserve() {}
      disconnect() {
        resizeCallbacks = resizeCallbacks.filter((cb) => cb !== this.callback);
      }
    } as unknown as typeof ResizeObserver;

    try {
      useWorkspaceSessionsMock.mockReturnValue({
        sessions: [session],
        selectedSession: session,
        selectedSessionId: session.id,
        selectSession: vi.fn(),
        selectLatestSession: vi.fn(),
        isLoading: false,
        isNewSessionMode: false,
        isPendingNewSessionMode: false,
        requestNewSession: vi.fn(),
        confirmNewSession: vi.fn(),
        cancelNewSession: vi.fn(),
        startNewSession: vi.fn(),
      });

      const queryClient = new QueryClient({
        defaultOptions: { queries: { retry: false } },
      });
      queryClient.setQueryData(['taskAttempt', workspace.id], workspace);
      queryClient.setQueryData(['session', session.id], session);

      const { container, rerender } = render(
        <MemoryRouter>
          <QueryClientProvider client={queryClient}>
            <KanbanSessionConversationPlacementProvider>
              <KanbanSessionConversationView
                workspaceId={workspace.id}
                sessionId={session.id}
                interactive={true}
              />
            </KanbanSessionConversationPlacementProvider>
          </QueryClientProvider>
        </MemoryRouter>
      );

      const stage = container.querySelector<HTMLElement>(
        '.conversation-floating-stage'
      );
      const dock = screen.getByTestId('conversation-floating-composer-dock');
      expect(stage).not.toBeNull();
      expect(stage).toHaveAttribute('data-floating-composer', 'true');
      expect(dock.className).toContain('absolute');
      expect(dock.className).toContain('bottom-0');
      expect(dock.className).toContain('pointer-events-none');
      expect(dock).toContainElement(screen.getByTestId('follow-up-section'));

      let dockHeight = 136;
      dock.getBoundingClientRect = () =>
        ({
          height: dockHeight,
          width: 720,
          top: 0,
          left: 0,
          right: 720,
          bottom: dockHeight,
          x: 0,
          y: 0,
          toJSON: () => ({}),
        }) as DOMRect;

      act(() => {
        resizeCallbacks.forEach((cb) => cb([], {} as ResizeObserver));
      });

      expect(
        stage?.style.getPropertyValue('--conv-floating-composer-height')
      ).toBe('136px');
      expect(virtualizedListScrollToBottomMock).toHaveBeenCalledWith('auto');

      // Detach from bottom -> composer resize updates CSS var without forcing scroll
      virtualizedListScrollToBottomMock.mockClear();
      act(() => {
        virtualizedListAtBottomHandlers.latest?.(false);
      });

      dockHeight = 196;
      act(() => {
        resizeCallbacks.forEach((cb) => cb([], {} as ResizeObserver));
      });

      expect(
        stage?.style.getPropertyValue('--conv-floating-composer-height')
      ).toBe('196px');
      expect(virtualizedListScrollToBottomMock).not.toHaveBeenCalled();

      // Switch to another session in the same workspace: ConversationStatusProvider
      // remounts the composer dock under a new key. ResizeObserver must re-attach
      // to the new dock and bottom-follow must reset for the newly mounted stream.
      const session2 = createSession('session-floating-2', workspace.id);
      queryClient.setQueryData(['session', session2.id], session2);
      virtualizedListScrollToBottomMock.mockClear();

      rerender(
        <MemoryRouter>
          <QueryClientProvider client={queryClient}>
            <KanbanSessionConversationPlacementProvider>
              <KanbanSessionConversationView
                workspaceId={workspace.id}
                sessionId={session2.id}
                interactive={true}
              />
            </KanbanSessionConversationPlacementProvider>
          </QueryClientProvider>
        </MemoryRouter>
      );

      const nextStage = container.querySelector<HTMLElement>(
        '.conversation-floating-stage'
      );
      const nextDock = screen.getByTestId(
        'conversation-floating-composer-dock'
      );
      expect(nextDock).not.toBe(dock);
      Object.defineProperty(nextDock, 'offsetHeight', {
        configurable: true,
        get: () => 260,
      });

      act(() => {
        resizeCallbacks.forEach((cb) => cb([], {} as ResizeObserver));
      });

      expect(
        nextStage?.style.getPropertyValue('--conv-floating-composer-height')
      ).toBe('260px');
      expect(virtualizedListScrollToBottomMock).toHaveBeenCalledWith('auto');
    } finally {
      globalThis.ResizeObserver = originalResizeObserver;
    }
  });

  it('reactively switches the active workspace when session-workspace-switched updates the session cache', async () => {
    const { syncSessionWorkspaceInCaches } = await import(
      '@/lib/sessionQueryCache'
    );
    const rootWorkspace = createWorkspace('ws-root');
    const targetWorkspace: Workspace = {
      ...createWorkspace('ws-wt'),
      branch: 'feat/agent-wt',
      use_worktree: true,
      container_ref: '/repo/.worktrees/feat-agent-wt',
    };
    const session = createSession('session-agent-switch', rootWorkspace.id);

    attemptsGetMock.mockResolvedValue(rootWorkspace);
    sessionsGetByIdMock.mockResolvedValue(session);

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    queryClient.setQueryData(['taskAttempt', rootWorkspace.id], rootWorkspace);
    queryClient.setQueryData(['session', session.id], session);

    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <KanbanSessionConversationPlacementProvider>
            <KanbanSessionConversationView
              workspaceId={rootWorkspace.id}
              sessionId={session.id}
              interactive={true}
            />
          </KanbanSessionConversationPlacementProvider>
        </QueryClientProvider>
      </MemoryRouter>
    );

    await waitFor(() => {
      expect(screen.getByTestId('virtualized-list')).toHaveTextContent(
        `${rootWorkspace.id}:${session.id}`
      );
    });

    attemptsGetMock.mockResolvedValue(targetWorkspace);
    sessionsGetByIdMock.mockResolvedValue({
      ...session,
      workspace_id: targetWorkspace.id,
      task_id: targetWorkspace.task_id,
    });

    act(() => {
      syncSessionWorkspaceInCaches(queryClient, {
        session_id: session.id,
        project_id: 'project-1',
        from_workspace_id: rootWorkspace.id,
        to_workspace_id: targetWorkspace.id,
        task_id: targetWorkspace.task_id,
        branch: targetWorkspace.branch,
        use_worktree: true,
        working_dir: targetWorkspace.container_ref,
      });
    });

    await waitFor(() => {
      expect(screen.getByTestId('virtualized-list')).toHaveTextContent(
        `${targetWorkspace.id}:${session.id}`
      );
    });
  });

  it('does not re-render sibling canvas conversation streams when another node updates markViewed or a hidden execution slot switches', () => {
    virtualizedListRenderCounts.clear();
    const workspace = createWorkspace('workspace-multi');
    const sessionA = createSession('session-a', workspace.id);
    const sessionB = createSession('session-b', workspace.id);
    const sessionC = createSession('session-c', workspace.id);

    const sharedSessionState = {
      sessions: [sessionA, sessionB, sessionC],
      selectedSession: sessionA,
      selectedSessionId: sessionA.id,
      selectSession: vi.fn(),
      selectLatestSession: vi.fn(),
      isLoading: false,
      isNewSessionMode: false,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession: vi.fn(),
    };
    useWorkspaceSessionsMock.mockReturnValue(sharedSessionState);

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    queryClient.setQueryData(['taskAttempt', workspace.id], workspace);
    queryClient.setQueryData(['session', sessionA.id], sessionA);
    queryClient.setQueryData(['session', sessionB.id], sessionB);
    queryClient.setQueryData(['session', sessionC.id], sessionC);

    function MultiCanvasHarness({ selected }: { selected: 'a' | 'b' }) {
      const rightSessionId = selected === 'a' ? sessionA.id : sessionB.id;
      return (
        <MemoryRouter>
          <QueryClientProvider client={queryClient}>
            <KanbanSessionConversationPlacementProvider>
              <div data-testid="canvas-a">
                <KanbanSessionConversationView
                  workspaceId={workspace.id}
                  sessionId={sessionA.id}
                  interactive={true}
                  markViewed={selected === 'a'}
                />
              </div>
              <div data-testid="canvas-b">
                <KanbanSessionConversationView
                  workspaceId={workspace.id}
                  sessionId={sessionB.id}
                  interactive={true}
                  markViewed={selected === 'b'}
                />
              </div>
              <div data-testid="canvas-c">
                <KanbanSessionConversationView
                  workspaceId={workspace.id}
                  sessionId={sessionC.id}
                  interactive={true}
                  markViewed={false}
                />
              </div>
              <div data-testid="hidden-right" style={{ display: 'none' }}>
                <KanbanSessionConversationView
                  workspaceId={workspace.id}
                  sessionId={rightSessionId}
                  interactive={true}
                  showSessionSelector={true}
                />
              </div>
            </KanbanSessionConversationPlacementProvider>
          </QueryClientProvider>
        </MemoryRouter>
      );
    }

    const { rerender } = render(<MultiCanvasHarness selected="a" />);
    const countABefore =
      virtualizedListRenderCounts.get(`${workspace.id}:${sessionA.id}`) ?? 0;
    const countBBefore =
      virtualizedListRenderCounts.get(`${workspace.id}:${sessionB.id}`) ?? 0;
    const countCBefore =
      virtualizedListRenderCounts.get(`${workspace.id}:${sessionC.id}`) ?? 0;

    expect(countABefore).toBeGreaterThan(0);
    expect(countBBefore).toBeGreaterThan(0);
    expect(countCBefore).toBeGreaterThan(0);

    // Switch selection from A to B (toggles markViewed on A & B and switches hidden right slot).
    rerender(<MultiCanvasHarness selected="b" />);

    expect(
      virtualizedListRenderCounts.get(`${workspace.id}:${sessionA.id}`)
    ).toBe(countABefore);
    expect(
      virtualizedListRenderCounts.get(`${workspace.id}:${sessionB.id}`)
    ).toBe(countBBefore);
    expect(
      virtualizedListRenderCounts.get(`${workspace.id}:${sessionC.id}`)
    ).toBe(countCBefore);
  });

  it('preserves conversation-logs scrollTop when a portal container detaches and reattaches within the grace window', () => {
    const workspace = createWorkspace('workspace-reattach');
    const session = createSession('session-reattach', workspace.id);
    useWorkspaceSessionsMock.mockReturnValue({
      sessions: [session],
      selectedSession: session,
      selectedSessionId: session.id,
      selectSession: vi.fn(),
      selectLatestSession: vi.fn(),
      isLoading: false,
      isNewSessionMode: false,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession: vi.fn(),
    });

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    queryClient.setQueryData(['taskAttempt', workspace.id], workspace);
    queryClient.setQueryData(['session', session.id], session);

    function ReattachHarness({ mounted }: { mounted: boolean }) {
      return (
        <MemoryRouter>
          <QueryClientProvider client={queryClient}>
            <KanbanSessionConversationPlacementProvider>
              {mounted ? (
                <div data-testid="canvas-slot-reattach">
                  <KanbanSessionConversationView
                    workspaceId={workspace.id}
                    sessionId={session.id}
                    interactive={true}
                  />
                </div>
              ) : null}
            </KanbanSessionConversationPlacementProvider>
          </QueryClientProvider>
        </MemoryRouter>
      );
    }

    const { rerender } = render(<ReattachHarness mounted={true} />);
    const list = screen.getByTestId('virtualized-list');
    const logs = document.createElement('div');
    logs.setAttribute('data-panel', 'conversation-logs');
    Object.defineProperty(logs, 'clientHeight', {
      configurable: true,
      get: () => 400,
    });
    Object.defineProperty(logs, 'scrollHeight', {
      configurable: true,
      get: () => 2400,
    });
    list.appendChild(logs);
    logs.scrollTop = 1400;

    // Simulate Chromium resetting scrollTop to 0 when the container is detached.
    const originalRemove = Element.prototype.remove;
    const removeSpy = vi
      .spyOn(Element.prototype, 'remove')
      .mockImplementation(function (this: Element) {
        if (this.contains(logs)) {
          logs.scrollTop = 0;
        }
        originalRemove.call(this);
      });

    try {
      rerender(<ReattachHarness mounted={false} />);
      expect(logs.scrollTop).toBe(0);

      rerender(<ReattachHarness mounted={true} />);
      expect(logs.scrollTop).toBe(1400);
    } finally {
      removeSpy.mockRestore();
    }
  });

  it('does not re-render Session A VirtualizedList when workspaceSessions refreshes for an unrelated sibling Session B', () => {
    virtualizedListRenderCounts.clear();
    const workspace = createWorkspace('workspace-sibling-refetch');
    const sessionA = createSession('session-a', workspace.id);
    const sessionB = createSession('session-b', workspace.id);
    const stableSelectSession = vi.fn();
    const stableRequestNewSession = vi.fn();
    const stableConfirmNewSession = vi.fn();
    const stableCancelNewSession = vi.fn();
    const stableStartNewSession = vi.fn();

    let sessionBRunning = false;
    let sessionBUpdatedAt = '2026-03-24T00:00:00.000Z';

    useWorkspaceSessionsMock.mockImplementation(() => {
      // Simulate React Query refetch rebuilding the sessions array, cloned
      // summary objects, and a fresh selectLatestSession callback every time.
      const clonedA = {
        ...sessionA,
        taskId: sessionA.task_id ?? null,
        isRunning: false,
        queueStatus: null,
        displayName: 'Session A',
      };
      const clonedB = {
        ...sessionB,
        taskId: sessionB.task_id ?? null,
        updated_at: sessionBUpdatedAt,
        isRunning: sessionBRunning,
        queueStatus: null,
        displayName: 'Session B',
      };
      return {
        sessions: [clonedA, clonedB],
        selectedSession: clonedB,
        selectedSessionId: clonedB.id,
        selectSession: stableSelectSession,
        selectLatestSession: vi.fn(),
        isLoading: false,
        isNewSessionMode: false,
        isPendingNewSessionMode: false,
        requestNewSession: stableRequestNewSession,
        confirmNewSession: stableConfirmNewSession,
        cancelNewSession: stableCancelNewSession,
        startNewSession: stableStartNewSession,
      };
    });

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    queryClient.setQueryData(['taskAttempt', workspace.id], workspace);
    queryClient.setQueryData(['session', sessionA.id], sessionA);
    queryClient.setQueryData(['session', sessionB.id], sessionB);

    function SiblingRefetchHarness({ tick }: { tick: number }) {
      return (
        <MemoryRouter>
          <QueryClientProvider client={queryClient}>
            <KanbanSessionConversationPlacementProvider>
              <div data-testid="canvas-session-a" data-tick={tick}>
                <KanbanSessionConversationView
                  workspaceId={workspace.id}
                  sessionId={sessionA.id}
                  interactive={true}
                />
              </div>
              <div data-testid="canvas-session-b" data-tick={tick}>
                <KanbanSessionConversationView
                  workspaceId={workspace.id}
                  sessionId={sessionB.id}
                  interactive={true}
                />
              </div>
            </KanbanSessionConversationPlacementProvider>
          </QueryClientProvider>
        </MemoryRouter>
      );
    }

    const { rerender } = render(<SiblingRefetchHarness tick={0} />);
    const countABefore =
      virtualizedListRenderCounts.get(`${workspace.id}:${sessionA.id}`) ?? 0;
    const countBBefore =
      virtualizedListRenderCounts.get(`${workspace.id}:${sessionB.id}`) ?? 0;
    expect(countABefore).toBeGreaterThan(0);
    expect(countBBefore).toBeGreaterThan(0);

    // Sibling Session B starts a turn and workspaceSessions refetches.
    sessionBRunning = true;
    sessionBUpdatedAt = '2026-03-24T00:05:00.000Z';
    rerender(<SiblingRefetchHarness tick={1} />);

    // Session A must NOT re-render; Session B updates normally.
    expect(
      virtualizedListRenderCounts.get(`${workspace.id}:${sessionA.id}`)
    ).toBe(countABefore);
    expect(
      virtualizedListRenderCounts.get(`${workspace.id}:${sessionB.id}`)
    ).toBeGreaterThan(countBBefore);
  });

  it('evicts excess inactive hidden non-running portals beyond LRU cap while protecting visible/running portals and preserving scrollTop', () => {
    const workspace = createWorkspace('workspace-lru');
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    queryClient.setQueryData(['taskAttempt', workspace.id], workspace);

    const hiddenCount = MAX_INACTIVE_HIDDEN_PORTALS + 3;
    const hiddenSessions = Array.from({ length: hiddenCount }, (_, index) => {
      const session = createSession(`hidden-${index}`, workspace.id);
      queryClient.setQueryData(['session', session.id], session);
      return session;
    });
    const runningHiddenSession = createSession('hidden-running', workspace.id);
    const visibleSession = createSession('visible-active', workspace.id);
    queryClient.setQueryData(
      ['session', runningHiddenSession.id],
      runningHiddenSession
    );
    queryClient.setQueryData(['session', visibleSession.id], visibleSession);

    const allSummarySessions = [
      ...hiddenSessions.map((session) => ({
        ...session,
        taskId: session.task_id ?? null,
        isRunning: false,
        queueStatus: null,
        displayName: session.id,
      })),
      {
        ...runningHiddenSession,
        taskId: runningHiddenSession.task_id ?? null,
        isRunning: true,
        queueStatus: null,
        displayName: runningHiddenSession.id,
      },
      {
        ...visibleSession,
        taskId: visibleSession.task_id ?? null,
        isRunning: false,
        queueStatus: null,
        displayName: visibleSession.id,
      },
    ];
    const stableSelectSession = vi.fn();
    useWorkspaceSessionsMock.mockReturnValue({
      sessions: allSummarySessions,
      selectedSession: visibleSession,
      selectedSessionId: visibleSession.id,
      selectSession: stableSelectSession,
      selectLatestSession: vi.fn(),
      isLoading: false,
      isNewSessionMode: false,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession: vi.fn(),
    });

    const intersectionObservers = new Map<
      Element,
      IntersectionObserverCallback
    >();
    const originalIntersectionObserver = globalThis.IntersectionObserver;
    globalThis.IntersectionObserver = class MockIntersectionObserver {
      private callback: IntersectionObserverCallback;
      constructor(callback: IntersectionObserverCallback) {
        this.callback = callback;
      }
      observe(target: Element) {
        intersectionObservers.set(target, this.callback);
      }
      unobserve(target: Element) {
        intersectionObservers.delete(target);
      }
      disconnect() {
        for (const [el, cb] of intersectionObservers.entries()) {
          if (cb === this.callback) {
            intersectionObservers.delete(el);
          }
        }
      }
    } as unknown as typeof IntersectionObserver;

    function LruHarness({
      mountedHiddenCount,
      revealFirstHidden,
    }: {
      mountedHiddenCount: number;
      revealFirstHidden: boolean;
    }) {
      return (
        <MemoryRouter>
          <QueryClientProvider client={queryClient}>
            <KanbanSessionConversationPlacementProvider>
              <div data-testid="visible-slot">
                <KanbanSessionConversationView
                  workspaceId={workspace.id}
                  sessionId={visibleSession.id}
                  interactive={true}
                />
              </div>
              <div
                data-testid="running-hidden-slot"
                style={{ display: 'none' }}
              >
                <KanbanSessionConversationView
                  workspaceId={workspace.id}
                  sessionId={runningHiddenSession.id}
                  interactive={true}
                />
              </div>
              {hiddenSessions
                .slice(0, mountedHiddenCount)
                .map((session, index) => (
                  <div
                    key={session.id}
                    data-testid={`hidden-slot-${index}`}
                    style={
                      index === 0 && revealFirstHidden
                        ? undefined
                        : { display: 'none' }
                    }
                  >
                    <KanbanSessionConversationView
                      workspaceId={workspace.id}
                      sessionId={session.id}
                      interactive={true}
                    />
                  </div>
                ))}
            </KanbanSessionConversationPlacementProvider>
          </QueryClientProvider>
        </MemoryRouter>
      );
    }

    virtualizedListRenderLogsPanel.enabled = true;
    try {

      // First mount visible + running-hidden + 1 hidden slot so we can attach a
      // scroller with scrollTop on hidden-0 while it is still mounted.
      const { rerender } = render(
        <LruHarness mountedHiddenCount={1} revealFirstHidden={false} />
      );
      const hidden0List = screen
        .getByTestId('hidden-slot-0')
        .querySelector('[data-testid="virtualized-list"]');
      expect(hidden0List).not.toBeNull();
      const hidden0Logs = hidden0List?.querySelector<HTMLElement>(
        '[data-panel="conversation-logs"]'
      );
      expect(hidden0Logs).not.toBeNull();
      hidden0Logs!.scrollTop = 920;

      // Now mount all hiddenCount (> MAX_INACTIVE_HIDDEN_PORTALS) hidden slots.
      rerender(
        <LruHarness
          mountedHiddenCount={hiddenCount}
          revealFirstHidden={false}
        />
      );

      // Visible slot and running hidden slot MUST remain mounted.
      expect(
        screen
          .getByTestId('visible-slot')
          .querySelector('[data-testid="virtualized-list"]')
      ).not.toBeNull();
      expect(
        screen
          .getByTestId('running-hidden-slot')
          .querySelector('[data-testid="virtualized-list"]')
      ).not.toBeNull();

      // Oldest 3 inactive hidden slots (hidden-0..hidden-2) must be evicted.
      for (let i = 0; i < 3; i += 1) {
        expect(
          screen
            .getByTestId(`hidden-slot-${i}`)
            .querySelector('[data-testid="virtualized-list"]')
        ).toBeNull();
      }
      // Newest MAX_INACTIVE_HIDDEN_PORTALS hidden slots remain mounted.
      for (let i = 3; i < hiddenCount; i += 1) {
        expect(
          screen
            .getByTestId(`hidden-slot-${i}`)
            .querySelector('[data-testid="virtualized-list"]')
        ).not.toBeNull();
      }

      // Reveal hidden-0 and trigger its IntersectionObserver -> portal resurrects cleanly.
      rerender(
        <LruHarness
          mountedHiddenCount={hiddenCount}
          revealFirstHidden={true}
        />
      );
      const slot0Target = screen
        .getByTestId('hidden-slot-0')
        .firstElementChild as Element;
      const observerCb = intersectionObservers.get(slot0Target);
      expect(observerCb).toBeDefined();
      act(() => {
        observerCb?.(
          [{ isIntersecting: true } as IntersectionObserverEntry],
          {} as IntersectionObserver
        );
      });

      const resurrectedList = screen
        .getByTestId('hidden-slot-0')
        .querySelector('[data-testid="virtualized-list"]');
      expect(resurrectedList).not.toBeNull();
      expect(resurrectedList).toHaveTextContent(`${workspace.id}:hidden-0`);
      const resurrectedLogs = resurrectedList?.querySelector<HTMLElement>(
        '[data-panel="conversation-logs"]'
      );
      expect(resurrectedLogs).not.toBeNull();
      expect(resurrectedLogs?.scrollTop).toBe(920);
    } finally {
      virtualizedListRenderLogsPanel.enabled = false;
      globalThis.IntersectionObserver = originalIntersectionObserver;
    }
  });

  it('renders the back-to-bottom button without backdrop-filter tahoe-popover class', () => {
    const workspace = createWorkspace('workspace-back-to-bottom');
    const session = createSession('session-back-to-bottom', workspace.id);
    useWorkspaceSessionsMock.mockReturnValue({
      sessions: [session],
      selectedSession: session,
      selectedSessionId: session.id,
      selectSession: vi.fn(),
      selectLatestSession: vi.fn(),
      isLoading: false,
      isNewSessionMode: false,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession: vi.fn(),
    });

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    queryClient.setQueryData(['taskAttempt', workspace.id], workspace);
    queryClient.setQueryData(['session', session.id], session);

    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <KanbanSessionConversationPlacementProvider>
            <KanbanSessionConversationView
              workspaceId={workspace.id}
              sessionId={session.id}
              interactive={true}
            />
          </KanbanSessionConversationPlacementProvider>
        </QueryClientProvider>
      </MemoryRouter>
    );

    act(() => {
      virtualizedListAtBottomHandlers.latest?.(false);
    });

    const backToBottomButton = screen.getByRole('button');
    expect(backToBottomButton.className).not.toContain('tahoe-popover');
    virtualizedListScrollToBottomMock.mockClear();
    fireEvent.click(backToBottomButton);
    expect(virtualizedListScrollToBottomMock).toHaveBeenCalledWith('auto');
  });

  it('keeps VirtualizedList and TaskFollowUpSection mounted without remounting when a new session acquires its sessionId on first send (Issue #150)', () => {
    const workspace = createWorkspace('workspace-first-send');
    const createdSession = createSession('session-first-send', workspace.id);
    useWorkspaceSessionsMock.mockReturnValue({
      sessions: [],
      selectedSession: undefined,
      selectedSessionId: undefined,
      selectSession: vi.fn(),
      selectLatestSession: vi.fn(),
      isLoading: false,
      isNewSessionMode: true,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession: vi.fn(),
    });

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    queryClient.setQueryData(['taskAttempt', workspace.id], workspace);

    const { rerender } = render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <KanbanSessionConversationView
            workspaceId={workspace.id}
            sessionId={undefined}
            embedded={true}
            interactive={true}
          />
        </QueryClientProvider>
      </MemoryRouter>
    );

    const listBefore = screen.getByTestId('virtualized-list');
    const followUpBefore = screen.getByTestId('follow-up-section');
    const dockBefore = screen.getByTestId('conversation-floating-composer-dock');
    expect(listBefore).toHaveTextContent(`${workspace.id}:none`);

    // First send creates the session and transitions sessionId from undefined -> session-first-send
    queryClient.setQueryData(['session', createdSession.id], createdSession);
    useWorkspaceSessionsMock.mockReturnValue({
      sessions: [createdSession],
      selectedSession: createdSession,
      selectedSessionId: createdSession.id,
      selectSession: vi.fn(),
      selectLatestSession: vi.fn(),
      isLoading: false,
      isNewSessionMode: false,
      isPendingNewSessionMode: false,
      requestNewSession: vi.fn(),
      confirmNewSession: vi.fn(),
      cancelNewSession: vi.fn(),
      startNewSession: vi.fn(),
    });

    rerender(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <KanbanSessionConversationView
            workspaceId={workspace.id}
            sessionId={createdSession.id}
            embedded={true}
            interactive={true}
          />
        </QueryClientProvider>
      </MemoryRouter>
    );

    const listAfter = screen.getByTestId('virtualized-list');
    const followUpAfter = screen.getByTestId('follow-up-section');
    const dockAfter = screen.getByTestId('conversation-floating-composer-dock');
    expect(listAfter).toBe(listBefore);
    expect(followUpAfter).toBe(followUpBefore);
    expect(dockAfter).toBe(dockBefore);
    expect(listAfter).toHaveTextContent(
      `${workspace.id}:${createdSession.id}`
    );
  });
});
