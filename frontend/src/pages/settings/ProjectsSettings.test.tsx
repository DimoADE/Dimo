import { act, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter, Route, Routes } from 'react-router-dom';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  Project,
  ProjectLinksChanged,
  ProjectLinkView,
} from 'shared/types';

import { ProjectsSettings } from './ProjectsSettings';

const api = vi.hoisted(() => ({
  getAll: vi.fn(),
  listLinks: vi.fn(),
  addLink: vi.fn(),
  removeLink: vi.fn(),
}));

const folderPickerShow = vi.hoisted(() => vi.fn());
const toastError = vi.hoisted(() => vi.fn());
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

vi.mock('@/lib/api', () => ({
  projectsApi: {
    getAll: api.getAll,
    listLinks: api.listLinks,
    addLink: api.addLink,
    removeLink: api.removeLink,
  },
}));

vi.mock('@/lib/backendTransport', () => ({
  backendListen,
}));

vi.mock('@/components/dialogs/shared/FolderPickerDialog', () => ({
  FolderPickerDialog: {
    show: folderPickerShow,
  },
}));

vi.mock('@/components/ui/toast', () => ({
  toast: {
    error: toastError,
    success: vi.fn(),
    warning: vi.fn(),
    info: vi.fn(),
  },
}));

function makeProject(overrides: Partial<Project> & { id: string; name: string }): Project {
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

function renderProjectsSettings(initialEntry = '/settings/projects') {
  return render(
    <MemoryRouter initialEntries={[initialEntry]}>
      <Routes>
        <Route path="/settings/projects" element={<ProjectsSettings />} />
      </Routes>
    </MemoryRouter>
  );
}

describe('ProjectsSettings', () => {
  const homeProject = makeProject({
    id: 'proj-home',
    name: 'Home',
    root_path: '/home',
    is_home: true,
  });
  const frontendProject = makeProject({
    id: 'proj-frontend',
    name: 'Frontend',
    root_path: '/workspace/frontend',
    is_git: true,
  });
  const backendProject = makeProject({
    id: 'proj-backend',
    name: 'Backend',
    root_path: '/workspace/backend',
    is_git: true,
  });
  const docsProject = makeProject({
    id: 'proj-docs',
    name: 'DesignDocs',
    root_path: '/workspace/design-docs',
    is_git: false,
  });

  beforeEach(() => {
    api.getAll.mockReset();
    api.listLinks.mockReset();
    api.addLink.mockReset();
    api.removeLink.mockReset();
    folderPickerShow.mockReset();
    toastError.mockReset();
    backendListen.mockClear();
    listenHandlers.clear();

    api.getAll.mockResolvedValue([
      homeProject,
      frontendProject,
      backendProject,
      docsProject,
    ]);
    api.listLinks.mockResolvedValue([]);
  });

  it('preselects the project specified by ?projectId= and excludes home projects', async () => {
    api.listLinks.mockResolvedValue([
      makeLink({
        id: 'link-1',
        project_id: 'proj-backend',
        target_project_id: 'proj-frontend',
        display_name: 'Frontend',
        resolved_path: '/workspace/frontend',
        is_git: true,
        path_exists: true,
      }),
    ]);

    renderProjectsSettings('/settings/projects?projectId=proj-backend');

    await waitFor(() => {
      expect(api.listLinks).toHaveBeenCalledWith('proj-backend');
    });
    expect(screen.getByText('/workspace/backend')).toBeInTheDocument();
    expect(await screen.findByText('Frontend')).toBeInTheDocument();
    expect(screen.getByText('/workspace/frontend')).toBeInTheDocument();
  });

  it('defaults to the first non-home project and renders empty state when no links exist', async () => {
    api.listLinks.mockResolvedValue([]);

    renderProjectsSettings('/settings/projects');

    await waitFor(() => {
      expect(api.listLinks).toHaveBeenCalledWith('proj-frontend');
    });
    expect(
      await screen.findByText(/暂无关联项目|No linked projects yet/i)
    ).toBeInTheDocument();
  });

  it('lists links including a warning badge with icon and label when path_exists is false', async () => {
    api.listLinks.mockResolvedValue([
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
    ]);

    renderProjectsSettings('/settings/projects?projectId=proj-frontend');

    expect(await screen.findByText('Backend')).toBeInTheDocument();
    expect(screen.getByText('/workspace/backend')).toBeInTheDocument();
    expect(screen.getByText('OldShared')).toBeInTheDocument();
    expect(screen.getByText('/workspace/deleted-shared')).toBeInTheDocument();
    const missingBadge = screen
      .getByText(/路径不存在|Path Missing/i)
      .closest('span.rounded-full');
    expect(missingBadge).toBeInTheDocument();
    expect(missingBadge).toHaveClass('text-[var(--status-warning-text)]');
    expect(missingBadge).not.toHaveClass('text-warning');
  });

  it('adds an existing project link via popover search and excludes already linked projects', async () => {
    const user = userEvent.setup();
    api.listLinks.mockResolvedValue([
      makeLink({
        id: 'link-existing',
        project_id: 'proj-frontend',
        target_project_id: 'proj-backend',
        display_name: 'Backend',
        resolved_path: '/workspace/backend',
      }),
    ]);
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
    await screen.findByText('Backend');

    const linkButtons = screen.getAllByRole('button', {
      name: /关联已有项目|Link Project/i,
    });
    await user.click(linkButtons[0]!);

    const searchInput = await screen.findByRole('searchbox');
    // Backend is already linked and Frontend is self; only DesignDocs should be listed.
    expect(
      screen.queryByRole('button', { name: /Backend/i })
    ).not.toBeInTheDocument();
    expect(
      screen.getByRole('button', { name: /DesignDocs/i })
    ).toBeInTheDocument();

    await user.type(searchInput, 'design');
    await user.click(screen.getByRole('button', { name: /DesignDocs/i }));

    await waitFor(() => {
      expect(api.addLink).toHaveBeenCalledWith('proj-frontend', {
        target_project_id: 'proj-docs',
      });
    });
    expect(await screen.findByText('DesignDocs')).toBeInTheDocument();
    expect(screen.getByText('/workspace/design-docs')).toBeInTheDocument();
  });

  it('adds an external folder link via FolderPickerDialog', async () => {
    const user = userEvent.setup();
    folderPickerShow.mockResolvedValue('/external/shared-libs');
    api.addLink.mockResolvedValue(
      makeLink({
        id: 'link-ext',
        project_id: 'proj-frontend',
        target_project_id: null,
        display_name: 'shared-libs',
        resolved_path: '/external/shared-libs',
        is_git: false,
      })
    );

    renderProjectsSettings('/settings/projects?projectId=proj-frontend');
    await waitFor(() => {
      expect(api.listLinks).toHaveBeenCalledWith('proj-frontend');
    });

    await user.click(
      screen.getByRole('button', { name: /添加外部文件夹|Add Folder/i })
    );

    await waitFor(() => {
      expect(api.addLink).toHaveBeenCalledWith('proj-frontend', {
        external_path: '/external/shared-libs',
      });
    });
    expect(await screen.findByText('shared-libs')).toBeInTheDocument();
    expect(screen.getByText('/external/shared-libs')).toBeInTheDocument();
  });

  it('guards concurrent FolderPickerDialog opens and aborts addLink if project changes while picker is open', async () => {
    const user = userEvent.setup();
    const originalScrollIntoView = Element.prototype.scrollIntoView;
    Element.prototype.scrollIntoView = vi.fn();
    let resolvePicker: ((value: string | null) => void) | null = null;
    folderPickerShow.mockImplementation(
      () =>
        new Promise<string | null>((resolve) => {
          resolvePicker = resolve;
        })
    );

    try {
      renderProjectsSettings('/settings/projects?projectId=proj-frontend');
      await waitFor(() => {
        expect(api.listLinks).toHaveBeenCalledWith('proj-frontend');
      });

      const addFolderButton = screen.getByRole('button', {
        name: /添加外部文件夹|Add Folder/i,
      });
      await user.click(addFolderButton);
      await user.click(addFolderButton);
      expect(folderPickerShow).toHaveBeenCalledTimes(1);

      // Switch project while folder picker is still open via keyboard on Radix Select.
      const selectTrigger = screen.getByRole('combobox');
      selectTrigger.focus();
      await user.keyboard('{ArrowDown}');
      const backendOption = await screen.findByRole('option', {
        name: 'Backend',
      });
      await user.click(backendOption);
      await waitFor(() => {
        expect(api.listLinks).toHaveBeenCalledWith('proj-backend');
      });

      await act(async () => {
        resolvePicker?.('/external/stale-folder');
      });

      expect(api.addLink).not.toHaveBeenCalled();
    } finally {
      Element.prototype.scrollIntoView = originalScrollIntoView;
    }
  });

  it('removes a link and re-fetches links with toast on error', async () => {
    const user = userEvent.setup();
    const serverLink = makeLink({
      id: 'link-1',
      project_id: 'proj-frontend',
      target_project_id: 'proj-backend',
      display_name: 'Backend',
      resolved_path: '/workspace/backend',
    });
    const refreshedLink = makeLink({
      id: 'link-2',
      project_id: 'proj-frontend',
      target_project_id: 'proj-docs',
      display_name: 'DesignDocs',
      resolved_path: '/workspace/design-docs',
      is_git: false,
    });
    api.listLinks
      .mockResolvedValueOnce([serverLink])
      .mockResolvedValueOnce([serverLink, refreshedLink]);
    api.removeLink.mockRejectedValueOnce(new Error('Permission denied'));
    api.removeLink.mockResolvedValueOnce(undefined);

    renderProjectsSettings('/settings/projects?projectId=proj-frontend');
    await screen.findByText('Backend');

    const removeBtn = screen.getByRole('button', {
      name: /移除关联|Remove link/i,
    });
    await user.click(removeBtn);

    await waitFor(() => {
      expect(toastError).toHaveBeenCalledWith(
        expect.stringMatching(/移除关联失败|Failed to remove link/i),
        { description: 'Permission denied' }
      );
      expect(api.listLinks).toHaveBeenCalledTimes(2);
    });
    // Fresh state from backend is reflected rather than stale pre-removal snapshot.
    expect(await screen.findByText('Backend')).toBeInTheDocument();
    expect(screen.getByText('DesignDocs')).toBeInTheDocument();

    const removeButtons = screen.getAllByRole('button', {
      name: /移除关联|Remove link/i,
    });
    await user.click(removeButtons[0]!);
    await waitFor(() => {
      expect(api.removeLink).toHaveBeenCalledWith('proj-frontend', 'link-1');
    });
    expect(screen.queryByText('Backend')).not.toBeInTheDocument();
  });

  it('refreshes links when project-links-changed fires for the selected project', async () => {
    api.listLinks
      .mockResolvedValueOnce([])
      .mockResolvedValueOnce([
        makeLink({
          id: 'link-live',
          project_id: 'proj-frontend',
          target_project_id: 'proj-backend',
          display_name: 'Backend',
          resolved_path: '/workspace/backend',
        }),
      ]);

    renderProjectsSettings('/settings/projects?projectId=proj-frontend');
    await screen.findByText(/暂无关联项目|No linked projects yet/i);

    await waitFor(() => {
      expect(listenHandlers.get('project-links-changed')?.size).toBe(1);
    });

    const payload: ProjectLinksChanged = { project_id: 'proj-frontend' };
    await act(async () => {
      for (const handler of listenHandlers.get('project-links-changed') ?? []) {
        handler(payload);
      }
    });

    expect(await screen.findByText('Backend')).toBeInTheDocument();
  });

  it('clears stale rows and shows a loading state while switching projects so Project A links cannot be removed against Project B', async () => {
    const user = userEvent.setup();
    const originalScrollIntoView = Element.prototype.scrollIntoView;
    Element.prototype.scrollIntoView = vi.fn();

    let resolveBackendLinks: ((links: ProjectLinkView[]) => void) | null = null;
    api.listLinks.mockImplementation((projectId: string) => {
      if (projectId === 'proj-frontend') {
        return Promise.resolve([
          makeLink({
            id: 'link-a',
            project_id: 'proj-frontend',
            target_project_id: 'proj-docs',
            display_name: 'DesignDocs',
            resolved_path: '/workspace/design-docs',
          }),
        ]);
      }
      return new Promise<ProjectLinkView[]>((resolve) => {
        resolveBackendLinks = resolve;
      });
    });

    try {
      renderProjectsSettings('/settings/projects?projectId=proj-frontend');
      expect(await screen.findByText('DesignDocs')).toBeInTheDocument();

      // Switch to Backend while its listLinks request is still pending.
      const selectTrigger = screen.getByRole('combobox');
      selectTrigger.focus();
      await user.keyboard('{ArrowDown}');
      const backendOption = await screen.findByRole('option', {
        name: 'Backend',
      });
      await user.click(backendOption);

      // Stale link from Project A must be cleared immediately and loading indicator shown.
      expect(screen.queryByText('DesignDocs')).not.toBeInTheDocument();
      expect(
        screen.queryByRole('button', { name: /移除关联|Remove link/i })
      ).not.toBeInTheDocument();
      expect(screen.getByTestId('projects-links-loading')).toBeInTheDocument();
      expect(api.removeLink).not.toHaveBeenCalled();

      await act(async () => {
        resolveBackendLinks?.([
          makeLink({
            id: 'link-b',
            project_id: 'proj-backend',
            target_project_id: 'proj-frontend',
            display_name: 'Frontend',
            resolved_path: '/workspace/frontend',
          }),
        ]);
      });

      expect(await screen.findByText('Frontend')).toBeInTheDocument();
      expect(
        screen.queryByTestId('projects-links-loading')
      ).not.toBeInTheDocument();

      await user.click(
        screen.getByRole('button', { name: /移除关联|Remove link/i })
      );
      await waitFor(() => {
        expect(api.removeLink).toHaveBeenCalledWith('proj-backend', 'link-b');
      });
    } finally {
      Element.prototype.scrollIntoView = originalScrollIntoView;
    }
  });
});
