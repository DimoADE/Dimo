import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import type { ComponentType } from 'react';
import NiceModal, { type NiceModalHocProps } from '@ebay/nice-modal-react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { HotkeysProvider } from 'react-hotkeys-hook';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { Project } from 'shared/types';

import { FolderPickerDialog } from '@/components/dialogs/shared/FolderPickerDialog';
import { toast } from '@/components/ui/toast';
import { projectsApi, repoApi } from '@/lib/api';
import * as hostFs from '@/lib/hostFs';
import {
  ProjectFormDialog,
  type ProjectFormDialogProps,
} from './ProjectFormDialog';

const Dialog = ProjectFormDialog as ComponentType<
  ProjectFormDialogProps & NiceModalHocProps
>;

function makeProject(overrides: Partial<Project> = {}): Project {
  return {
    id: overrides.id ?? 'project-1',
    name: overrides.name ?? 'Project One',
    root_path: overrides.root_path ?? '/Users/mac/Projects/project-one',
    parent_project_id: overrides.parent_project_id ?? null,
    hidden: overrides.hidden ?? false,
    is_git: overrides.is_git ?? true,
    default_agent_working_dir: overrides.default_agent_working_dir ?? null,
    default_main_branch: overrides.default_main_branch ?? null,
    created_at: overrides.created_at ?? new Date('2026-01-01T00:00:00Z'),
    updated_at: overrides.updated_at ?? new Date('2026-01-01T00:00:00Z'),
    is_home: overrides.is_home ?? false,
  };
}

function renderDialog(props: ProjectFormDialogProps = {}) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });

  return render(
    <QueryClientProvider client={queryClient}>
      <HotkeysProvider initiallyActiveScopes={['dialog', 'kanban', 'projects']}>
        <NiceModal.Provider>
          <Dialog id="project-form-dialog-test" defaultVisible {...props} />
        </NiceModal.Provider>
      </HotkeysProvider>
    </QueryClientProvider>
  );
}

describe('ProjectFormDialog', () => {
  beforeEach(() => {
    vi.spyOn(repoApi, 'checkGitRepoPath').mockReset().mockResolvedValue(false);
    vi.spyOn(projectsApi, 'previewImport').mockReset().mockResolvedValue({
      path: '/Users/mac/Projects/workspace',
      is_git: false,
      children: [],
    });
    vi.spyOn(projectsApi, 'getAll').mockReset().mockResolvedValue([]);
    vi.spyOn(projectsApi, 'create').mockReset();
    vi.spyOn(projectsApi, 'addLink').mockReset().mockResolvedValue({
      id: 'link-1',
      project_id: 'child-api',
      target_project_id: 'child-web',
      resolved_path: '/Users/mac/Projects/workspace/web',
      display_name: 'web',
      is_git: true,
      path_exists: true,
      access_mode: 'read_write',
      sort_order: 0n,
    });
    vi.spyOn(projectsApi, 'setLinks').mockReset().mockResolvedValue([]);
    vi.spyOn(FolderPickerDialog, 'show').mockReset().mockResolvedValue(null);
    vi.spyOn(hostFs, 'pickHostDirectory').mockReset().mockResolvedValue(null);
    vi.spyOn(toast, 'warning').mockReset();
  });

  it('creates new projects through the Host command, not the client filesystem', () => {
    const source = readFileSync(
      join(import.meta.dirname, 'ProjectFormDialog.tsx'),
      'utf8'
    );
    expect(source).not.toContain('writeTextFile');
    expect(source).not.toContain('@tauri-apps/plugin-fs');
    expect(source).toContain('parentPath');
    expect(source).toContain('folderName');
  });

  it('uses an Astryx multiline field for the project description', async () => {
    renderDialog();

    const descriptionInput = await screen.findByRole('textbox', {
      name: '项目简介（可选，用于 README）',
    });

    expect(descriptionInput.tagName).toBe('TEXTAREA');
    expect(descriptionInput.closest('.astryx-textarea')).toHaveClass(
      'project-form-description-field'
    );
    expect(descriptionInput).toHaveAttribute('rows', '4');
  });

  it('uses Astryx fields and a compact location row', async () => {
    const { baseElement } = renderDialog();

    const nameInput = await screen.findByRole('textbox', {
      name: '项目名称',
    });
    const locationPreview = screen.getByRole('textbox', {
      name: '创建位置',
    });
    const locationButton = screen.getByRole('button', { name: '选择位置' });

    const nameField = nameInput.closest('.astryx-text-input');
    const locationField = locationPreview.closest('.astryx-text-input');
    const dialogSurface = baseElement.querySelector('[role="dialog"]');

    expect(dialogSurface).toHaveClass('welcome-project-form-surface');
    expect(nameField).toHaveClass('[&_input]:text-sm');
    expect(nameField).not.toHaveStyle({
      backgroundColor: 'var(--surface-control)',
    });
    expect(locationField).toHaveAttribute('data-size', 'sm');
    expect(locationField).not.toHaveStyle({
      backgroundColor: 'var(--surface-control)',
    });
    expect(locationPreview).toHaveAttribute('readonly');
    expect(locationPreview).toHaveAttribute('aria-readonly', 'true');
    expect(locationButton).toHaveClass(
      'h-7',
      'text-xs',
      'bg-[var(--surface-control-hover)]'
    );
  });

  it('uses a dropped folder as the selected existing project folder', async () => {
    vi.mocked(repoApi.checkGitRepoPath).mockResolvedValue(true);

    renderDialog({
      autoOpenFolderPicker: true,
      initialFolderPath: '/Users/mac/Projects/app',
    });

    expect(
      await screen.findByDisplayValue('/Users/mac/Projects/app')
    ).toBeInTheDocument();
    expect(await screen.findByText('已识别为 Git 仓库')).toBeInTheDocument();
    expect(repoApi.checkGitRepoPath).toHaveBeenCalledWith(
      '/Users/mac/Projects/app'
    );
  });

  it('uses the same compact folder picker row for existing projects', async () => {
    const { baseElement } = renderDialog({ autoOpenFolderPicker: true });

    await screen.findByRole('heading', { name: '选择文件夹' });

    const folderPreview = screen.getByRole('textbox', {
      name: '项目文件夹',
    });
    const folderButton = screen.getByRole('button', { name: '选择文件夹' });
    const folderField = folderPreview.closest('.astryx-text-input');
    const dialogSurface = baseElement.querySelector('[role="dialog"]');

    expect(dialogSurface).toHaveClass('welcome-project-form-surface');
    expect(folderField).toHaveAttribute('data-size', 'sm');
    expect(folderField).not.toHaveStyle({
      backgroundColor: 'var(--surface-control)',
    });
    expect(folderPreview).toHaveAttribute('readonly');
    expect(folderPreview).toHaveAttribute('aria-readonly', 'true');
    expect(folderButton).toHaveClass(
      'h-7',
      'text-xs',
      'bg-[var(--surface-control-hover)]'
    );
  });

  it('selects and deselects all discovered git child repos, with a scrollable list', async () => {
    const user = userEvent.setup();
    vi.mocked(projectsApi.previewImport).mockResolvedValue({
      path: '/Users/mac/Projects/workspace',
      is_git: false,
      children: [
        {
          name: 'api',
          path: '/Users/mac/Projects/workspace/api',
          existing_project_id: null,
        },
        {
          name: 'web',
          path: '/Users/mac/Projects/workspace/web',
          existing_project_id: null,
        },
        {
          name: 'cli',
          path: '/Users/mac/Projects/workspace/cli',
          existing_project_id: null,
        },
      ],
    });

    renderDialog({
      autoOpenFolderPicker: true,
      initialFolderPath: '/Users/mac/Projects/workspace',
    });

    expect(await screen.findByText('发现 3 个 Git 仓库')).toBeInTheDocument();

    const list = screen.getByTestId('discovered-git-repos-list');
    expect(list).toHaveClass('overflow-y-auto', 'max-h-40');

    const checkboxes = within(list).getAllByRole('checkbox');
    expect(checkboxes).toHaveLength(3);
    for (const checkbox of checkboxes) {
      expect(checkbox).not.toBeChecked();
    }

    await user.click(screen.getByRole('button', { name: '全选' }));
    for (const checkbox of within(list).getAllByRole('checkbox')) {
      expect(checkbox).toBeChecked();
    }

    await user.click(screen.getByRole('button', { name: '取消全选' }));
    for (const checkbox of within(list).getAllByRole('checkbox')) {
      expect(checkbox).not.toBeChecked();
    }
  });

  it('starts the linked projects section collapsed and expands on click', async () => {
    const user = userEvent.setup();
    renderDialog();

    const toggle = await screen.findByRole('button', {
      name: '关联项目与目录（可选）',
    });
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(
      screen.queryByTestId('linked-projects-panel')
    ).not.toBeInTheDocument();

    await user.click(toggle);

    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByTestId('linked-projects-panel')).toBeInTheDocument();
  });

  it('filters existing projects, adds/removes external folders, and submits linkedProjectIds & linkedExternalPaths', async () => {
    const user = userEvent.setup();
    vi.mocked(projectsApi.getAll).mockResolvedValue([
      makeProject({
        id: 'home-proj',
        name: 'Global',
        root_path: '/Users/mac/.dimo/home',
        is_home: true,
      }),
      makeProject({
        id: 'same-folder-proj',
        name: 'Current Workspace',
        root_path: '/Users/mac/Projects/workspace',
      }),
      makeProject({
        id: 'proj-backend',
        name: 'Backend API',
        root_path: '/Users/mac/Projects/backend',
      }),
      makeProject({
        id: 'proj-shared',
        name: 'Shared UI',
        root_path: '/Users/mac/Projects/shared-ui',
      }),
    ]);

    const createdProject = makeProject({
      id: 'created-workspace',
      name: 'workspace',
      root_path: '/Users/mac/Projects/workspace',
      is_git: false,
    });
    const createSpy = vi
      .spyOn(projectsApi, 'create')
      .mockResolvedValue(createdProject);
    const pickerSpy = vi
      .spyOn(FolderPickerDialog, 'show')
      .mockResolvedValueOnce('/Users/mac/Projects/external-docs')
      .mockResolvedValueOnce('/Users/mac/Projects/external-docs') // duplicate ignored
      .mockResolvedValueOnce('/Users/mac/Projects/workspace') // same folder ignored
      .mockResolvedValueOnce('/Users/mac/Projects/extra-assets');
    const warnSpy = vi.spyOn(toast, 'warning');

    renderDialog({
      autoOpenFolderPicker: true,
      initialFolderPath: '/Users/mac/Projects/workspace',
    });

    await screen.findByDisplayValue('/Users/mac/Projects/workspace');

    const toggle = screen.getByRole('button', {
      name: '关联项目与目录（可选）',
    });
    await user.click(toggle);

    // Home project and current folder project are excluded
    const list = await screen.findByTestId('linkable-projects-list');
    expect(within(list).queryByText('Global')).not.toBeInTheDocument();
    expect(
      within(list).queryByText('Current Workspace')
    ).not.toBeInTheDocument();
    expect(within(list).getByText('Backend API')).toBeInTheDocument();
    expect(within(list).getByText('Shared UI')).toBeInTheDocument();

    // Filter projects via search input
    const searchInput = screen.getByPlaceholderText('搜索已有项目…');
    await user.type(searchInput, 'backend');
    expect(within(list).getByText('Backend API')).toBeInTheDocument();
    expect(within(list).queryByText('Shared UI')).not.toBeInTheDocument();

    // Check Backend API
    await user.click(within(list).getByRole('checkbox'));
    expect(screen.getByText('已选 1 项')).toBeInTheDocument();

    // Add external folders (with duplicate + same-folder guards)
    const addFolderButton = screen.getByRole('button', {
      name: '添加外部文件夹',
    });
    await user.click(addFolderButton);
    await user.click(addFolderButton);
    await user.click(addFolderButton);
    await user.click(addFolderButton);

    expect(pickerSpy).toHaveBeenCalledTimes(4);
    expect(warnSpy).toHaveBeenCalledWith('不能关联当前正在导入的目录');

    const externalList = screen.getByTestId('linked-external-folders-list');
    expect(
      within(externalList).getAllByText('/Users/mac/Projects/external-docs')
    ).toHaveLength(1);
    expect(
      within(externalList).getByText('/Users/mac/Projects/extra-assets')
    ).toBeInTheDocument();
    expect(screen.getByText('已选 3 项')).toBeInTheDocument();

    // Remove one external folder
    await user.click(
      screen.getByRole('button', {
        name: '移除关联目录 /Users/mac/Projects/extra-assets',
      })
    );
    expect(
      within(externalList).queryByText('/Users/mac/Projects/extra-assets')
    ).not.toBeInTheDocument();
    expect(screen.getByText('已选 2 项')).toBeInTheDocument();

    // Submit form
    await user.click(screen.getByRole('button', { name: '打开文件夹' }));

    await waitFor(() => {
      expect(createSpy).toHaveBeenCalledWith(
        expect.objectContaining({
          name: 'workspace',
          rootPath: '/Users/mac/Projects/workspace',
          linkedProjectIds: ['proj-backend'],
          linkedExternalPaths: ['/Users/mac/Projects/external-docs'],
        })
      );
    });
  });

  it('passes linkedProjectIds and linkedExternalPaths when creating a new project', async () => {
    const user = userEvent.setup();
    vi.mocked(projectsApi.getAll).mockResolvedValue([
      makeProject({
        id: 'proj-lib',
        name: 'Core Lib',
        root_path: '/Users/mac/Projects/core-lib',
      }),
    ]);
    vi.spyOn(hostFs, 'pickHostDirectory').mockResolvedValue(
      '/Users/mac/Projects'
    );
    vi.spyOn(FolderPickerDialog, 'show').mockResolvedValue(
      '/Users/mac/SharedSchemas'
    );
    const createSpy = vi.spyOn(projectsApi, 'create').mockResolvedValue(
      makeProject({
        id: 'new-app',
        name: 'New App',
        root_path: '/Users/mac/Projects/New App',
      })
    );

    renderDialog();

    await user.type(
      await screen.findByRole('textbox', { name: '项目名称' }),
      'New App'
    );
    await user.click(screen.getByRole('button', { name: '选择位置' }));
    await screen.findByDisplayValue('/Users/mac/Projects');

    await user.click(
      screen.getByRole('button', { name: '关联项目与目录（可选）' })
    );
    const list = await screen.findByTestId('linkable-projects-list');
    await user.click(within(list).getByRole('checkbox'));
    await user.click(screen.getByRole('button', { name: '添加外部文件夹' }));

    await user.click(screen.getByRole('button', { name: '创建项目' }));

    await waitFor(() => {
      expect(createSpy).toHaveBeenCalledWith(
        expect.objectContaining({
          name: 'New App',
          linkedProjectIds: ['proj-lib'],
          linkedExternalPaths: ['/Users/mac/SharedSchemas'],
          init: expect.objectContaining({
            parentPath: '/Users/mac/Projects',
            folderName: 'New App',
          }),
        })
      );
    });
  });

  it('shows crossLinkChildren when >= 2 nested child repos are selected and cross-links them on submit', async () => {
    const user = userEvent.setup();
    vi.mocked(projectsApi.previewImport).mockResolvedValue({
      path: '/Users/mac/Projects/workspace',
      is_git: false,
      children: [
        {
          name: 'api',
          path: '/Users/mac/Projects/workspace/api',
          existing_project_id: null,
        },
        {
          name: 'web',
          path: '/Users/mac/Projects/workspace/web',
          existing_project_id: null,
        },
        {
          name: 'cli',
          path: '/Users/mac/Projects/workspace/cli',
          existing_project_id: null,
        },
      ],
    });

    const createSpy = vi
      .spyOn(projectsApi, 'create')
      .mockResolvedValueOnce(
        makeProject({
          id: 'parent-id',
          name: 'workspace',
          root_path: '/Users/mac/Projects/workspace',
          is_git: false,
        })
      )
      .mockResolvedValueOnce(
        makeProject({
          id: 'child-api',
          name: 'api',
          root_path: '/Users/mac/Projects/workspace/api',
          parent_project_id: 'parent-id',
        })
      )
      .mockResolvedValueOnce(
        makeProject({
          id: 'child-web',
          name: 'web',
          root_path: '/Users/mac/Projects/workspace/web',
          parent_project_id: 'parent-id',
        })
      );
    const addLinkSpy = vi.spyOn(projectsApi, 'addLink');
    const setLinksSpy = vi.spyOn(projectsApi, 'setLinks');

    renderDialog({
      autoOpenFolderPicker: true,
      initialFolderPath: '/Users/mac/Projects/workspace',
    });

    expect(await screen.findByText('发现 3 个 Git 仓库')).toBeInTheDocument();

    // Hidden when 0 or 1 child selected
    expect(
      screen.queryByRole('checkbox', { name: '为选中的子项目互相建立关联' })
    ).not.toBeInTheDocument();

    const list = screen.getByTestId('discovered-git-repos-list');
    const childCheckboxes = within(list).getAllByRole('checkbox');
    await user.click(childCheckboxes[0]);
    expect(
      screen.queryByRole('checkbox', { name: '为选中的子项目互相建立关联' })
    ).not.toBeInTheDocument();

    // Appears and is checked by default once >= 2 children are selected
    await user.click(childCheckboxes[1]);
    const crossLinkCheckbox = screen.getByRole('checkbox', {
      name: '为选中的子项目互相建立关联',
    });
    expect(crossLinkCheckbox).toBeChecked();

    await user.click(screen.getByRole('button', { name: '打开文件夹' }));

    await waitFor(() => {
      expect(createSpy).toHaveBeenCalledTimes(3);
      expect(addLinkSpy).toHaveBeenCalledTimes(2);
    });
    expect(setLinksSpy).not.toHaveBeenCalled();
    expect(addLinkSpy).toHaveBeenCalledWith('child-api', {
      target_project_id: 'child-web',
    });
    expect(addLinkSpy).toHaveBeenCalledWith('child-web', {
      target_project_id: 'child-api',
    });
  });

  it('skips calling projectsApi.addLink when crossLinkChildren is unchecked', async () => {
    const user = userEvent.setup();
    vi.mocked(projectsApi.previewImport).mockResolvedValue({
      path: '/Users/mac/Projects/workspace',
      is_git: false,
      children: [
        {
          name: 'api',
          path: '/Users/mac/Projects/workspace/api',
          existing_project_id: null,
        },
        {
          name: 'web',
          path: '/Users/mac/Projects/workspace/web',
          existing_project_id: null,
        },
      ],
    });

    vi.spyOn(projectsApi, 'create')
      .mockResolvedValueOnce(
        makeProject({
          id: 'parent-id',
          name: 'workspace',
          root_path: '/Users/mac/Projects/workspace',
          is_git: false,
        })
      )
      .mockResolvedValueOnce(
        makeProject({
          id: 'child-api',
          name: 'api',
          root_path: '/Users/mac/Projects/workspace/api',
          parent_project_id: 'parent-id',
        })
      )
      .mockResolvedValueOnce(
        makeProject({
          id: 'child-web',
          name: 'web',
          root_path: '/Users/mac/Projects/workspace/web',
          parent_project_id: 'parent-id',
        })
      );
    const addLinkSpy = vi.spyOn(projectsApi, 'addLink');
    const setLinksSpy = vi.spyOn(projectsApi, 'setLinks');

    renderDialog({
      autoOpenFolderPicker: true,
      initialFolderPath: '/Users/mac/Projects/workspace',
    });

    expect(await screen.findByText('发现 2 个 Git 仓库')).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: '全选' }));
    const crossLinkCheckbox = screen.getByRole('checkbox', {
      name: '为选中的子项目互相建立关联',
    });
    expect(crossLinkCheckbox).toBeChecked();
    await user.click(crossLinkCheckbox);
    expect(crossLinkCheckbox).not.toBeChecked();

    await user.click(screen.getByRole('button', { name: '打开文件夹' }));

    await waitFor(() => {
      expect(projectsApi.create).toHaveBeenCalledTimes(3);
    });
    expect(addLinkSpy).not.toHaveBeenCalled();
    expect(setLinksSpy).not.toHaveBeenCalled();
  });

  it('ignores duplicate link errors without warning and handles real partial cross-link failure cleanly', async () => {
    const user = userEvent.setup();
    vi.mocked(projectsApi.previewImport).mockResolvedValue({
      path: '/Users/mac/Projects/workspace',
      is_git: false,
      children: [
        {
          name: 'api',
          path: '/Users/mac/Projects/workspace/api',
          existing_project_id: 'child-api',
        },
        {
          name: 'web',
          path: '/Users/mac/Projects/workspace/web',
          existing_project_id: 'child-web',
        },
      ],
    });

    vi.spyOn(projectsApi, 'create')
      .mockResolvedValueOnce(
        makeProject({
          id: 'parent-id',
          name: 'workspace',
          root_path: '/Users/mac/Projects/workspace',
          is_git: false,
        })
      )
      .mockResolvedValueOnce(
        makeProject({
          id: 'child-api',
          name: 'api',
          root_path: '/Users/mac/Projects/workspace/api',
          parent_project_id: 'parent-id',
        })
      )
      .mockResolvedValueOnce(
        makeProject({
          id: 'child-web',
          name: 'web',
          root_path: '/Users/mac/Projects/workspace/web',
          parent_project_id: 'parent-id',
        })
      );
    const addLinkSpy = vi
      .spyOn(projectsApi, 'addLink')
      .mockRejectedValueOnce(new Error('Project link already exists'))
      .mockRejectedValueOnce(new Error('permission denied'));
    const warnSpy = vi.spyOn(toast, 'warning');

    renderDialog({
      autoOpenFolderPicker: true,
      initialFolderPath: '/Users/mac/Projects/workspace',
    });

    expect(await screen.findByText('发现 2 个 Git 仓库')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '全选' }));
    await user.click(screen.getByRole('button', { name: '打开文件夹' }));

    await waitFor(() => {
      expect(addLinkSpy).toHaveBeenCalledTimes(2);
      expect(warnSpy).toHaveBeenCalledWith(
        '项目已导入，但部分子项目互相关联失败，可在设置中重试。'
      );
    });
  });

  it('guards against concurrent FolderPickerDialog opens when adding external folders', async () => {
    const user = userEvent.setup();
    const deferred: { resolve?: (value: string | null) => void } = {};
    const pickerSpy = vi.spyOn(FolderPickerDialog, 'show').mockImplementation(
      () =>
        new Promise<string | null>((resolve) => {
          deferred.resolve = resolve;
        })
    );

    renderDialog();
    await user.click(
      await screen.findByRole('button', { name: '关联项目与目录（可选）' })
    );

    const addFolderButton = screen.getByRole('button', {
      name: '添加外部文件夹',
    });
    await user.click(addFolderButton);
    await user.click(addFolderButton);
    expect(pickerSpy).toHaveBeenCalledTimes(1);

    deferred.resolve?.('/Users/mac/SharedSchemas');
    expect(
      await screen.findByText('/Users/mac/SharedSchemas')
    ).toBeInTheDocument();
  });

  it('ignores duplicate-only cross-link errors without showing a warning toast', async () => {
    const user = userEvent.setup();
    vi.mocked(projectsApi.previewImport).mockResolvedValue({
      path: '/Users/mac/Projects/workspace',
      is_git: false,
      children: [
        {
          name: 'api',
          path: '/Users/mac/Projects/workspace/api',
          existing_project_id: 'child-api',
        },
        {
          name: 'web',
          path: '/Users/mac/Projects/workspace/web',
          existing_project_id: 'child-web',
        },
      ],
    });

    vi.spyOn(projectsApi, 'create')
      .mockResolvedValueOnce(
        makeProject({
          id: 'parent-id',
          name: 'workspace',
          root_path: '/Users/mac/Projects/workspace',
          is_git: false,
        })
      )
      .mockResolvedValueOnce(
        makeProject({
          id: 'child-api',
          name: 'api',
          root_path: '/Users/mac/Projects/workspace/api',
          parent_project_id: 'parent-id',
        })
      )
      .mockResolvedValueOnce(
        makeProject({
          id: 'child-web',
          name: 'web',
          root_path: '/Users/mac/Projects/workspace/web',
          parent_project_id: 'parent-id',
        })
      );
    const addLinkSpy = vi
      .spyOn(projectsApi, 'addLink')
      .mockRejectedValue(new Error('Project link already exists'));
    const warnSpy = vi.spyOn(toast, 'warning');

    renderDialog({
      autoOpenFolderPicker: true,
      initialFolderPath: '/Users/mac/Projects/workspace',
    });

    expect(await screen.findByText('发现 2 个 Git 仓库')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: '全选' }));
    await user.click(screen.getByRole('button', { name: '打开文件夹' }));

    await waitFor(() => {
      expect(addLinkSpy).toHaveBeenCalledTimes(2);
    });
    expect(warnSpy).not.toHaveBeenCalled();
  });

  it('ignores stale previewImport responses when a newer folder is picked', async () => {
    const user = userEvent.setup();
    const slowPreview: {
      resolve:
        | ((
            value: Awaited<ReturnType<typeof projectsApi.previewImport>>
          ) => void)
        | null;
    } = { resolve: null };

    vi.mocked(projectsApi.previewImport)
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            slowPreview.resolve = resolve;
          })
      )
      .mockResolvedValueOnce({
        path: '/Users/mac/Projects/newer-workspace',
        is_git: false,
        children: [
          {
            name: 'fresh-repo',
            path: '/Users/mac/Projects/newer-workspace/fresh-repo',
            existing_project_id: null,
          },
        ],
      });

    vi.spyOn(hostFs, 'pickHostDirectory').mockResolvedValueOnce(
      '/Users/mac/Projects/newer-workspace'
    );

    renderDialog({
      autoOpenFolderPicker: true,
      initialFolderPath: '/Users/mac/Projects/older-workspace',
    });

    await screen.findByDisplayValue('/Users/mac/Projects/older-workspace');

    await user.click(screen.getByRole('button', { name: '选择文件夹' }));

    await screen.findByDisplayValue('/Users/mac/Projects/newer-workspace');
    expect(await screen.findByText('fresh-repo')).toBeInTheDocument();

    slowPreview.resolve?.({
      path: '/Users/mac/Projects/older-workspace',
      is_git: false,
      children: [
        {
          name: 'stale-repo',
          path: '/Users/mac/Projects/older-workspace/stale-repo',
          existing_project_id: null,
        },
      ],
    });

    await waitFor(() => {
      expect(screen.getByText('fresh-repo')).toBeInTheDocument();
      expect(screen.queryByText('stale-repo')).not.toBeInTheDocument();
    });
  });
});
