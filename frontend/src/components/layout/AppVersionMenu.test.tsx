import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import i18n from '@/i18n';
import { AppVersionMenu, GITHUB_RELEASES_URL } from './AppVersionMenu';

const {
  checkAppUpdateMock,
  dismissAppUpdateVersionMock,
  getAppVersionMock,
  openExternalUrlMock,
  readCachedAppUpdateMock,
  subscribeAppUpdateMock,
  toastErrorMock,
  toastSuccessMock,
} = vi.hoisted(() => ({
  checkAppUpdateMock: vi.fn(),
  dismissAppUpdateVersionMock: vi.fn(),
  getAppVersionMock: vi.fn(),
  openExternalUrlMock: vi.fn(),
  readCachedAppUpdateMock: vi.fn(),
  subscribeAppUpdateMock: vi.fn(),
  toastErrorMock: vi.fn(),
  toastSuccessMock: vi.fn(),
}));

vi.mock('@/lib/appUpdate', () => ({
  checkAppUpdate: checkAppUpdateMock,
  dismissAppUpdateVersion: dismissAppUpdateVersionMock,
  readCachedAppUpdate: readCachedAppUpdateMock,
  subscribeAppUpdate: subscribeAppUpdateMock,
}));

vi.mock('@/lib/desktopShell', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/desktopShell')>();
  return {
    ...actual,
    getDesktopShell: () => ({
      getAppVersion: getAppVersionMock,
    }),
    openExternalUrl: openExternalUrlMock,
  };
});

vi.mock('@/components/ui/toast', () => ({
  toast: {
    success: toastSuccessMock,
    error: toastErrorMock,
  },
}));

describe('AppVersionMenu', () => {
  beforeEach(async () => {
    await i18n.changeLanguage('zh-CN');
    vi.clearAllMocks();
    readCachedAppUpdateMock.mockReturnValue(null);
    getAppVersionMock.mockResolvedValue('0.5.5');
    subscribeAppUpdateMock.mockReturnValue(() => undefined);
    openExternalUrlMock.mockResolvedValue(undefined);
  });

  it('displays the app version with product UI sans font and opens the canonical product menu on click or right-click', async () => {
    const user = userEvent.setup();
    render(<AppVersionMenu />);

    const trigger = await screen.findByTestId('statusbar-app-version-trigger');
    await waitFor(() => {
      expect(trigger).toHaveTextContent('v0.5.5');
    });
    expect(trigger.className).toContain('font-sans');
    expect(trigger.className).not.toContain('font-mono');

    await user.click(trigger);

    const menu = await screen.findByTestId('statusbar-app-version-menu');
    expect(menu).toBeInTheDocument();
    expect(menu.className).toContain('product-context-menu');
    expect(
      screen.getByTestId('statusbar-version-check-updates')
    ).toHaveTextContent('检查更新');
    expect(
      screen.getByTestId('statusbar-version-view-changelog')
    ).toHaveTextContent('查看更新日志');

    await user.keyboard('{Escape}');
    await waitFor(() => {
      expect(
        screen.queryByTestId('statusbar-app-version-menu')
      ).not.toBeInTheDocument();
    });

    fireEvent.contextMenu(trigger);
    expect(
      await screen.findByTestId('statusbar-app-version-menu')
    ).toBeInTheDocument();
  });

  it('checks for updates and surfaces newly discovered releases', async () => {
    const user = userEvent.setup();
    checkAppUpdateMock.mockResolvedValue({
      currentVersion: '0.5.5',
      update: {
        version: '0.6.0',
        body: 'Release notes',
        date: '2026-12-09',
        releaseUrl: 'https://github.com/DimoADE/Dimo/releases/tag/v0.6.0',
        canInstall: true,
      },
      lastCheckedAt: Date.now(),
      checked: true,
      error: null,
    });

    render(<AppVersionMenu />);
    await user.click(screen.getByTestId('statusbar-app-version-trigger'));
    await user.click(
      await screen.findByTestId('statusbar-version-check-updates')
    );

    await waitFor(() => {
      expect(checkAppUpdateMock).toHaveBeenCalledWith({ force: true });
      expect(dismissAppUpdateVersionMock).toHaveBeenCalledWith(null);
      expect(toastSuccessMock).toHaveBeenCalledWith('发现新版本 v0.6.0');
    });
  });

  it('reports up-to-date status when no newer release exists', async () => {
    const user = userEvent.setup();
    checkAppUpdateMock.mockResolvedValue({
      currentVersion: '0.5.5',
      update: null,
      lastCheckedAt: Date.now(),
      checked: true,
      error: null,
    });

    render(<AppVersionMenu />);
    await user.click(screen.getByTestId('statusbar-app-version-trigger'));
    await user.click(
      await screen.findByTestId('statusbar-version-check-updates')
    );

    await waitFor(() => {
      expect(toastSuccessMock).toHaveBeenCalledWith(
        '当前已是最新版本（v0.5.5）'
      );
    });
  });

  it('reports check errors via toast', async () => {
    const user = userEvent.setup();
    checkAppUpdateMock.mockResolvedValue({
      currentVersion: '0.5.5',
      update: null,
      lastCheckedAt: Date.now(),
      checked: false,
      error: 'network timeout',
    });

    render(<AppVersionMenu />);
    await user.click(screen.getByTestId('statusbar-app-version-trigger'));
    await user.click(
      await screen.findByTestId('statusbar-version-check-updates')
    );

    await waitFor(() => {
      expect(toastErrorMock).toHaveBeenCalledWith(
        '检查更新失败：network timeout'
      );
    });
  });

  it('opens the GitHub releases page when clicking view changelog', async () => {
    const user = userEvent.setup();
    render(<AppVersionMenu />);
    await user.click(screen.getByTestId('statusbar-app-version-trigger'));
    await user.click(
      await screen.findByTestId('statusbar-version-view-changelog')
    );

    expect(openExternalUrlMock).toHaveBeenCalledWith(GITHUB_RELEASES_URL);
    expect(GITHUB_RELEASES_URL).toBe(
      'https://github.com/DimoADE/Dimo/releases'
    );
  });
});
