import { describe, expect, it } from 'vitest';
import {
  getGitHostErrorPresentation,
  isGiteaAuthError,
  isGitHubCliSetupError,
} from './gitHostUiErrors';

describe('getGitHostErrorPresentation', () => {
  it('maps missing remote configuration to a localized explanation', () => {
    expect(
      getGitHostErrorPresentation(
        'Internal error: Invalid repository: No remotes configured',
        'Issues'
      )
    ).toEqual({
      title: '无法加载Issues：当前仓库还没有配置远程仓库。',
      hint: '解决方法：先为仓库添加 origin 等远程地址，例如执行 git remote add origin <仓库地址>，然后再点击刷新。',
    });
  });

  it('falls back to a generic localized message for unknown errors', () => {
    expect(getGitHostErrorPresentation('boom', 'PRs')).toEqual({
      title: '无法加载PRs。',
      hint: 'boom',
    });
  });

  it('safely normalizes Error objects and detects GitHub CLI setup/auth errors without throwing', () => {
    const presentation = getGitHostErrorPresentation(
      new Error('GitHub CLI (`gh`) executable not found or not runnable'),
      'Issues'
    );
    expect(presentation?.requiresGhSetup).toBe(true);
  });

  it('does not prompt for GitHub CLI on Gitea auth errors and shows Gitea token guidance', () => {
    const err =
      'Authentication failed: Gitea authentication failed (HTTP 401) for http://localhost:3000: token is required';
    expect(isGiteaAuthError(err)).toBe(true);
    expect(isGitHubCliSetupError(err)).toBe(false);

    const presentation = getGitHostErrorPresentation(err, 'PRs');
    expect(presentation?.requiresGhSetup).toBeUndefined();
    expect(presentation?.title).toContain('Gitea');
    expect(presentation?.hint).toContain('GITEA_TOKEN');
  });

  it('does not prompt for GitHub CLI on Gitea connection errors', () => {
    const err =
      'Failed to connect to Gitea at http://localhost:3000: connection refused';
    expect(isGitHubCliSetupError(err)).toBe(false);

    const presentation = getGitHostErrorPresentation(err, 'Issues');
    expect(presentation?.requiresGhSetup).toBeUndefined();
    expect(presentation?.hint).toBe(err);
  });
});
