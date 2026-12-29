import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/react';
import React from 'react';
import { HotkeysProvider } from 'react-hotkeys-hook';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  GitFileStatusEntry,
  GitLogEntry,
  RepoWithTargetBranch,
  WorkspaceRepoMemberStatus,
} from 'shared/types';
import { BundleCreatePrDialog } from './BundleCreatePrDialog';
import { GitChangeStats } from './GitChangeStats';
import { GitCommitBox } from './GitCommitBox';
import { GitFileRow } from './GitFileRow';
import { GitLogView } from './GitLogView';
import { GitPanel } from './GitPanel';
import { GitStagingArea } from './GitStagingArea';
import { GitStatusBadge } from './GitStatusBadge';

const gitPanelMocks = vi.hoisted(() => ({
  activeWorktreeId: 'ws-1' as string | null,
  workspaceRepos: [] as RepoWithTargetBranch[],
  selectedRepoId: null as string | null,
  setSelectedRepoId: vi.fn(),
  projectRepos: [
    {
      id: 'repo-primary',
      name: 'frontend',
      display_name: 'frontend',
      default_target_branch: 'main',
    },
  ],
  repoStatuses: [] as WorkspaceRepoMemberStatus[],
  refetchRepoStatuses: vi.fn(),
  useGitStatusSpy: vi.fn(),
  pushMock: vi.fn(),
  createPrMock: vi.fn(),
  getRepoStatusesMock: vi.fn(),
  toastSuccess: vi.fn(),
  toastWarning: vi.fn(),
  toastInfo: vi.fn(),
  toastError: vi.fn(),
}));

vi.mock('@/components/ui/toast', () => ({
  toast: {
    success: gitPanelMocks.toastSuccess,
    warning: gitPanelMocks.toastWarning,
    info: gitPanelMocks.toastInfo,
    error: gitPanelMocks.toastError,
  },
}));

vi.mock('react-router-dom', () => ({
  useParams: () => ({ projectId: 'proj-1' }),
}));

vi.mock('@tanstack/react-query', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@tanstack/react-query')>();
  return {
    ...actual,
    useQuery: (options: { queryKey?: unknown[] }) => {
      if (options.queryKey?.[0] === 'workspaceRepoStatuses') {
        return {
          data: gitPanelMocks.repoStatuses,
          isLoading: false,
          isSuccess: true,
          refetch: gitPanelMocks.refetchRepoStatuses,
        };
      }
      return {
        data: [],
        isLoading: false,
        isSuccess: true,
        refetch: vi.fn(async () => ({ data: [] })),
      };
    },
    useQueryClient: () => ({ invalidateQueries: vi.fn() }),
  };
});

vi.mock('@/lib/api', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/api')>();
  return {
    ...actual,
    attemptsApi: {
      ...actual.attemptsApi,
      getRepoStatuses: gitPanelMocks.getRepoStatusesMock,
      push: gitPanelMocks.pushMock,
      createPR: gitPanelMocks.createPrMock,
    },
  };
});

vi.mock('@/contexts/WorktreeContext', () => ({
  useWorktree: () => ({ activeWorktreeId: gitPanelMocks.activeWorktreeId }),
}));

vi.mock('@/hooks/useAttempt', () => ({
  useAttempt: () => ({
    data: gitPanelMocks.activeWorktreeId
      ? { id: gitPanelMocks.activeWorktreeId, branch: 'feat/multi' }
      : null,
  }),
}));

vi.mock('@/hooks/useAttemptRepo', () => ({
  useAttemptRepo: () => ({
    repos: gitPanelMocks.workspaceRepos,
    selectedRepoId: gitPanelMocks.selectedRepoId,
    setSelectedRepoId: gitPanelMocks.setSelectedRepoId,
    isLoading: false,
  }),
}));

vi.mock('@/hooks', () => ({
  useProjectRepos: () => ({
    data: gitPanelMocks.projectRepos,
    isLoading: false,
    isSuccess: true,
  }),
}));

vi.mock('@/hooks/useProjectWorktrees', () => ({
  useProjectWorktrees: () => ({ worktrees: [], isLoading: false }),
}));

vi.mock('@/hooks/useBranchStatus', () => ({
  useBranchStatus: () => ({ data: undefined }),
}));

vi.mock('@/hooks/useAttemptConflicts', () => ({
  useAttemptConflicts: () => ({ abortConflicts: vi.fn() }),
}));

vi.mock('@/hooks/usePanelActions', () => ({
  usePanelActions: () => ({
    openDiffPreview: vi.fn(),
    openMergePanel: vi.fn(),
  }),
}));

vi.mock('@/components/context-menu', () => ({
  useAppContextMenu: () => ({ openSurfaceMenu: vi.fn() }),
}));

vi.mock('@/components/layout/ShellNavPanelDragHandle', () => ({
  ShellNavPanelDragHandle: () => <div data-testid="drag-handle" />,
}));

vi.mock('@/components/ui/select', () => {
  const SelectContext = React.createContext<{
    value?: string;
    onValueChange?: (value: string) => void;
  }>({});
  return {
    Select: ({
      value,
      onValueChange,
      children,
    }: {
      value?: string;
      onValueChange?: (value: string) => void;
      children: React.ReactNode;
    }) => (
      <SelectContext.Provider value={{ value, onValueChange }}>
        <div data-select-value={value}>{children}</div>
      </SelectContext.Provider>
    ),
    SelectTrigger: ({
      children,
      ...props
    }: React.ButtonHTMLAttributes<HTMLButtonElement>) => (
      <button type="button" {...props}>
        {children}
      </button>
    ),
    SelectValue: () => {
      const { value } = React.useContext(SelectContext);
      return <span>{value}</span>;
    },
    SelectContent: ({ children }: { children: React.ReactNode }) => (
      <div role="listbox">{children}</div>
    ),
    SelectItem: ({
      value,
      children,
      ...props
    }: {
      value: string;
      children: React.ReactNode;
    } & React.HTMLAttributes<HTMLButtonElement>) => {
      const { onValueChange } = React.useContext(SelectContext);
      return (
        <button
          type="button"
          role="option"
          onClick={() => onValueChange?.(value)}
          {...props}
        >
          {children}
        </button>
      );
    },
  };
});

vi.mock('@/components/ui/dropdown-menu', () => ({
  DropdownMenu: ({ children }: { children: React.ReactNode }) => (
    <div>{children}</div>
  ),
  DropdownMenuTrigger: ({ children }: { children: React.ReactNode }) => (
    <>{children}</>
  ),
  DropdownMenuContent: ({ children }: { children: React.ReactNode }) => (
    <div role="menu">{children}</div>
  ),
  DropdownMenuItem: ({
    children,
    onSelect,
    disabled,
    ...props
  }: {
    children: React.ReactNode;
    onSelect?: () => void;
    disabled?: boolean;
  } & React.ButtonHTMLAttributes<HTMLButtonElement>) => (
    <button
      type="button"
      role="menuitem"
      disabled={disabled}
      onClick={() => onSelect?.()}
      {...props}
    >
      {children}
    </button>
  ),
}));

vi.mock('@astryxdesign/core/Selector', () => ({
  Selector: ({
    value,
    onChange,
    'data-testid': dataTestId,
  }: {
    value: string;
    onChange: (value: string) => void;
    'data-testid'?: string;
  }) => (
    <select
      className="raised-control"
      data-testid={dataTestId ?? 'git-mode-select'}
      value={value}
      onChange={(e) => onChange(e.target.value)}
    >
      <option value="diff">Diff</option>
    </select>
  ),
  SelectorOption: ({ label }: { label: React.ReactNode }) => <>{label}</>,
}));

vi.mock('@/hooks/git', () => ({
  useGitPanelController: () => ({
    mode: 'diff',
    diffListView: 'flat',
    logViewMode: 'graph',
    setMode: vi.fn(),
    toggleDiffListView: vi.fn(),
    toggleLogViewMode: vi.fn(),
    selectedDiffPath: null,
    setSelectedDiffPath: vi.fn(),
  }),
  useRepoWorktrees: () => ({
    worktrees: [],
    isLoading: false,
    error: null,
    refresh: vi.fn(),
  }),
  useBranchDiffs: () => ({
    diffs: [],
    files: [],
    totalAdditions: 0,
    totalDeletions: 0,
    isLoading: false,
    error: null,
    refresh: vi.fn(),
  }),
  useGitStatus: (...args: unknown[]) => {
    gitPanelMocks.useGitStatusSpy(...args);
    return {
      branchName: 'feat/multi',
      stagedFiles: [],
      unstagedFiles: [],
      totalAdditions: 0,
      totalDeletions: 0,
      isLoading: false,
      refresh: vi.fn(),
    };
  },
  useGitDiffs: () => ({ diffs: [] }),
  shouldAutoPreloadDiffs: () => false,
  useGitActions: () => ({
    stageFile: vi.fn(),
    unstageFile: vi.fn(),
    revertFile: vi.fn(),
    stageAll: vi.fn(),
    revertAll: vi.fn(),
    error: null,
  }),
  useGitCommit: () => ({
    commitMessage: '',
    setCommitMessage: vi.fn(),
    commitLoading: false,
    pushLoading: false,
    pullLoading: false,
    fetchLoading: false,
    commitError: null,
    operationError: null,
    onCommit: vi.fn(),
    onCommitAndPush: vi.fn(),
    onPush: vi.fn(),
    onPull: vi.fn(),
    onFetch: vi.fn(),
  }),
  useGitLog: () => ({
    entries: [],
    total: 0,
    ahead: 0,
    behind: 0,
    upstream: null,
    branchName: 'feat/multi',
    isLoading: false,
    refresh: vi.fn(),
  }),
  useGitBranches: () => ({
    branches: [],
    remotes: [],
    isLoading: false,
    error: null,
    checkoutBranch: vi.fn(),
    createBranch: vi.fn(),
    deleteBranch: vi.fn(),
    refresh: vi.fn(),
  }),
  useGitHubData: () => ({
    issues: [],
    issuesLoading: false,
    issuesError: null,
    issueFilter: 'open',
    setIssueFilter: vi.fn(),
    refreshIssues: vi.fn(),
    prs: [],
    prsLoading: false,
    prsError: null,
    refreshPrs: vi.fn(),
  }),
}));

vi.mock('@/utils/clipboard', () => ({
  writeTextToClipboard: vi.fn(async () => true),
}));

vi.mock('react-virtuoso', () => ({
  Virtuoso: ({
    data,
    itemContent,
  }: {
    data: unknown[];
    itemContent: (index: number, item: unknown) => React.ReactNode;
  }) => (
    <div data-testid="virtuoso-mock">
      {data.map((item, idx) => (
        <div key={idx}>{itemContent(idx, item)}</div>
      ))}
    </div>
  ),
}));

describe('GitStatusBadge & GitChangeStats', () => {
  it('renders GitStatusBadge as a bold letter without background or border', () => {
    render(<GitStatusBadge status="M" />);
    const badge = screen.getByText('M');
    expect(badge.className).toContain('font-bold');
    expect(badge.className).not.toContain('bg-');
    expect(badge.className).not.toContain('border');
  });

  it('renders GitChangeStats as a rounded pill component', () => {
    render(<GitChangeStats additions={14} deletions={3} />);
    expect(screen.getByText('+14')).toBeTruthy();
    expect(screen.getByText('-3')).toBeTruthy();
  });
});

describe('GitCommitBox', () => {
  it('renders single-row auto-expanding textarea without collapsible header and wraps Push button row', () => {
    const onCommit = vi.fn();
    const onCommitAndPush = vi.fn();
    const onPush = vi.fn();

    render(
      <GitCommitBox
        commitMessage="feat: update UI"
        onCommitMessageChange={vi.fn()}
        hasStagedFiles={true}
        hasUnstagedFiles={false}
        commitLoading={false}
        pushLoading={false}
        commitError={null}
        operationError={null}
        commitsAhead={2}
        onCommit={onCommit}
        onCommitAndPush={onCommitAndPush}
        onPush={onPush}
      />
    );

    const textarea = screen.getByPlaceholderText('提交信息...');
    expect(textarea.getAttribute('rows')).toBe('1');
    const inputFrame = textarea.closest('[data-control-frame]');
    expect(inputFrame?.className).toContain('astryx-text-input');
    expect(inputFrame?.className).toContain('rounded-lg');
    expect(inputFrame?.className).not.toContain('bg-background');

    const actionsRow = screen.getByTestId('git-commit-actions-row');
    expect(actionsRow.className).toContain('flex-wrap');

    const group = screen.getByRole('group', { name: 'Commit actions' });
    const commitBtn = within(group).getByRole('button', { name: 'Commit' });
    const commitPushBtn = within(group).getByRole('button', {
      name: 'Commit&Push',
    });
    const pushBtn = screen.getByRole('button', { name: /Push 2 commits/i });

    expect(commitBtn).toBeTruthy();
    expect(commitPushBtn).toBeTruthy();
    expect(pushBtn).toBeTruthy();

    fireEvent.click(commitBtn);
    expect(onCommit).toHaveBeenCalledTimes(1);

    fireEvent.click(commitPushBtn);
    expect(onCommitAndPush).toHaveBeenCalledTimes(1);

    fireEvent.click(pushBtn);
    expect(onPush).toHaveBeenCalledTimes(1);
  });

  it('always renders Push 0 commits button in disabled state when commitsAhead is 0', () => {
    render(
      <GitCommitBox
        commitMessage=""
        onCommitMessageChange={vi.fn()}
        hasStagedFiles={false}
        hasUnstagedFiles={false}
        commitLoading={false}
        pushLoading={false}
        commitError={null}
        operationError={null}
        commitsAhead={0}
        onCommit={vi.fn()}
        onCommitAndPush={vi.fn()}
        onPush={vi.fn()}
      />
    );

    const pushBtn = screen.getByRole('button', { name: /Push 0 commits/i });
    expect(pushBtn.hasAttribute('disabled')).toBe(true);
  });
});

describe('GitFileRow & GitStagingArea', () => {
  const sampleFile: GitFileStatusEntry = {
    path: 'src/components/App.tsx',
    status: 'M',
    additions: 8,
    deletions: 2,
  };

  it('renders bold file name, status letter to the left of stats, no hover path title attribute, and Review/Stage/Discard in a ButtonGroup', () => {
    const onSelect = vi.fn();
    const onReviewFile = vi.fn();
    const onStageFile = vi.fn();
    const onRevertFile = vi.fn();

    const { container } = render(
      <GitFileRow
        file={sampleFile}
        section="unstaged"
        isActive={false}
        onSelect={onSelect}
        onReviewFile={onReviewFile}
        onStageFile={onStageFile}
        onUnstageFile={vi.fn()}
        onRevertFile={onRevertFile}
      />
    );

    const fileRow = container.querySelector('[data-section="unstaged"]');
    expect(fileRow?.getAttribute('title')).toBeNull();

    const fileName = screen.getByText('App.tsx');
    expect(fileName.className).toContain('font-bold');
    expect(screen.getByText('src/components/App.tsx')).toBeTruthy();
    expect(screen.getByText('M')).toBeTruthy();
    expect(screen.getByText('+8')).toBeTruthy();
    expect(screen.getByText('-2')).toBeTruthy();

    const reviewBtn = screen.getByRole('button', { name: 'Review' });
    const stageBtn = screen.getByRole('button', { name: 'Stage' });
    const discardBtn = screen.getByRole('button', { name: 'Discard Changes' });

    fireEvent.click(reviewBtn);
    expect(onReviewFile).toHaveBeenCalledWith(sampleFile.path);

    fireEvent.click(stageBtn);
    expect(onStageFile).toHaveBeenCalledWith(sampleFile.path);

    fireEvent.click(discardBtn);
    expect(onRevertFile).toHaveBeenCalledWith(sampleFile.path);
  });

  it('renders STAGED and CHANGES section headers with rounded background', () => {
    const stagedFile: GitFileStatusEntry = {
      ...sampleFile,
      path: 'src/staged.ts',
      status: 'A',
    };

    render(
      <GitStagingArea
        stagedFiles={[stagedFile]}
        unstagedFiles={[sampleFile]}
        selectedPath={null}
        viewMode="flat"
        onSelectFile={vi.fn()}
        onStageFile={vi.fn()}
        onUnstageFile={vi.fn()}
        onRevertFile={vi.fn()}
        onStageAll={vi.fn()}
        onRevertAll={vi.fn()}
      />
    );

    const stagedHeader = screen.getByTestId('git-section-header-staged');
    const changesHeader = screen.getByTestId('git-section-header-changes');
    expect(stagedHeader.className).toContain('rounded-md');
    expect(stagedHeader.className).toContain('bg-muted/60');
    expect(changesHeader.className).toContain('rounded-md');
    expect(changesHeader.className).toContain('bg-muted/60');

    // Clicking STAGED header collapses and expands its child file items
    expect(screen.getByText('staged.ts')).toBeTruthy();
    fireEvent.click(stagedHeader);
    expect(screen.queryByText('staged.ts')).toBeNull();
    fireEvent.click(stagedHeader);
    expect(screen.getByText('staged.ts')).toBeTruthy();

    // Clicking CHANGES header collapses and expands its child file items
    expect(screen.getByText('App.tsx')).toBeTruthy();
    fireEvent.click(changesHeader);
    expect(screen.queryByText('App.tsx')).toBeNull();
    fireEvent.click(changesHeader);
    expect(screen.getByText('App.tsx')).toBeTruthy();
  });

  it('hides staging and discard controls in readOnly mode while keeping file selection working', () => {
    const onSelectFile = vi.fn();
    render(
      <GitStagingArea
        stagedFiles={[]}
        unstagedFiles={[sampleFile]}
        selectedPath={null}
        viewMode="flat"
        readOnly
        onSelectFile={onSelectFile}
      />
    );

    expect(screen.queryByRole('button', { name: 'Stage' })).toBeNull();
    expect(
      screen.queryByRole('button', { name: 'Discard Changes' })
    ).toBeNull();
    expect(screen.getByRole('button', { name: 'Review' })).toBeTruthy();

    fireEvent.click(screen.getByText('App.tsx'));
    expect(onSelectFile).toHaveBeenCalledWith(sampleFile.path);
  });
});

describe('GitLogView', () => {
  it('renders a permanent TextInput search bar with left magnifying glass button and does not render branch header', () => {
    const entries: GitLogEntry[] = [
      {
        sha: 'abc1234567890',
        summary: 'feat: initial commit',
        author: 'Alice',
        timestamp: 1700000000,
        refs: ['HEAD -> main'],
        parents: [],
      },
    ];

    render(
      <GitLogView
        entries={entries}
        total={1}
        ahead={1}
        behind={0}
        upstream="origin/main"
        branchName="feature/hidden-branch-header"
        loading={false}
        workspaceId={null}
        repoId="repo-1"
      />
    );

    const searchInput = screen.getByPlaceholderText('搜索提交...');
    expect(searchInput.closest('.astryx-text-input')).toBeTruthy();
    expect(
      searchInput.closest('.git-log-search-input.astryx-text-input')
    ).toBeTruthy();
    expect(screen.getByRole('button', { name: '搜索提交' })).toBeTruthy();
    expect(screen.queryByText('feature/hidden-branch-header')).toBeNull();

    // Clicking TO PUSH section header collapses and expands its commit entries
    const toPushHeader = screen.getByTestId('git-log-section-header-to-push');
    expect(screen.getByText('feat: initial commit')).toBeTruthy();
    fireEvent.click(toPushHeader);
    expect(screen.queryByText('feat: initial commit')).toBeNull();
    fireEvent.click(toPushHeader);
    expect(screen.getByText('feat: initial commit')).toBeTruthy();
  });

  it('renders SVG commit graph cells and branch filter in graph mode without section header breaks', () => {
    const entries: GitLogEntry[] = [
      {
        sha: 'merge111',
        summary: 'Merge branch feat/ui',
        author: 'Alice',
        timestamp: 1700000300,
        refs: ['HEAD -> main'],
        parents: ['main000', 'feat111'],
      },
      {
        sha: 'feat111',
        summary: 'feat: add selector',
        author: 'Bob',
        timestamp: 1700000200,
        refs: ['feat/ui'],
        parents: ['main000'],
      },
      {
        sha: 'main000',
        summary: 'chore: base commit',
        author: 'Alice',
        timestamp: 1700000100,
        refs: ['origin/main'],
        parents: [],
      },
    ];

    render(
      <GitLogView
        entries={entries}
        total={3}
        ahead={1}
        behind={0}
        upstream="origin/main"
        branchName="main"
        viewMode="graph"
        branches={[
          {
            name: 'main',
            is_current: true,
            is_remote: false,
            is_worktree: false,
            worktree_path: null,
            last_commit_date: new Date('2026-01-01T00:00:00Z'),
          },
          {
            name: 'origin/main',
            is_current: false,
            is_remote: true,
            is_worktree: false,
            worktree_path: null,
            last_commit_date: new Date('2026-01-01T00:00:00Z'),
          },
        ]}
        selectedBranches={['main', 'origin/main']}
        defaultBranches={['main', 'origin/main']}
        onSelectedBranchesChange={vi.fn()}
        loading={false}
        workspaceId={null}
        repoId="repo-1"
      />
    );

    const branchFilter = screen.getByTestId('git-log-branch-filter');
    expect(branchFilter).toBeTruthy();
    expect(branchFilter.textContent).toContain('main');
    expect(branchFilter.textContent).toContain('+1');

    // Branch filter sits in the same horizontal toolbar row as the search box
    const searchInput = screen.getByPlaceholderText('搜索提交...');
    expect(branchFilter.parentElement?.contains(searchInput)).toBe(true);

    const graphCells = screen.getAllByTestId('git-log-graph-cell');
    expect(graphCells).toHaveLength(3);
    expect(graphCells[0].className).toContain('relative');
    const svg = graphCells[0].querySelector('svg');
    expect(svg?.getAttribute('class')).toContain('absolute');
    expect(svg?.getAttribute('class')).toContain('inset-0');
    expect(screen.queryByTestId('git-log-section-header-to-push')).toBeNull();
  });

  it('renders Issue and PR empty states with in-panel GitHub CLI setup modal trigger instead of crashing when gh is missing', async () => {
    const { GitIssuesView } = await import('./GitIssuesView');
    const { GitPRsView } = await import('./GitPRsView');

    const { unmount } = render(
      <GitIssuesView
        issues={[]}
        isLoading={false}
        error="GitHub CLI (`gh`) executable not found or not runnable"
        issueState="open"
        onSetIssueState={vi.fn()}
        onRefresh={vi.fn()}
      />
    );

    expect(screen.getByText('暂无可用 Issue')).toBeTruthy();
    expect(
      screen.getByRole('button', { name: /安装 \/ 登录 GitHub CLI/ })
    ).toBeTruthy();
    unmount();

    render(
      <GitPRsView
        prs={[]}
        isLoading={false}
        error="GitHub CLI authentication failed: try running gh auth login"
        onRefresh={vi.fn()}
      />
    );

    expect(screen.getByText('暂无可用 Pull Request')).toBeTruthy();
    expect(
      screen.getByRole('button', { name: /安装 \/ 登录 GitHub CLI/ })
    ).toBeTruthy();
  });
});

describe('GitBranchList', () => {
  const sampleBranches = [
    {
      name: 'main',
      is_current: true,
      is_remote: false,
      is_worktree: false,
      worktree_path: null,
      last_commit_date: new Date(),
    },
    {
      name: 'feature/login',
      is_current: false,
      is_remote: false,
      is_worktree: false,
      worktree_path: null,
      last_commit_date: new Date(),
    },
    {
      name: 'origin/main',
      is_current: false,
      is_remote: true,
      is_worktree: false,
      worktree_path: null,
      last_commit_date: new Date(),
    },
  ];

  it('removes top Branches header, styles LOCAL & REMOTE like STAGED with right-aligned counts and create button, styles groups/branches with rounded bg and bold names, and wires branch checkout for non-current local branches', async () => {
    const { GitBranchList } = await import('./GitBranchList');
    const onCheckout = vi.fn().mockResolvedValue(undefined);
    const onCreate = vi.fn();
    const onDelete = vi.fn();

    const { rerender } = render(
      <GitBranchList
        branches={sampleBranches}
        remotes={[{ name: 'origin', url: 'https://github.com/org/repo.git' }]}
        isLoading={false}
        error={null}
        onCheckout={onCheckout}
        onCreate={onCreate}
        onDelete={onDelete}
        onRefresh={vi.fn()}
      />
    );

    // 1. Top "Branches" header and "remote" badge are removed
    expect(screen.queryByText('Branches')).toBeNull();
    expect(screen.queryByText(/1 remote/i)).toBeNull();

    // 2. LOCAL and REMOTE headers match STAGED rounded background, right counts, create button on LOCAL, and provider icon on REMOTE
    const localHeader = screen.getByTestId('git-branch-section-header-local');
    const remoteHeader = screen.getByTestId('git-branch-section-header-remote');
    expect(localHeader.className).toContain('rounded-md');
    expect(localHeader.className).toContain('bg-muted/60');
    expect(remoteHeader.className).toContain('rounded-md');
    expect(remoteHeader.className).toContain('bg-muted/60');

    expect(within(localHeader).getByTitle('新建分支')).toBeTruthy();
    expect(screen.getByTestId('git-branch-local-count').textContent).toBe('2');
    expect(screen.getByTestId('git-branch-remote-count').textContent).toBe('1');
    expect(
      within(remoteHeader).getByTestId('remote-provider-icon-github')
    ).toBeTruthy();

    // Verify Gitee icon and fallback default git icon on REMOTE
    rerender(
      <GitBranchList
        branches={sampleBranches}
        remotes={[{ name: 'origin', url: 'https://gitee.com/org/repo.git' }]}
        isLoading={false}
        error={null}
        onCheckout={onCheckout}
        onCreate={onCreate}
        onDelete={onDelete}
        onRefresh={vi.fn()}
      />
    );
    expect(
      within(
        screen.getByTestId('git-branch-section-header-remote')
      ).getByTestId('remote-provider-icon-gitee')
    ).toBeTruthy();

    rerender(
      <GitBranchList
        branches={sampleBranches}
        remotes={[
          { name: 'origin', url: 'https://git.internal.corp/org/repo.git' },
        ]}
        isLoading={false}
        error={null}
        onCheckout={onCheckout}
        onCreate={onCreate}
        onDelete={onDelete}
        onRefresh={vi.fn()}
      />
    );
    expect(
      within(
        screen.getByTestId('git-branch-section-header-remote')
      ).getByTestId('remote-provider-icon-default')
    ).toBeTruthy();

    // 3. Branch groups have rounded-md background, no scope icon, and 3-level hierarchy indentation
    const localBody = screen.getByTestId('git-branch-section-body-local');
    expect(localBody.className).toContain('ml-2.5');
    expect(localBody.className).toContain('border-l');

    const featureGroup = within(localBody).getByTestId(
      'git-branch-group-feature'
    );
    expect(featureGroup.className).toContain('rounded-md');
    expect(featureGroup.querySelectorAll('svg').length).toBe(1);

    // Expand the feature group to inspect the branch row inside
    fireEvent.click(featureGroup);

    const featureGroupItems = within(localBody).getByTestId(
      'git-branch-group-items-feature'
    );
    expect(featureGroupItems.className).toContain('ml-2.5');
    expect(featureGroupItems.className).toContain('border-l');

    // Branch rows have rounded-md background, bold branch name, and clicking local non-current branch triggers checkout
    const featureRow = within(featureGroupItems).getByTestId(
      'git-branch-row-feature/login'
    );
    expect(featureRow.className).toContain('rounded-md');
    expect(featureRow.className).toContain('cursor-pointer');
    const loginLabel = within(featureRow).getByText('login');
    expect(loginLabel.className).toContain('font-bold');

    fireEvent.click(featureRow);
    expect(onCheckout).toHaveBeenCalledWith('feature/login');

    onCheckout.mockClear();
    fireEvent.click(screen.getByTestId('git-branch-row-main'));
    fireEvent.click(screen.getByTestId('git-branch-row-origin/main'));
    expect(onCheckout).not.toHaveBeenCalled();

    // Clicking LOCAL header collapses all local branches/groups, clicking again expands them
    fireEvent.click(screen.getByTestId('git-branch-section-header-local'));
    expect(screen.queryByTestId('git-branch-group-feature')).toBeNull();
    fireEvent.click(screen.getByTestId('git-branch-section-header-local'));
    expect(screen.getByTestId('git-branch-group-feature')).toBeTruthy();

    // Clicking REMOTE header collapses all remote branches, clicking again expands them
    expect(screen.getByTestId('git-branch-row-origin/main')).toBeTruthy();
    fireEvent.click(screen.getByTestId('git-branch-section-header-remote'));
    expect(screen.queryByTestId('git-branch-row-origin/main')).toBeNull();
    fireEvent.click(screen.getByTestId('git-branch-section-header-remote'));
    expect(screen.getByTestId('git-branch-row-origin/main')).toBeTruthy();
  });

  it('defines gap between Selector listbox options and margin-block between Selector trigger and popover menu', async () => {
    const fs = await import('node:fs');
    const path = await import('node:path');
    const css = fs.readFileSync(
      path.resolve(__dirname, '../../../styles/legacy/index.css'),
      'utf8'
    );

    expect(css).toMatch(
      /\.legacy-design \[popover\]:has\(\[role='listbox'\]\)\s*\{[^}]*margin-block:\s*4px !important;/
    );
    expect(css).toMatch(
      /\.legacy-design \[popover\]:has\(\[role='listbox'\]\) \[role='listbox'\][\s\S]*?\{[^}]*display:\s*flex;[^}]*flex-direction:\s*column;[^}]*gap:\s*6px;/
    );
  });
});

function makeMemberRepo(
  id: string,
  displayName: string,
  isPrimary = false
): RepoWithTargetBranch {
  return {
    id,
    path: `/worktrees/ws-1/${displayName}`,
    name: displayName,
    display_name: displayName,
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
    target_branch: 'main',
    member_dir_name: displayName,
    source_project_id: isPrimary ? 'proj-1' : 'proj-2',
    is_primary: isPrimary,
  };
}

function makeMemberStatus(
  repoId: string,
  displayName: string,
  overrides: Partial<WorkspaceRepoMemberStatus> = {}
): WorkspaceRepoMemberStatus {
  return {
    repo_id: repoId,
    source_project_id: overrides.is_primary ? 'proj-1' : 'proj-2',
    display_name: displayName,
    member_dir_name: displayName,
    worktree_path: `/worktrees/ws-1/${displayName}`,
    primary_repo_path: `/repos/${displayName}`,
    branch: 'feat/multi',
    target_branch: 'main',
    changed_files: 0,
    untracked_files: 0,
    conflict_files: 0,
    ahead: 0,
    behind: 0,
    has_uncommitted_changes: false,
    has_unmerged_commits: false,
    exists: true,
    is_primary: false,
    ...overrides,
  };
}

describe('GitPanel multi-repo bundle', () => {
  beforeEach(() => {
    gitPanelMocks.activeWorktreeId = 'ws-1';
    gitPanelMocks.workspaceRepos = [];
    gitPanelMocks.selectedRepoId = null;
    gitPanelMocks.setSelectedRepoId.mockReset();
    gitPanelMocks.repoStatuses = [];
    gitPanelMocks.refetchRepoStatuses.mockReset();
    gitPanelMocks.refetchRepoStatuses.mockResolvedValue({
      data: gitPanelMocks.repoStatuses,
    });
    gitPanelMocks.useGitStatusSpy.mockReset();
    gitPanelMocks.pushMock.mockReset();
    gitPanelMocks.createPrMock.mockReset();
    gitPanelMocks.toastSuccess.mockReset();
    gitPanelMocks.toastWarning.mockReset();
    gitPanelMocks.toastInfo.mockReset();
    gitPanelMocks.toastError.mockReset();
  });

  it('hides the multi-repo toolbar in single-repo workspaces', () => {
    gitPanelMocks.workspaceRepos = [
      makeMemberRepo('repo-primary', 'frontend', true),
    ];
    gitPanelMocks.selectedRepoId = 'repo-primary';

    render(<GitPanel />);

    expect(screen.queryByTestId('git-panel-multi-repo-toolbar')).toBeNull();
  });

  it('shows member repo selector with file counts, conflict badge, and switches to linked repos resolved from workspaceRepos', () => {
    gitPanelMocks.workspaceRepos = [
      makeMemberRepo('repo-primary', 'frontend', true),
      makeMemberRepo('repo-linked', 'backend', false),
    ];
    gitPanelMocks.selectedRepoId = 'repo-linked';
    gitPanelMocks.repoStatuses = [
      makeMemberStatus('repo-primary', 'frontend', {
        is_primary: true,
        changed_files: 2,
        untracked_files: 1,
        conflict_files: 0,
        ahead: 1,
      }),
      makeMemberStatus('repo-linked', 'backend', {
        changed_files: 4,
        untracked_files: 2,
        conflict_files: 2,
        ahead: 2,
      }),
    ];

    render(<GitPanel />);

    expect(
      screen.getByTestId('git-panel-multi-repo-toolbar')
    ).toBeInTheDocument();
    expect(screen.getByTestId('git-member-repo-selector')).toBeInTheDocument();
    expect(
      screen.getByTestId('git-repo-changed-count-repo-primary')
    ).toHaveTextContent('3');
    expect(
      screen.getByTestId('git-repo-changed-count-repo-linked')
    ).toHaveTextContent('6');
    expect(
      screen.queryByTestId('git-repo-conflict-icon-repo-primary')
    ).toBeNull();
    expect(
      screen.getByTestId('git-repo-conflict-icon-repo-linked')
    ).toBeInTheDocument();

    // Verify linked repo ID is passed down to useGitStatus even though projectRepos only contains repo-primary
    expect(gitPanelMocks.useGitStatusSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        workspaceId: 'ws-1',
        repoId: 'repo-linked',
      })
    );

    fireEvent.click(screen.getByTestId('git-member-repo-option-repo-primary'));
    expect(gitPanelMocks.setSelectedRepoId).toHaveBeenCalledWith(
      'repo-primary'
    );
  });

  it('pushes all committed repos sequentially without aborting when one repo fails', async () => {
    const statuses = [
      makeMemberStatus('repo-primary', 'frontend', {
        is_primary: true,
        ahead: 2,
      }),
      makeMemberStatus('repo-linked', 'backend', {
        ahead: 1,
      }),
      makeMemberStatus('repo-clean', 'shared', {
        ahead: 0,
      }),
    ];
    gitPanelMocks.workspaceRepos = [
      makeMemberRepo('repo-primary', 'frontend', true),
      makeMemberRepo('repo-linked', 'backend', false),
      makeMemberRepo('repo-clean', 'shared', false),
    ];
    gitPanelMocks.selectedRepoId = 'repo-primary';
    gitPanelMocks.repoStatuses = statuses;
    gitPanelMocks.refetchRepoStatuses.mockResolvedValue({ data: statuses });
    gitPanelMocks.getRepoStatusesMock.mockResolvedValue(statuses);

    gitPanelMocks.pushMock
      .mockResolvedValueOnce({
        success: false,
        message: 'rejected non-fast-forward',
      })
      .mockResolvedValueOnce({
        success: true,
        data: undefined,
      });

    render(<GitPanel />);

    fireEvent.click(screen.getByTestId('git-bundle-push-all-item'));

    await waitFor(() => {
      expect(gitPanelMocks.pushMock).toHaveBeenCalledTimes(2);
    });
    expect(gitPanelMocks.pushMock).toHaveBeenNthCalledWith(1, 'ws-1', {
      repo_id: 'repo-primary',
    });
    expect(gitPanelMocks.pushMock).toHaveBeenNthCalledWith(2, 'ws-1', {
      repo_id: 'repo-linked',
    });
    await waitFor(() => {
      expect(gitPanelMocks.toastError).toHaveBeenCalledTimes(1);
    });
  });
});

describe('BundleCreatePrDialog', () => {
  beforeEach(() => {
    gitPanelMocks.createPrMock.mockReset();
  });

  it('lists committed repos and creates PRs sequentially without aborting on a single-repo failure', async () => {
    const statuses = [
      makeMemberStatus('repo-primary', 'frontend', {
        is_primary: true,
        ahead: 2,
        branch: 'feat/multi',
        target_branch: 'main',
      }),
      makeMemberStatus('repo-linked', 'backend', {
        ahead: 1,
        branch: 'feat/multi',
        target_branch: 'develop',
      }),
      makeMemberStatus('repo-clean', 'shared', {
        ahead: 0,
      }),
    ];

    gitPanelMocks.createPrMock
      .mockResolvedValueOnce({
        success: false,
        message: 'gh auth required',
      })
      .mockResolvedValueOnce({
        success: true,
        data: 'https://github.com/org/backend/pull/42',
      });

    render(
      <HotkeysProvider initiallyActiveScopes={['dialog', 'kanban', 'projects']}>
        <BundleCreatePrDialog
          open={true}
          onOpenChange={vi.fn()}
          workspaceId="ws-1"
          defaultTitle="feat: multi-repo bundle"
          repoStatuses={statuses}
        />
      </HotkeysProvider>
    );

    expect(
      screen.getByTestId('bundle-pr-repo-row-repo-primary')
    ).toBeInTheDocument();
    expect(
      screen.getByTestId('bundle-pr-repo-row-repo-linked')
    ).toBeInTheDocument();
    expect(screen.queryByTestId('bundle-pr-repo-row-repo-clean')).toBeNull();

    fireEvent.click(screen.getByTestId('bundle-create-pr-submit'));

    await waitFor(() => {
      expect(gitPanelMocks.createPrMock).toHaveBeenCalledTimes(2);
    });
    expect(gitPanelMocks.createPrMock).toHaveBeenNthCalledWith(1, 'ws-1', {
      repo_id: 'repo-primary',
      title: 'feat: multi-repo bundle',
      body: null,
      target_branch: 'main',
      draft: false,
      auto_generate_description: false,
    });
    expect(gitPanelMocks.createPrMock).toHaveBeenNthCalledWith(2, 'ws-1', {
      repo_id: 'repo-linked',
      title: 'feat: multi-repo bundle',
      body: null,
      target_branch: 'develop',
      draft: false,
      auto_generate_description: false,
    });

    await waitFor(() => {
      expect(
        screen.getByTestId('bundle-pr-repo-row-repo-primary')
      ).toHaveTextContent('gh auth required');
    });
    const linkedLink = within(
      screen.getByTestId('bundle-pr-repo-row-repo-linked')
    ).getByRole('link');
    expect(linkedLink).toHaveAttribute(
      'href',
      'https://github.com/org/backend/pull/42'
    );
  });

  it('preserves created PR links and error statuses when repoStatuses rerenders with a new array reference', async () => {
    const initialStatuses = [
      makeMemberStatus('repo-primary', 'frontend', {
        is_primary: true,
        ahead: 2,
        branch: 'feat/multi',
        target_branch: 'main',
      }),
      makeMemberStatus('repo-linked', 'backend', {
        ahead: 1,
        branch: 'feat/multi',
        target_branch: 'develop',
      }),
    ];

    gitPanelMocks.createPrMock
      .mockResolvedValueOnce({
        success: false,
        message: 'gh auth required',
      })
      .mockResolvedValueOnce({
        success: true,
        data: 'https://github.com/org/backend/pull/99',
      });

    const onOpenChange = vi.fn();
    const { rerender } = render(
      <HotkeysProvider initiallyActiveScopes={['dialog', 'kanban', 'projects']}>
        <BundleCreatePrDialog
          open={true}
          onOpenChange={onOpenChange}
          workspaceId="ws-1"
          defaultTitle="feat: multi-repo bundle"
          repoStatuses={initialStatuses}
        />
      </HotkeysProvider>
    );

    fireEvent.click(screen.getByTestId('bundle-create-pr-submit'));

    await waitFor(() => {
      expect(
        screen.getByTestId('bundle-pr-repo-row-repo-primary')
      ).toHaveTextContent('gh auth required');
      expect(
        within(screen.getByTestId('bundle-pr-repo-row-repo-linked')).getByRole(
          'link'
        )
      ).toHaveAttribute('href', 'https://github.com/org/backend/pull/99');
    });

    // Simulate parent refetchRepoStatuses() returning a brand-new array identity
    const refetchedStatuses = initialStatuses.map((status) => ({ ...status }));
    rerender(
      <HotkeysProvider initiallyActiveScopes={['dialog', 'kanban', 'projects']}>
        <BundleCreatePrDialog
          open={true}
          onOpenChange={onOpenChange}
          workspaceId="ws-1"
          defaultTitle="feat: multi-repo bundle"
          repoStatuses={refetchedStatuses}
        />
      </HotkeysProvider>
    );

    expect(
      screen.getByTestId('bundle-pr-repo-row-repo-primary')
    ).toHaveTextContent('gh auth required');
    expect(
      within(screen.getByTestId('bundle-pr-repo-row-repo-linked')).getByRole(
        'link'
      )
    ).toHaveAttribute('href', 'https://github.com/org/backend/pull/99');
  });

  it('localizes structured PrError variants and only switches Cancel to Close when all eligible repos are created or none are eligible', async () => {
    const statuses = [
      makeMemberStatus('repo-a', 'frontend', {
        is_primary: true,
        ahead: 1,
        branch: 'feat/multi',
        target_branch: 'main',
      }),
      makeMemberStatus('repo-b', 'backend', {
        ahead: 1,
        branch: 'feat/multi',
        target_branch: 'develop',
      }),
    ];

    gitPanelMocks.createPrMock
      .mockResolvedValueOnce({
        success: false,
        error: { type: 'cli_not_installed', provider: 'GitHub' },
      })
      .mockResolvedValueOnce({
        success: false,
        error: { type: 'target_branch_not_found', branch: 'develop' },
      });

    const { rerender } = render(
      <HotkeysProvider initiallyActiveScopes={['dialog', 'kanban', 'projects']}>
        <BundleCreatePrDialog
          open={true}
          onOpenChange={vi.fn()}
          workspaceId="ws-1"
          defaultTitle="feat: multi-repo bundle"
          repoStatuses={statuses}
        />
      </HotkeysProvider>
    );

    const dismissBtn = screen.getByTestId('bundle-create-pr-dismiss');
    expect(dismissBtn).toHaveTextContent(/取消|Cancel/);

    // Unchecking all repos must NOT switch Cancel to Close
    fireEvent.click(screen.getByTestId('bundle-pr-checkbox-repo-a'));
    fireEvent.click(screen.getByTestId('bundle-pr-checkbox-repo-b'));
    expect(dismissBtn).toHaveTextContent(/取消|Cancel/);

    // Re-check both and submit to verify localized PrError strings
    fireEvent.click(screen.getByTestId('bundle-pr-checkbox-repo-a'));
    fireEvent.click(screen.getByTestId('bundle-pr-checkbox-repo-b'));
    fireEvent.click(screen.getByTestId('bundle-create-pr-submit'));

    await waitFor(() => {
      expect(screen.getByTestId('bundle-pr-repo-row-repo-a')).toHaveTextContent(
        /未安装 GitHub CLI|GitHub CLI is not installed/
      );
      expect(screen.getByTestId('bundle-pr-repo-row-repo-b')).toHaveTextContent(
        /未找到目标分支“develop”|Target branch "develop" not found/
      );
    });
    // Errors remain, so dismiss button stays Cancel
    expect(dismissBtn).toHaveTextContent(/取消|Cancel/);

    // Retry and succeed for both repos -> allDone switches button to Close
    gitPanelMocks.createPrMock
      .mockResolvedValueOnce({
        success: true,
        data: 'https://github.com/org/frontend/pull/1',
      })
      .mockResolvedValueOnce({
        success: true,
        data: 'https://github.com/org/backend/pull/2',
      });
    fireEvent.click(screen.getByTestId('bundle-create-pr-submit'));

    await waitFor(() => {
      expect(dismissBtn).toHaveTextContent(/关闭|Close/);
    });

    // When zero repos are eligible (ahead === 0), dismiss button shows Close immediately
    rerender(
      <HotkeysProvider initiallyActiveScopes={['dialog', 'kanban', 'projects']}>
        <BundleCreatePrDialog
          open={true}
          onOpenChange={vi.fn()}
          workspaceId="ws-1"
          defaultTitle="feat: empty"
          repoStatuses={[
            makeMemberStatus('repo-clean', 'shared', { ahead: 0 }),
          ]}
        />
      </HotkeysProvider>
    );
    expect(screen.getByTestId('bundle-create-pr-dismiss')).toHaveTextContent(
      /关闭|Close/
    );
  });
});
