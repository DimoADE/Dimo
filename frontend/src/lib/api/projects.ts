import type {
  CreateProject,
  OpenEditorRequest,
  OpenEditorResponse,
  Project,
  ProjectLinkInput,
  ProjectLinkView,
  Repo,
  CreateProjectRepo,
  SearchMode,
  SearchResult,
  UpdateProject,
} from 'shared/types';

import { desktopShellCall } from '@/lib/desktopShell';

import { backendCall } from './base';

export type HostCreateProject = {
  name: string;
  repositories?: CreateProjectRepo[];
  rootPath?: string;
  parentProjectId?: string | null;
  linkedProjectIds?: string[];
  linkedExternalPaths?: string[];
  init?: {
    parentPath: string;
    folderName: string;
    templates?: {
      readme?: string;
      gitignore?: string;
      license?: string;
    };
  };
};

export type CreateProjectWithLinks = CreateProject & {
  linkedProjectIds?: string[];
  linkedExternalPaths?: string[];
};

export type ProjectImportPreview = {
  path: string;
  is_git: boolean;
  children: Array<{
    name: string;
    path: string;
    existing_project_id: string | null;
  }>;
};

// Project Management APIs
export const projectsApi = {
  getAll: async (): Promise<Project[]> => {
    return backendCall<Project[]>('get_projects');
  },

  create: async (
    data: HostCreateProject | CreateProjectWithLinks
  ): Promise<Project> => {
    const rootPath =
      'rootPath' in data && data.rootPath !== undefined
        ? data.rootPath
        : 'root_path' in data
          ? data.root_path
          : undefined;
    const parentProjectId =
      'parentProjectId' in data && data.parentProjectId !== undefined
        ? data.parentProjectId
        : 'parent_project_id' in data
          ? data.parent_project_id
          : undefined;
    const payload: HostCreateProject = {
      name: data.name,
      ...(data.repositories !== undefined
        ? { repositories: data.repositories }
        : {}),
      ...(rootPath !== undefined ? { rootPath } : {}),
      ...(parentProjectId !== undefined ? { parentProjectId } : {}),
      ...(data.linkedProjectIds !== undefined
        ? { linkedProjectIds: data.linkedProjectIds }
        : {}),
      ...(data.linkedExternalPaths !== undefined
        ? { linkedExternalPaths: data.linkedExternalPaths }
        : {}),
      ...('init' in data && data.init !== undefined ? { init: data.init } : {}),
    };
    return backendCall<Project>('create_project', { payload });
  },

  update: async (id: string, data: UpdateProject): Promise<Project> => {
    return backendCall<Project>('update_project', { id, payload: data });
  },

  delete: async (id: string): Promise<void> => {
    return backendCall<void>('hide_project', { id });
  },

  hide: async (id: string): Promise<Project> => {
    return backendCall<Project>('hide_project', { id });
  },

  previewImport: async (path: string): Promise<ProjectImportPreview> => {
    return backendCall<ProjectImportPreview>('preview_project_import', {
      path,
    });
  },

  setParent: async (
    id: string,
    parentProjectId: string | null
  ): Promise<Project> => {
    return backendCall<Project>('set_project_parent', {
      id,
      parentProjectId,
    });
  },

  initGit: async (id: string): Promise<Project> => {
    return backendCall<Project>('init_project_git', { id });
  },

  gitChildren: async (projectId: string): Promise<Project[]> => {
    return backendCall<Project[]>('get_project_git_children', {
      id: projectId,
    });
  },

  openEditor: async (
    id: string,
    data: OpenEditorRequest
  ): Promise<OpenEditorResponse> => {
    return desktopShellCall<OpenEditorResponse>('open_project_in_editor', {
      id,
      payload: data,
    });
  },

  searchFiles: async (
    id: string,
    query: string,
    mode?: SearchMode
  ): Promise<SearchResult[]> => {
    return backendCall<SearchResult[]>('search_project_files', {
      id,
      q: query,
      mode: mode ?? null,
    });
  },

  getRepositories: async (projectId: string): Promise<Repo[]> => {
    return backendCall<Repo[]>('get_project_repositories', { id: projectId });
  },

  addRepository: async (
    projectId: string,
    data: CreateProjectRepo
  ): Promise<Repo> => {
    return backendCall<Repo>('add_project_repository', {
      id: projectId,
      payload: data,
    });
  },

  deleteRepository: async (
    projectId: string,
    repoId: string
  ): Promise<void> => {
    return backendCall<void>('delete_project_repository', {
      projectId,
      repoId,
    });
  },

  listLinks: async (projectId: string): Promise<ProjectLinkView[]> => {
    return backendCall<ProjectLinkView[]>('get_project_links', {
      projectId,
    });
  },

  addLink: async (
    projectId: string,
    input: Partial<ProjectLinkInput>
  ): Promise<ProjectLinkView> => {
    return backendCall<ProjectLinkView>('add_project_link', {
      projectId,
      targetProjectId: input.target_project_id ?? null,
      externalPath: input.external_path ?? null,
      label: input.label ?? null,
      accessMode: input.access_mode ?? null,
    });
  },

  removeLink: async (projectId: string, linkId: string): Promise<void> => {
    return backendCall<void>('remove_project_link', {
      projectId,
      linkId,
    });
  },

  setLinks: async (
    projectId: string,
    items: Array<Partial<ProjectLinkInput>>
  ): Promise<ProjectLinkView[]> => {
    return backendCall<ProjectLinkView[]>('set_project_links', {
      projectId,
      items: items.map((item) => ({
        target_project_id: item.target_project_id ?? null,
        external_path: item.external_path ?? null,
        label: item.label ?? null,
        access_mode: item.access_mode ?? null,
      })),
    });
  },
};
