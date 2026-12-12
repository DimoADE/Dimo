import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter, Route, Routes, useLocation } from 'react-router-dom';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  Config,
  Project,
  ProjectLinksChanged,
  ProjectLinkView,
} from 'shared/types';

import { ProjectDetailSettings } from './ProjectDetailSettings';
import { ProjectsSettings } from './ProjectsSettings';

const api = vi.hoisted(() => ({
  getAll: vi.fn(),
  deleteProject: vi.fn(),
  listLinks: vi.fn(),
  addLink: vi.fn(),
  removeLink: vi.fn(),
  getWorktreeSettings: vi.fn(),
  updateWorktreeSettings: vi.fn(),
  getCleanupStatus: vi.fn(),
  runCleanup: vi.fn(),
  getProjectWorkspaces: vi.fn(),
}));

const configMocks = vi.hoisted(() => ({
  config: {
    workspace_dir: '/workspace',
    git_branch_prefix: 'codex',
  } as Config | null,
  updateAndSaveConfig: vi.fn(),
}));

const confirmDialogShow = vi.hoisted(() => vi.fn());
const folderPickerShow = vi.hoisted(() => vi.fn());
const toastError = vi.hoisted(() => vi.fn());
const toastSuccess = vi.hoisted(() => vi.fn());
const listenHandlers = vi.hoisted(
  () => new Map<string, Set<(payload: unknown) => void>>()
);
const backendListen = vi.hoisted(() =>
  vi.fn(async (event: string, handler: (payload: unknown) => void) => {
    let handlers = listenHandlers.get(event);
    if (!handlers) {
      handlers = new Set();
      listenHandlers.set(event, handlers);
    }
    handlers.add(handler);
    return () => {
      handlers?.delete(handler);
    };
  })
);

vi.mock('./WorktreeProjectDetails', () => ({
  ProjectRepoCopyFiles: ({ projectId }: { projectId: string }) => (
    <div data-testid={`repo-copy-files-${projectId}`} />
  ),
  ProjectWorktreeList: ({ projectId }: { projectId: string }) => (
    <div data-testid={`worktree-list-${projectId}`} />
  ),
}));

vi.mock('@/lib/api', () => ({
  projectsApi: {
    getAll: api.getAll,
    delete: api.deleteProject,
    listLinks: api.listLinks,
    addLink: api.addLink,
    removeLink: api.removeLink,
  },
  worktreeSettingsApi: {
    get: api.getWorktreeSettings,
    update: api.updateWorktreeSettings,
    getCleanupStatus: api.getCleanupStatus,
    runCleanup: api.runCleanup,
  },
  attemptsApi: {
    getProjectWorkspaces: api.getProjectWorkspaces,
  },
}));

vi.mock('@/components/ConfigProvider', () => ({
  useOptionalUserSystem: () => ({
    config: configMocks.config,
    loading: false,
    updateAndSaveConfig: configMocks.updateAndSaveConfig,
  }),
}));

vi.mock('@/lib/backendTransport', () => ({
  backendListen,
}));

vi.mock('@/components/dialogs/shared/ConfirmDialog', () => ({
  ConfirmDialog: {
    show: confirmDialogShow,
  },
}));

vi.mock('@/components/dialogs/shared/FolderPickerDialog', () => ({
  FolderPickerDialog: {
    show: folderPickerShow,
  },
}));

vi.mock('@/components/ui/toast', () => ({
  toast: {
    error: toastError,
    success: toastSuccess,
    warning: vi.fn(),
    info: vi.fn(),
  },
}));

function makeProject(
  overrides: Partial<Project> & { id: string; name: string }
): Project {
  return {
    root_path: `/workspace/${overrides.name.toLowerCase()}`,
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

function makeLink(
  overrides: Partial<ProjectLinkView> & { id: string; project_id: string }
): ProjectLinkView {
  return {
    target_project_id: null,
    resolved_path: '/workspace/linked',
    display_name: 'linked',
    is_git: true,
    path_exists: true,
    access_mode: 'read_write',
    sort_order: 0n,
    ...overrides,
  };
}

function LocationProbe() {
  const { pathname, search } = useLocation();
  return <output data-testid="location-probe">{`${pathname}${search}`}</output>;
}

function renderProjectsSettings(initialEntry = '/settings/projects') {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return render(
    <QueryClientProvider client={queryClient}>
      <MemoryRouter initialEntries={[initialEntry]}>
        <Routes>
          <Route path="/settings/projects" element={<ProjectsSettings />} />
          <Route
            path="/settings/projects/:projectId"
            element={<ProjectDetailSettings />}
          />
          <Route
            path="/settings/projects/:projectId/:section"
            element={<ProjectDetailSettings />}
          />
        </Routes>
        <LocationProbe />
      </MemoryRouter>
    </QueryClientProvider>
  );
}

describe('ProjectsSettings & ProjectDetailSettings', () => {
  const homeProject = makeProject({
    id: 'proj-home',
    name: 'Home',
    root_path: '/home',
    is_home: true,
  });
  const hiddenProject = makeProject({
    id: 'proj-hidden',
    name: 'HiddenApp',
    root_path: '/workspace/hidden',
    hidden: true,
  });
  const frontendProject = makeProject({
    id: 'proj-frontend',
    name: 'Frontend',
    root_path: '/workspace/frontend',
    is_git: true,
    default_main_branch: 'main',
  });
  const backendProject = makeProject({
    id: 'proj-backend',
    name: 'Backend',
    root_path: '/workspace/backend',
    is_git: true,
    default_main_branch: 'develop',
  });
  const docsProject = makeProject({
    id: 'proj-docs',
    name: 'DesignDocs',
    root_path: '/workspace/design-docs',
    is_git: false,
    default_main_branch: null,
  });

  beforeEach(() => {
    HTMLElement.prototype.hasPointerCapture = vi.fn(() => false);
    HTMLElement.prototype.setPointerCapture = vi.fn();
    HTMLElement.prototype.scrollIntoView = vi.fn();
    Object.values(api).forEach((mock) => mock.mockReset());
    configMocks.updateAndSaveConfig.mockReset();
    configMocks.updateAndSaveConfig.mockResolvedValue(true);
    configMocks.config = {
      workspace_dir: '/workspace',
      git_branch_prefix: 'codex',
    } as Config;
    confirmDialogShow.mockReset();
    folderPickerShow.mockReset();
    toastError.mockReset();
    toastSuccess.mockReset();
    backendListen.mockClear();
    listenHandlers.clear();

    api.getAll.mockResolvedValue([
      homeProject,
      hiddenProject,
      frontendProject,
      backendProject,
      docsProject,
    ]);
    api.deleteProject.mockResolvedValue(undefined);
    api.listLinks.mockResolvedValue([]);
    api.getWorktreeSettings.mockResolvedValue({
      create_command: 'pnpm install',
      delete_command: 'pnpm run clean',
      cleanup_prompt_enabled: true,
      cleanup_prompt_threshold: 4,
    });
    api.getCleanupStatus.mockResolvedValue({
      current_count: 2,
      threshold: 4,
      should_prompt: false,
    });
    api.runCleanup.mockResolvedValue({
      cleaned_count: 0,
      skipped_protected_count: 0,
    });
    api.getProjectWorkspaces.mockResolvedValue([]);
    api.updateWorktreeSettings.mockImplementation(
      async (_projectId, settings) => settings
    );
  });

  it('shows unified global project settings (worktree dir, auto-cleanup, protection) above the project list without removed fields', async () => {
    const user = userEvent.setup();
    renderProjectsSettings('/settings/projects');

    // Global project settings are flat and directly visible.
    expect(await screen.findByDisplayValue('/workspace')).toBeInTheDocument();
    expect(
      screen.getByRole('heading', {
        name: /全局项目设置|Global Project Settings/i,
      })
    ).toBeInTheDocument();
    expect(
      screen.getByRole('heading', { name: /自动清理|Auto-cleanup/i })
    ).toBeInTheDocument();
    expect(
      screen.getByRole('heading', { name: /保护|Protection/i })
    ).toBeInTheDocument();

    // Removed settings must not appear.
    expect(
      screen.queryByText(/分支前缀|Branch prefix/i)
    ).not.toBeInTheDocument();
    expect(
      screen.queryByText(/默认勾选关联仓库上限|Auto-Select Linked Repo Limit/i)
    ).not.toBeInTheDocument();
    expect(
      screen.queryByText(
        /允许隔离工作区访问主工作区|Allow Worktree Access to Primary Checkout/i
      )
    ).not.toBeInTheDocument();

    // Project list below uses inset-divided settings rows and excludes home & hidden entries.
    const projectList = await screen.findByTestId('projects-list');
    expect(projectList).toHaveClass('settings-card__list');
    const frontendRow = within(projectList).getByTestId(
      'project-row-proj-frontend'
    );
    const backendRow = within(projectList).getByTestId(
      'project-row-proj-backend'
    );
    const docsRow = within(projectList).getByTestId('project-row-proj-docs');
    expect(
      screen.queryByTestId('project-row-proj-home')
    ).not.toBeInTheDocument();
    expect(
      screen.queryByTestId('project-row-proj-hidden')
    ).not.toBeInTheDocument();

    expect(within(frontendRow).getByText('Frontend')).toBeInTheDocument();
    expect(
      within(frontendRow).getByText('/workspace/frontend')
    ).toBeInTheDocument();
    expect(within(backendRow).getByText('develop')).toBeInTheDocument();
    expect(within(docsRow).getByText(/文件夹|Folder/i)).toBeInTheDocument();

    const filterInput = screen.getByRole('searchbox', {
      name: /筛选项目|Filter projects/i,
    });
    await user.type(filterInput, 'backend');

    expect(screen.getByTestId('project-row-proj-backend')).toBeInTheDocument();
    expect(
      screen.queryByTestId('project-row-proj-frontend')
    ).not.toBeInTheDocument();
  });

  it('saves worktree directory, runs cleanup rules immediately, and saves auto-cleanup/protection switches with rollback on failure', async () => {
    const user = userEvent.setup();
    api.runCleanup.mockResolvedValueOnce({
      cleaned_count: 2,
      skipped_protected_count: 1,
    });
    renderProjectsSettings('/settings/projects');

    const dirInput = await screen.findByDisplayValue('/workspace');
    await user.clear(dirInput);
    await user.type(dirInput, '/new-worktrees');
    await user.tab();
    await waitFor(() =>
      expect(configMocks.updateAndSaveConfig).toHaveBeenCalledWith({
        workspace_dir: '/new-worktrees',
      })
    );

    // Run rules now button triggers backend cleanup and updates status copy.
    await user.click(
      screen.getByRole('button', { name: /立即运行规则|Run rules now/i })
    );
    await waitFor(() => expect(api.runCleanup).toHaveBeenCalledTimes(1));
    expect(
      await screen.findByText(/已清理 2 个工作区.*1|Cleaned 2 workspace.*1/i)
    ).toBeInTheDocument();

    // Toggling protection switch preserves defaults (limit=16, allowPrimary=true).
    const protectUncommittedSwitch = screen.getByRole('switch', {
      name: /保护含未提交更改的工作区|Keep workspaces with uncommitted changes/i,
    });
    expect(protectUncommittedSwitch).toBeChecked();
    await user.click(protectUncommittedSwitch);
    await waitFor(() =>
      expect(configMocks.updateAndSaveConfig).toHaveBeenCalledWith({
        worktree_settings: {
          auto_select_linked_repo_limit: 16,
          allow_primary_checkout_access: true,
          keep_unmerged_branches_on_cleanup: true,
          auto_cleanup_completed_enabled: true,
          auto_cleanup_inactive_enabled: true,
          auto_cleanup_inactive_days: 3,
          protect_uncommitted_changes: false,
        },
      })
    );

    // Roll back switch when save fails.
    const completedSwitch = screen.getByRole('switch', {
      name: /清理已完成或已归档的工作区|Delete completed or archived workspaces/i,
    });
    configMocks.updateAndSaveConfig.mockResolvedValueOnce(false);
    await user.click(completedSwitch);
    await waitFor(() => expect(completedSwitch).toBeChecked());
  });

  it('opens a dedicated secondary project page on click and navigates cleanly into sub-pages and back', async () => {
    const user = userEvent.setup();
    api.getCleanupStatus.mockResolvedValue({
      current_count: 5,
      threshold: 4,
      should_prompt: true,
    });
    renderProjectsSettings('/settings/projects');

    await user.click(await screen.findByTestId('project-row-proj-frontend'));

    expect(
      await screen.findByTestId('project-detail-proj-frontend')
    ).toBeInTheDocument();
    expect(screen.getByTestId('location-probe')).toHaveTextContent(
      '/settings/projects/proj-frontend'
    );
    expect(
      screen.getByRole('heading', { name: 'Frontend' })
    ).toBeInTheDocument();
    expect(screen.getByText('/workspace/frontend')).toBeInTheDocument();
    expect(
      await screen.findByText(/需清理 \(5\/4\)|Cleanup \(5\/4\)/i)
    ).toBeInTheDocument();

    // Drill into workspaces subpage
    await user.click(screen.getByTestId('project-nav-workspaces'));
    expect(
      await screen.findByTestId('project-subpage-workspaces')
    ).toBeInTheDocument();
    expect(
      screen.getByTestId('worktree-list-proj-frontend')
    ).toBeInTheDocument();

    // Navigate back to project detail overview
    await user.click(screen.getByRole('button', { name: 'Frontend' }));
    expect(
      await screen.findByTestId('project-detail-proj-frontend')
    ).toBeInTheDocument();

    // Navigate back to projects list
    await user.click(
      screen.getByRole('button', { name: /^(?:项目|Projects)$/ })
    );
    expect(await screen.findByTestId('projects-list')).toBeInTheDocument();
  });

  it('redirects ?projectId= deep links directly to the project linked directories sub-page and manages links', async () => {
    const user = userEvent.setup();
    api.listLinks.mockImplementation(async (projectId: string) =>
      projectId === 'proj-frontend'
        ? [
            makeLink({
              id: 'link-ok',
              project_id: 'proj-frontend',
              target_project_id: 'proj-backend',
              display_name: 'Backend',
              resolved_path: '/workspace/backend',
              is_git: true,
              path_exists: true,
            }),
            makeLink({
              id: 'link-missing',
              project_id: 'proj-frontend',
              target_project_id: null,
              display_name: 'OldShared',
              resolved_path: '/workspace/deleted-shared',
              is_git: false,
              path_exists: false,
            }),
          ]
        : []
    );
    api.addLink.mockResolvedValue(
      makeLink({
        id: 'link-docs',
        project_id: 'proj-frontend',
        target_project_id: 'proj-docs',
        display_name: 'DesignDocs',
        resolved_path: '/workspace/design-docs',
        is_git: false,
      })
    );

    renderProjectsSettings('/settings/projects?projectId=proj-frontend');

    expect(
      await screen.findByTestId('project-subpage-links')
    ).toBeInTheDocument();
    expect(screen.getByTestId('location-probe')).toHaveTextContent(
      '/settings/projects/proj-frontend/links'
    );
    expect(await screen.findByText('OldShared')).toBeInTheDocument();
    const missingBadge = screen
      .getByText(/路径不存在|Path Missing/i)
      .closest('span.rounded-full');
    expect(missingBadge).toHaveClass('text-[var(--status-warning-text)]');
    expect(missingBadge).not.toHaveClass('text-warning');

    await user.click(
      screen.getByRole('button', { name: /关联已有项目|Link Project/i })
    );
    const searchInput = await screen.findByRole('searchbox', {
      name: /搜索项目|Search projects/i,
    });
    expect(
      screen.queryByRole('button', { name: /Backend/i })
    ).not.toBeInTheDocument();
    await user.type(searchInput, 'design');
    await user.click(screen.getByRole('button', { name: /DesignDocs/i }));

    await waitFor(() => {
      expect(api.addLink).toHaveBeenCalledWith('proj-frontend', {
        target_project_id: 'proj-docs',
      });
    });
    expect(await screen.findByText('DesignDocs')).toBeInTheDocument();

    // Live project-links-changed refresh
    api.listLinks.mockResolvedValueOnce([
      makeLink({
        id: 'link-live',
        project_id: 'proj-frontend',
        target_project_id: null,
        display_name: 'ExternalLive',
        resolved_path: '/external/live',
        is_git: false,
      }),
    ]);
    const payload: ProjectLinksChanged = { project_id: 'proj-frontend' };
    await act(async () => {
      for (const handler of listenHandlers.get('project-links-changed') ?? []) {
        handler(payload);
      }
    });
    expect(await screen.findByText('ExternalLive')).toBeInTheDocument();
  });

  it('edits per-project hooks and cleanup settings on dedicated sub-pages without clobbering newer edits', async () => {
    const user = userEvent.setup();
    let resolveSave!: (settings: unknown) => void;
    api.updateWorktreeSettings.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveSave = resolve;
        })
    );

    renderProjectsSettings('/settings/projects/proj-frontend/hooks');

    expect(
      await screen.findByTestId('repo-copy-files-proj-frontend')
    ).toBeInTheDocument();
    const createInput = await screen.findByDisplayValue('pnpm install');
    expect(screen.getByDisplayValue('pnpm run clean')).toBeInTheDocument();

    await user.clear(createInput);
    await user.type(createInput, 'first');
    await user.tab();
    await waitFor(() =>
      expect(api.updateWorktreeSettings).toHaveBeenCalledWith('proj-frontend', {
        create_command: 'first',
        delete_command: 'pnpm run clean',
        cleanup_prompt_enabled: true,
        cleanup_prompt_threshold: 4,
      })
    );

    await user.clear(createInput);
    await user.type(createInput, 'second');
    await act(async () => {
      resolveSave({
        create_command: 'first',
        delete_command: 'pnpm run clean',
        cleanup_prompt_enabled: true,
        cleanup_prompt_threshold: 4,
      });
    });
    await waitFor(() => expect(createInput).toHaveValue('second'));
  });

  it('removes the project from Dimo via Danger Zone confirmation and returns to /settings/projects', async () => {
    const user = userEvent.setup();
    confirmDialogShow.mockResolvedValue('confirmed');

    renderProjectsSettings('/settings/projects/proj-frontend');

    expect(
      await screen.findByTestId('project-detail-proj-frontend')
    ).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: /移除|Remove/i }));

    await waitFor(() => {
      expect(confirmDialogShow).toHaveBeenCalledTimes(1);
      expect(api.deleteProject).toHaveBeenCalledWith('proj-frontend');
    });
    expect(screen.getByTestId('location-probe')).toHaveTextContent(
      '/settings/projects'
    );
  });
});
