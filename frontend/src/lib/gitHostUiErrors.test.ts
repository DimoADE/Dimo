import { afterEach, describe, expect, it } from 'vitest';
import i18n from '@/i18n';
import {
  getGitHostErrorPresentation,
  isGiteaAuthError,
  isGitHubCliSetupError,
} from './gitHostUiErrors';

const initialLanguage = i18n.language;

describe('getGitHostErrorPresentation', () => {
  afterEach(async () => {
    await i18n.changeLanguage(initialLanguage);
  });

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

  it('localizes GitHub CLI setup/auth errors from app.json in both en and zh-CN', async () => {
    await i18n.changeLanguage('en');
    const enIssues = getGitHostErrorPresentation(
      new Error('GitHub CLI (`gh`) executable not found or not runnable'),
      'Issues'
    );
    expect(enIssues).toEqual({
      title:
        'Unable to load Issues: GitHub CLI (gh) must be installed and signed in',
      hint: 'Install or check GitHub CLI (gh) and sign in to your GitHub account to view this.',
      requiresGhSetup: true,
    });
    expect(`${enIssues?.title ?? ''}${enIssues?.hint ?? ''}`).not.toMatch(
      /[\u3400-\u9fff]/u
    );

    await i18n.changeLanguage('zh-CN');
    const zhPrs = getGitHostErrorPresentation(
      new Error('GitHub CLI (`gh`) executable not found or not runnable'),
      'PRs'
    );
    expect(zhPrs).toEqual({
      title: '暂无法加载 PRs：需要安装并登录 GitHub CLI (gh)',
      hint: '请检查或安装 GitHub CLI (gh)，并完成 GitHub 账号登录后即可查看。',
      requiresGhSetup: true,
    });
  });

  it('does not prompt for GitHub CLI on Gitea auth errors and localizes Gitea token guidance', async () => {
    const err =
      'Authentication failed: Gitea authentication failed (HTTP 401) for http://localhost:3000: token is required';
    expect(isGiteaAuthError(err)).toBe(true);
    expect(isGitHubCliSetupError(err)).toBe(false);

    const presentation = getGitHostErrorPresentation(err, 'PRs');
    expect(presentation?.requiresGhSetup).toBeUndefined();
    expect(presentation?.title).toBe(
      '无法加载 PRs：Gitea 认证失败或缺少访问令牌'
    );
    expect(presentation?.hint).toContain('GITEA_TOKEN');

    await i18n.changeLanguage('en');
    expect(getGitHostErrorPresentation(err, 'Issues')).toEqual({
      title:
        'Failed to load Issues: Gitea sign-in failed or the access token is missing',
      hint: 'Check the Gitea address and personal access token. You can set the token in git_hosts.json, the GITEA_TOKEN environment variable, or git config dimo.giteaToken.',
    });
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
