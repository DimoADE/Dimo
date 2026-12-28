import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { render, screen } from '@testing-library/react';
import type { ReactNode } from 'react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { BranchInfoHeader } from './BranchInfoHeader';

const branchHeaderMocks = vi.hoisted(() => ({
  useTaskAttempt: vi.fn(),
  useWorkspaceBranchStatus: vi.fn(),
}));

const legacyStyles = readFileSync(
  resolve(process.cwd(), 'src/styles/legacy/index.css'),
  'utf8'
);

vi.mock('liquid-glass-react', () => ({
  default: ({
    children,
    cornerRadius,
    mode,
  }: {
    children: ReactNode;
    cornerRadius?: number;
    mode?: string;
  }) => (
    <div
      data-testid="liquid-glass"
      data-corner-radius={cornerRadius}
      data-mode={mode}
    >
      {children}
    </div>
  ),
}));

vi.mock('@/utils/platform', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/utils/platform')>();
  return {
    ...actual,
    usesSolidHostChrome: () => false,
  };
});

vi.mock('@/contexts/WorktreeContext', () => ({
  useWorktree: () => ({ activeWorktreeId: 'workspace-1' }),
  useOptionalWorktree: () => ({ activeWorktreeId: 'workspace-1' }),
}));

vi.mock('@/contexts/KanbanSessionContext', () => ({
  useKanbanSessionContext: () => ({ visibleRightSession: null }),
  useOptionalKanbanSessionContext: () => ({ visibleRightSession: null }),
}));

vi.mock('@/hooks/useWorkspaceBranchStatus', () => ({
  useWorkspaceBranchStatus: (...args: unknown[]) =>
    branchHeaderMocks.useWorkspaceBranchStatus(...args),
}));

vi.mock('@/hooks/useTaskAttempt', () => ({
  useTaskAttempt: branchHeaderMocks.useTaskAttempt,
}));

vi.mock('@/hooks/useTask', () => ({
  useTask: () => ({
    data: {
      id: 'task-1',
      status: 'inprogress',
    },
  }),
}));

describe('BranchInfoHeader', () => {
  beforeEach(() => {
    branchHeaderMocks.useWorkspaceBranchStatus.mockReturnValue({
      data: [
        {
          repo_id: 'repo-1',
          repo_name: 'Dimo',
          target_branch_name: 'main',
          commits_ahead: 2,
          commits_behind: 1,
          is_rebase_in_progress: false,
        },
      ],
    });
    branchHeaderMocks.useTaskAttempt.mockReturnValue({
      data: {
        task_id: 'task-1',
        use_worktree: true,
        branch: 'feature/liquid-toolbar',
      },
    });
  });

  it('omits top-left current and target branch labels while keeping commit status and Git Actions', () => {
    render(<BranchInfoHeader />);

    const toolbar = screen.getByRole('toolbar', {
      name: 'Git 工作区控制',
    });
    const glass = screen.getByTestId('liquid-glass');

    expect(glass).toHaveAttribute('data-corner-radius', '12');
    expect(glass).toHaveAttribute('data-mode', 'prominent');
    expect(glass).toContainElement(toolbar);
    expect(screen.getByRole('button', { name: 'Git 操作' })).toBeVisible();
    expect(
      screen.queryByRole('button', { name: '目标分支：main' })
    ).not.toBeInTheDocument();
    expect(screen.queryByText('main')).not.toBeInTheDocument();
    expect(
      screen.queryByText('feature/liquid-toolbar')
    ).not.toBeInTheDocument();
    expect(screen.queryByText('–')).not.toBeInTheDocument();
    expect(screen.getByText('2')).toBeVisible();
    expect(screen.getByText('1')).toBeVisible();

    const actionsRule =
      legacyStyles.match(/\.branch-info-actions\s*\{[^}]+\}/u)?.[0] ?? '';
    const primaryActionRule =
      legacyStyles.match(/\.branch-info-action-primary\s*\{[^}]+\}/u)?.[0] ??
      '';
    expect(actionsRule).not.toContain('border-left');
    expect(primaryActionRule).toContain(
      'color: var(--text-strong) !important;'
    );
  });

  it('does not render Git controls or branch banner for a workspace without a worktree', () => {
    branchHeaderMocks.useTaskAttempt.mockReturnValue({
      data: {
        task_id: 'task-1',
        use_worktree: false,
        branch: 'main',
      },
    });

    const { container } = render(<BranchInfoHeader />);

    expect(container).toBeEmptyDOMElement();
    expect(
      screen.queryByRole('toolbar', { name: 'Git 工作区控制' })
    ).not.toBeInTheDocument();
    expect(screen.queryByText('Git 操作')).not.toBeInTheDocument();
  });

  it('reserves scrollable clearance below the floating toolbar', () => {
    const clearanceRule =
      legacyStyles.match(
        /\.branch-info-header-host\s*\+\s*\.right-panel-conversation-region\s*\[data-panel='conversation-logs'\]\s*\{[^}]+\}/u
      )?.[0] ?? '';

    expect(clearanceRule).not.toBe('');

    render(
      <div className="legacy-design">
        <style>{clearanceRule}</style>
        <div className="branch-info-header-host" />
        <div className="right-panel-conversation-region">
          <div
            data-testid="conversation-viewport"
            data-panel="conversation-logs"
            className="h-full overflow-y-auto px-2 py-3"
            style={{ overflowY: 'auto' }}
          >
            First user message
          </div>
        </div>
      </div>
    );

    const viewport = screen.getByTestId('conversation-viewport');

    expect(getComputedStyle(viewport).overflowY).toBe('auto');
    expect(getComputedStyle(viewport).paddingTop).toBe('44px');
  });

  it('keeps the toolbar stably mounted for a worktree workspace while branchStatus is loading or empty', () => {
    branchHeaderMocks.useWorkspaceBranchStatus.mockReturnValue({
      data: [],
    });

    render(<BranchInfoHeader workspaceId="workspace-1" />);

    expect(
      screen.getByRole('toolbar', { name: 'Git 工作区控制' })
    ).toBeVisible();
    expect(screen.getByRole('button', { name: 'Git 操作' })).toBeVisible();
  });
});
