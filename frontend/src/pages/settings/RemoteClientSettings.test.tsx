import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { ConfirmDialog } from '@/components/dialogs/shared/ConfirmDialog';
import type {
  PluginContributionCatalog,
  PluginControlCatalog,
} from '@/lib/api/plugins';
import { RemoteClientSettings } from './RemoteClientSettings';

const hostClientApiMock = vi.hoisted(() => ({
  status: vi.fn(),
  discover: vi.fn(),
  identity: vi.fn(),
  connect: vi.fn(),
  connectWithGrant: vi.fn(),
  disconnect: vi.fn(),
  delete: vi.fn(),
  hostUpdates: vi.fn(),
  applyHostUpdate: vi.fn(),
  sshLoad: vi.fn(),
  sshEnsure: vi.fn(),
}));

const pluginControlApiMock = vi.hoisted(() => ({
  catalog: vi.fn(
    async (): Promise<PluginControlCatalog> => ({ plugins: [], runtimes: [] })
  ),
  contributionCatalog: vi.fn(
    async (): Promise<PluginContributionCatalog> => ({
      generation: 0,
      items: [],
    })
  ),
  setEnabled: vi.fn(async () => ({})),
  invokeContribution: vi.fn(),
}));

vi.mock('@/lib/api', () => ({
  hostClientApi: hostClientApiMock,
}));

vi.mock('@/lib/api/plugins', () => ({
  createPluginControlApi: () => pluginControlApiMock,
}));

vi.mock('@/components/plugins/AppSurfaceHost', () => ({
  AppSurfaceHost: ({
    descriptor,
  }: {
    descriptor: { surfaceId: string; label: string };
  }) => <div data-testid="provisioner-surface">{descriptor.label}</div>,
}));

vi.mock('@/components/dialogs/shared/ConfirmDialog', () => ({
  ConfirmDialog: { show: vi.fn() },
}));

vi.mock('@/components/ui/toast', () => ({
  toast: {
    success: vi.fn(),
    error: vi.fn(),
    info: vi.fn(),
  },
}));

const connectedHost = {
  id: 'current',
  origin: 'http://192.168.1.9:17891',
  host_id: 'host-b',
  name: 'Beta',
  last_connected_at: '2026-08-20T00:00:00Z',
  needs_token: false,
  has_credential: true,
  connected: true,
};

const otherHost = {
  id: 'other',
  origin: 'http://192.168.1.8:17891',
  host_id: 'host-a',
  name: 'Alpha',
  last_connected_at: '2026-08-01T00:00:00Z',
  needs_token: false,
  has_credential: true,
  connected: false,
};

const sshHost = {
  id: 'ssh-lab',
  origin: 'http://127.0.0.1:41234',
  host_id: 'host-ssh',
  name: 'Lab',
  last_connected_at: '2026-09-01T00:00:00Z',
  needs_token: false,
  has_credential: true,
  connected: false,
  provision_kind: 'ssh',
  provision: { host: '203.0.113.8', port: 22, user: 'root' },
};

describe('RemoteClientSettings', () => {
  beforeEach(() => {
    for (const fn of Object.values(hostClientApiMock)) {
      fn.mockReset();
    }
    pluginControlApiMock.catalog.mockResolvedValue({
      plugins: [],
      runtimes: [],
    });
    pluginControlApiMock.contributionCatalog.mockResolvedValue({
      generation: 0,
      items: [],
    });
    pluginControlApiMock.setEnabled.mockReset();
    pluginControlApiMock.invokeContribution.mockReset();
    hostClientApiMock.status.mockResolvedValue({
      connected: true,
      profile: connectedHost,
      profiles: [connectedHost, otherHost],
    });
    hostClientApiMock.discover.mockResolvedValue([
      {
        origin: 'http://192.168.1.12:17891',
        host_id: 'host-c',
        name: 'Office',
        saved: false,
      },
    ]);
    hostClientApiMock.connect.mockResolvedValue({
      profile: { ...otherHost, connected: true },
      stopped_host: true,
    });
    hostClientApiMock.delete.mockResolvedValue(undefined);
    hostClientApiMock.hostUpdates.mockResolvedValue([]);
    hostClientApiMock.applyHostUpdate.mockResolvedValue({
      fromVersion: '0.2.0',
      toVersion: '0.2.1',
    });
    hostClientApiMock.sshLoad.mockResolvedValue({
      settings: {},
      history: [],
    });
  });

  it('lists a discovered Host and asks for a connection code on first connect', async () => {
    const user = userEvent.setup();
    render(<RemoteClientSettings />);

    expect(await screen.findByText('Office')).toBeVisible();
    const discoverHeading = screen.getByRole('heading', { name: '发现 Host' });
    const discoverHeader = discoverHeading.parentElement
      ?.parentElement as HTMLElement;
    const headerActionButtons = within(discoverHeader)
      .getAllByRole('button')
      .map((btn) => btn.textContent?.trim());
    expect(headerActionButtons).toEqual(['连接 Host', 'SSH', '刷新']);
    expect(
      screen.queryByRole('heading', { name: '连接 Host' })
    ).not.toBeInTheDocument();
    const lanRow = screen
      .getByText('Office')
      .closest('.settings-host-row') as HTMLElement;
    await user.click(within(lanRow).getByRole('button', { name: '连接' }));

    const codeField = await within(lanRow).findByPlaceholderText('8 位连接码');
    expect(codeField).toBeVisible();
    expect(hostClientApiMock.connect).not.toHaveBeenCalled();

    await user.type(codeField, 'K7M2NPQX');
    await user.click(
      within(lanRow).getAllByRole('button', { name: '连接' }).at(-1)!
    );

    await waitFor(() =>
      expect(hostClientApiMock.connect).toHaveBeenCalledWith({
        origin: 'http://192.168.1.12:17891',
        token: 'K7M2NPQX',
        profile_id: undefined,
      })
    );
  });

  it('pins the connected Host and offers switch on another saved Host', async () => {
    const user = userEvent.setup();
    render(<RemoteClientSettings />);

    const beta = await screen.findByText('Beta');
    const saved = screen
      .getByRole('heading', { name: '连接记录' })
      .closest('.settings-section') as HTMLElement;
    const names = within(saved)
      .getAllByRole('button')
      .map((button) => button.textContent);

    expect(names[0]).toContain('Beta');
    expect(names[0]).toContain('已连接');
    expect(
      within(beta.closest('.settings-host-row')!).queryByRole('button', {
        name: '连接',
      })
    ).toBeNull();
    await user.click(beta);
    expect(screen.getByRole('button', { name: '断开' })).toBeVisible();
    await user.click(beta);

    await user.click(screen.getByText('Alpha'));
    expect(
      await screen.findByRole('button', { name: '切换连接' })
    ).toBeVisible();

    await user.click(screen.getByRole('button', { name: '切换连接' }));
    await waitFor(() =>
      expect(hostClientApiMock.connect).toHaveBeenCalledWith({
        origin: 'http://192.168.1.8:17891',
        token: undefined,
        profile_id: 'other',
      })
    );
  });

  it('connects a saved Host without a connection code when none is currently connected', async () => {
    const user = userEvent.setup();
    hostClientApiMock.status.mockResolvedValue({
      connected: false,
      profile: null,
      profiles: [{ ...otherHost, connected: false }],
    });
    render(<RemoteClientSettings />);

    const saved = (
      await screen.findByRole('heading', { name: '连接记录' })
    ).closest('.settings-section') as HTMLElement;
    await user.click(await within(saved).findByText('Alpha'));
    await user.click(within(saved).getByRole('button', { name: '连接' }));
    await waitFor(() =>
      expect(hostClientApiMock.connect).toHaveBeenCalledWith({
        origin: 'http://192.168.1.8:17891',
        token: undefined,
        profile_id: 'other',
      })
    );
  });

  it('shows a saved Host in this window without enabling it after connect', async () => {
    const user = userEvent.setup();
    const { toast } = await import('@/components/ui/toast');
    vi.mocked(toast.success).mockClear();
    hostClientApiMock.status.mockResolvedValue({
      connected: false,
      profile: null,
      profiles: [{ ...otherHost, connected: false }],
    });
    hostClientApiMock.connect.mockResolvedValue({
      profile: { ...otherHost, connected: false },
      stopped_host: false,
    });
    render(<RemoteClientSettings />);

    const saved = (
      await screen.findByRole('heading', { name: '连接记录' })
    ).closest('.settings-section') as HTMLElement;
    expect(within(saved).queryByText('已连接')).toBeNull();
    await user.click(await within(saved).findByText('Alpha'));
    await user.click(within(saved).getByRole('button', { name: '连接' }));
    await waitFor(() => expect(hostClientApiMock.connect).toHaveBeenCalled());
    expect(within(saved).queryByText('已连接')).toBeNull();
    expect(toast.success).not.toHaveBeenCalled();
  });

  it('exposes built-in SSH alongside third-party provisioner plugins while keeping LAN scan and saved Hosts', async () => {
    const user = userEvent.setup();
    pluginControlApiMock.catalog.mockResolvedValue({
      plugins: [
        {
          id: 'acme.tunnel',
          name: 'Acme Tunnel',
          version: '1.0.0',
          description: null,
          enabled: true,
          builtin: true,
          sourceKind: 'dimo',
          sourcePath: '/plugins/acme.tunnel',
          formats: ['dimo'],
          skills: [],
          runtimes: [],
          warnings: [],
        },
      ],
      runtimes: [],
    });
    pluginControlApiMock.contributionCatalog.mockResolvedValue({
      generation: 1,
      items: [
        {
          pluginId: 'acme.tunnel',
          id: 'wireguard',
          kind: 'remote_provisioner',
          label: 'WireGuard',
          generation: 1,
          metadata: {
            provisionKind: 'wireguard',
            handler: 'provision.ensure',
            timeoutSeconds: 300,
            icon: 'cloud',
          },
        },
        {
          pluginId: 'acme.tunnel',
          id: 'connect-panel',
          kind: 'app_surface',
          label: 'Acme Tunnel',
          generation: 1,
          metadata: {
            slot: 'plugin.detail.panel',
            handler: 'surface.createSession',
            appEntrypoint: 'app',
            allowedMethods: ['session.start'],
            minHeight: 640,
          },
        },
      ],
    });
    render(<RemoteClientSettings />);

    expect(
      await screen.findByRole('heading', { name: '发现 Host' })
    ).toBeVisible();
    expect(screen.getByRole('heading', { name: '连接记录' })).toBeVisible();
    expect(screen.getByRole('button', { name: 'SSH' })).toBeVisible();
    expect(screen.getByRole('button', { name: 'WireGuard' })).toBeVisible();
    expect(
      screen.queryByTestId('ssh-host-connect-panel')
    ).not.toBeInTheDocument();
    expect(screen.queryByTestId('provisioner-surface')).not.toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'SSH' }));
    expect(await screen.findByTestId('ssh-host-connect-panel')).toBeVisible();

    await user.click(screen.getByRole('button', { name: 'WireGuard' }));
    expect(await screen.findByTestId('provisioner-surface')).toBeVisible();
    expect(screen.getByRole('heading', { name: '发现 Host' })).toBeVisible();
    expect(screen.getByRole('heading', { name: '连接记录' })).toBeVisible();
  });

  it('reconnects a saved SSH Host through built-in hostClientApi.sshEnsure without any plugin', async () => {
    const user = userEvent.setup();
    const { toast } = await import('@/components/ui/toast');
    vi.mocked(toast.info).mockClear();
    hostClientApiMock.sshEnsure.mockResolvedValue({
      origin: 'http://127.0.0.1:56001',
    });
    hostClientApiMock.status.mockResolvedValue({
      connected: false,
      profile: null,
      profiles: [sshHost],
    });
    render(<RemoteClientSettings />);
    const saved = (
      await screen.findByRole('heading', { name: '连接记录' })
    ).closest('.settings-section') as HTMLElement;
    await user.click(await within(saved).findByText('Lab'));
    await user.click(within(saved).getByRole('button', { name: '连接' }));
    expect(toast.info).not.toHaveBeenCalledWith('正在重新连接远程服务');
    await waitFor(() =>
      expect(hostClientApiMock.sshEnsure).toHaveBeenCalledWith({
        profileId: 'ssh-lab',
      })
    );
    await waitFor(() =>
      expect(hostClientApiMock.connect).toHaveBeenCalledWith({
        origin: 'http://127.0.0.1:56001',
        token: undefined,
        profile_id: 'ssh-lab',
      })
    );
    expect(pluginControlApiMock.invokeContribution).not.toHaveBeenCalled();
  });

  it('shows the error and opens prefilled built-in SSH panel when reconnecting a saved SSH Host fails', async () => {
    const user = userEvent.setup();
    const { toast } = await import('@/components/ui/toast');
    vi.mocked(toast.error).mockClear();
    hostClientApiMock.sshEnsure.mockRejectedValue(
      new Error('Permission denied (publickey,password)')
    );
    hostClientApiMock.status.mockResolvedValue({
      connected: false,
      profile: null,
      profiles: [sshHost],
    });
    render(<RemoteClientSettings />);
    const saved = (
      await screen.findByRole('heading', { name: '连接记录' })
    ).closest('.settings-section') as HTMLElement;
    await user.click(await within(saved).findByText('Lab'));
    await user.click(within(saved).getByRole('button', { name: '连接' }));
    await waitFor(() =>
      expect(toast.error).toHaveBeenCalledWith(
        'SSH 拒绝登录。核对用户名、密码或密钥。'
      )
    );
    const panel = await screen.findByTestId('ssh-host-connect-panel');
    expect(within(panel).getByDisplayValue('203.0.113.8')).toBeInTheDocument();
    expect(hostClientApiMock.connect).not.toHaveBeenCalled();
  });

  it('reconnects a third-party provisioned saved Host and blocks when its provisioner plugin is missing', async () => {
    const user = userEvent.setup();
    const { toast } = await import('@/components/ui/toast');
    vi.mocked(toast.error).mockClear();
    const wgHost = {
      ...sshHost,
      id: 'wg-lab',
      name: 'WG Lab',
      provision_kind: 'wireguard',
      provision: { endpoint: 'wg.internal:51820' },
    };
    hostClientApiMock.status.mockResolvedValue({
      connected: false,
      profile: null,
      profiles: [wgHost],
    });
    const { unmount } = render(<RemoteClientSettings />);
    const savedMissing = (
      await screen.findByRole('heading', { name: '连接记录' })
    ).closest('.settings-section') as HTMLElement;
    await user.click(await within(savedMissing).findByText('WG Lab'));
    await user.click(
      within(savedMissing).getByRole('button', { name: '连接' })
    );
    await waitFor(() =>
      expect(toast.error).toHaveBeenCalledWith(
        '请先启用 WIREGUARD 再连接这台 Host。'
      )
    );
    expect(hostClientApiMock.connect).not.toHaveBeenCalled();
    unmount();

    pluginControlApiMock.catalog.mockResolvedValue({
      plugins: [
        {
          id: 'acme.tunnel',
          name: 'Acme Tunnel',
          version: '1.0.0',
          description: null,
          enabled: true,
          builtin: true,
          sourceKind: 'dimo',
          sourcePath: '/plugins/acme.tunnel',
          formats: ['dimo'],
          skills: [],
          runtimes: [],
          warnings: [],
        },
      ],
      runtimes: [],
    });
    pluginControlApiMock.contributionCatalog.mockResolvedValue({
      generation: 1,
      items: [
        {
          pluginId: 'acme.tunnel',
          id: 'wireguard',
          kind: 'remote_provisioner',
          label: 'WireGuard',
          generation: 1,
          metadata: {
            provisionKind: 'wireguard',
            handler: 'provision.ensure',
            timeoutSeconds: 300,
            icon: 'cloud',
          },
        },
        {
          pluginId: 'acme.tunnel',
          id: 'connect-panel',
          kind: 'app_surface',
          label: 'Acme Tunnel',
          generation: 1,
          metadata: {
            slot: 'plugin.detail.panel',
            handler: 'surface.createSession',
            appEntrypoint: 'app',
            allowedMethods: ['provision.ensure'],
            minHeight: 640,
          },
        },
      ],
    });
    pluginControlApiMock.invokeContribution.mockResolvedValue({
      origin: 'http://127.0.0.1:56002',
    });

    render(<RemoteClientSettings />);
    const saved = (
      await screen.findByRole('heading', { name: '连接记录' })
    ).closest('.settings-section') as HTMLElement;
    await user.click(await within(saved).findByText('WG Lab'));
    await user.click(within(saved).getByRole('button', { name: '连接' }));
    await waitFor(() =>
      expect(pluginControlApiMock.invokeContribution).toHaveBeenCalledWith(
        'acme.tunnel',
        'provision.ensure',
        {
          profile: {
            id: 'wg-lab',
            origin: 'http://127.0.0.1:41234',
            name: 'WG Lab',
            provisionKind: 'wireguard',
            provision: { endpoint: 'wg.internal:51820' },
            hasCredential: true,
          },
        },
        300
      )
    );
    await waitFor(() =>
      expect(hostClientApiMock.connect).toHaveBeenCalledWith({
        origin: 'http://127.0.0.1:56002',
        token: undefined,
        profile_id: 'wg-lab',
      })
    );
  });

  it('marks SSH-provisioned saved Hosts without treating them as the current connection', async () => {
    const user = userEvent.setup();
    hostClientApiMock.status.mockResolvedValue({
      connected: true,
      profile: connectedHost,
      profiles: [connectedHost, sshHost],
    });
    render(<RemoteClientSettings />);

    const lab = await screen.findByText('Lab');
    expect(lab).toBeVisible();
    const labRow = lab.closest('.settings-host-row') as HTMLElement;
    const sshBadge = within(labRow).getByTestId('saved-host-ssh-badge-ssh-lab');
    expect(sshBadge).toBeVisible();
    expect(sshBadge).toHaveTextContent('SSH');
    expect(within(labRow).queryByText('203.0.113.8:17891')).toBeNull();
    await user.click(lab);
    expect(within(labRow).queryByText('host-ssh')).toBeNull();
    expect(within(labRow).queryByText('203.0.113.8:17891')).toBeNull();
    await user.click(within(labRow).getByText('查看详细信息'));
    expect(within(labRow).getByText('203.0.113.8:17891')).toBeVisible();
    expect(within(labRow).getByText('host-ssh')).toBeVisible();
    expect(within(labRow).getByText('配置来源')).toBeVisible();
    expect(within(labRow).getAllByText('SSH').length).toBeGreaterThanOrEqual(2);
    expect(within(labRow).queryByText(/127\.0\.0\.1/)).toBeNull();
    expect(
      within(
        screen.getByText('Beta').closest('.settings-host-row') as HTMLElement
      ).queryByText('SSH')
    ).toBeNull();
  });

  it('offers a Host-shell update when the saved Host is behind', async () => {
    const user = userEvent.setup();
    hostClientApiMock.status.mockResolvedValue({
      connected: true,
      profile: connectedHost,
      profiles: [connectedHost, sshHost],
    });
    hostClientApiMock.hostUpdates.mockResolvedValue([
      {
        profile_id: 'ssh-lab',
        current_version: '0.2.0',
        latest_version: '0.2.1',
        update_available: true,
        reachable: true,
      },
    ]);
    render(<RemoteClientSettings />);
    const lab = await screen.findByText('Lab');
    const labRow = lab.closest('.settings-host-row') as HTMLElement;
    vi.mocked(ConfirmDialog.show).mockResolvedValue('confirmed');
    await user.click(
      await within(labRow).findByRole('button', { name: '可更新' })
    );
    await waitFor(() =>
      expect(ConfirmDialog.show).toHaveBeenCalledWith(
        expect.objectContaining({
          title: '请确认远程更新',
          message: expect.stringContaining('Lab'),
        })
      )
    );
    expect(ConfirmDialog.show).toHaveBeenCalledWith(
      expect.objectContaining({
        message: expect.stringContaining('203.0.113.8:17891'),
      })
    );
    expect(ConfirmDialog.show).toHaveBeenCalledWith(
      expect.objectContaining({
        message: expect.stringMatching(/0\.2\.0.*0\.2\.1/),
      })
    );
    expect(ConfirmDialog.show).toHaveBeenCalledWith(
      expect.objectContaining({
        message: expect.stringContaining('2 分钟'),
      })
    );
    await waitFor(() =>
      expect(hostClientApiMock.applyHostUpdate).toHaveBeenCalledWith('ssh-lab')
    );
  });

  it('shows the remote Host unreachable error when the update cannot connect', async () => {
    const user = userEvent.setup();
    const { toast } = await import('@/components/ui/toast');
    vi.mocked(toast.error).mockClear();
    hostClientApiMock.status.mockResolvedValue({
      connected: true,
      profile: connectedHost,
      profiles: [connectedHost, sshHost],
    });
    hostClientApiMock.hostUpdates.mockResolvedValue([
      {
        profile_id: 'ssh-lab',
        current_version: '0.2.0',
        latest_version: '0.2.1',
        update_available: true,
        reachable: true,
      },
    ]);
    hostClientApiMock.applyHostUpdate.mockRejectedValue(
      new Error('Bad request: host_update_unreachable')
    );
    vi.mocked(ConfirmDialog.show).mockResolvedValue('confirmed');
    render(<RemoteClientSettings />);
    const lab = await screen.findByText('Lab');
    const labRow = lab.closest('.settings-host-row') as HTMLElement;
    await user.click(
      await within(labRow).findByRole('button', { name: '可更新' })
    );
    await waitFor(() =>
      expect(toast.error).toHaveBeenCalledWith(
        '远程 Host 连接失败，更新错误，请检查远程服务状态'
      )
    );
  });

  it('lists My Account Hosts when signed in, excludes local_host_id and saved profiles, and connects via Ed25519 grant', async () => {
    const user = userEvent.setup();
    const { ACCOUNT_TOKEN_STORAGE_KEY } = await import(
      '@/features/model-router'
    );
    window.localStorage.setItem(ACCOUNT_TOKEN_STORAGE_KEY, 'tok_client_dir');

    const fetchSpy = vi
      .spyOn(globalThis, 'fetch')
      .mockImplementation(async (input: RequestInfo | URL) => {
        const url = String(input);
        if (url.includes('/api/account/hosts/remote-cloud-1/access-grant')) {
          return new Response(
            JSON.stringify({
              grantToken: 'payload.sig',
              expiresAt: '2026-12-01T00:00:00Z',
              kid: 'k1',
              hostId: 'remote-cloud-1',
            }),
            { status: 200, headers: { 'Content-Type': 'application/json' } }
          );
        }
        if (url.includes('/api/account/hosts')) {
          return new Response(
            JSON.stringify({
              hosts: [
                {
                  hostId: 'local-desktop-1',
                  hostName: 'This Desktop',
                  hostKind: 'desktop',
                  online: true,
                  endpoints: [
                    {
                      origin: 'https://relay.dimo-ai.com/t/local-desktop-1',
                      kind: 'official_relay',
                    },
                  ],
                },
                {
                  hostId: 'host-b',
                  hostName: 'Beta (Saved)',
                  hostKind: 'desktop',
                  online: true,
                  endpoints: [
                    {
                      origin: 'http://192.168.1.9:17891',
                      kind: 'lan',
                    },
                  ],
                },
                {
                  hostId: 'remote-cloud-1',
                  hostName: 'Cloud Build Box',
                  hostKind: 'headless',
                  online: true,
                  endpoints: [
                    {
                      origin: 'https://relay.dimo-ai.com/t/remote-cloud-1',
                      kind: 'official_relay',
                    },
                  ],
                },
              ],
            }),
            { status: 200, headers: { 'Content-Type': 'application/json' } }
          );
        }
        return new Response(
          JSON.stringify({
            user: { id: 'u1', username: 'alice', displayName: 'Alice' },
            relayPermission: true,
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } }
        );
      });

    try {
      hostClientApiMock.status.mockResolvedValue({
        connected: true,
        profile: connectedHost,
        profiles: [connectedHost, otherHost],
        local_host_id: 'local-desktop-1',
      });
      hostClientApiMock.identity.mockResolvedValue({
        publicKeyEd25519: 'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=',
        clientId: 'client-1',
      });
      hostClientApiMock.connectWithGrant.mockResolvedValue({
        profile: {
          id: 'p-cloud-1',
          origin: 'https://relay.dimo-ai.com/t/remote-cloud-1',
          host_id: 'remote-cloud-1',
          name: 'Cloud Build Box',
          connected: true,
          has_credential: true,
          needs_token: false,
        },
        stopped_host: false,
      });

      render(<RemoteClientSettings />);

      const historySection = (
        await screen.findByRole('heading', { name: '连接记录' })
      ).closest('.settings-section') as HTMLElement;
      const row = await within(historySection).findByTestId(
        'account-host-row-remote-cloud-1'
      );
      expect(row).toBeInTheDocument();
      expect(within(historySection).getByText('账号同步')).toBeVisible();
      expect(within(historySection).getByText('本地记录')).toBeVisible();
      expect(
        screen.queryByTestId('account-host-row-local-desktop-1')
      ).not.toBeInTheDocument();
      expect(
        screen.queryByTestId('account-host-row-host-b')
      ).not.toBeInTheDocument();

      const discoverCallsBefore = hostClientApiMock.discover.mock.calls.length;
      const accountHostFetchesBefore = fetchSpy.mock.calls.filter(([input]) =>
        String(input).includes('/api/account/hosts')
      ).length;
      await user.click(screen.getByRole('button', { name: '刷新' }));
      await waitFor(() =>
        expect(hostClientApiMock.discover.mock.calls.length).toBeGreaterThan(
          discoverCallsBefore
        )
      );
      await waitFor(() =>
        expect(
          fetchSpy.mock.calls.filter(([input]) =>
            String(input).includes('/api/account/hosts')
          ).length
        ).toBeGreaterThan(accountHostFetchesBefore)
      );

      await user.click(within(row).getByRole('button'));

      await waitFor(() =>
        expect(hostClientApiMock.connectWithGrant).toHaveBeenCalledWith({
          hostId: 'remote-cloud-1',
          name: 'Cloud Build Box',
          endpoints: [
            {
              origin: 'https://relay.dimo-ai.com/t/remote-cloud-1',
              kind: 'official_relay',
            },
          ],
          grantToken: 'payload.sig',
        })
      );
    } finally {
      fetchSpy.mockRestore();
      window.localStorage.removeItem(ACCOUNT_TOKEN_STORAGE_KEY);
    }
  });

  it('omits client cloud-relay switches for both manual and saved Hosts and passes unmodified origin and profile endpoints', async () => {
    const user = userEvent.setup();
    const { ACCOUNT_TOKEN_STORAGE_KEY } = await import(
      '@/features/model-router'
    );
    window.localStorage.setItem(ACCOUNT_TOKEN_STORAGE_KEY, 'tok_no_relay_ui');

    const fetchSpy = vi
      .spyOn(globalThis, 'fetch')
      .mockImplementation(async (input: RequestInfo | URL) => {
        const url = String(input);
        if (url.includes('/api/account/hosts')) {
          return new Response(JSON.stringify({ hosts: [] }), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        return new Response(
          JSON.stringify({
            user: { id: 'u1', username: 'alice', displayName: 'Alice' },
            relayPermission: true,
            assignedRelayServer: {
              id: 'relay-1',
              name: 'SG Relay',
              region: 'ap-southeast',
              relayHost: 'relay.dimo-ai.com',
              relayPort: 443,
              publicOrigin: 'https://relay.dimo-ai.com',
            },
          }),
          { status: 200, headers: { 'Content-Type': 'application/json' } }
        );
      });

    try {
      const savedWithEndpoints = {
        ...otherHost,
        endpoints: [
          { origin: 'http://192.168.1.8:17891', kind: 'lan' },
          {
            origin: 'https://relay.dimo-ai.com/t/host-a',
            kind: 'official_relay',
          },
        ],
      };
      hostClientApiMock.status.mockResolvedValue({
        connected: false,
        profile: null,
        profiles: [savedWithEndpoints],
      });
      hostClientApiMock.connect.mockResolvedValueOnce({
        profile: {
          id: 'manual-new',
          origin: 'http://10.0.0.42:17891',
          host_id: 'host-manual',
          name: 'Manual Host',
          last_connected_at: '2026-08-20T00:00:00Z',
          needs_token: false,
          has_credential: true,
          connected: true,
        },
        stopped_host: false,
      });

      render(<RemoteClientSettings />);

      // Verify manual connect popover has no cloud-relay toggle and submits unmodified origin
      await user.click(
        await screen.findByRole('button', { name: '连接 Host' })
      );
      const manualPopover = document.querySelector(
        '.settings-manual-connect'
      ) as HTMLElement;
      expect(manualPopover).toBeTruthy();
      expect(
        within(manualPopover).queryByTestId('manual-connect-cloud-relay-row')
      ).not.toBeInTheDocument();

      await user.type(
        within(manualPopover).getByLabelText('Host 地址'),
        'http://10.0.0.42:17891'
      );
      await user.type(
        within(manualPopover).getByLabelText('连接码'),
        'ABCDEF23'
      );
      await user.click(
        within(manualPopover).getByRole('button', { name: '连接' })
      );

      await waitFor(() =>
        expect(hostClientApiMock.connect).toHaveBeenCalledWith({
          origin: 'http://10.0.0.42:17891',
          token: 'ABCDEF23',
          profile_id: undefined,
        })
      );

      // Verify saved host detail has no cloud-relay toggle and forwards unmodified origin + endpoints
      hostClientApiMock.connect.mockClear();
      const saved = screen
        .getByRole('heading', { name: '连接记录' })
        .closest('.settings-section') as HTMLElement;
      await user.click(within(saved).getByText('Alpha'));
      expect(
        screen.queryByTestId('saved-host-cloud-relay-row-other')
      ).not.toBeInTheDocument();

      await user.click(within(saved).getByRole('button', { name: '连接' }));

      await waitFor(() =>
        expect(hostClientApiMock.connect).toHaveBeenCalledWith({
          origin: 'http://192.168.1.8:17891',
          token: undefined,
          profile_id: 'other',
          endpoints: savedWithEndpoints.endpoints,
        })
      );
    } finally {
      fetchSpy.mockRestore();
      window.localStorage.removeItem(ACCOUNT_TOKEN_STORAGE_KEY);
    }
  });
});
