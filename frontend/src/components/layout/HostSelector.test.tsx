import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { HotkeysProvider } from 'react-hotkeys-hook';
import { MemoryRouter } from 'react-router-dom';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { Scope } from '@/keyboard';
import { HostSelector } from './HostSelector';

const mocks = vi.hoisted(() => ({
  isTauri: true,
  status: vi.fn(),
  discover: vi.fn(),
  identity: vi.fn(),
  connect: vi.fn(),
  connectWithGrant: vi.fn(),
  disconnect: vi.fn(),
  sshLoad: vi.fn(),
  sshEnsure: vi.fn(),
  openSettingsSurface: vi.fn(),
  catalog: vi.fn(),
  contributionCatalog: vi.fn(),
  setEnabled: vi.fn(),
  invokeContribution: vi.fn(),
  hostCall: vi.fn(),
}));

vi.mock('@/lib/desktopShell', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/desktopShell')>();
  return {
    ...actual,
    isTauriClient: () => mocks.isTauri,
  };
});

vi.mock('@/lib/backendTransport', async (importOriginal) => {
  const actual =
    await importOriginal<typeof import('@/lib/backendTransport')>();
  return {
    ...actual,
    backendListen: vi.fn(() => Promise.resolve(() => undefined)),
  };
});

vi.mock('@/lib/api', () => ({
  hostClientApi: {
    status: (...args: unknown[]) => mocks.status(...args),
    discover: (...args: unknown[]) => mocks.discover(...args),
    identity: (...args: unknown[]) => mocks.identity(...args),
    connect: (...args: unknown[]) => mocks.connect(...args),
    connectWithGrant: (...args: unknown[]) => mocks.connectWithGrant(...args),
    disconnect: (...args: unknown[]) => mocks.disconnect(...args),
    sshLoad: (...args: unknown[]) => mocks.sshLoad(...args),
    sshEnsure: (...args: unknown[]) => mocks.sshEnsure(...args),
  },
  openSettingsSurface: (...args: unknown[]) =>
    mocks.openSettingsSurface(...args),
}));

vi.mock('@/lib/api/plugins', () => ({
  createPluginControlApi: () => ({
    catalog: (...args: unknown[]) => mocks.catalog(...args),
    contributionCatalog: (...args: unknown[]) =>
      mocks.contributionCatalog(...args),
    setEnabled: (...args: unknown[]) => mocks.setEnabled(...args),
    invokeContribution: (...args: unknown[]) =>
      mocks.invokeContribution(...args),
    hostCall: (...args: unknown[]) => mocks.hostCall(...args),
  }),
}));

vi.mock('@/contexts/WorkspaceOverlayContext', () => ({
  NativeSurfaceOcclusionHold: () => null,
  useRevealAfterOverlayReady: () => true,
}));

function renderHostSelector() {
  return render(
    <MemoryRouter>
      <HotkeysProvider initiallyActiveScopes={[Scope.GLOBAL]}>
        <HostSelector />
      </HotkeysProvider>
    </MemoryRouter>
  );
}

describe('HostSelector', () => {
  beforeEach(() => {
    mocks.isTauri = true;
    mocks.status.mockReset();
    mocks.discover.mockReset();
    mocks.identity.mockReset();
    mocks.connect.mockReset();
    mocks.connectWithGrant.mockReset();
    mocks.disconnect.mockReset();
    mocks.sshLoad.mockReset();
    mocks.sshEnsure.mockReset();
    mocks.openSettingsSurface.mockReset();
    mocks.catalog.mockReset();
    mocks.contributionCatalog.mockReset();
    mocks.setEnabled.mockReset();
    mocks.invokeContribution.mockReset();
    mocks.hostCall.mockReset();
    mocks.hostCall.mockResolvedValue({});

    mocks.status.mockResolvedValue({ profiles: [] });
    mocks.sshLoad.mockResolvedValue({
      settings: {},
      history: [],
      has_saved_password: false,
      active_job: null,
    });
    mocks.discover.mockResolvedValue([
      {
        host_id: 'lan-mac',
        name: 'macdeMacBook-Air.local',
        origin: 'http://192.168.31.102:17891',
      },
    ]);
    mocks.catalog.mockResolvedValue({ plugins: [] });
    mocks.contributionCatalog.mockResolvedValue({ items: [] });
  });

  it('places the 3 host quick actions at the top and renders a Local badge without daemon copy', async () => {
    const user = userEvent.setup();
    renderHostSelector();

    await user.click(screen.getByTestId('toolbar-host-selector'));

    const popover = await screen.findByTestId('host-selector-popover');
    const actionsBar = within(popover).getByTestId('host-selector-actions');

    expect(popover.firstElementChild).toBe(actionsBar);
    expect(actionsBar.className).toContain('border-b');

    expect(
      within(actionsBar).getByTestId('host-selector-connect-host')
    ).toBeInTheDocument();
    expect(
      within(actionsBar).getByTestId('host-selector-new-ssh-host')
    ).toBeInTheDocument();
    expect(
      within(actionsBar).getByTestId('host-selector-manage-remote')
    ).toBeInTheDocument();

    const localItem = within(popover).getByTestId('host-selector-item-local');
    expect(within(localItem).getByText('Local Host')).toBeInTheDocument();
    expect(
      within(localItem).getByTestId('host-selector-local-badge')
    ).toBeInTheDocument();
    expect(within(localItem).getByText('127.0.0.1')).toBeInTheDocument();
    expect(popover.textContent).not.toContain('本机守护进程');
    expect(popover.textContent).not.toContain('管理远程主机连接');
  });

  it('opens the Connect Host dialog and connects via hostClientApi', async () => {
    const user = userEvent.setup();
    mocks.connect.mockResolvedValue({
      profile: {
        id: 'p-1',
        name: 'Office Mac',
        origin: 'http://192.168.1.20:17891',
        connected: true,
        has_credential: true,
      },
      stopped_host: false,
    });

    renderHostSelector();

    await user.click(screen.getByTestId('toolbar-host-selector'));
    await user.click(await screen.findByTestId('host-selector-connect-host'));

    const dialog = await screen.findByTestId('connect-host-dialog');
    const inputs = within(dialog).getAllByRole('textbox');
    await user.type(inputs[0]!, 'http://192.168.1.20:17891');
    await user.type(inputs[1]!, 'ABCD1234');

    const submitButton = dialog.querySelector(
      'button[data-dialog-primary="true"]'
    ) as HTMLButtonElement;
    await user.click(submitButton);

    await waitFor(() => {
      expect(mocks.connect).toHaveBeenCalledWith({
        origin: 'http://192.168.1.20:17891',
        token: 'ABCD1234',
        profile_id: undefined,
      });
    });
  });

  it('connects synced HTTP hosts directly without asking for a code and prefills ConnectHostDialog if needs_token', async () => {
    const user = userEvent.setup();
    mocks.status.mockResolvedValue({
      profiles: [
        {
          id: 'p-http-synced',
          name: 'Studio Mini',
          origin: 'http://192.168.1.50:17891',
          connected: false,
          has_credential: true,
          needs_token: false,
        },
        {
          id: 'p-http-revoked',
          name: 'Revoked Studio',
          origin: 'http://192.168.1.60:17891',
          connected: false,
          has_credential: false,
          needs_token: true,
        },
      ],
    });
    mocks.connect.mockResolvedValue({
      profile: {
        id: 'p-http-synced',
        name: 'Studio Mini',
        origin: 'http://192.168.1.50:17891',
        connected: true,
        has_credential: true,
      },
      stopped_host: false,
    });

    renderHostSelector();

    await user.click(screen.getByTestId('toolbar-host-selector'));
    await user.click(
      await screen.findByTestId('host-selector-item-p-http-synced')
    );

    await waitFor(() => {
      expect(mocks.connect).toHaveBeenCalledWith({
        profile_id: 'p-http-synced',
        origin: 'http://192.168.1.50:17891',
      });
    });
    expect(screen.queryByTestId('connect-host-dialog')).not.toBeInTheDocument();

    // Clicking the revoked profile opens ConnectHostDialog prefilled with origin & profileId
    await user.click(screen.getByTestId('toolbar-host-selector'));
    await user.click(
      await screen.findByTestId('host-selector-item-p-http-revoked')
    );

    const dialog = await screen.findByTestId('connect-host-dialog');
    const inputs = within(dialog).getAllByRole('textbox');
    expect((inputs[0] as HTMLInputElement).value).toBe(
      'http://192.168.1.60:17891'
    );

    await user.type(inputs[1]!, 'NEWCODE8');
    const submitButton = dialog.querySelector(
      'button[data-dialog-primary="true"]'
    ) as HTMLButtonElement;
    await user.click(submitButton);

    await waitFor(() => {
      expect(mocks.connect).toHaveBeenLastCalledWith({
        origin: 'http://192.168.1.60:17891',
        token: 'NEWCODE8',
        profile_id: 'p-http-revoked',
      });
    });
  });

  it('renders durable SSH address and prefills built-in SSH dialog when SSH login fails on a new device', async () => {
    const user = userEvent.setup();
    mocks.status.mockResolvedValue({
      profiles: [
        {
          id: 'p-ssh-synced',
          name: 'Prod GPU Box',
          origin: 'http://127.0.0.1:54321',
          connected: false,
          has_credential: true,
          provision_kind: 'ssh',
          provision: {
            host: '10.0.0.8',
            port: 2222,
            user: 'ubuntu',
            jump: 'bastion.internal',
            remotePort: 17891,
          },
        },
      ],
    });
    mocks.sshEnsure.mockRejectedValue(
      new Error('Permission denied (publickey,password)')
    );

    renderHostSelector();

    await user.click(screen.getByTestId('toolbar-host-selector'));
    const sshItem = await screen.findByTestId(
      'host-selector-item-p-ssh-synced'
    );
    expect(sshItem.textContent).toContain('10.0.0.8:17891');
    expect(sshItem.textContent).not.toContain('127.0.0.1:54321');

    await user.click(sshItem);

    await waitFor(() => {
      expect(mocks.sshEnsure).toHaveBeenCalledWith({
        profileId: 'p-ssh-synced',
      });
    });

    const dialog = await screen.findByTestId('new-ssh-host-dialog');
    const panel = await within(dialog).findByTestId('ssh-host-connect-panel');
    expect(panel).toBeInTheDocument();
    expect(within(panel).getByDisplayValue('10.0.0.8')).toBeInTheDocument();
    expect(within(panel).getByDisplayValue('ubuntu')).toBeInTheDocument();
    expect(within(panel).getByDisplayValue('2222')).toBeInTheDocument();
    expect(mocks.invokeContribution).not.toHaveBeenCalled();
  });

  it('opens the New SSH Host dialog and renders the built-in SSH connect panel', async () => {
    const user = userEvent.setup();
    renderHostSelector();

    await user.click(screen.getByTestId('toolbar-host-selector'));
    await user.click(await screen.findByTestId('host-selector-new-ssh-host'));

    const dialog = await screen.findByTestId('new-ssh-host-dialog');
    expect(
      await within(dialog).findByTestId('ssh-host-connect-panel')
    ).toBeInTheDocument();
  });

  it('opens the Remote Connection settings client tab when clicking Manage Remote Connections', async () => {
    const user = userEvent.setup();
    renderHostSelector();

    await user.click(screen.getByTestId('toolbar-host-selector'));
    await user.click(await screen.findByTestId('host-selector-manage-remote'));

    expect(mocks.openSettingsSurface).toHaveBeenCalledWith(
      expect.any(Function),
      '/settings/web-service?role=client'
    );
  });

  it('displays the bound user avatar and name in the Host list when a Host is logged into another user account', async () => {
    const user = userEvent.setup();
    const { writeHostBoundAccount } = await import('@/features/model-router');
    writeHostBoundAccount(['p-other-user'], {
      username: 'alice',
      displayName: 'Alice Chen',
      avatarUrl: 'https://example.com/alice.png',
    });
    mocks.status.mockResolvedValue({
      profiles: [
        {
          id: 'p-other-user',
          name: 'Alice Workstation',
          origin: 'http://192.168.1.90:17891',
          connected: false,
          has_credential: true,
        },
      ],
    });

    renderHostSelector();

    await user.click(screen.getByTestId('toolbar-host-selector'));
    const badge = await screen.findByTestId(
      'host-selector-bound-account-p-other-user'
    );
    expect(badge).toBeVisible();
    expect(within(badge).getByText('Alice Chen')).toBeVisible();
    expect(
      within(badge).getByRole('img', { name: 'Alice Chen' })
    ).toHaveAttribute('src', 'https://example.com/alice.png');
  });

  it('excludes the local machine hostId from My Account Hosts while showing other online account hosts', async () => {
    const user = userEvent.setup();
    const { ACCOUNT_TOKEN_STORAGE_KEY } = await import(
      '@/features/model-router'
    );
    window.localStorage.setItem(ACCOUNT_TOKEN_STORAGE_KEY, 'tok_self_filter');
    const fetchSpy = vi
      .spyOn(globalThis, 'fetch')
      .mockImplementation(async (input: RequestInfo | URL) => {
        const url = String(input);
        if (url.includes('/api/account/hosts')) {
          return new Response(
            JSON.stringify({
              hosts: [
                {
                  hostId: 'local-machine-id',
                  hostName: 'This Local Mac',
                  hostKind: 'desktop',
                  online: true,
                  endpoints: [
                    {
                      origin: 'https://relay.dimo-ai.com/t/local-machine-id',
                      kind: 'official_relay',
                    },
                  ],
                },
                {
                  hostId: 'remote-gpu-id',
                  hostName: 'Remote GPU Box',
                  hostKind: 'headless',
                  online: true,
                  endpoints: [
                    {
                      origin: 'https://relay.dimo-ai.com/t/remote-gpu-id',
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
      mocks.status.mockResolvedValue({
        profiles: [],
        local_host_id: 'local-machine-id',
      });

      renderHostSelector();
      await user.click(screen.getByTestId('toolbar-host-selector'));

      expect(
        await screen.findByTestId('host-selector-account-remote-gpu-id')
      ).toBeInTheDocument();
      expect(
        screen.queryByTestId('host-selector-account-local-machine-id')
      ).not.toBeInTheDocument();
    } finally {
      fetchSpy.mockRestore();
      window.localStorage.removeItem(ACCOUNT_TOKEN_STORAGE_KEY);
    }
  });

  it('opens directly to the create form when neither account nor local records exist, and renders no client cloud relay toggle', async () => {
    const user = userEvent.setup();
    renderHostSelector();

    await user.click(screen.getByTestId('toolbar-host-selector'));
    await user.click(await screen.findByTestId('host-selector-connect-host'));

    const dialog = await screen.findByTestId('connect-host-dialog');
    expect(
      await within(dialog).findByTestId('connect-host-create-form')
    ).toBeVisible();
    expect(
      within(dialog).queryByTestId('connect-host-records-view')
    ).not.toBeInTheDocument();
    expect(
      within(dialog).queryByTestId('connect-host-back-button')
    ).not.toBeInTheDocument();
    expect(
      within(dialog).queryByTestId('connect-host-cloud-relay-row')
    ).not.toBeInTheDocument();
  });

  it('defaults to the connection records view with local records (including SSH badge) and toggles inline to the create form via the top-right button', async () => {
    const user = userEvent.setup();
    mocks.status.mockResolvedValue({
      profiles: [
        {
          id: 'local-ssh-1',
          name: 'GPU-Box',
          origin: 'http://127.0.0.1:41234',
          connected: false,
          has_credential: true,
          needs_token: false,
          provision_kind: 'ssh',
          provision: { host: '10.0.0.8', port: 22, user: 'dev' },
        },
        {
          id: 'local-revoked',
          name: 'Office-Server',
          origin: 'http://192.168.1.44:17891',
          connected: false,
          has_credential: false,
          needs_token: true,
        },
      ],
    });

    renderHostSelector();
    await user.click(screen.getByTestId('toolbar-host-selector'));
    await user.click(await screen.findByTestId('host-selector-connect-host'));

    const dialog = await screen.findByTestId('connect-host-dialog');
    expect(
      await within(dialog).findByTestId('connect-host-records-view')
    ).toBeVisible();
    expect(
      within(dialog).getByTestId('connect-host-account-signed-out')
    ).toBeVisible();
    expect(
      within(dialog).getByTestId('connect-host-local-section')
    ).toBeVisible();
    expect(
      within(dialog).getByTestId('connect-host-local-ssh-badge-local-ssh-1')
    ).toHaveTextContent('SSH');
    expect(
      within(dialog).queryByTestId('connect-host-create-form')
    ).not.toBeInTheDocument();

    // Clicking the top-right "New Connection" button swaps inline to the create form
    await user.click(within(dialog).getByTestId('connect-host-new-button'));
    expect(
      await within(dialog).findByTestId('connect-host-create-form')
    ).toBeVisible();
    expect(
      within(dialog).getByTestId('connect-host-back-button')
    ).toBeVisible();

    // Going back restores the records list
    await user.click(within(dialog).getByTestId('connect-host-back-button'));
    expect(
      await within(dialog).findByTestId('connect-host-records-view')
    ).toBeVisible();

    // Clicking reconnect on a needs_token local record switches inline with address prefilled
    await user.click(
      within(dialog).getByTestId('connect-host-local-connect-local-revoked')
    );
    expect(
      await within(dialog).findByTestId('connect-host-create-form')
    ).toBeVisible();
    const inputs = within(dialog).getAllByRole('textbox');
    expect((inputs[0] as HTMLInputElement).value).toBe(
      'http://192.168.1.44:17891'
    );
  });

  it('lists online account hosts with route badges in ConnectHostDialog and connects via one-click grant without any cloud relay toggle', async () => {
    const user = userEvent.setup();
    const { ACCOUNT_TOKEN_STORAGE_KEY } = await import(
      '@/features/model-router'
    );
    window.localStorage.setItem(ACCOUNT_TOKEN_STORAGE_KEY, 'tok_dialog_hosts');

    const fetchSpy = vi
      .spyOn(globalThis, 'fetch')
      .mockImplementation(async (input: RequestInfo | URL) => {
        const url = String(input);
        if (
          url.includes('/api/account/hosts/remote-workstation/access-grant')
        ) {
          return new Response(
            JSON.stringify({
              grantToken: 'grant.payload.sig',
              expiresAt: 1999999999,
              kid: 'k1',
              hostId: 'remote-workstation',
            }),
            { status: 200, headers: { 'Content-Type': 'application/json' } }
          );
        }
        if (url.includes('/api/account/hosts')) {
          return new Response(
            JSON.stringify({
              hosts: [
                {
                  hostId: 'local-self',
                  hostName: 'This Machine',
                  online: true,
                  endpoints: [
                    {
                      origin: 'https://relay.dimo-ai.com/t/local-self',
                      kind: 'official_relay',
                    },
                  ],
                },
                {
                  hostId: 'remote-workstation',
                  hostName: 'Studio Workstation',
                  hostIdentityPubkey: 'ed25519-pub-123',
                  online: true,
                  endpoints: [
                    { origin: 'http://192.168.1.42:17891', kind: 'lan' },
                    {
                      origin: 'https://relay.dimo-ai.com/t/remote-workstation',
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
      mocks.status.mockResolvedValue({
        profiles: [],
        local_host_id: 'local-self',
      });
      mocks.identity.mockResolvedValue({
        publicKeyEd25519: 'PUBKEY_B64',
      });
      mocks.connectWithGrant.mockResolvedValue({
        profile: {
          id: 'p-remote-ws',
          origin: 'https://relay.dimo-ai.com/t/remote-workstation',
          host_id: 'remote-workstation',
          name: 'Studio Workstation',
          connected: true,
          has_credential: true,
          needs_token: false,
        },
        stopped_host: false,
      });

      renderHostSelector();
      await user.click(screen.getByTestId('toolbar-host-selector'));
      await user.click(await screen.findByTestId('host-selector-connect-host'));

      const dialog = await screen.findByTestId('connect-host-dialog');
      expect(
        within(dialog).queryByTestId('connect-host-cloud-relay-row')
      ).not.toBeInTheDocument();

      const item = await within(dialog).findByTestId(
        'connect-host-account-item-remote-workstation'
      );
      expect(item).toBeVisible();
      expect(
        within(dialog).queryByTestId('connect-host-account-item-local-self')
      ).not.toBeInTheDocument();
      expect(
        within(item).getByTestId(
          'connect-host-route-badge-remote-workstation-lan'
        )
      ).toBeVisible();
      expect(
        within(item).getByTestId(
          'connect-host-route-badge-remote-workstation-relay'
        )
      ).toBeVisible();

      await user.click(
        within(item).getByTestId(
          'connect-host-account-connect-remote-workstation'
        )
      );

      await waitFor(() => {
        expect(mocks.connectWithGrant).toHaveBeenCalledWith({
          hostId: 'remote-workstation',
          hostIdentityPubkey: 'ed25519-pub-123',
          name: 'Studio Workstation',
          endpoints: [
            { origin: 'http://192.168.1.42:17891', kind: 'lan' },
            {
              origin: 'https://relay.dimo-ai.com/t/remote-workstation',
              kind: 'official_relay',
            },
          ],
          grantToken: 'grant.payload.sig',
        });
      });
    } finally {
      fetchSpy.mockRestore();
      window.localStorage.removeItem(ACCOUNT_TOKEN_STORAGE_KEY);
    }
  });

  it('shows loading, error + retry, and transitions directly to the create form when no records exist', async () => {
    const user = userEvent.setup();
    const { ACCOUNT_TOKEN_STORAGE_KEY } = await import(
      '@/features/model-router'
    );
    window.localStorage.setItem(ACCOUNT_TOKEN_STORAGE_KEY, 'tok_dialog_states');

    let hostsCallCount = 0;
    const deferred: { resolve: ((resp: Response) => void) | null } = {
      resolve: null,
    };
    const fetchSpy = vi
      .spyOn(globalThis, 'fetch')
      .mockImplementation(async (input: RequestInfo | URL) => {
        const url = String(input);
        if (url.includes('/api/account/hosts')) {
          hostsCallCount += 1;
          if (hostsCallCount === 1) {
            // Dropdown initial load
            return new Response(JSON.stringify({ hosts: [] }), {
              status: 200,
              headers: { 'Content-Type': 'application/json' },
            });
          }
          if (hostsCallCount === 2) {
            // Dialog initial load: stay pending to verify loading state, then fail
            return new Promise<Response>((resolve) => {
              deferred.resolve = resolve;
            });
          }
          // Dialog retry: succeed with empty list
          return new Response(JSON.stringify({ hosts: [] }), {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          });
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
      renderHostSelector();
      await user.click(screen.getByTestId('toolbar-host-selector'));
      await user.click(await screen.findByTestId('host-selector-connect-host'));

      const dialog = await screen.findByTestId('connect-host-dialog');
      expect(
        await within(dialog).findByTestId('connect-host-account-loading')
      ).toBeVisible();

      deferred.resolve?.(
        new Response(JSON.stringify({ error: 'server_down' }), {
          status: 500,
          headers: { 'Content-Type': 'application/json' },
        })
      );

      expect(
        await within(dialog).findByTestId('connect-host-account-error')
      ).toBeVisible();

      await user.click(
        within(dialog).getByTestId('connect-host-account-retry')
      );

      expect(
        await within(dialog).findByTestId('connect-host-create-form')
      ).toBeVisible();
    } finally {
      fetchSpy.mockRestore();
      window.localStorage.removeItem(ACCOUNT_TOKEN_STORAGE_KEY);
    }
  });

  it('shows explicit error + retry in HostSelector dropdown when Account Hosts fetch fails and displays read-only route badge for connected remote Host', async () => {
    const user = userEvent.setup();
    const { ACCOUNT_TOKEN_STORAGE_KEY } = await import(
      '@/features/model-router'
    );
    window.localStorage.setItem(ACCOUNT_TOKEN_STORAGE_KEY, 'tok_dropdown_err');

    let hostsCallCount = 0;
    const fetchSpy = vi
      .spyOn(globalThis, 'fetch')
      .mockImplementation(async (input: RequestInfo | URL) => {
        const url = String(input);
        if (url.includes('/api/account/hosts')) {
          hostsCallCount += 1;
          if (hostsCallCount === 1) {
            return new Response(JSON.stringify({ error: 'temporary_error' }), {
              status: 500,
              headers: { 'Content-Type': 'application/json' },
            });
          }
          return new Response(
            JSON.stringify({
              hosts: [
                {
                  hostId: 'recovered-host',
                  hostName: 'Recovered Box',
                  online: true,
                  endpoints: [
                    {
                      origin: 'https://box.example.com',
                      kind: 'custom_public',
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
      mocks.status.mockResolvedValue({
        profiles: [
          {
            id: 'p-relay',
            name: 'Cloud GPU',
            origin: 'https://relay.dimo-ai.com/t/gpu-1',
            host_id: 'gpu-1',
            connected: true,
            has_credential: true,
            needs_token: false,
          },
        ],
      });

      renderHostSelector();

      const activeRouteBadge = await screen.findByTestId(
        'host-selector-active-route-badge'
      );
      expect(activeRouteBadge).toBeVisible();
      expect(activeRouteBadge.textContent).toBe('云中继');

      await user.click(screen.getByTestId('toolbar-host-selector'));

      const profileRouteBadge = await screen.findByTestId(
        'host-selector-profile-route-p-relay'
      );
      expect(profileRouteBadge.textContent).toBe('云中继');

      expect(
        await screen.findByTestId('host-selector-account-error')
      ).toBeVisible();

      await user.click(screen.getByTestId('host-selector-account-retry'));
      expect(
        await screen.findByTestId('host-selector-account-recovered-host')
      ).toBeVisible();
    } finally {
      fetchSpy.mockRestore();
      window.localStorage.removeItem(ACCOUNT_TOKEN_STORAGE_KEY);
    }
  });
});
