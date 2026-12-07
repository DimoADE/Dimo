import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { Project, SessionExtraDirectoryView } from 'shared/types';
import type { ConversationTimelineTurn } from '@/features/conversation/conversationStore';
import {
  CrossDirectorySandboxNotice,
  extractLatestCrossDirectorySandboxBlocked,
} from './CrossDirectorySandboxNotice';

const mocks = vi.hoisted(() => ({
  listExtraDirectories: vi.fn(),
  addExtraDirectory: vi.fn(),
  getAllProjects: vi.fn(),
  toastSuccess: vi.fn(),
  toastError: vi.fn(),
}));

vi.mock('@/lib/api', () => ({
  sessionsApi: {
    listExtraDirectories: (...args: unknown[]) =>
      mocks.listExtraDirectories(...args),
    addExtraDirectory: (...args: unknown[]) => mocks.addExtraDirectory(...args),
  },
  projectsApi: {
    getAll: (...args: unknown[]) => mocks.getAllProjects(...args),
  },
}));

vi.mock('@/lib/backendTransport', () => ({
  configuredBackendTransport: {
    listen: vi.fn().mockResolvedValue(() => {}),
  },
}));

vi.mock('@/components/ui/toast', () => ({
  toast: {
    success: (...args: unknown[]) => mocks.toastSuccess(...args),
    error: (...args: unknown[]) => mocks.toastError(...args),
  },
}));

function makeAssistantBlockedTurn(
  targetPath: string,
  turnId = 'turn-2'
): ConversationTimelineTurn {
  return {
    key: turnId,
    phase: 'settled',
    revision: 1n,
    turn: {
      id: turnId,
      role: 'assistant',
      timestamp: '2026-12-03T00:00:00Z',
      blocks: [
        {
          type: 'tool_use',
          tool_use_id: 'call-1',
          tool_name: 'fileChange',
          status: 'failed',
          meta: {
            crossDirectorySandboxBlocked: {
              targetPath,
              reason: 'Read-only file system',
              toolName: 'fileChange',
              toolCallId: 'call-1',
            },
          },
        },
      ],
    },
  };
}

function makeUserTurn(turnId = 'turn-1'): ConversationTimelineTurn {
  return {
    key: turnId,
    phase: 'settled',
    revision: 1n,
    turn: {
      id: turnId,
      role: 'user',
      timestamp: '2026-12-03T00:00:00Z',
      blocks: [{ type: 'text', text: 'Update sibling repo' }],
    },
  };
}

function makeProject(overrides: Partial<Project>): Project {
  return {
    id: 'proj-backend',
    name: 'Backend',
    root_path: '/workspace/backend',
    parent_project_id: null,
    hidden: false,
    is_git: true,
    default_agent_working_dir: null,
    default_main_branch: 'main',
    created_at: new Date('2026-01-01T00:00:00Z'),
    updated_at: new Date('2026-01-01T00:00:00Z'),
    is_home: false,
    ...overrides,
  };
}

function renderNotice(
  props: Partial<React.ComponentProps<typeof CrossDirectorySandboxNotice>> = {}
) {
  const queryClient = new QueryClient({
    defaultOptions: {
      queries: { retry: false },
    },
  });
  return render(
    <QueryClientProvider client={queryClient}>
      <CrossDirectorySandboxNotice
        sessionId="sess-1"
        workingDir="/workspace/frontend"
        timeline={[
          makeUserTurn('turn-1'),
          makeAssistantBlockedTurn('/workspace/backend/src/lib.rs', 'turn-2'),
        ]}
        {...props}
      />
    </QueryClientProvider>
  );
}

describe('extractLatestCrossDirectorySandboxBlocked', () => {
  it('extracts blocked metadata from the latest assistant tool_use block', () => {
    const finding = extractLatestCrossDirectorySandboxBlocked([
      makeUserTurn('turn-1'),
      makeAssistantBlockedTurn('/workspace/backend/src/lib.rs', 'turn-2'),
    ]);
    expect(finding).toEqual({
      key: 'turn-2:call-1:/workspace/backend/src/lib.rs',
      targetPath: '/workspace/backend/src/lib.rs',
      reason: 'Read-only file system',
      toolName: 'fileChange',
      toolCallId: 'call-1',
    });
  });

  it('ignores stale blocked tool calls from earlier turns after a newer user turn', () => {
    const finding = extractLatestCrossDirectorySandboxBlocked([
      makeUserTurn('turn-1'),
      makeAssistantBlockedTurn('/workspace/backend/src/lib.rs', 'turn-2'),
      makeUserTurn('turn-3'),
      {
        key: 'turn-4',
        phase: 'settled',
        revision: 1n,
        turn: {
          id: 'turn-4',
          role: 'assistant',
          timestamp: '2026-12-03T00:01:00Z',
          blocks: [{ type: 'text', text: 'All done.' }],
        },
      },
    ]);
    expect(finding).toBeNull();
  });
});

describe('CrossDirectorySandboxNotice', () => {
  beforeEach(() => {
    mocks.listExtraDirectories.mockReset();
    mocks.addExtraDirectory.mockReset();
    mocks.getAllProjects.mockReset();
    mocks.toastSuccess.mockReset();
    mocks.toastError.mockReset();
    mocks.listExtraDirectories.mockResolvedValue([]);
    mocks.getAllProjects.mockResolvedValue([makeProject({})]);
  });

  it('shows recovery bar for blocked external project and invokes addExtraDirectory and retry on click', async () => {
    const user = userEvent.setup();
    const onRetry = vi.fn();
    const updatedDirs: SessionExtraDirectoryView[] = [
      {
        id: 'dir-backend',
        session_id: 'sess-1',
        target_project_id: 'proj-backend',
        path: '/workspace/backend',
        display_name: 'Backend',
        is_git: true,
        path_exists: true,
        access_mode: 'read_write',
        source: 'session_override',
      },
    ];
    mocks.addExtraDirectory.mockResolvedValue(updatedDirs);

    renderNotice({ onRetry });

    const notice = await screen.findByTestId('cross-directory-sandbox-notice');
    expect(notice).toHaveTextContent('Backend');

    await user.click(screen.getByTestId('cross-directory-sandbox-link-btn'));

    await waitFor(() => {
      expect(mocks.addExtraDirectory).toHaveBeenCalledWith('sess-1', {
        targetProjectId: 'proj-backend',
        path: null,
        persistToProject: false,
      });
    });
    expect(onRetry).toHaveBeenCalledTimes(1);
    expect(mocks.toastSuccess).toHaveBeenCalledTimes(1);
    await waitFor(() => {
      expect(
        screen.queryByTestId('cross-directory-sandbox-notice')
      ).not.toBeInTheDocument();
    });
  });

  it('hides automatically when the blocked path is already linked in session extra directories', async () => {
    mocks.listExtraDirectories.mockResolvedValue([
      {
        id: 'dir-backend',
        session_id: 'sess-1',
        target_project_id: 'proj-backend',
        path: '/workspace/backend',
        display_name: 'Backend',
        is_git: true,
        path_exists: true,
        access_mode: 'read_write',
        source: 'session_override',
      },
    ]);

    renderNotice();

    await waitFor(() => {
      expect(mocks.listExtraDirectories).toHaveBeenCalledWith('sess-1');
    });
    expect(
      screen.queryByTestId('cross-directory-sandbox-notice')
    ).not.toBeInTheDocument();
  });

  it('links parent directory when blocked path is outside all imported projects and dismisses cleanly', async () => {
    const user = userEvent.setup();
    mocks.getAllProjects.mockResolvedValue([]);
    mocks.addExtraDirectory.mockResolvedValue([
      {
        id: 'dir-ext',
        session_id: 'sess-1',
        target_project_id: null,
        path: '/external/shared',
        display_name: 'shared',
        is_git: false,
        path_exists: true,
        access_mode: 'read_write',
        source: 'session_override',
      },
    ]);

    renderNotice({
      timeline: [
        makeUserTurn('turn-1'),
        makeAssistantBlockedTurn('/external/shared/config.toml', 'turn-2'),
      ],
    });

    expect(
      await screen.findByTestId('cross-directory-sandbox-notice')
    ).toHaveTextContent('shared');

    await user.click(screen.getByTestId('cross-directory-sandbox-link-btn'));
    await waitFor(() => {
      expect(mocks.addExtraDirectory).toHaveBeenCalledWith('sess-1', {
        targetProjectId: null,
        path: '/external/shared',
        persistToProject: false,
      });
    });
    expect(mocks.toastSuccess).toHaveBeenCalledTimes(1);
  });

  it('can be dismissed by the user', async () => {
    const user = userEvent.setup();
    renderNotice();

    expect(
      await screen.findByTestId('cross-directory-sandbox-notice')
    ).toBeInTheDocument();

    await user.click(screen.getByTestId('cross-directory-sandbox-dismiss-btn'));
    expect(
      screen.queryByTestId('cross-directory-sandbox-notice')
    ).not.toBeInTheDocument();
  });

  it('guards against duplicate clicks while linking and ignores stale session after session switch', async () => {
    const user = userEvent.setup();
    const deferred: {
      resolve?: (value: SessionExtraDirectoryView[]) => void;
    } = {};
    mocks.addExtraDirectory.mockImplementation(
      () =>
        new Promise<SessionExtraDirectoryView[]>((resolve) => {
          deferred.resolve = resolve;
        })
    );
    const onRetry = vi.fn();

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    const timeline = [
      makeUserTurn('turn-1'),
      makeAssistantBlockedTurn('/workspace/backend/src/lib.rs', 'turn-2'),
    ];
    const { rerender } = render(
      <QueryClientProvider client={queryClient}>
        <CrossDirectorySandboxNotice
          sessionId="sess-1"
          workingDir="/workspace/frontend"
          timeline={timeline}
          onRetry={onRetry}
        />
      </QueryClientProvider>
    );

    const linkBtn = await screen.findByTestId(
      'cross-directory-sandbox-link-btn'
    );
    await user.click(linkBtn);
    await user.click(linkBtn);
    expect(mocks.addExtraDirectory).toHaveBeenCalledTimes(1);

    rerender(
      <QueryClientProvider client={queryClient}>
        <CrossDirectorySandboxNotice
          sessionId="sess-2"
          workingDir="/workspace/frontend"
          timeline={timeline}
          onRetry={onRetry}
        />
      </QueryClientProvider>
    );

    deferred.resolve?.([
      {
        id: 'dir-backend',
        session_id: 'sess-1',
        target_project_id: 'proj-backend',
        path: '/workspace/backend',
        display_name: 'Backend',
        is_git: true,
        path_exists: true,
        access_mode: 'read_write',
        source: 'session_override',
      },
    ]);

    await waitFor(() => {
      expect(mocks.listExtraDirectories).toHaveBeenCalledWith('sess-2');
    });
    expect(onRetry).not.toHaveBeenCalled();
    expect(mocks.toastSuccess).not.toHaveBeenCalled();
  });

  it('catches rejected onRetry promises and reports via toast.error without unhandled rejection', async () => {
    const user = userEvent.setup();
    mocks.addExtraDirectory.mockResolvedValue([
      {
        id: 'dir-backend',
        session_id: 'sess-1',
        target_project_id: 'proj-backend',
        path: '/workspace/backend',
        display_name: 'Backend',
        is_git: true,
        path_exists: true,
        access_mode: 'read_write',
        source: 'session_override',
      },
    ]);
    const onRetry = vi
      .fn()
      .mockRejectedValue(new Error('Failed to send retry prompt'));

    renderNotice({ onRetry });

    const linkBtn = await screen.findByTestId(
      'cross-directory-sandbox-link-btn'
    );
    await user.click(linkBtn);

    await waitFor(() => {
      expect(onRetry).toHaveBeenCalledTimes(1);
      expect(mocks.toastError).toHaveBeenCalledWith(
        'Failed to send retry prompt'
      );
    });
  });
});
