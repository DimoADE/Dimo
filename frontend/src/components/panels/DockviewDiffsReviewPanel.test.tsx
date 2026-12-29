import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import React from 'react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  Diff,
  RepoWithTargetBranch,
  WorkspaceRepoMemberStatus,
} from 'shared/types';
import DockviewDiffsReviewPanel from './DockviewDiffsReviewPanel';

import type { DiffReviewSource } from '@/stores/useGitDiffNavigationStore';

const {
  activeWorktreeIdState,
  diffState,
  attemptReposState,
  getRepoStatusesMock,
  commitDiffState,
  targetPathState,
  clearTargetPathMock,
  reviewSourceState,
  clearReviewSourceMock,
  getWorktreeDiffsMock,
  useDiffStreamSpy,
} = vi.hoisted(() => ({
  activeWorktreeIdState: { current: 'workspace-1' as string | null },
  diffState: { current: [] as Diff[] },
  attemptReposState: { current: [] as RepoWithTargetBranch[] },
  getRepoStatusesMock: vi.fn(async () => [] as WorkspaceRepoMemberStatus[]),
  commitDiffState: {
    current: {
      commitSha: null as string | null,
      commitInfo: null as {
        sha: string;
        summary: string;
        body?: string;
        author: string;
        timestamp: number;
      } | null,
      commitDiffs: [] as Diff[],
      isLoading: false,
      clearCommitDiff: vi.fn(),
    },
  },
  targetPathState: {
    current: {
      targetPath: null as string | null,
      targetRepoId: null as string | null,
      requestToken: 0,
    },
  },
  clearTargetPathMock: vi.fn(),
  reviewSourceState: { current: null as DiffReviewSource | null },
  clearReviewSourceMock: vi.fn(),
  getWorktreeDiffsMock: vi.fn(async () => [] as Diff[]),
  useDiffStreamSpy: vi.fn(),
}));

vi.mock('@/lib/api', () => ({
  repoApi: {
    getWorktreeDiffs: getWorktreeDiffsMock,
  },
  attemptsApi: {
    getRepoStatuses: getRepoStatusesMock,
  },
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

vi.mock('@/contexts/WorktreeContext', () => ({
  useWorktree: () => ({ activeWorktreeId: activeWorktreeIdState.current }),
}));

vi.mock('@/hooks/useAttempt', () => ({
  useAttempt: () => ({
    data: activeWorktreeIdState.current
      ? { id: activeWorktreeIdState.current }
      : null,
  }),
}));

vi.mock('@/hooks/useAttemptRepo', () => ({
  useAttemptRepo: () => ({
    repos: attemptReposState.current,
    selectedRepoId: attemptReposState.current[0]?.id ?? null,
    setSelectedRepoId: vi.fn(),
    isLoading: false,
  }),
}));

vi.mock('@/hooks/useDiffStream', () => ({
  useDiffStream: (workspaceId: string | null, enabled: boolean) => {
    useDiffStreamSpy(workspaceId, enabled);
    return {
      diffs: diffState.current,
      error: null,
      isInitialized: true,
    };
  },
}));

vi.mock('@/stores/useCommitDiffStore', () => ({
  useCommitDiffStore: () => commitDiffState.current,
}));

vi.mock('@/stores/useGitDiffNavigationStore', () => ({
  useGitDiffNavigationStore: (selector: (state: unknown) => unknown) =>
    selector({
      targetPath: targetPathState.current.targetPath,
      targetRepoId: targetPathState.current.targetRepoId,
      requestToken: targetPathState.current.requestToken,
      clearTargetPath: clearTargetPathMock,
      reviewSource: reviewSourceState.current,
      clearReviewSource: clearReviewSourceMock,
    }),
}));

vi.mock('@/components/DiffViewSwitch', async (importOriginal) => {
  const actual =
    await importOriginal<typeof import('@/components/DiffViewSwitch')>();
  return {
    ...actual,
    default: ({ visibleLabelCount }: { visibleLabelCount?: number }) => (
      <div
        data-testid="diff-view-switch"
        data-visible-labels={String(visibleLabelCount ?? 4)}
      />
    ),
  };
});

vi.mock('@/components/DiffCard', () => ({
  default: ({ diff, expanded }: { diff: Diff; expanded: boolean }) => (
    <div
      data-testid="diff-card"
      data-path={diff.newPath ?? diff.oldPath}
      data-repo-id={diff.repoId ?? ''}
      data-expanded={String(expanded)}
    />
  ),
}));

vi.mock('@/components/diff/DiffFileTree', () => ({
  DiffFileTree: ({
    files,
    onFileClick,
    activeFileId,
    groupByRepo,
  }: {
    files: { id: string; path: string; repoId?: string | null }[];
    onFileClick: (id: string) => void;
    activeFileId?: string | null;
    groupByRepo?: boolean;
  }) => (
    <div
      aria-label="Changed file tree"
      data-active-file-id={activeFileId ?? ''}
      data-group-by-repo={String(Boolean(groupByRepo))}
    >
      {files.map((file) => (
        <button
          key={file.id}
          data-file-id={file.id}
          onClick={() => onFileClick(file.id)}
        >
          {file.path}
        </button>
      ))}
    </div>
  ),
}));

function diff(
  path: string,
  additions: number,
  deletions = 0,
  repoId: string | null = null
): Diff {
  return {
    change: 'modified',
    oldPath: path,
    newPath: path,
    oldContent: 'old',
    newContent: 'new',
    contentOmitted: false,
    additions,
    deletions,
    repoId,
  };
}

function makeWorkspaceRepo(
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

function renderPanel(queryClient?: QueryClient) {
  const client =
    queryClient ??
    new QueryClient({
      defaultOptions: {
        queries: { retry: false },
      },
    });
  const utils = render(
    <QueryClientProvider client={client}>
      <DockviewDiffsReviewPanel />
    </QueryClientProvider>
  );
  return {
    ...utils,
    queryClient: client,
    rerenderPanel: () =>
      utils.rerender(
        <QueryClientProvider client={client}>
          <DockviewDiffsReviewPanel />
        </QueryClientProvider>
      ),
  };
}

describe('DockviewDiffsReviewPanel large changes', () => {
  beforeEach(() => {
    activeWorktreeIdState.current = 'workspace-1';
    attemptReposState.current = [];
    getRepoStatusesMock.mockReset();
    getRepoStatusesMock.mockResolvedValue([]);
    targetPathState.current = {
      targetPath: null,
      targetRepoId: null,
      requestToken: 0,
    };
    clearTargetPathMock.mockReset();
    clearReviewSourceMock.mockReset();
    getWorktreeDiffsMock.mockReset();
    getWorktreeDiffsMock.mockResolvedValue([]);
    useDiffStreamSpy.mockReset();
    reviewSourceState.current = null;
    commitDiffState.current = {
      commitSha: null,
      commitInfo: null,
      commitDiffs: [],
      isLoading: false,
      clearCommitDiff: vi.fn(),
    };
    vi.stubGlobal(
      'IntersectionObserver',
      class {
        observe() {}
        disconnect() {}
      }
    );
    HTMLElement.prototype.scrollIntoView = vi.fn();
  });

  it('renders one expanded diff while keeping the complete file tree above 10,000 changed lines', async () => {
    diffState.current = [
      diff('src/large.ts', 10_001),
      diff('src/second.ts', 3),
      diff('src/third.ts', 2),
    ];

    renderPanel();

    await waitFor(() =>
      expect(screen.getAllByTestId('diff-card')).toHaveLength(1)
    );
    expect(screen.getByTestId('diff-card')).toHaveAttribute(
      'data-path',
      'src/large.ts'
    );
    expect(screen.getByTestId('diff-card')).toHaveAttribute(
      'data-expanded',
      'true'
    );
    expect(
      screen.getByLabelText('Changed file tree').querySelectorAll('button')
    ).toHaveLength(3);

    fireEvent.click(screen.getByRole('button', { name: 'src/third.ts' }));

    await waitFor(() =>
      expect(screen.getByTestId('diff-card')).toHaveAttribute(
        'data-path',
        'src/third.ts'
      )
    );
    expect(screen.getAllByTestId('diff-card')).toHaveLength(1);
  });

  it('continues rendering every diff at or below 10,000 changed lines', () => {
    diffState.current = [diff('src/first.ts', 9_995), diff('src/second.ts', 5)];

    renderPanel();

    expect(screen.getAllByTestId('diff-card')).toHaveLength(2);
  });

  it('puts the file count beside Changes and resizes from the left edge', () => {
    diffState.current = [
      diff('src/first.ts', 160, 140),
      diff('src/second.ts', 4, 2),
    ];

    renderPanel();

    expect(screen.getByText('Changes')).toBeInTheDocument();
    expect(screen.getByText('2 Files')).toBeInTheDocument();
    expect(screen.queryByText(/个文件已更改/)).not.toBeInTheDocument();
    expect(screen.queryByText(/个文件$/)).not.toBeInTheDocument();
    expect(screen.getByTestId('diff-view-switch')).toBeInTheDocument();

    const stats = screen.getByTestId('changes-line-stats');
    expect(stats).toHaveTextContent('+164');
    expect(stats).toHaveTextContent('-142');
    expect(stats.className).toContain('hidden');

    const sidebar = screen.getByRole('separator').parentElement;
    expect(sidebar).toHaveStyle({ width: '240px' });
    fireEvent.pointerDown(screen.getByRole('separator'), { clientX: 100 });
    fireEvent.pointerMove(window, { clientX: 40 });
    expect(sidebar).toHaveStyle({ width: '300px' });
    fireEvent.pointerMove(window, { clientX: -1000 });
    expect(sidebar).toHaveStyle({ width: '480px' });
    fireEvent.pointerUp(window);
  });

  it('progressively hides DiffViewSwitch button labels from right to left as available width shrinks while keeping all icons', async () => {
    const actualModule = await vi.importActual<
      typeof import('@/components/DiffViewSwitch')
    >('@/components/DiffViewSwitch');
    const RealDiffViewSwitch = actualModule.default;
    const { computeDiffViewVisibleLabelCount } = actualModule;

    expect(computeDiffViewVisibleLabelCount(320)).toBe(4);
    expect(computeDiffViewVisibleLabelCount(280)).toBe(3);
    expect(computeDiffViewVisibleLabelCount(230)).toBe(2);
    expect(computeDiffViewVisibleLabelCount(180)).toBe(1);
    expect(computeDiffViewVisibleLabelCount(130)).toBe(0);

    const { rerender, container } = render(
      <RealDiffViewSwitch visibleLabelCount={4} />
    );
    expect(container.querySelectorAll('.diff-toolbar-btn-label')).toHaveLength(
      4
    );
    expect(container.querySelectorAll('button svg')).toHaveLength(4);

    // Narrow step 1: rightmost label (4th button) hides first
    rerender(<RealDiffViewSwitch visibleLabelCount={3} />);
    expect(container.querySelectorAll('.diff-toolbar-btn-label')).toHaveLength(
      3
    );
    expect(
      container
        .querySelectorAll('button')[3]
        ?.querySelector('.diff-toolbar-btn-label')
    ).toBeNull();
    expect(container.querySelectorAll('button svg')).toHaveLength(4);

    // Narrow step 2: 3rd button label hides next
    rerender(<RealDiffViewSwitch visibleLabelCount={2} />);
    expect(container.querySelectorAll('.diff-toolbar-btn-label')).toHaveLength(
      2
    );
    expect(
      container
        .querySelectorAll('button')[2]
        ?.querySelector('.diff-toolbar-btn-label')
    ).toBeNull();
    expect(container.querySelectorAll('button svg')).toHaveLength(4);

    // Narrow step 3: 2nd button label hides next
    rerender(<RealDiffViewSwitch visibleLabelCount={1} />);
    expect(container.querySelectorAll('.diff-toolbar-btn-label')).toHaveLength(
      1
    );
    expect(
      container
        .querySelectorAll('button')[0]
        ?.querySelector('.diff-toolbar-btn-label')
    ).not.toBeNull();
    expect(container.querySelectorAll('button svg')).toHaveLength(4);

    // Narrow step 4: all labels hidden, all 4 icons still rendered
    rerender(<RealDiffViewSwitch visibleLabelCount={0} />);
    expect(container.querySelectorAll('.diff-toolbar-btn-label')).toHaveLength(
      0
    );
    expect(container.querySelectorAll('button svg')).toHaveLength(4);
  });

  it('renders Commit Diff info card with rounded corners, bottom spacing, widened description, and left-aligned ButtonGroup with right-aligned Expand All button', () => {
    commitDiffState.current = {
      commitSha: '3ab7835d80de',
      commitInfo: {
        sha: '3ab7835d80de1234',
        summary: 'merge(workspace): reshape the right sidebar',
        body: 'Bring the session timeline, diff review, notes quoting, and the\nelement-picker removal onto master.',
        author: 'Xircth',
        timestamp: 1700000000,
      },
      commitDiffs: [diff('crates/agents/src/conversation.rs', 6, 0)],
      isLoading: false,
      clearCommitDiff: vi.fn(),
    };

    const { container } = renderPanel();

    const infoCard = screen.getByTestId('commit-diff-info-card');
    expect(infoCard.className).toContain('rounded-xl');
    expect(infoCard.className).toContain('mb-2.5');

    const bodyEl = screen.getByTestId('commit-diff-body');
    expect(bodyEl.className).toContain('w-full');
    expect(bodyEl.className).toContain('max-w-none');
    expect(bodyEl.textContent).toBe(
      'Bring the session timeline, diff review, notes quoting, and the element-picker removal onto master.'
    );

    const toolbar = container.querySelector('.diff-review-toolbar');
    expect(toolbar?.className).toContain('justify-between');
    expect(toolbar?.className).not.toContain('justify-end');

    const expandGroup = container.querySelector('.diff-expand-button-group');
    expect(expandGroup?.className).toContain('ml-auto');
  });

  it('renders read-only branch diff from reviewSource with dismissible context banner', () => {
    reviewSourceState.current = {
      kind: 'branch',
      repoId: 'repo-1',
      branch: 'feat/readonly-branch',
      baseBranch: 'main',
      diffs: [diff('src/branch-only.ts', 12, 3)],
      isLoading: false,
    };

    renderPanel();

    const banner = screen.getByTestId('diff-review-source-banner');
    expect(banner.textContent).toContain('feat/readonly-branch');
    expect(banner.textContent).toContain('main');
    expect(screen.getByTestId('diff-card')).toHaveAttribute(
      'data-path',
      'src/branch-only.ts'
    );

    const closeBtn = banner.querySelector('button');
    expect(closeBtn).toBeTruthy();
    fireEvent.click(closeBtn!);
    expect(clearReviewSourceMock).toHaveBeenCalledTimes(1);
  });

  it('loads external worktree diffs via repoApi.getWorktreeDiffs when reviewSource has no workspaceId', async () => {
    getWorktreeDiffsMock.mockResolvedValueOnce([
      diff('src/external-worktree.ts', 4, 1),
    ]);
    reviewSourceState.current = {
      kind: 'worktree',
      repoId: 'repo-1',
      worktreePath: '/tmp/external-wt',
      workspaceId: null,
      label: 'external-wt',
      branch: 'hotfix/auth',
      isMain: false,
    };

    renderPanel();

    await waitFor(() =>
      expect(getWorktreeDiffsMock).toHaveBeenCalledWith(
        'repo-1',
        '/tmp/external-wt'
      )
    );
    await waitFor(() =>
      expect(screen.getByTestId('diff-card')).toHaveAttribute(
        'data-path',
        'src/external-worktree.ts'
      )
    );
    const banner = screen.getByTestId('diff-review-source-banner');
    expect(banner.textContent).toContain('external-wt');
    expect(banner.textContent).toContain('hotfix/auth');
  });

  it('hides the repo filter selector in single-repo workspaces', () => {
    attemptReposState.current = [makeWorkspaceRepo('repo-1', 'frontend', true)];
    diffState.current = [diff('src/app.ts', 5, 1, 'repo-1')];

    renderPanel();

    expect(screen.queryByTestId('diff-repo-filter')).toBeNull();
    expect(screen.getAllByTestId('diff-card')).toHaveLength(1);
  });

  it('shows All Repositories by default in multi-repo workspaces, filters diffs by member repo, and marks conflicting repos', async () => {
    attemptReposState.current = [
      makeWorkspaceRepo('repo-1', 'frontend', true),
      makeWorkspaceRepo('repo-2', 'backend', false),
    ];
    getRepoStatusesMock.mockResolvedValue([
      {
        repo_id: 'repo-1',
        source_project_id: 'proj-1',
        display_name: 'frontend',
        member_dir_name: 'frontend',
        worktree_path: '/worktrees/ws-1/frontend',
        primary_repo_path: '/repos/frontend',
        branch: 'feat/multi',
        target_branch: 'main',
        changed_files: 1,
        untracked_files: 0,
        conflict_files: 0,
        ahead: 1,
        behind: 0,
        has_uncommitted_changes: true,
        has_unmerged_commits: true,
        exists: true,
        is_primary: true,
      },
      {
        repo_id: 'repo-2',
        source_project_id: 'proj-2',
        display_name: 'backend',
        member_dir_name: 'backend',
        worktree_path: '/worktrees/ws-1/backend',
        primary_repo_path: '/repos/backend',
        branch: 'feat/multi',
        target_branch: 'main',
        changed_files: 2,
        untracked_files: 0,
        conflict_files: 1,
        ahead: 1,
        behind: 0,
        has_uncommitted_changes: true,
        has_unmerged_commits: true,
        exists: true,
        is_primary: false,
      },
    ]);
    diffState.current = [
      diff('src/ui.ts', 5, 1, 'repo-1'),
      diff('src/server.rs', 12, 2, 'repo-2'),
      diff('src/routes.rs', 8, 0, 'repo-2'),
    ];

    renderPanel();

    expect(screen.getByTestId('diff-repo-filter')).toBeInTheDocument();
    expect(screen.getByTestId('diff-repo-option-all')).toHaveTextContent('3');
    expect(screen.getByTestId('diff-repo-option-repo-1')).toHaveTextContent(
      'frontend'
    );
    expect(screen.getByTestId('diff-repo-option-repo-1')).toHaveTextContent(
      '1'
    );
    expect(screen.getByTestId('diff-repo-option-repo-2')).toHaveTextContent(
      'backend'
    );
    expect(screen.getByTestId('diff-repo-option-repo-2')).toHaveTextContent(
      '2'
    );

    await waitFor(() => {
      expect(
        screen.getByTestId('diff-repo-conflict-icon-repo-2')
      ).toBeInTheDocument();
    });
    expect(screen.queryByTestId('diff-repo-conflict-icon-repo-1')).toBeNull();

    // All 3 diffs visible by default
    expect(screen.getAllByTestId('diff-card')).toHaveLength(3);

    // Filter to repo-1
    fireEvent.click(screen.getByTestId('diff-repo-option-repo-1'));
    await waitFor(() => {
      expect(screen.getAllByTestId('diff-card')).toHaveLength(1);
    });
    expect(screen.getByTestId('diff-card')).toHaveAttribute(
      'data-path',
      'src/ui.ts'
    );

    // Filter to repo-2
    fireEvent.click(screen.getByTestId('diff-repo-option-repo-2'));
    await waitFor(() => {
      expect(screen.getAllByTestId('diff-card')).toHaveLength(2);
    });

    // Switch back to All Repositories
    fireEvent.click(screen.getByTestId('diff-repo-option-all'));
    await waitFor(() => {
      expect(screen.getAllByTestId('diff-card')).toHaveLength(3);
    });
  });

  it('switches selectedRepoFilter when targetPath matches a diff in another repo and refreshes conflicts on query invalidation', async () => {
    attemptReposState.current = [
      makeWorkspaceRepo('repo-1', 'frontend', true),
      makeWorkspaceRepo('repo-2', 'backend', false),
    ];
    getRepoStatusesMock
      .mockResolvedValueOnce([
        {
          repo_id: 'repo-1',
          source_project_id: 'proj-1',
          display_name: 'frontend',
          member_dir_name: 'frontend',
          worktree_path: '/worktrees/ws-1/frontend',
          primary_repo_path: '/repos/frontend',
          branch: 'feat/multi',
          target_branch: 'main',
          changed_files: 1,
          untracked_files: 0,
          conflict_files: 0,
          ahead: 0,
          behind: 0,
          has_uncommitted_changes: true,
          has_unmerged_commits: false,
          exists: true,
          is_primary: true,
        },
        {
          repo_id: 'repo-2',
          source_project_id: 'proj-2',
          display_name: 'backend',
          member_dir_name: 'backend',
          worktree_path: '/worktrees/ws-1/backend',
          primary_repo_path: '/repos/backend',
          branch: 'feat/multi',
          target_branch: 'main',
          changed_files: 1,
          untracked_files: 0,
          conflict_files: 0,
          ahead: 0,
          behind: 0,
          has_uncommitted_changes: true,
          has_unmerged_commits: false,
          exists: true,
          is_primary: false,
        },
      ])
      .mockResolvedValueOnce([
        {
          repo_id: 'repo-1',
          source_project_id: 'proj-1',
          display_name: 'frontend',
          member_dir_name: 'frontend',
          worktree_path: '/worktrees/ws-1/frontend',
          primary_repo_path: '/repos/frontend',
          branch: 'feat/multi',
          target_branch: 'main',
          changed_files: 1,
          untracked_files: 0,
          conflict_files: 0,
          ahead: 0,
          behind: 0,
          has_uncommitted_changes: true,
          has_unmerged_commits: false,
          exists: true,
          is_primary: true,
        },
        {
          repo_id: 'repo-2',
          source_project_id: 'proj-2',
          display_name: 'backend',
          member_dir_name: 'backend',
          worktree_path: '/worktrees/ws-1/backend',
          primary_repo_path: '/repos/backend',
          branch: 'feat/multi',
          target_branch: 'main',
          changed_files: 1,
          untracked_files: 0,
          conflict_files: 2,
          ahead: 0,
          behind: 0,
          has_uncommitted_changes: true,
          has_unmerged_commits: false,
          exists: true,
          is_primary: false,
        },
      ]);
    diffState.current = [
      diff('src/ui.ts', 5, 1, 'repo-1'),
      diff('src/server.rs', 12, 2, 'repo-2'),
    ];

    const { queryClient, rerenderPanel } = renderPanel();

    // Narrow filter to repo-1
    fireEvent.click(screen.getByTestId('diff-repo-option-repo-1'));
    await waitFor(() => {
      expect(screen.getAllByTestId('diff-card')).toHaveLength(1);
    });

    // Navigate to a diff belonging to repo-2
    targetPathState.current = {
      targetPath: 'src/server.rs',
      targetRepoId: null,
      requestToken: 1,
    };
    rerenderPanel();

    await waitFor(() => {
      expect(clearTargetPathMock).toHaveBeenCalledTimes(1);
      expect(screen.getByTestId('diff-card')).toHaveAttribute(
        'data-path',
        'src/server.rs'
      );
    });

    // Invalidate workspaceRepoStatuses query (simulating workspace-repos-changed event)
    expect(screen.queryByTestId('diff-repo-conflict-icon-repo-2')).toBeNull();
    await queryClient.invalidateQueries({
      queryKey: ['workspaceRepoStatuses', 'workspace-1'],
    });
    await waitFor(() => {
      expect(
        screen.getByTestId('diff-repo-conflict-icon-repo-2')
      ).toBeInTheDocument();
    });

    // Verify streamResubscribing resets cleanly if workspace changes mid-resubscribe
    attemptReposState.current = [
      makeWorkspaceRepo('repo-1', 'frontend', true),
      makeWorkspaceRepo('repo-2', 'backend', false),
      makeWorkspaceRepo('repo-3', 'sdk', false),
    ];
    rerenderPanel();
    activeWorktreeIdState.current = 'workspace-2';
    attemptReposState.current = [makeWorkspaceRepo('repo-4', 'other', true)];
    rerenderPanel();

    await waitFor(() => {
      const lastCall =
        useDiffStreamSpy.mock.calls[useDiffStreamSpy.mock.calls.length - 1];
      expect(lastCall).toEqual(['workspace-2', true]);
    });
  });

  it('focuses the matching repoId when duplicate relative paths exist across repositories', async () => {
    attemptReposState.current = [
      makeWorkspaceRepo('repo-a', 'frontend', true),
      makeWorkspaceRepo('repo-b', 'backend', false),
    ];
    diffState.current = [
      diff('package.json', 2, 1, 'repo-a'),
      diff('package.json', 5, 0, 'repo-b'),
    ];
    targetPathState.current = {
      targetPath: 'package.json',
      targetRepoId: 'repo-b',
      requestToken: 1,
    };

    renderPanel();

    const tree = screen.getByLabelText('Changed file tree');
    expect(tree).toHaveAttribute('data-group-by-repo', 'true');

    await waitFor(() => {
      expect(clearTargetPathMock).toHaveBeenCalledTimes(1);
      expect(tree).toHaveAttribute(
        'data-active-file-id',
        'repo-b:package.json'
      );
    });
  });

  it('uses a wider compact toolbar breakpoint in multi-repo mode to prevent overflow', async () => {
    let observedCallback: ResizeObserverCallback | null = null;
    vi.stubGlobal(
      'ResizeObserver',
      class {
        constructor(callback: ResizeObserverCallback) {
          observedCallback = callback;
        }
        observe() {}
        disconnect() {}
      }
    );

    attemptReposState.current = [
      makeWorkspaceRepo('repo-a', 'frontend', true),
      makeWorkspaceRepo('repo-b', 'backend', false),
    ];
    diffState.current = [
      diff('src/a.ts', 2, 1, 'repo-a'),
      diff('src/b.ts', 3, 1, 'repo-b'),
    ];

    renderPanel();

    const toolbar = document.querySelector('.diff-review-toolbar');
    expect(toolbar).not.toBeNull();
    expect(observedCallback).not.toBeNull();

    // At 360px width (innerWidth 336px < 380px multi-repo threshold),
    // visibleLabelCount shrinks to 0 and expand/collapse becomes icon-only.
    observedCallback!(
      [
        {
          target: toolbar as Element,
          contentRect: { width: 360 } as DOMRectReadOnly,
        } as ResizeObserverEntry,
      ],
      {} as ResizeObserver
    );

    await waitFor(() => {
      expect(screen.getByTestId('diff-view-switch')).toHaveAttribute(
        'data-visible-labels',
        '0'
      );
      expect(screen.queryByText('diffsReviewPanel.collapseAll')).toBeNull();
    });
  });
});
