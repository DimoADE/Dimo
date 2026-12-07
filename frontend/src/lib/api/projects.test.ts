import { beforeEach, describe, expect, it, vi } from 'vitest';

const backendCall = vi.hoisted(() => vi.fn());

vi.mock('./base', () => ({
  backendCall,
}));

import { projectsApi } from './projects';

describe('projectsApi.create', () => {
  beforeEach(() => {
    backendCall.mockReset();
    backendCall.mockResolvedValue({ id: 'proj-1', name: 'Demo' });
  });

  it('emits canonical camelCase payload fields for CreateProjectWithLinks', async () => {
    await projectsApi.create({
      name: 'Demo',
      root_path: '/workspace/demo',
      parent_project_id: 'parent-1',
      repositories: [],
      linkedProjectIds: ['proj-2'],
      linkedExternalPaths: ['/external/docs'],
    });

    expect(backendCall).toHaveBeenCalledWith('create_project', {
      payload: {
        name: 'Demo',
        repositories: [],
        rootPath: '/workspace/demo',
        parentProjectId: 'parent-1',
        linkedProjectIds: ['proj-2'],
        linkedExternalPaths: ['/external/docs'],
      },
    });
  });

  it('preserves canonical camelCase HostCreateProject fields', async () => {
    await projectsApi.create({
      name: 'NewApp',
      rootPath: '/workspace/new-app',
      linkedProjectIds: ['proj-a'],
      init: {
        parentPath: '/workspace',
        folderName: 'new-app',
      },
    });

    expect(backendCall).toHaveBeenCalledWith('create_project', {
      payload: {
        name: 'NewApp',
        rootPath: '/workspace/new-app',
        linkedProjectIds: ['proj-a'],
        init: {
          parentPath: '/workspace',
          folderName: 'new-app',
        },
      },
    });
  });
});
