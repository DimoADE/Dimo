import { beforeEach, describe, expect, it, vi } from 'vitest';

const backendCall = vi.hoisted(() => vi.fn());

vi.mock('./base', () => ({
  backendCall,
}));

import { sessionsApi } from './sessions';

describe('sessionsApi.createProject', () => {
  beforeEach(() => {
    backendCall.mockReset();
    backendCall.mockResolvedValue({ id: 'session-1' });
  });

  it('sends the Host camelCase create-session payload', async () => {
    await sessionsApi.createProject({
      project_id: '11111111-1111-1111-1111-111111111111',
      workspace_id: null,
      branch: 'main',
      executor: 'grok',
      name: 'Plan review',
      create_workspace: true,
      include_uncommitted: true,
      repos: [
        {
          repo_id: '22222222-2222-2222-2222-222222222222',
          target_branch: 'main',
        },
      ],
    });

    expect(backendCall).toHaveBeenCalledWith('create_project_session', {
      payload: {
        sessionId: null,
        projectId: '11111111-1111-1111-1111-111111111111',
        workspaceId: null,
        branch: 'main',
        executor: 'grok',
        name: 'Plan review',
        initialPrompt: null,
        createWorkspace: true,
        includeUncommitted: true,
        repos: [
          {
            repoId: '22222222-2222-2222-2222-222222222222',
            targetBranch: 'main',
          },
        ],
        modeOverride: null,
        configOverrides: null,
      },
    });
  });

  it('sends the create-form mode and config with the new session', async () => {
    await sessionsApi.createProject({
      project_id: '11111111-1111-1111-1111-111111111111',
      executor: 'antigravity',
      mode_override: 'yolo',
      config_overrides: { model: 'gemini-4-argon' },
    });

    expect(backendCall).toHaveBeenCalledWith('create_project_session', {
      payload: expect.objectContaining({
        executor: 'antigravity',
        modeOverride: 'yolo',
        configOverrides: { model: 'gemini-4-argon' },
      }),
    });
  });

  it('forwards canonical linked_worktree_repos as camelCase linkedWorktreeRepos while preserving nested snake_case DTO fields', async () => {
    const linkedRepos = [
      {
        project_id: '33333333-3333-3333-3333-333333333333',
        base_branch: 'develop',
        include_uncommitted: true,
      },
    ];

    await sessionsApi.createProject({
      project_id: '11111111-1111-1111-1111-111111111111',
      executor: 'codex',
      create_workspace: true,
      linked_worktree_repos: linkedRepos,
    });

    expect(backendCall).toHaveBeenCalledWith('create_project_session', {
      payload: expect.objectContaining({
        createWorkspace: true,
        linkedWorktreeRepos: linkedRepos,
      }),
    });
    const sentPayload = backendCall.mock.calls[0]?.[1]?.payload as Record<
      string,
      unknown
    >;
    expect(sentPayload).not.toHaveProperty('linked_worktree_repos');
  });
});
