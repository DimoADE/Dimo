import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, expect, it, vi } from 'vitest';
import type { Config, WorkspaceRepoMemberStatus } from 'shared/types';
import { WorktreeProjectDetails } from './WorktreeProjectDetails';

const api = vi.hoisted(() => ({
  repos: vi.fn(),
  workspaces: vi.fn(),
  status: vi.fn(),
  repoStatuses: vi.fn(),
  retry: vi.fn(),
  remove: vi.fn(),
  deleteBundle: vi.fn(),
  update: vi.fn(),
  confirm: vi.fn(),
  cancel: vi.fn(),
  listen: vi.fn(),
  toastSuccess: vi.fn(),
  toastError: vi.fn(),
  config: {
    worktree_settings: {
      auto_select_linked_repo_limit: 8,
      allow_primary_checkout_access: false,
      keep_unmerged_branches_on_cleanup: true,
    },
  } as Config,
}));

vi.mock('@/components/ui/toast', () => ({
  toast: {
    success: api.toastSuccess,
    error: api.toastError,
    info: vi.fn(),
    warning: vi.fn(),
  },
}));

vi.mock('@/lib/api', () => ({
  projectsApi: { getRepositories: api.repos },
  repoApi: { update: api.update },
  attemptsApi: {
    getProjectWorkspaces: api.workspaces,
    getInitialization: api.status,
    getRepoStatuses: api.repoStatuses,
    retryInitialization: api.retry,
    delete: api.remove,
    deleteBundle: api.deleteBundle,
    cancelInitialization: api.cancel,
  },
}));

vi.mock('@/components/dialogs/shared/ConfirmDialog', () => ({
  ConfirmDialog: { show: api.confirm },
}));

vi.mock('@/components/ConfigProvider', () => ({
  useOptionalUserSystem: () => ({
    config: api.config,
  }),
}));

vi.mock('@/lib/backendTransport', () => ({
  configuredBackendTransport: {
    listen: api.listen,
  },
}));

function renderDetails(projectId = 'project') {
  const queryClient = new QueryClient({
    defaultOptions: {
      queries: { retry: false },
    },
  });
  return render(
    <QueryClientProvider client={queryClient}>
      <WorktreeProjectDetails projectId={projectId} />
    </QueryClientProvider>
  );
}

function makeMember(
  overrides: Partial<WorkspaceRepoMemberStatus>
): WorkspaceRepoMemberStatus {
  return {
    repo_id: 'repo-1',
    source_project_id: 'project-1',
    display_name: 'frontend',
    member_dir_name: 'frontend',
    worktree_path: '/managed/feature/frontend',
    primary_repo_path: '/src/frontend',
    branch: 'dimo/feature',
    target_branch: 'main',
    is_primary: true,
    exists: true,
    changed_files: 0,
    untracked_files: 0,
    conflict_files: 0,
    ahead: 0,
    behind: 0,
    has_uncommitted_changes: false,
    has_unmerged_commits: false,
    ...overrides,
  };
}

beforeEach(() => {
  api.repos.mockReset();
  api.workspaces.mockReset();
  api.status.mockReset();
  api.repoStatuses.mockReset();
  api.retry.mockReset();
  api.remove.mockReset();
  api.deleteBundle.mockReset();
  api.update.mockReset();
  api.confirm.mockReset();
  api.cancel.mockReset();
  api.listen.mockReset();
  api.toastSuccess.mockReset();
  api.toastError.mockReset();

  api.config = {
    worktree_settings: {
      auto_select_linked_repo_limit: 8,
      allow_primary_checkout_access: false,
      keep_unmerged_branches_on_cleanup: true,
    },
  } as Config;

  api.repos.mockResolvedValue([
    {
      id: 'repo',
      name: 'web',
      display_name: 'Web',
      default_working_dir: 'app',
      copy_files: '.env',
    },
  ]);
  api.workspaces.mockResolvedValue([
    {
      id: 'workspace',
      use_worktree: true,
      name: 'Feature',
      branch: 'feature',
      container_ref: '/managed/feature',
      setup_completed_at: null,
    },
    { id: 'root', use_worktree: false, name: 'Project root' },
  ]);
  api.status.mockResolvedValue({
    phase: 'failed',
    error: 'setup exited 7',
    active: false,
    logs: 'install failed',
  });
  api.repoStatuses.mockResolvedValue([]);
  api.deleteBundle.mockResolvedValue({
    workspace_id: 'workspace',
    removed_worktrees: [],
    deleted_branches: [],
    kept_unmerged_branches: [],
  });
  api.confirm.mockResolvedValue('confirmed');
  api.listen.mockResolvedValue(() => undefined);
});

it('shows repository cwd, source file rules, failed output and explicit recovery', async () => {
  const user = userEvent.setup();
  renderDetails();
  expect(await screen.findByText('Feature')).toBeInTheDocument();
  expect(screen.queryByText('Project root')).not.toBeInTheDocument();
  expect(screen.getByText(/web\/app/)).toBeInTheDocument();
  expect(await screen.findByText('setup exited 7')).toBeInTheDocument();
  await user.click(screen.getByText('查看初始化输出'));
  expect(screen.getByText('install failed')).toBeVisible();
  await user.clear(screen.getByDisplayValue('.env'));
  await user.type(screen.getByLabelText('Web'), '.env.local');
  await user.tab();
  await waitFor(() =>
    expect(api.update).toHaveBeenCalledWith('repo', {
      copy_files: '.env.local',
    })
  );
  api.status.mockResolvedValue({
    phase: 'ready',
    error: null,
    active: false,
    logs: 'ready',
  });
  await user.click(screen.getByRole('button', { name: '重试初始化' }));
  await waitFor(() => expect(api.retry).toHaveBeenCalledWith('workspace'));
});

it('keeps a workspace visible after deletion fails', async () => {
  const user = userEvent.setup();
  api.deleteBundle.mockRejectedValue(new Error('stop the active turn first'));
  renderDetails();
  await user.click(await screen.findByRole('button', { name: '删除工作区' }));
  const dialog = await screen.findByRole('dialog');
  await user.click(
    within(dialog).getByRole('button', { name: /确认删除|Delete workspace/i })
  );
  expect(
    await screen.findByText(/stop the active turn first/)
  ).toBeInTheDocument();
  expect(screen.getByText('Feature')).toBeInTheDocument();
  expect(api.remove).not.toHaveBeenCalled();
});

it('always calls deleteBundle for worktree workspaces even if getRepoStatuses fails and surfaces kept unmerged branches', async () => {
  const user = userEvent.setup();
  api.repoStatuses.mockRejectedValue(new Error('transient status error'));
  api.deleteBundle.mockResolvedValue({
    workspace_id: 'workspace',
    removed_worktrees: ['/managed/feature/web-app'],
    deleted_branches: [],
    kept_unmerged_branches: ['dimo/feat-x'],
  });

  renderDetails();
  await user.click(await screen.findByRole('button', { name: '删除工作区' }));
  const dialog = await screen.findByRole('dialog');
  await user.click(
    within(dialog).getByRole('button', { name: /确认删除|Delete workspace/i })
  );

  await waitFor(() =>
    expect(api.deleteBundle).toHaveBeenCalledWith('workspace', {
      force: false,
      keepUnmergedBranches: true,
      deleteBranches: true,
    })
  );
  expect(api.remove).not.toHaveBeenCalled();
  expect(api.toastSuccess).toHaveBeenCalledWith(
    expect.any(String),
    expect.objectContaining({
      description: expect.stringContaining('dimo/feat-x'),
    })
  );
});

it('renders multi-repo member badge and expands to show member statuses', async () => {
  const user = userEvent.setup();
  api.repoStatuses.mockResolvedValue([
    makeMember({
      repo_id: 'r1',
      display_name: 'web-app',
      branch: 'dimo/feat-1',
      worktree_path: '/managed/feature/web-app',
      is_primary: true,
    }),
    makeMember({
      repo_id: 'r2',
      display_name: 'api-core',
      branch: 'dimo/feat-1',
      worktree_path: '/managed/feature/api-core',
      is_primary: false,
      has_uncommitted_changes: true,
      changed_files: 2,
    }),
    makeMember({
      repo_id: 'r3',
      display_name: 'shared-lib',
      branch: 'dimo/feat-1',
      worktree_path: '/managed/feature/shared-lib',
      is_primary: false,
      conflict_files: 1,
    }),
    makeMember({
      repo_id: 'r4',
      display_name: 'docs-site',
      branch: 'dimo/feat-1',
      worktree_path: '/managed/feature/docs-site',
      is_primary: false,
      exists: false,
    }),
  ]);

  renderDetails();

  const toggleButton = await screen.findByRole('button', {
    name: /展开或收起成员仓库|Toggle repository members/i,
  });
  expect(toggleButton).toHaveTextContent(/4 个仓库|4 repos/i);
  expect(toggleButton).toHaveAttribute('aria-expanded', 'false');

  await user.click(toggleButton);
  expect(toggleButton).toHaveAttribute('aria-expanded', 'true');

  expect(screen.getByText('web-app')).toBeInTheDocument();
  expect(screen.getByText('/managed/feature/web-app')).toBeInTheDocument();
  expect(screen.getByText(/正常|Clean/)).toBeInTheDocument();

  expect(screen.getByText('api-core')).toBeInTheDocument();
  expect(screen.getByText('/managed/feature/api-core')).toBeInTheDocument();
  expect(
    screen.getByText(/有未提交改动|Uncommitted changes/)
  ).toBeInTheDocument();

  expect(screen.getByText('shared-lib')).toBeInTheDocument();
  expect(screen.getByText(/存在冲突|Conflicts/)).toBeInTheDocument();

  expect(screen.getByText('docs-site')).toBeInTheDocument();
  expect(screen.getByText(/缺失|Missing/)).toBeInTheDocument();
});

it('lists all bundle members in delete confirmation, requires force when dirty, and calls deleteBundle', async () => {
  const user = userEvent.setup();
  const members: WorkspaceRepoMemberStatus[] = [
    makeMember({
      repo_id: 'r1',
      display_name: 'web-app',
      branch: 'dimo/feat-x',
      worktree_path: '/managed/feature/web-app',
      is_primary: true,
      has_uncommitted_changes: true,
      changed_files: 2,
      untracked_files: 1,
    }),
    makeMember({
      repo_id: 'r2',
      display_name: 'api-core',
      branch: 'dimo/feat-x',
      worktree_path: '/managed/feature/api-core',
      is_primary: false,
      has_unmerged_commits: true,
      ahead: 2,
    }),
    makeMember({
      repo_id: 'r3',
      display_name: 'shared-sdk',
      branch: 'dimo/feat-x',
      worktree_path: '/managed/feature/shared-sdk',
      is_primary: false,
    }),
  ];
  api.repoStatuses.mockResolvedValue(members);

  renderDetails();

  await screen.findByText(/3 个仓库|3 repos/i);
  await user.click(screen.getByRole('button', { name: '删除工作区' }));

  const dialog = await screen.findByRole('dialog');
  expect(within(dialog).getByText('web-app')).toBeInTheDocument();
  expect(within(dialog).getByText('api-core')).toBeInTheDocument();
  expect(within(dialog).getByText('shared-sdk')).toBeInTheDocument();
  expect(
    within(dialog).getByText(/有未提交改动 \(3\)|Uncommitted changes \(3\)/)
  ).toBeInTheDocument();
  expect(
    within(dialog).getByText(/2 个未合并提交|2 unmerged commits/)
  ).toBeInTheDocument();

  const forceCheckbox = within(dialog).getByRole('checkbox');
  expect(forceCheckbox).toHaveAttribute('aria-checked', 'false');

  const confirmBtn = within(dialog).getByRole('button', {
    name: /确认删除|Delete workspace/i,
  });
  expect(confirmBtn).toBeDisabled();

  await user.click(forceCheckbox);
  expect(forceCheckbox).toHaveAttribute('aria-checked', 'true');
  expect(confirmBtn).toBeEnabled();

  await user.click(confirmBtn);
  await waitFor(() =>
    expect(api.deleteBundle).toHaveBeenCalledWith('workspace', {
      force: true,
      keepUnmergedBranches: true,
      deleteBranches: true,
    })
  );
});

it('shows explicit error notice and Retry button in delete dialog when getRepoStatuses fails without cache', async () => {
  const user = userEvent.setup();
  api.repoStatuses
    .mockRejectedValueOnce(new Error('network blip'))
    .mockRejectedValueOnce(new Error('network blip'))
    .mockResolvedValueOnce([
      makeMember({
        repo_id: 'r1',
        display_name: 'web-app',
        has_uncommitted_changes: true,
        changed_files: 3,
      }),
    ]);

  renderDetails();
  await user.click(await screen.findByRole('button', { name: '删除工作区' }));

  const dialog = await screen.findByRole('dialog');
  const alert = await within(dialog).findByTestId('bundle-delete-status-error');
  expect(alert).toHaveAttribute('role', 'alert');

  const retryBtn = within(alert).getByRole('button', { name: /重试|Retry/i });
  await user.click(retryBtn);

  await waitFor(() => {
    expect(
      within(dialog).queryByTestId('bundle-delete-status-error')
    ).not.toBeInTheDocument();
  });
  expect(
    within(dialog).getByText(/有未提交改动 \(3\)|Uncommitted changes \(3\)/)
  ).toBeInTheDocument();
  expect(
    within(dialog).getByRole('button', { name: /确认删除|Delete workspace/i })
  ).toBeDisabled();
});
