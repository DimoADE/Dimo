import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router-dom';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  Project,
  ProjectLinkView,
  RepoWithTargetBranch,
  SessionExtraDirectoryView,
} from 'shared/types';
import {
  normalizePathKey,
  resolveAdditionalDirectoriesSupported,
  SessionLinkedDirectoriesPopover,
} from './SessionLinkedDirectoriesPopover';

const mocks = vi.hoisted(() => ({
  listExtraDirectories: vi.fn(),
  addExtraDirectory: vi.fn(),
  removeExtraDirectory: vi.fn(),
  getAllProjects: vi.fn(),
  listProjectLinks: vi.fn(),
  getAttemptRepos: vi.fn(),
  addLinkedRepo: vi.fn(),
  openSettingsSurface: vi.fn(),
  folderPickerShow: vi.fn(),
  conversationDetail: vi.fn(),
  listen: vi.fn(),
  listeners: new Map<string, (payload: unknown) => void>(),
  toastSuccess: vi.fn(),
  toastError: vi.fn(),
}));

vi.mock('@/lib/api', () => ({
  sessionsApi: {
    listExtraDirectories: (...args: unknown[]) =>
      mocks.listExtraDirectories(...args),
    addExtraDirectory: (...args: unknown[]) => mocks.addExtraDirectory(...args),
    removeExtraDirectory: (...args: unknown[]) =>
      mocks.removeExtraDirectory(...args),
  },
  projectsApi: {
    getAll: (...args: unknown[]) => mocks.getAllProjects(...args),
    listLinks: (...args: unknown[]) => mocks.listProjectLinks(...args),
  },
  attemptsApi: {
    getRepos: (...args: unknown[]) => mocks.getAttemptRepos(...args),
    addLinkedRepo: (...args: unknown[]) => mocks.addLinkedRepo(...args),
  },
  openSettingsSurface: (...args: unknown[]) =>
    mocks.openSettingsSurface(...args),
}));

vi.mock('@/components/ui/toast', () => ({
  toast: {
    success: (...args: unknown[]) => mocks.toastSuccess(...args),
    error: (...args: unknown[]) => mocks.toastError(...args),
  },
}));

vi.mock('@/features/conversation/conversationApi', () => ({
  conversationApi: {
    detail: (...args: unknown[]) => mocks.conversationDetail(...args),
  },
}));

vi.mock('@/components/dialogs', () => ({
  FolderPickerDialog: {
    show: (...args: unknown[]) => mocks.folderPickerShow(...args),
  },
}));

vi.mock('@/lib/backendTransport', () => ({
  configuredBackendTransport: {
    listen: (...args: unknown[]) => mocks.listen(...args),
  },
}));

function makeDir(
  overrides: Partial<SessionExtraDirectoryView>
): SessionExtraDirectoryView {
  return {
    id: 'dir-1',
    session_id: 'sess-1',
    target_project_id: null,
    path: '/workspace/other',
    display_name: 'other',
    is_git: true,
    path_exists: true,
    access_mode: 'read_write',
    source: 'session_override',
    ...overrides,
  };
}

function makeProject(overrides: Partial<Project>): Project {
  return {
    id: 'proj-2',
    name: 'Backend API',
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

function renderPopover(
  props: Partial<
    React.ComponentProps<typeof SessionLinkedDirectoriesPopover>
  > = {}
) {
  const queryClient = new QueryClient({
    defaultOptions: {
      queries: { retry: false },
    },
  });
  return {
    queryClient,
    ...render(
      <QueryClientProvider client={queryClient}>
        <MemoryRouter>
          <SessionLinkedDirectoriesPopover
            sessionId="sess-1"
            projectId="proj-1"
            additionalDirectoriesSupported={true}
            {...props}
          />
        </MemoryRouter>
      </QueryClientProvider>
    ),
  };
}

describe('SessionLinkedDirectoriesPopover', () => {
  beforeEach(() => {
    mocks.listExtraDirectories.mockReset();
    mocks.addExtraDirectory.mockReset();
    mocks.removeExtraDirectory.mockReset();
    mocks.getAllProjects.mockReset();
    mocks.listProjectLinks.mockReset();
    mocks.getAttemptRepos.mockReset();
    mocks.addLinkedRepo.mockReset();
    mocks.openSettingsSurface.mockReset();
    mocks.folderPickerShow.mockReset();
    mocks.conversationDetail.mockReset();
    mocks.toastSuccess.mockReset();
    mocks.toastError.mockReset();
    mocks.listeners.clear();
    mocks.listen.mockImplementation(
      async (eventName: string, handler: (payload: unknown) => void) => {
        mocks.listeners.set(eventName, handler);
        return () => {
          mocks.listeners.delete(eventName);
        };
      }
    );
  });

  it('lists project links as read-only with Manage link and session overrides as removable', async () => {
    const user = userEvent.setup();
    const projectLink = makeDir({
      id: 'link-proj',
      target_project_id: 'proj-2',
      path: '/workspace/backend',
      display_name: 'Backend API',
      source: 'project_link',
      path_exists: false,
    });
    const sessionOverride = makeDir({
      id: 'ov-1',
      path: '/workspace/docs',
      display_name: 'Docs',
      is_git: false,
      source: 'session_override',
    });

    mocks.listExtraDirectories.mockResolvedValue([
      projectLink,
      sessionOverride,
    ]);
    mocks.removeExtraDirectory.mockResolvedValue([projectLink]);

    renderPopover();

    const trigger = await screen.findByTestId('composer-footer-linked-dirs');
    await waitFor(() => {
      expect(
        screen.getByTestId('composer-footer-linked-dirs-count')
      ).toHaveTextContent('2');
    });

    await user.click(trigger);

    expect(
      screen.getByTestId('linked-dirs-project-section')
    ).toBeInTheDocument();
    expect(screen.getByText('Backend API')).toBeInTheDocument();
    expect(screen.queryByTestId('linked-dir-remove-link-proj')).toBeNull();
    expect(
      screen.getByLabelText(/路径不存在|Path Missing/i)
    ).toBeInTheDocument();

    expect(
      screen.getByTestId('linked-dirs-session-section')
    ).toBeInTheDocument();
    expect(screen.getByText('Docs')).toBeInTheDocument();

    await user.click(screen.getByTestId('linked-dir-remove-ov-1'));
    expect(mocks.removeExtraDirectory).toHaveBeenCalledWith('sess-1', 'ov-1');
    await waitFor(() => {
      expect(screen.queryByText('Docs')).not.toBeInTheDocument();
    });

    await user.click(screen.getByTestId('linked-dirs-manage-project'));
    expect(mocks.openSettingsSurface).toHaveBeenCalledWith(
      expect.any(Function),
      '/settings/projects?projectId=proj-1'
    );
  });

  it('adds an existing imported project via the inline picker', async () => {
    const user = userEvent.setup();
    mocks.listExtraDirectories.mockResolvedValue([]);
    mocks.getAllProjects.mockResolvedValue([
      makeProject({ id: 'proj-1', name: 'Current App', root_path: '/cur' }),
      makeProject({
        id: 'proj-2',
        name: 'Backend API',
        root_path: '/workspace/backend',
      }),
      makeProject({
        id: 'proj-3',
        name: 'Shared UI',
        root_path: '/workspace/ui',
      }),
    ]);
    const added = makeDir({
      id: 'ov-backend',
      target_project_id: 'proj-2',
      path: '/workspace/backend',
      display_name: 'Backend API',
      source: 'session_override',
    });
    mocks.addExtraDirectory.mockResolvedValue([added]);

    renderPopover();

    const trigger = screen.getByTestId('composer-footer-linked-dirs');
    expect(
      screen.queryByTestId('composer-footer-linked-dirs-count')
    ).not.toBeInTheDocument();

    await user.click(trigger);
    await user.click(screen.getByTestId('linked-dirs-add-project-btn'));

    expect(
      await screen.findByTestId('linked-dirs-project-option-proj-2')
    ).toBeInTheDocument();
    expect(
      screen.queryByTestId('linked-dirs-project-option-proj-1')
    ).not.toBeInTheDocument();

    await user.type(
      screen.getByRole('textbox'),
      'Backend'
    );
    expect(
      screen.queryByTestId('linked-dirs-project-option-proj-3')
    ).not.toBeInTheDocument();

    await user.click(screen.getByTestId('linked-dirs-project-option-proj-2'));
    expect(mocks.addExtraDirectory).toHaveBeenCalledWith('sess-1', {
      targetProjectId: 'proj-2',
      persistToProject: false,
    });
    expect(await screen.findByText('Backend API')).toBeInTheDocument();
  });

  it('adds an external folder via FolderPickerDialog', async () => {
    const user = userEvent.setup();
    mocks.listExtraDirectories.mockResolvedValue([]);
    mocks.folderPickerShow.mockResolvedValue('/external/shared-config');
    mocks.addExtraDirectory.mockResolvedValue([
      makeDir({
        id: 'ov-ext',
        path: '/external/shared-config',
        display_name: 'shared-config',
        is_git: false,
        source: 'session_override',
      }),
    ]);

    renderPopover();

    await user.click(screen.getByTestId('composer-footer-linked-dirs'));
    await user.click(screen.getByTestId('linked-dirs-choose-folder-btn'));

    await waitFor(() => {
      expect(mocks.folderPickerShow).toHaveBeenCalled();
      expect(mocks.addExtraDirectory).toHaveBeenCalledWith('sess-1', {
        path: '/external/shared-config',
        persistToProject: false,
      });
    });
    expect(await screen.findByText('shared-config')).toBeInTheDocument();
  });

  it('shows the ACP unsupported capability notice when additionalDirectoriesSupported is false and directories exist', async () => {
    const user = userEvent.setup();
    mocks.listExtraDirectories.mockResolvedValue([
      makeDir({
        id: 'ov-1',
        path: '/workspace/other',
        display_name: 'Other',
      }),
    ]);

    renderPopover({ additionalDirectoriesSupported: false });

    await waitFor(() => {
      expect(
        screen.getByTestId('composer-footer-linked-dirs-count')
      ).toHaveTextContent('1');
    });

    await user.click(screen.getByTestId('composer-footer-linked-dirs'));
    expect(
      screen.getByTestId('linked-dirs-acp-unsupported')
    ).toBeInTheDocument();
  });

  it('refetches when session-extra-directories-changed event fires', async () => {
    mocks.listExtraDirectories
      .mockResolvedValueOnce([])
      .mockResolvedValueOnce([
        makeDir({
          id: 'ov-live',
          path: '/workspace/live',
          display_name: 'live',
        }),
      ]);

    renderPopover();

    await waitFor(() => {
      expect(mocks.listExtraDirectories).toHaveBeenCalledTimes(1);
      expect(
        mocks.listeners.has('session-extra-directories-changed')
      ).toBe(true);
    });

    act(() => {
      mocks.listeners.get('session-extra-directories-changed')?.({
        session_id: 'sess-1',
        effective_count: 1,
      });
    });

    await waitFor(() => {
      expect(
        screen.getByTestId('composer-footer-linked-dirs-count')
      ).toHaveTextContent('1');
    });
  });

  it('renders visible pathMissing text with accessible warning text token beside icon', async () => {
    const user = userEvent.setup();
    mocks.listExtraDirectories.mockResolvedValue([
      makeDir({
        id: 'missing-1',
        path: '/workspace/gone',
        display_name: 'GoneRepo',
        path_exists: false,
      }),
    ]);

    renderPopover();
    await user.click(await screen.findByTestId('composer-footer-linked-dirs'));

    const missingBadge = screen.getByTestId('linked-dir-missing-missing-1');
    expect(missingBadge).toHaveTextContent(/路径不存在|Path Missing/i);
    expect(missingBadge).toHaveClass('text-[var(--status-warning-text)]');
  });

  it('does not show false-positive ACP unsupported warning for unbound or native sessions, and shows it for established unsupported ACP sessions', async () => {
    const user = userEvent.setup();
    mocks.listExtraDirectories.mockResolvedValue([
      makeDir({
        id: 'ov-1',
        path: '/workspace/other',
        display_name: 'Other',
      }),
    ]);
    mocks.conversationDetail.mockResolvedValueOnce({
      summary: { agent_id: 'claude_code' },
      active_binding: {
        id: 'bind-1',
        agent_type: 'claude_code',
        working_dir: '/workspace/main',
        acp_session_id: null,
        status: 'pending',
        capabilities: {
          additional_directories: false,
        },
        delegation_mcp_delivered: false,
      },
    });

    const first = renderPopover({ additionalDirectoriesSupported: undefined });
    await user.click(await screen.findByTestId('composer-footer-linked-dirs'));
    await waitFor(() => {
      expect(mocks.conversationDetail).toHaveBeenCalledWith('sess-1', {
        tailTurns: 1,
      });
    });
    expect(
      screen.queryByTestId('linked-dirs-acp-unsupported')
    ).not.toBeInTheDocument();
    first.unmount();

    mocks.conversationDetail.mockResolvedValueOnce({
      summary: { agent_id: 'custom_acp' },
      active_binding: {
        id: 'bind-2',
        agent_type: 'custom_acp',
        working_dir: '/workspace/main',
        acp_session_id: 'acp-live-123',
        status: 'ready',
        capabilities: {
          additional_directories: false,
        },
        delegation_mcp_delivered: false,
      },
    });

    renderPopover({
      sessionId: 'sess-acp',
      additionalDirectoriesSupported: undefined,
    });
    await user.click(await screen.findByTestId('composer-footer-linked-dirs'));
    expect(
      await screen.findByTestId('linked-dirs-acp-unsupported')
    ).toBeInTheDocument();
  });

  it('guards handleChooseFolder against session switch while FolderPickerDialog is open', async () => {
    const user = userEvent.setup();
    let resolvePicker: ((value: string | null) => void) | null = null;
    mocks.listExtraDirectories.mockResolvedValue([]);
    mocks.folderPickerShow.mockImplementation(
      () =>
        new Promise<string | null>((resolve) => {
          resolvePicker = resolve;
        })
    );

    const { rerender, queryClient } = renderPopover({ sessionId: 'sess-1' });
    await user.click(screen.getByTestId('composer-footer-linked-dirs'));
    await user.click(screen.getByTestId('linked-dirs-choose-folder-btn'));
    expect(mocks.folderPickerShow).toHaveBeenCalledTimes(1);

    rerender(
      <QueryClientProvider client={queryClient}>
        <MemoryRouter>
          <SessionLinkedDirectoriesPopover
            sessionId="sess-2"
            projectId="proj-1"
            additionalDirectoriesSupported={true}
          />
        </MemoryRouter>
      </QueryClientProvider>
    );

    await act(async () => {
      resolvePicker?.('/external/switched-dir');
    });

    expect(mocks.addExtraDirectory).not.toHaveBeenCalled();
  });

  it('normalizes root paths, Windows extended paths, and resolves native capability safely', () => {
    expect(normalizePathKey('/')).toBe('/');
    expect(normalizePathKey('///')).toBe('/');
    expect(normalizePathKey('\\\\?\\C:\\')).toBe('c:/');
    expect(normalizePathKey('\\\\?\\C:\\Users\\Dev\\Repo\\')).toBe(
      'c:/users/dev/repo'
    );
    expect(normalizePathKey('\\\\?\\UNC\\Server\\Share\\Dir\\')).toBe(
      '//server/share/dir'
    );

    expect(
      resolveAdditionalDirectoriesSupported({
        agentId: 'codex',
        binding: null,
      })
    ).toBe(true);
    expect(
      resolveAdditionalDirectoriesSupported({
        agentId: 'custom_acp',
        binding: {
          id: 'b-1',
          agent_type: 'custom_acp',
          working_dir: '/repo',
          acp_session_id: null,
          status: 'pending',
          capabilities: {
            protocol_version: 'acp-v1',
            prompt: {
              text: true,
              image: false,
              audio: false,
              resource: false,
              resource_link: false,
            },
            load_session: false,
            resume_session: false,
            close_session: false,
            fork_session: false,
            list_sessions: false,
            delete_session: false,
            steering: false,
            delivery_channel: 'none',
            terminal: false,
            additional_directories: false,
            filesystem_requests: false,
            mcp_stdio: true,
            mcp_http: false,
            mcp_sse: false,
            auth_logout: false,
            auth_status: false,
            modes: [],
            config_options: [],
            available_commands: [],
          },
          delegation_mcp_delivered: false,
        },
      })
    ).toBeNull();
  });

  it('shows isolated members and allows adding unisolated linked git projects to worktree at runtime', async () => {
    const user = userEvent.setup();
    const primaryRepo: RepoWithTargetBranch = {
      id: 'repo-main',
      name: 'main-app',
      display_name: 'Main App',
      path: '/workspace/main',
      target_branch: 'main',
      member_dir_name: 'main-app',
      source_project_id: 'proj-1',
      is_primary: true,
      setup_script: null,
      cleanup_script: null,
      archive_script: null,
      copy_files: null,
      parallel_setup_script: false,
      dev_server_script: null,
      default_target_branch: 'main',
      default_working_dir: null,
      created_at: new Date('2026-01-01T00:00:00Z'),
      updated_at: new Date('2026-01-01T00:00:00Z'),
    };
    const joinedRepo: RepoWithTargetBranch = {
      ...primaryRepo,
      id: 'repo-backend',
      name: 'backend-api',
      display_name: 'Backend API',
      path: '/workspace/backend',
      target_branch: 'develop',
      member_dir_name: 'backend-api',
      source_project_id: 'proj-2',
      is_primary: false,
    };

    const projectLinkViews: ProjectLinkView[] = [
      {
        id: 'plink-1',
        project_id: 'proj-1',
        target_project_id: 'proj-2',
        resolved_path: '/workspace/backend',
        display_name: 'Backend API',
        is_git: true,
        path_exists: true,
        access_mode: 'read_write',
        sort_order: 0n,
      },
      {
        id: 'plink-docs',
        project_id: 'proj-1',
        target_project_id: 'proj-docs',
        resolved_path: '/workspace/docs',
        display_name: 'Docs',
        is_git: false,
        path_exists: true,
        access_mode: 'read_write',
        sort_order: 1n,
      },
    ];

    mocks.listExtraDirectories.mockResolvedValue([
      makeDir({
        id: 'dir-docs',
        target_project_id: 'proj-docs',
        path: '/workspace/docs',
        display_name: 'Docs',
        is_git: false,
        source: 'project_link',
      }),
    ]);
    mocks.listProjectLinks.mockResolvedValue(projectLinkViews);
    mocks.getAttemptRepos
      .mockResolvedValueOnce([primaryRepo])
      .mockResolvedValueOnce([primaryRepo, joinedRepo]);

    let resolveJoin: ((value: RepoWithTargetBranch) => void) | null = null;
    mocks.addLinkedRepo.mockImplementation(
      () =>
        new Promise<RepoWithTargetBranch>((resolve) => {
          resolveJoin = resolve;
        })
    );

    renderPopover({
      useWorktree: true,
      workspaceId: 'ws-1',
    });

    await user.click(await screen.findByTestId('composer-footer-linked-dirs'));

    expect(
      await screen.findByTestId('linked-dirs-isolated-section')
    ).toBeInTheDocument();
    expect(
      screen.getByTestId('linked-dir-isolated-repo-main')
    ).toHaveTextContent('Main App');
    expect(
      screen.getByTestId('linked-dirs-unisolated-section')
    ).toBeInTheDocument();
    expect(
      screen.getByTestId('linked-dir-unisolated-proj-2')
    ).toHaveTextContent('Backend API');
    // Non-git project link remains visible under From Project
    expect(
      screen.getByTestId('linked-dirs-project-section')
    ).toHaveTextContent('Docs');

    const joinBtn = screen.getByTestId('linked-dir-join-isolation-proj-2');
    await user.click(joinBtn);

    expect(mocks.addLinkedRepo).toHaveBeenCalledWith(
      'ws-1',
      'proj-2',
      undefined,
      'sess-1'
    );
    expect(joinBtn).toBeDisabled();

    await act(async () => {
      resolveJoin?.(joinedRepo);
    });

    await waitFor(() => {
      expect(
        screen.getByTestId('linked-dir-isolated-repo-backend')
      ).toHaveTextContent('Backend API');
      expect(
        screen.queryByTestId('linked-dir-unisolated-proj-2')
      ).not.toBeInTheDocument();
    });
    expect(mocks.toastSuccess).toHaveBeenCalledTimes(1);
  });

  it('shows toast error and restores button state when addLinkedRepo fails', async () => {
    const user = userEvent.setup();
    mocks.listExtraDirectories.mockResolvedValue([]);
    mocks.getAttemptRepos.mockResolvedValue([]);
    mocks.listProjectLinks.mockResolvedValue([
      {
        id: 'plink-1',
        project_id: 'proj-1',
        target_project_id: 'proj-2',
        resolved_path: '/workspace/backend',
        display_name: 'Backend API',
        is_git: true,
        path_exists: true,
        access_mode: 'read_write',
        sort_order: 0n,
      },
    ]);
    mocks.addLinkedRepo.mockRejectedValueOnce(new Error('Branch conflict'));

    renderPopover({
      useWorktree: true,
      workspaceId: 'ws-1',
    });

    await user.click(await screen.findByTestId('composer-footer-linked-dirs'));
    const joinBtn = await screen.findByTestId(
      'linked-dir-join-isolation-proj-2'
    );
    await user.click(joinBtn);

    await waitFor(() => {
      expect(mocks.toastError).toHaveBeenCalledTimes(1);
      expect(joinBtn).not.toBeDisabled();
    });
  });

  it('displays workspaceBranch on Isolated Members and falls back to repo.target_branch when omitted', async () => {
    const user = userEvent.setup();
    const isolatedRepo: RepoWithTargetBranch = {
      id: 'repo-main',
      name: 'main-app',
      display_name: 'Main App',
      path: '/workspace/main',
      target_branch: 'main',
      member_dir_name: 'main-app',
      source_project_id: 'proj-1',
      is_primary: true,
      setup_script: null,
      cleanup_script: null,
      archive_script: null,
      copy_files: null,
      parallel_setup_script: false,
      dev_server_script: null,
      default_target_branch: 'main',
      default_working_dir: null,
      created_at: new Date('2026-01-01T00:00:00Z'),
      updated_at: new Date('2026-01-01T00:00:00Z'),
    };
    mocks.listExtraDirectories.mockResolvedValue([]);
    mocks.listProjectLinks.mockResolvedValue([]);
    mocks.getAttemptRepos.mockResolvedValue([isolatedRepo]);

    const { rerender, queryClient } = renderPopover({
      useWorktree: true,
      workspaceId: 'ws-1',
      workspaceBranch: 'dimo/feat-bundle',
    });

    await user.click(await screen.findByTestId('composer-footer-linked-dirs'));

    const row = await screen.findByTestId('linked-dir-isolated-repo-main');
    expect(row).toHaveTextContent('dimo/feat-bundle');
    expect(row).not.toHaveTextContent(/\bmain\b/);

    rerender(
      <QueryClientProvider client={queryClient}>
        <MemoryRouter>
          <SessionLinkedDirectoriesPopover
            sessionId="sess-1"
            projectId="proj-1"
            workspaceId="ws-1"
            workspaceBranch={null}
            useWorktree={true}
            additionalDirectoriesSupported={true}
          />
        </MemoryRouter>
      </QueryClientProvider>
    );

    expect(
      screen.getByTestId('linked-dir-isolated-repo-main')
    ).toHaveTextContent('main');
  });

  it('includes unisolated linked git projects in the footer count badge in worktree mode', async () => {
    mocks.listExtraDirectories.mockResolvedValue([]);
    mocks.getAttemptRepos.mockResolvedValue([
      {
        id: 'repo-main',
        name: 'main-app',
        display_name: 'Main App',
        path: '/workspace/main',
        target_branch: 'main',
        member_dir_name: 'main-app',
        source_project_id: 'proj-1',
        is_primary: true,
        setup_script: null,
        cleanup_script: null,
        archive_script: null,
        copy_files: null,
        parallel_setup_script: false,
        dev_server_script: null,
        default_target_branch: 'main',
        default_working_dir: null,
        created_at: new Date('2026-01-01T00:00:00Z'),
        updated_at: new Date('2026-01-01T00:00:00Z'),
      },
    ]);
    mocks.listProjectLinks.mockResolvedValue([
      {
        id: 'plink-unisolated',
        project_id: 'proj-1',
        target_project_id: 'proj-2',
        resolved_path: '/workspace/backend',
        display_name: 'Backend API',
        is_git: true,
        path_exists: true,
        access_mode: 'read_write',
        sort_order: 0n,
      },
    ]);

    renderPopover({
      useWorktree: true,
      workspaceId: 'ws-1',
    });

    // 0 additional (non-primary) isolated repos + 1 unisolated linked git repo = 1
    await waitFor(() => {
      expect(
        screen.getByTestId('composer-footer-linked-dirs-count')
      ).toHaveTextContent('1');
    });
  });

  it('renders a Loader2 spinner icon instead of plain ellipsis text while loading projects', async () => {
    const user = userEvent.setup();
    mocks.listExtraDirectories.mockResolvedValue([]);
    mocks.getAllProjects.mockImplementation(() => new Promise(() => {}));

    renderPopover();

    await user.click(screen.getByTestId('composer-footer-linked-dirs'));
    await user.click(screen.getByTestId('linked-dirs-add-project-btn'));

    const loadingContainer = await screen.findByTestId(
      'linked-dirs-projects-loading'
    );
    const spinner = loadingContainer.querySelector('svg');
    expect(spinner).not.toBeNull();
    expect(spinner).toHaveClass('animate-spin');
    expect(loadingContainer.textContent).not.toContain('…');
  });
});
