import { act, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { HotkeysProvider } from 'react-hotkeys-hook';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import i18n from '@/i18n';
import {
  DEFAULT_BROWSER_SETTINGS,
  type BrowserCapabilities,
  type BrowserSettings as BrowserSettingsData,
} from '@/features/host-browser/browserPrefsStore';
import { BrowserSettings } from './BrowserSettings';

const mocks = vi.hoisted(() => ({
  settings: null as BrowserSettingsData | null,
  capabilities: null as BrowserCapabilities | null,
  loadBrowserPrefs: vi.fn(),
  updateBrowserPrefs: vi.fn(),
  dispatchHostBrowser: vi.fn(),
  createBrowserProfile: vi.fn(),
  clearBrowserProfile: vi.fn(),
  removeBrowserProfile: vi.fn(),
  clearOriginGrants: vi.fn(),
}));

vi.mock('@/features/host-browser/browserPrefsStore', async (importOriginal) => {
  const actual =
    await importOriginal<
      typeof import('@/features/host-browser/browserPrefsStore')
    >();
  return {
    ...actual,
    useBrowserPrefs: () => ({
      settings: mocks.settings ?? actual.DEFAULT_BROWSER_SETTINGS,
      capabilities: mocks.capabilities,
      loading: false,
    }),
    loadBrowserPrefs: mocks.loadBrowserPrefs,
    updateBrowserPrefs: mocks.updateBrowserPrefs,
    dispatchHostBrowser: mocks.dispatchHostBrowser,
    createBrowserProfile: mocks.createBrowserProfile,
    clearBrowserProfile: mocks.clearBrowserProfile,
    removeBrowserProfile: mocks.removeBrowserProfile,
    clearOriginGrants: mocks.clearOriginGrants,
  };
});

function renderBrowserSettings() {
  return render(
    <HotkeysProvider>
      <BrowserSettings />
    </HotkeysProvider>
  );
}

describe('BrowserSettings', () => {
  beforeEach(() => {
    HTMLElement.prototype.hasPointerCapture = vi.fn(() => false);
    HTMLElement.prototype.setPointerCapture = vi.fn();
    HTMLElement.prototype.scrollIntoView = vi.fn();

    mocks.settings = structuredClone(DEFAULT_BROWSER_SETTINGS);
    mocks.capabilities = {
      available: true,
      platform: 'darwin',
      surface: 'child-webview',
      profiles: true,
      docGuest: false,
      proxy: {},
      downloadsDir: '/Users/dev/Downloads',
      policy: {
        source: 'none',
        enabled: false,
        managedRules: [],
        rulesCount: 0,
      },
    };

    mocks.loadBrowserPrefs.mockReset();
    mocks.loadBrowserPrefs.mockResolvedValue(undefined);
    mocks.updateBrowserPrefs.mockReset();
    mocks.updateBrowserPrefs.mockResolvedValue(mocks.settings);
    mocks.dispatchHostBrowser.mockReset();
    mocks.dispatchHostBrowser.mockImplementation(async (operation: string) => {
      if (operation === 'tab.list') {
        return {
          tabs: [
            {
              tabId: 'tab-1',
              url: 'https://example.com',
              title: 'Example Domain',
              grant: { level: 'read' },
            },
          ],
        };
      }
      if (operation === 'userdata.summaries') {
        return {
          summaries: {
            default: {
              profileId: 'default',
              bookmarksCount: 12,
              historyCount: 34,
              credentialsCount: 2,
            },
          },
        };
      }
      if (operation === 'userdata.import.detect') {
        return {
          browsers: [
            {
              id: 'chrome-default',
              browserId: 'chrome',
              browserName: 'Google Chrome',
              profileName: 'Default',
              profilePath: '/Users/dev/Chrome/Default',
              engine: 'chromium',
              hasBookmarks: true,
              hasHistory: true,
            },
          ],
        };
      }
      return {};
    });
    mocks.createBrowserProfile.mockReset();
    mocks.clearBrowserProfile.mockReset();
    mocks.removeBrowserProfile.mockReset();
    mocks.clearOriginGrants.mockReset();
  });

  it('renders standard SettingsSection cards with zero native select elements', async () => {
    const { container } = renderBrowserSettings();

    await waitFor(() => {
      expect(screen.getByText('Example Domain')).toBeInTheDocument();
    });

    expect(
      screen.getByRole('heading', { name: '基础设置' })
    ).toBeInTheDocument();
    expect(
      screen.getByRole('heading', { name: 'Agent 浏览器控制' })
    ).toBeInTheDocument();
    expect(
      screen.getByRole('heading', { name: '站点规则' })
    ).toBeInTheDocument();
    expect(
      screen.getByRole('heading', { name: '浏览器配置文件与数据隔离' })
    ).toBeInTheDocument();

    expect(container.querySelectorAll('.settings-card')).toHaveLength(4);
    expect(container.querySelectorAll('select')).toHaveLength(0);
    expect(container.querySelectorAll('input[type="checkbox"]')).toHaveLength(
      0
    );
  });

  it('keeps BrowserUserDataImport out of inline layout and opens it in a Dialog without native selects or checkboxes', async () => {
    const user = userEvent.setup();
    renderBrowserSettings();

    expect(
      screen.queryByTestId('browser-userdata-import')
    ).not.toBeInTheDocument();

    const triggerButton = screen.getByRole('button', { name: '导入数据…' });
    await user.click(triggerButton);

    const dialog = await screen.findByRole('dialog');
    expect(dialog).toBeInTheDocument();
    expect(
      within(dialog).getByTestId('browser-userdata-import')
    ).toBeInTheDocument();

    await waitFor(() => {
      expect(within(dialog).getByText('Google Chrome')).toBeInTheDocument();
      expect(within(dialog).getByText('12')).toBeInTheDocument();
      expect(within(dialog).getByText('34')).toBeInTheDocument();
    });

    expect(dialog.querySelectorAll('select')).toHaveLength(0);
    expect(dialog.querySelectorAll('input[type="checkbox"]')).toHaveLength(0);
    expect(within(dialog).getAllByRole('checkbox')).toHaveLength(2);
    expect(
      within(dialog).getByRole('combobox', { name: '导入目标配置文件' })
    ).toBeInTheDocument();
  });

  it('does not render stale MCP or browser_eval copy in zh-CN or en locales', async () => {
    const { container } = renderBrowserSettings();

    await waitFor(() => {
      expect(screen.getByText('Example Domain')).toBeInTheDocument();
    });

    expect(container.textContent).not.toContain('(MCP)');
    expect(container.textContent).not.toContain('MCP');
    expect(container.textContent).not.toContain('browser_eval');

    await act(async () => {
      await i18n.changeLanguage('en');
    });
    await waitFor(() => {
      expect(
        screen.getByRole('heading', { name: 'Agent browser control' })
      ).toBeInTheDocument();
    });

    expect(container.textContent).not.toContain('(MCP)');
    expect(container.textContent).not.toContain('MCP');
    expect(container.textContent).not.toContain('browser_eval');
    expect(
      screen.getByRole('button', { name: 'Import…' })
    ).toBeInTheDocument();
  });

  it('toggles switches and adds a site rule via updateBrowserPrefs', async () => {
    const user = userEvent.setup();
    renderBrowserSettings();

    const devtoolsSwitch = screen.getByRole('switch', {
      name: '显示开发者工具 (DevTools) 按钮',
    });
    await user.click(devtoolsSwitch);
    expect(mocks.updateBrowserPrefs).toHaveBeenCalledWith({ devtools: false });

    const agentToolsSwitch = screen.getByRole('switch', {
      name: '启用 Agent 浏览器控制',
    });
    await user.click(agentToolsSwitch);
    expect(mocks.updateBrowserPrefs).toHaveBeenCalledWith({
      toolsEnabled: false,
    });

    const patternInput = screen.getByPlaceholderText(
      '例如 *.corp.internal、localhost:3000 或 https://*.example.com:8443'
    );
    await user.type(patternInput, 'example.com');
    await user.click(screen.getByRole('button', { name: '添加规则' }));

    expect(mocks.updateBrowserPrefs).toHaveBeenCalledWith({
      hostRules: [{ pattern: 'example.com', action: 'builtin' }],
    });
  });
});
