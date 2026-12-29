import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from '@testing-library/react';
import type { IDockviewPanelProps } from 'dockview-react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  RepoWithTargetBranch,
  WorkspaceRepoMemberStatus,
} from 'shared/types';
import { useFileTreeStore } from '@/stores/useFileTreeStore';
import DockviewFileTreePanel from './DockviewFileTreePanel';

const mocks = vi.hoisted(() => ({
  pickHostDirectory: vi.fn(),
  listDirectoryChildren: vi.fn(),
  subscribeFileTreeChanges: vi.fn(),
  openFilePreview: vi.fn(),
  renameFilePreviews: vi.fn(),
  openEditor: vi.fn(),
  getRepoStatuses: vi.fn(),
  projectState: {
    projectId: undefined as string | undefined,
    project: undefined as { id: string; root_path?: string | null } | undefined,
  },
  repos: [] as Array<{ path: string }>,
  activeWorktreeId: null as string | null,
  workspace: undefined as
    | {
        id: string;
        project_id: string;
        use_worktree: boolean;
        branch: string;
        container_ref?: string | null;
      }
    | undefined,
  workspaceRepos: [] as RepoWithTargetBranch[],
}));

vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (key: string) => key,
  }),
}));

vi.mock('@/lib/hostFs', () => ({
  pickHostDirectory: mocks.pickHostDirectory,
}));

vi.mock('@/lib/api', () => ({
  fileTreeApi: {
    listDirectoryChildren: mocks.listDirectoryChildren,
  },
  attemptsApi: {
    openEditor: mocks.openEditor,
    getRepoStatuses: mocks.getRepoStatuses,
  },
}));

vi.mock('@/lib/fileTreeChangeStream', () => ({
  subscribeFileTreeChanges: mocks.subscribeFileTreeChanges,
}));

vi.mock('@/hooks/usePanelActions', () => ({
  usePanelActions: () => ({
    openFilePreview: mocks.openFilePreview,
    renameFilePreviews: mocks.renameFilePreviews,
  }),
}));

vi.mock('@/contexts/ProjectContext', () => ({
  useProject: () => mocks.projectState,
}));

vi.mock('@/hooks/useProjectRepos', () => ({
  useProjectRepos: () => ({ data: mocks.repos }),
}));

vi.mock('@/contexts/WorktreeContext', () => ({
  useWorktree: () => ({ activeWorktreeId: mocks.activeWorktreeId }),
}));

vi.mock('@/hooks/useAttempt', () => ({
  useAttempt: () => ({ data: mocks.workspace }),
}));

vi.mock('@/hooks/useAttemptRepo', () => ({
  useAttemptRepo: () => ({ repos: mocks.workspaceRepos }),
}));

vi.mock('@/components/file-tree/FileTreePanel', () => ({
  FileTreePanel: ({
    workspacePath,
    files,
    directories,
    revealTarget,
    onOpenInExternalEditor,
  }: {
    workspacePath: string;
    files: string[];
    directories: string[];
    revealTarget?: {
      path: string;
      nodeType: 'file' | 'folder';
      requestId: number;
    } | null;
    onOpenInExternalEditor?: (relativePath: string) => void;
  }) => (
    <div data-testid="mock-file-tree-panel">
      <div data-testid="workspace-path">{workspacePath}</div>
      <div data-testid="file-list">{files.join(',')}</div>
      <div data-testid="dir-list">{directories.join(',')}</div>
      <div data-testid="reveal-target">{revealTarget?.path ?? ''}</div>
      <button
        type="button"
        data-testid="open-external-editor-btn"
        onClick={() => onOpenInExternalEditor?.('src/lib.rs')}
      >
        Open External
      </button>
    </div>
  ),
}));

function buildPanelProps(): IDockviewPanelProps {
  return {
    params: {},
    api: {} as IDockviewPanelProps['api'],
    containerApi: {} as IDockviewPanelProps['containerApi'],
  };
}

function renderPanel() {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  const utils = render(
    <QueryClientProvider client={queryClient}>
      <DockviewFileTreePanel {...buildPanelProps()} />
    </QueryClientProvider>
  );
  return {
    ...utils,
    rerenderPanel: () =>
      utils.rerender(
        <QueryClientProvider client={queryClient}>
          <DockviewFileTreePanel {...buildPanelProps()} />
        </QueryClientProvider>
      ),
  };
}

describe('DockviewFileTreePanel', () => {
  beforeEach(() => {
    useFileTreeStore.setState({
      rootPath: null,
      selectedFilePath: null,
      diffFilePath: null,
      revealTarget: null,
    });
    mocks.pickHostDirectory.mockReset();
    mocks.listDirectoryChildren.mockReset();
    mocks.subscribeFileTreeChanges.mockReset();
    mocks.subscribeFileTreeChanges.mockReturnValue(() => {});
    mocks.openEditor.mockReset();
    mocks.openEditor.mockResolvedValue({ url: null });
    mocks.getRepoStatuses.mockReset();
    mocks.getRepoStatuses.mockResolvedValue([]);
    mocks.projectState = { projectId: undefined, project: undefined };
    mocks.repos = [];
    mocks.activeWorktreeId = null;
    mocks.workspace = undefined;
    mocks.workspaceRepos = [];
  });

  it('loads directory contents after picking a folder manually when no project folder is active', async () => {
    const pickedFolder = 'C:\\Users\\alice\\Documents\\demo-folder';
    mocks.pickHostDirectory.mockResolvedValue(pickedFolder);
    mocks.listDirectoryChildren.mockResolvedValue({
      files: ['README.md'],
      directories: ['src'],
      gitignored_files: [],
      gitignored_directories: [],
    });

    renderPanel();

    const openButton = screen.getByRole('button', {
      name: 'fileTreePanel.openFolder',
    });
    fireEvent.click(openButton);

    await waitFor(() => {
      expect(mocks.listDirectoryChildren).toHaveBeenCalledWith(
        pickedFolder,
        ''
      );
    });

    expect(screen.getByTestId('workspace-path')).toHaveTextContent(
      pickedFolder
    );
    expect(screen.getByTestId('file-list')).toHaveTextContent('README.md');
    expect(screen.getByTestId('dir-list')).toHaveTextContent('src');
  });

  it('clears the manually picked folder when switching to another project', async () => {
    const pickedFolder = 'C:\\Users\\alice\\Documents\\manual-folder';
    const nextProjectFolder = 'C:\\Users\\alice\\Documents\\project-b';
    mocks.pickHostDirectory.mockResolvedValue(pickedFolder);
    mocks.listDirectoryChildren.mockImplementation(async (rootPath: string) => {
      if (rootPath === pickedFolder) {
        return {
          files: ['manual.txt'],
          directories: [],
          gitignored_files: [],
          gitignored_directories: [],
        };
      }
      if (rootPath === nextProjectFolder) {
        return {
          files: ['project-b.ts'],
          directories: [],
          gitignored_files: [],
          gitignored_directories: [],
        };
      }
      return {
        files: [],
        directories: [],
        gitignored_files: [],
        gitignored_directories: [],
      };
    });

    const { rerenderPanel } = renderPanel();

    fireEvent.click(
      screen.getByRole('button', { name: 'fileTreePanel.openFolder' })
    );

    await waitFor(() => {
      expect(screen.getByTestId('file-list')).toHaveTextContent('manual.txt');
    });

    mocks.projectState = {
      projectId: 'project-b',
      project: { id: 'project-b', root_path: nextProjectFolder },
    };

    rerenderPanel();

    await waitFor(() => {
      expect(mocks.listDirectoryChildren).toHaveBeenCalledWith(
        nextProjectFolder,
        ''
      );
    });
    expect(screen.getByTestId('workspace-path')).toHaveTextContent(
      nextProjectFolder
    );
    expect(screen.getByTestId('file-list')).toHaveTextContent('project-b.ts');
  });

  it('keeps single-repo worktrees on the standard single FileTreePanel layout', async () => {
    const primaryPath = '/worktrees/ws-1/frontend';
    mocks.activeWorktreeId = 'ws-1';
    mocks.projectState = {
      projectId: 'proj-1',
      project: { id: 'proj-1', root_path: '/repos/frontend' },
    };
    mocks.workspace = {
      id: 'ws-1',
      project_id: 'proj-1',
      use_worktree: true,
      branch: 'feat/single',
      container_ref: '/worktrees/ws-1',
    };
    mocks.workspaceRepos = [
      {
        id: 'repo-primary',
        path: primaryPath,
        name: 'frontend',
        display_name: 'frontend',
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
        member_dir_name: 'frontend',
        source_project_id: 'proj-1',
        is_primary: true,
      },
    ];
    mocks.listDirectoryChildren.mockResolvedValue({
      files: ['index.tsx'],
      directories: [],
      gitignored_files: [],
      gitignored_directories: [],
    });

    renderPanel();

    expect(screen.queryByTestId('multi-repo-file-tree')).toBeNull();
    await waitFor(() => {
      expect(screen.getByTestId('workspace-path')).toHaveTextContent(
        '/worktrees/ws-1'
      );
    });
  });

  it('renders collapsible roots for multi-repo worktrees with primary first & expanded and secondary collapsed by default', async () => {
    const primaryPath = '/worktrees/ws-multi/frontend';
    const secondaryPath = '/worktrees/ws-multi/backend';
    mocks.activeWorktreeId = 'ws-multi';
    mocks.projectState = {
      projectId: 'proj-1',
      project: { id: 'proj-1', root_path: '/repos/frontend' },
    };
    mocks.workspace = {
      id: 'ws-multi',
      project_id: 'proj-1',
      use_worktree: true,
      branch: 'feat/multi',
      container_ref: '/worktrees/ws-multi',
    };
    // Intentionally put secondary before primary to verify primary-first ordering
    mocks.workspaceRepos = [
      {
        id: 'repo-secondary',
        path: secondaryPath,
        name: 'backend',
        display_name: 'backend',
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
        member_dir_name: 'backend',
        source_project_id: 'proj-2',
        is_primary: false,
      },
      {
        id: 'repo-primary',
        path: primaryPath,
        name: 'frontend',
        display_name: 'frontend',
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
        member_dir_name: 'frontend',
        source_project_id: 'proj-1',
        is_primary: true,
      },
    ];
    mocks.listDirectoryChildren.mockImplementation(async (rootPath: string) => {
      if (rootPath === primaryPath) {
        return {
          files: ['App.tsx'],
          directories: ['src'],
          gitignored_files: [],
          gitignored_directories: [],
        };
      }
      if (rootPath === secondaryPath) {
        return {
          files: ['Cargo.toml'],
          directories: ['crates'],
          gitignored_files: [],
          gitignored_directories: [],
        };
      }
      return {
        files: [],
        directories: [],
        gitignored_files: [],
        gitignored_directories: [],
      };
    });

    renderPanel();

    const container = screen.getByTestId('multi-repo-file-tree');
    const sections = container.querySelectorAll(
      '[data-testid^="multi-repo-tree-section-"]'
    );
    expect(sections).toHaveLength(2);
    expect(sections[0]).toHaveAttribute(
      'data-testid',
      'multi-repo-tree-section-repo-primary'
    );
    expect(sections[1]).toHaveAttribute(
      'data-testid',
      'multi-repo-tree-section-repo-secondary'
    );

    const primaryToggle = screen.getByTestId(
      'multi-repo-tree-toggle-repo-primary'
    );
    const secondaryToggle = screen.getByTestId(
      'multi-repo-tree-toggle-repo-secondary'
    );
    expect(primaryToggle).toHaveAttribute('aria-expanded', 'true');
    expect(secondaryToggle).toHaveAttribute('aria-expanded', 'false');

    // Primary expanded & loaded; secondary collapsed & not loaded yet
    await waitFor(() => {
      expect(mocks.listDirectoryChildren).toHaveBeenCalledWith(primaryPath, '');
    });
    expect(mocks.listDirectoryChildren).not.toHaveBeenCalledWith(
      secondaryPath,
      ''
    );
    expect(
      screen.getByTestId('multi-repo-tree-content-repo-primary')
    ).toBeInTheDocument();
    expect(
      screen.queryByTestId('multi-repo-tree-content-repo-secondary')
    ).toBeNull();

    // Expanding secondary mounts and loads its worktree directory
    fireEvent.click(secondaryToggle);
    expect(secondaryToggle).toHaveAttribute('aria-expanded', 'true');
    await waitFor(() => {
      expect(mocks.listDirectoryChildren).toHaveBeenCalledWith(
        secondaryPath,
        ''
      );
    });
    expect(
      screen.getByTestId('multi-repo-tree-content-repo-secondary')
    ).toHaveTextContent('Cargo.toml');
  });

  it('displays each repo actual branch from workspaceRepoStatuses and falls back to workspace.branch', async () => {
    const primaryPath = '/worktrees/ws-branches/frontend';
    const secondaryPath = '/worktrees/ws-branches/backend';
    const thirdPath = '/worktrees/ws-branches/shared';
    mocks.activeWorktreeId = 'ws-branches';
    mocks.projectState = {
      projectId: 'proj-1',
      project: { id: 'proj-1', root_path: '/repos/frontend' },
    };
    mocks.workspace = {
      id: 'ws-branches',
      project_id: 'proj-1',
      use_worktree: true,
      branch: 'feat/workspace-fallback',
      container_ref: '/worktrees/ws-branches',
    };
    const makeRepo = (
      id: string,
      name: string,
      path: string,
      isPrimary: boolean
    ): RepoWithTargetBranch => ({
      id,
      path,
      name,
      display_name: name,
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
      member_dir_name: name,
      source_project_id: isPrimary ? 'proj-1' : 'proj-2',
      is_primary: isPrimary,
    });
    mocks.workspaceRepos = [
      makeRepo('repo-primary', 'frontend', primaryPath, true),
      makeRepo('repo-secondary', 'backend', secondaryPath, false),
      makeRepo('repo-third', 'shared', thirdPath, false),
    ];
    const memberStatuses: WorkspaceRepoMemberStatus[] = [
      {
        repo_id: 'repo-primary',
        source_project_id: 'proj-1',
        display_name: 'frontend',
        member_dir_name: 'frontend',
        worktree_path: primaryPath,
        primary_repo_path: '/repos/frontend',
        branch: 'feat/frontend-branch',
        target_branch: 'main',
        changed_files: 0,
        untracked_files: 0,
        conflict_files: 0,
        ahead: 0,
        behind: 0,
        has_uncommitted_changes: false,
        has_unmerged_commits: false,
        exists: true,
        is_primary: true,
      },
      {
        repo_id: 'repo-secondary',
        source_project_id: 'proj-2',
        display_name: 'backend',
        member_dir_name: 'backend',
        worktree_path: secondaryPath,
        primary_repo_path: '/repos/backend',
        branch: 'hotfix/backend-branch',
        target_branch: 'develop',
        changed_files: 0,
        untracked_files: 0,
        conflict_files: 0,
        ahead: 0,
        behind: 0,
        has_uncommitted_changes: false,
        has_unmerged_commits: false,
        exists: true,
        is_primary: false,
      },
    ];
    mocks.getRepoStatuses.mockResolvedValue(memberStatuses);
    mocks.listDirectoryChildren.mockResolvedValue({
      files: [],
      directories: [],
      gitignored_files: [],
      gitignored_directories: [],
    });

    renderPanel();

    await waitFor(() => {
      expect(
        screen.getByTestId('multi-repo-tree-toggle-repo-primary')
      ).toHaveTextContent('feat/frontend-branch');
    });
    expect(
      screen.getByTestId('multi-repo-tree-toggle-repo-secondary')
    ).toHaveTextContent('hotfix/backend-branch');
    // repo-third has no status entry -> falls back to workspace.branch
    expect(
      screen.getByTestId('multi-repo-tree-toggle-repo-third')
    ).toHaveTextContent('feat/workspace-fallback');
  });

  it('resolves secondary repo paths for external editor and matches Windows drive-casing revealTarget', async () => {
    const primaryPath = 'C:\\Worktrees\\ws-win\\frontend';
    const secondaryPath = 'C:\\Worktrees\\ws-win\\backend';
    mocks.activeWorktreeId = 'ws-win';
    mocks.projectState = {
      projectId: 'proj-1',
      project: { id: 'proj-1', root_path: 'C:\\Repos\\frontend' },
    };
    mocks.workspace = {
      id: 'ws-win',
      project_id: 'proj-1',
      use_worktree: true,
      branch: 'feat/win',
      container_ref: 'C:\\Worktrees\\ws-win',
    };
    mocks.workspaceRepos = [
      {
        id: 'repo-primary',
        path: primaryPath,
        name: 'frontend',
        display_name: 'frontend',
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
        member_dir_name: 'frontend',
        source_project_id: 'proj-1',
        is_primary: true,
      },
      {
        id: 'repo-secondary',
        path: secondaryPath,
        name: 'backend',
        display_name: 'backend',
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
        member_dir_name: 'backend',
        source_project_id: 'proj-2',
        is_primary: false,
      },
    ];
    mocks.listDirectoryChildren.mockResolvedValue({
      files: ['lib.rs'],
      directories: ['src'],
      gitignored_files: [],
      gitignored_directories: [],
    });

    renderPanel();

    // Trigger revealTarget with lowercase Windows drive letter (c:\...)
    act(() => {
      useFileTreeStore
        .getState()
        .revealInTree('c:\\worktrees\\ws-win\\backend\\src\\lib.rs', 'file');
    });

    await waitFor(() => {
      expect(
        screen.getByTestId('multi-repo-tree-toggle-repo-secondary')
      ).toHaveAttribute('aria-expanded', 'true');
    });

    const secondaryContent = screen.getByTestId(
      'multi-repo-tree-content-repo-secondary'
    );
    expect(secondaryContent).toHaveTextContent('src/lib.rs');

    // Click open-in-external-editor inside the secondary repo section
    const secondaryExternalBtn = secondaryContent.querySelector(
      '[data-testid="open-external-editor-btn"]'
    );
    expect(secondaryExternalBtn).not.toBeNull();
    fireEvent.click(secondaryExternalBtn!);

    await waitFor(() => {
      expect(mocks.openEditor).toHaveBeenCalledWith(
        'ws-win',
        expect.objectContaining({
          file_path: 'C:\\Worktrees\\ws-win\\backend\\src\\lib.rs',
        })
      );
    });
  });
});
