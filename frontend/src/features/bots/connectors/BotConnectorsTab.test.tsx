import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { HotkeysProvider } from 'react-hotkeys-hook';
import type {
  BotConnectorBindingRecord,
  ConnectorAccountRecord,
} from 'shared/types';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import i18n from '@/i18n';
import {
  BackendTransportProvider,
  type BackendTransport,
} from '@/lib/transport';

const mcpMarketMocks = vi.hoisted(() => ({
  search: vi.fn(async () => []),
  detail: vi.fn(async () => null),
  scanLocal: vi.fn(async () => []),
  install: vi.fn(async () => []),
  upsertLocal: vi.fn(async () => []),
  uninstall: vi.fn(async () => []),
}));

vi.mock('@/lib/api', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/api')>();
  return {
    ...actual,
    mcpMarketApi: mcpMarketMocks,
  };
});

import { emptyChannelDraft } from '@/components/channels/chatChannelModel';

import {
  buildBotImChannelBindingConfig,
  buildImChannelPolicyUpsertPayload,
  buildMcpPolicyUpsertPayload,
  prepareBotMcpBindingPayload,
} from './botConnectorAdapters';
import { BotConnectorsTab } from './BotConnectorsTab';

function createMockTransport(
  initialAccounts: ConnectorAccountRecord[],
  initialBindings: BotConnectorBindingRecord[]
) {
  let accounts = [...initialAccounts];
  let bindings = [...initialBindings];

  const call = vi.fn(
    async (command: string, args: Record<string, unknown> = {}) => {
      switch (command) {
        case 'bot_v2.connector_accounts_list':
          return accounts;
        case 'bot_v2.connector_account_save': {
          const saved: ConnectorAccountRecord = {
            id: (args.id as string | null) ?? `acc-${accounts.length + 1}`,
            provider: String(args.provider),
            label: String(args.label),
            vaultKey: `vault/${String(args.provider)}/${accounts.length + 1}`,
            authKind: args.authKind as ConnectorAccountRecord['authKind'],
            status:
              (args.status as ConnectorAccountRecord['status']) ?? 'active',
            createdAt: '2026-11-30T00:00:00Z',
            updatedAt: '2026-11-30T00:00:00Z',
          };
          accounts = [...accounts.filter((a) => a.id !== saved.id), saved];
          return saved;
        }
        case 'bot_v2.connector_bindings_list':
          return bindings;
        case 'bot_v2.connector_binding_upsert': {
          const upserted: BotConnectorBindingRecord = {
            id: `bind-${String(args.bindingId)}`,
            ownerKind: args.ownerKind as BotConnectorBindingRecord['ownerKind'],
            ownerId: String(args.ownerId),
            bindingId: String(args.bindingId),
            connectorKind:
              args.connectorKind as BotConnectorBindingRecord['connectorKind'],
            accountId: (args.accountId as string | null) ?? null,
            configJson:
              (args.configJson as BotConnectorBindingRecord['configJson']) ??
              {},
            allowedTools: (args.allowedTools as string[]) ?? [],
            inheritableByWorkers: Boolean(args.inheritableByWorkers),
            whoCanAsk:
              (args.whoCanAsk as BotConnectorBindingRecord['whoCanAsk']) ??
              null,
            enabled: Boolean(args.enabled),
            createdAt: '2026-11-30T00:00:00Z',
            updatedAt: '2026-11-30T00:00:00Z',
          };
          bindings = [
            ...bindings.filter((b) => b.bindingId !== upserted.bindingId),
            upserted,
          ];
          return upserted;
        }
        case 'bot_v2.connector_binding_delete': {
          bindings = bindings.filter((b) => b.bindingId !== args.bindingId);
          return true;
        }
        default:
          throw new Error(`Unexpected command: ${command}`);
      }
    }
  );

  const transport: BackendTransport = {
    environment: 'desktop',
    call,
  };

  return { transport, call };
}

function renderWithProviders(
  ui: React.ReactNode,
  transport: BackendTransport
) {
  const queryClient = new QueryClient({
    defaultOptions: {
      queries: { retry: false },
      mutations: { retry: false },
    },
  });
  return render(
    <HotkeysProvider initiallyActiveScopes={['dialog', 'kanban', 'projects']}>
      <BackendTransportProvider transport={transport}>
        <QueryClientProvider client={queryClient}>{ui}</QueryClientProvider>
      </BackendTransportProvider>
    </HotkeysProvider>
  );
}

describe('BotConnectorsTab', () => {
  const seedBindings: BotConnectorBindingRecord[] = [
    {
      id: 'bind-gh',
      ownerKind: 'bot',
      ownerId: 'bot-release',
      bindingId: 'github-mcp',
      connectorKind: 'mcp_server',
      accountId: 'acc-gh-vault',
      configJson: {
        transport: 'http',
        endpoint: 'https://mcp.github.local',
      },
      allowedTools: ['issues_list'],
      inheritableByWorkers: false,
      whoCanAsk: null,
      enabled: true,
      createdAt: '2026-11-30T00:00:00Z',
      updatedAt: '2026-11-30T00:00:00Z',
    },
  ];

  const seedImBinding: BotConnectorBindingRecord = {
    id: 'bind-tg',
    ownerKind: 'bot',
    ownerId: 'bot-release',
    bindingId: 'telegram-ops',
    connectorKind: 'im_channel',
    accountId: 'acc-tg-vault',
    configJson: {
      name: 'Ops Telegram',
      kind: 'telegram',
      platform: 'telegram',
      chat_id: '-100555',
      ownerIds: ['U_OWNER_1'],
    },
    allowedTools: [],
    inheritableByWorkers: false,
    whoCanAsk: {
      policy: 'owner_only',
      allowlist: [],
    },
    enabled: true,
    createdAt: '2026-11-30T00:00:00Z',
    updatedAt: '2026-11-30T00:00:00Z',
  };

  beforeEach(() => {
    vi.clearAllMocks();
  });

  it('hides connectors title, account pool, unified add button, and webhooks section', async () => {
    await i18n.changeLanguage('en');
    const { transport } = createMockTransport([], seedBindings);

    renderWithProviders(
      <BotConnectorsTab botId="bot-release" botName="Release Bot" />,
      transport
    );

    expect(await screen.findByText('github-mcp')).toBeInTheDocument();
    expect(
      screen.queryByRole('heading', { name: /release bot · connectors/i })
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole('button', { name: /accounts/i })
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole('button', { name: /add connector/i })
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole('region', { name: /webhooks/i })
    ).not.toBeInTheDocument();
  });

  it('configures a per-Bot messaging channel via the dedicated ChatChannelFormDialog', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const { transport, call } = createMockTransport([], seedBindings);

    renderWithProviders(
      <BotConnectorsTab botId="bot-release" botName="Release Bot" />,
      transport
    );

    const channelsSection = await screen.findByTestId(
      'bot-connectors-channels-section'
    );
    await user.click(
      within(channelsSection).getByRole('button', { name: /new channel/i })
    );

    const dialog = await screen.findByRole('dialog');
    await user.type(
      within(dialog).getByLabelText(/name/i),
      'Release Ops Telegram'
    );
    await user.type(within(dialog).getByLabelText('Chat ID'), '-100123456');
    await user.type(within(dialog).getByLabelText('Bot Token'), '123:secret');
    await user.type(
      within(dialog).getByLabelText(/authorized senders/i),
      '42001\n42002'
    );

    await user.click(
      within(dialog).getByRole('button', { name: /^(new|create)$/i })
    );

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.connector_account_save',
        expect.objectContaining({
          provider: 'telegram',
          authKind: 'bot_token',
          secretPayload: { token: '123:secret' },
        })
      );
      expect(call).toHaveBeenCalledWith(
        'bot_v2.connector_binding_upsert',
        expect.objectContaining({
          ownerKind: 'bot',
          ownerId: 'bot-release',
          connectorKind: 'im_channel',
          accountId: 'acc-1',
          enabled: true,
          configJson: expect.objectContaining({
            name: 'Release Ops Telegram',
            kind: 'telegram',
            platform: 'telegram',
            chat_id: '-100123456',
            authorized_senders: ['42001', '42002'],
          }),
          whoCanAsk: {
            policy: 'allowlist',
            allowlist: ['42001', '42002'],
          },
        })
      );
    });

    // Secret must never leak into configJson.
    const upsertCall = call.mock.calls.find(
      ([cmd]) => cmd === 'bot_v2.connector_binding_upsert'
    );
    expect(JSON.stringify(upsertCall?.[1])).not.toContain('123:secret');

    expect(await screen.findByText('Release Ops Telegram')).toBeInTheDocument();
  });

  it('installs a Bot-scoped MCP server via ConnectorMarketplace without touching global agent MCP APIs', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const { transport, call } = createMockTransport([], []);

    renderWithProviders(
      <BotConnectorsTab botId="bot-release" botName="Release Bot" />,
      transport
    );

    const mcpSection = await screen.findByTestId('bot-connectors-mcp-section');
    const connectButton = await within(mcpSection).findByRole('button', {
      name: /connect github/i,
    });
    await user.click(connectButton);

    const dialog = await screen.findByRole('dialog');
    // Bot-scoped marketplace hides global/agent target selector.
    expect(
      within(dialog).queryByText(/apply to all agents|install to/i)
    ).not.toBeInTheDocument();
    expect(
      within(dialog).getByText(/applies only to this bot/i)
    ).toBeInTheDocument();

    await user.click(within(dialog).getByRole('button', { name: /^connect$/i }));

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.connector_binding_upsert',
        expect.objectContaining({
          ownerKind: 'bot',
          ownerId: 'bot-release',
          bindingId: 'github',
          connectorKind: 'mcp_server',
          enabled: true,
          configJson: expect.objectContaining({
            transport: 'stdio',
            command: 'npx',
            args: ['-y', '@modelcontextprotocol/server-github'],
          }),
        })
      );
    });
    expect(mcpMarketMocks.install).not.toHaveBeenCalled();
    expect(mcpMarketMocks.upsertLocal).not.toHaveBeenCalled();

    // Policy panel immediately opens for the newly bound MCP server.
    expect(
      await screen.findByTestId('mcp-policy-panel-github')
    ).toBeInTheDocument();
  });

  it('applies selected default worker inheritance on new marketplace MCP installs and stores stdio secrets under env.<KEY>', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const { transport, call } = createMockTransport([], []);

    renderWithProviders(
      <BotConnectorsTab botId="bot-release" botName="Release Bot" />,
      transport
    );

    const mcpSection = await screen.findByTestId('bot-connectors-mcp-section');
    await user.click(
      within(mcpSection).getByLabelText(/share new with workers/i)
    );

    const connectButton = await within(mcpSection).findByRole('button', {
      name: /connect github/i,
    });
    await user.click(connectButton);

    const dialog = await screen.findByRole('dialog');
    const tokenInput = within(dialog).getByPlaceholderText(/ghp_/i);
    await user.type(tokenInput, 'ghp_stdio_secret_value');
    await user.click(within(dialog).getByRole('button', { name: /^connect$/i }));

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.connector_account_save',
        expect.objectContaining({
          provider: 'mcp:github',
          authKind: 'api_key',
          secretPayload: {
            'env.GITHUB_PERSONAL_ACCESS_TOKEN': 'ghp_stdio_secret_value',
          },
        })
      );
      expect(call).toHaveBeenCalledWith(
        'bot_v2.connector_binding_upsert',
        expect.objectContaining({
          bindingId: 'github',
          connectorKind: 'mcp_server',
          accountId: 'acc-1',
          inheritableByWorkers: true,
          allowedTools: [],
          configJson: expect.objectContaining({
            transport: 'stdio',
            command: 'npx',
            args: ['-y', '@modelcontextprotocol/server-github'],
          }),
        })
      );
    });

    const upsertCall = call.mock.calls.find(
      ([cmd]) => cmd === 'bot_v2.connector_binding_upsert'
    );
    expect(JSON.stringify(upsertCall?.[1])).not.toContain(
      'ghp_stdio_secret_value'
    );
  });

  it('toggles inheritableByWorkers and edits allowedTools on bound MCP servers while preserving all other fields', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const { transport, call } = createMockTransport([], seedBindings);

    renderWithProviders(
      <BotConnectorsTab botId="bot-release" botName="Release Bot" />,
      transport
    );

    expect(await screen.findByText('github-mcp')).toBeInTheDocument();

    // Open MCP policy panel.
    await user.click(
      screen.getByRole('button', { name: /configure policy for github-mcp/i })
    );
    const panel = await screen.findByTestId('mcp-policy-panel-github-mcp');

    // 1. Toggle inheritableByWorkers -> true.
    await user.click(
      within(panel).getByLabelText(/allow workers to inherit/i)
    );
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.connector_binding_upsert', {
        ownerKind: 'bot',
        ownerId: 'bot-release',
        bindingId: 'github-mcp',
        connectorKind: 'mcp_server',
        accountId: 'acc-gh-vault',
        configJson: {
          transport: 'http',
          endpoint: 'https://mcp.github.local',
        },
        allowedTools: ['issues_list'],
        inheritableByWorkers: true,
        whoCanAsk: null,
        enabled: true,
      });
    });

    // 2. Add comma-separated allowed tools.
    const toolInput = within(panel).getByLabelText(
      /add allowed tool names for github-mcp/i
    );
    await user.type(toolInput, 'pull_request_read, issues_create');
    await user.click(within(panel).getByRole('button', { name: /^add$/i }));

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.connector_binding_upsert', {
        ownerKind: 'bot',
        ownerId: 'bot-release',
        bindingId: 'github-mcp',
        connectorKind: 'mcp_server',
        accountId: 'acc-gh-vault',
        configJson: {
          transport: 'http',
          endpoint: 'https://mcp.github.local',
        },
        allowedTools: ['issues_list', 'pull_request_read', 'issues_create'],
        inheritableByWorkers: true,
        whoCanAsk: null,
        enabled: true,
      });
    });

    // 3. Remove an individual tool chip.
    await user.click(
      within(panel).getByRole('button', { name: /remove tool issues_list/i })
    );
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.connector_binding_upsert', {
        ownerKind: 'bot',
        ownerId: 'bot-release',
        bindingId: 'github-mcp',
        connectorKind: 'mcp_server',
        accountId: 'acc-gh-vault',
        configJson: {
          transport: 'http',
          endpoint: 'https://mcp.github.local',
        },
        allowedTools: ['pull_request_read', 'issues_create'],
        inheritableByWorkers: true,
        whoCanAsk: null,
        enabled: true,
      });
    });

    // 4. Clear all allowed tools ("Allow all" -> empty array).
    await user.click(within(panel).getByRole('button', { name: /allow all/i }));
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.connector_binding_upsert', {
        ownerKind: 'bot',
        ownerId: 'bot-release',
        bindingId: 'github-mcp',
        connectorKind: 'mcp_server',
        accountId: 'acc-gh-vault',
        configJson: {
          transport: 'http',
          endpoint: 'https://mcp.github.local',
        },
        allowedTools: [],
        inheritableByWorkers: true,
        whoCanAsk: null,
        enabled: true,
      });
    });
  });

  it('switches IM whoCanAsk.policy across all 4 modes and persists ownerIds and allowlist cleanly', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const { transport, call } = createMockTransport([], [seedImBinding]);

    renderWithProviders(
      <BotConnectorsTab botId="bot-release" botName="Release Bot" />,
      transport
    );

    expect(await screen.findByText('Ops Telegram')).toBeInTheDocument();

    const openPolicyPanel = async () => {
      await user.click(
        screen.getByRole('button', {
          name: /configure access policy for ops telegram/i,
        })
      );
      return screen.findByTestId('im-policy-panel-telegram-ops');
    };

    // 1. owner_only: verify all 4 modes exist, update ownerIds, save.
    let panel = await openPolicyPanel();
    const radios = within(panel).getAllByRole('radio');
    expect(radios).toHaveLength(4);
    expect(
      within(panel).getByRole('radio', { name: /only me/i })
    ).toHaveAttribute('aria-checked', 'true');
    expect(
      within(panel).queryByLabelText(/allowed sender ids/i)
    ).not.toBeInTheDocument();

    const ownerInput = within(panel).getByLabelText(/owner sender ids/i);
    expect(ownerInput).toHaveValue('U_OWNER_1');
    await user.clear(ownerInput);
    await user.type(ownerInput, 'U_OWNER_1, U_OWNER_2');
    await user.click(
      within(panel).getByRole('button', { name: /save policy/i })
    );

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.connector_binding_upsert', {
        ownerKind: 'bot',
        ownerId: 'bot-release',
        bindingId: 'telegram-ops',
        connectorKind: 'im_channel',
        accountId: 'acc-tg-vault',
        configJson: {
          name: 'Ops Telegram',
          kind: 'telegram',
          platform: 'telegram',
          chat_id: '-100555',
          ownerIds: ['U_OWNER_1', 'U_OWNER_2'],
        },
        allowedTools: [],
        inheritableByWorkers: false,
        whoCanAsk: {
          policy: 'owner_only',
          allowlist: [],
        },
        enabled: true,
      });
    });

    // 2. allowlist: switch mode, enter allowlist IDs, save.
    panel = await openPolicyPanel();
    await user.click(
      within(panel).getByRole('radio', { name: /^allowed senders$/i })
    );
    const allowlistInput = within(panel).getByLabelText(/allowed sender ids/i);
    await user.type(allowlistInput, 'U_FRIEND_1\nU_FRIEND_2');
    await user.click(
      within(panel).getByRole('button', { name: /save policy/i })
    );

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.connector_binding_upsert',
        expect.objectContaining({
          bindingId: 'telegram-ops',
          accountId: 'acc-tg-vault',
          configJson: expect.objectContaining({
            chat_id: '-100555',
            ownerIds: ['U_OWNER_1', 'U_OWNER_2'],
          }),
          whoCanAsk: {
            policy: 'allowlist',
            allowlist: ['U_FRIEND_1', 'U_FRIEND_2'],
          },
        })
      );
    });

    // 3. allowlist_with_approval: switch mode, update allowlist, save.
    panel = await openPolicyPanel();
    await user.click(
      within(panel).getByRole('radio', {
        name: /allowed senders \+ approval/i,
      })
    );
    const approvalAllowlistInput =
      within(panel).getByLabelText(/allowed sender ids/i);
    await user.clear(approvalAllowlistInput);
    await user.type(approvalAllowlistInput, 'U_TRUSTED');
    await user.click(
      within(panel).getByRole('button', { name: /save policy/i })
    );

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.connector_binding_upsert',
        expect.objectContaining({
          bindingId: 'telegram-ops',
          whoCanAsk: {
            policy: 'allowlist_with_approval',
            allowlist: ['U_TRUSTED'],
          },
        })
      );
    });

    // 4. open: switch mode, verify allowlist input hidden, save.
    panel = await openPolicyPanel();
    await user.click(
      within(panel).getByRole('radio', { name: /anyone in channel/i })
    );
    expect(
      within(panel).queryByLabelText(/allowed sender ids/i)
    ).not.toBeInTheDocument();
    await user.click(
      within(panel).getByRole('button', { name: /save policy/i })
    );

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.connector_binding_upsert',
        expect.objectContaining({
          bindingId: 'telegram-ops',
          accountId: 'acc-tg-vault',
          configJson: expect.objectContaining({
            chat_id: '-100555',
            ownerIds: ['U_OWNER_1', 'U_OWNER_2'],
          }),
          whoCanAsk: {
            policy: 'open',
            allowlist: [],
          },
        })
      );
    });
  });

  it('confirms and deletes a bound connector strictly for the current Bot', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const { transport, call } = createMockTransport([], seedBindings);

    renderWithProviders(<BotConnectorsTab botId="bot-release" />, transport);

    expect(await screen.findByText('github-mcp')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Remove github-mcp' }));

    const confirmDialog = await screen.findByRole('dialog');
    await user.click(
      within(confirmDialog).getByRole('button', { name: /remove connector/i })
    );

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.connector_binding_delete', {
        ownerKind: 'bot',
        ownerId: 'bot-release',
        bindingId: 'github-mcp',
      });
    });
  });

  it('hydrates authorized_senders from binding.whoCanAsk.allowlist in edit dialog and preserves policy across edits', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const allowlistImBinding: BotConnectorBindingRecord = {
      ...seedImBinding,
      bindingId: 'telegram-allowlist',
      configJson: {
        name: 'Allowlist Telegram',
        kind: 'telegram',
        platform: 'telegram',
        chat_id: '-100777',
        ownerIds: ['U_OWNER_1'],
      },
      whoCanAsk: {
        policy: 'allowlist',
        allowlist: ['U_ALICE', 'U_BOB'],
      },
    };
    const openImBinding: BotConnectorBindingRecord = {
      ...seedImBinding,
      id: 'bind-tg-open',
      bindingId: 'telegram-open',
      configJson: {
        name: 'Open Telegram',
        kind: 'telegram',
        platform: 'telegram',
        chat_id: '-100888',
        authorized_senders: ['U_STALE'],
      },
      whoCanAsk: {
        policy: 'open',
        allowlist: [],
      },
    };
    const { transport, call } = createMockTransport(
      [],
      [allowlistImBinding, openImBinding]
    );

    renderWithProviders(
      <BotConnectorsTab botId="bot-release" botName="Release Bot" />,
      transport
    );

    // 1. Open edit dialog for allowlist channel with no configJson.authorized_senders.
    await user.click(await screen.findByText('Allowlist Telegram'));
    let dialog = await screen.findByRole('dialog');
    const sendersField = within(dialog).getByLabelText(/authorized senders/i);
    expect(sendersField).toHaveValue('U_ALICE\nU_BOB');

    await user.click(within(dialog).getByRole('button', { name: /save/i }));

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.connector_binding_upsert',
        expect.objectContaining({
          bindingId: 'telegram-allowlist',
          configJson: expect.objectContaining({
            authorized_senders: ['U_ALICE', 'U_BOB'],
            ownerIds: ['U_OWNER_1'],
          }),
          whoCanAsk: {
            policy: 'allowlist',
            allowlist: ['U_ALICE', 'U_BOB'],
          },
        })
      );
    });

    // 2. Open edit dialog for open channel and save: must preserve policy='open'.
    await user.click(await screen.findByText('Open Telegram'));
    dialog = await screen.findByRole('dialog');
    expect(within(dialog).getByLabelText(/authorized senders/i)).toHaveValue(
      ''
    );

    await user.click(within(dialog).getByRole('button', { name: /save/i }));

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.connector_binding_upsert',
        expect.objectContaining({
          bindingId: 'telegram-open',
          whoCanAsk: {
            policy: 'open',
            allowlist: [],
          },
        })
      );
    });
  });

  it('wires Weixin iLink QR login dialog via real transport commands and hides unsupported Test Send button', async () => {
    await i18n.changeLanguage('en');
    const weixinBinding: BotConnectorBindingRecord = {
      id: 'bind-wx',
      ownerKind: 'bot',
      ownerId: 'bot-release',
      bindingId: 'weixin-personal',
      connectorKind: 'im_channel',
      accountId: null,
      configJson: {
        name: 'Personal WeChat',
        kind: 'weixin',
        platform: 'weixin',
        mode: 'ilink',
      },
      allowedTools: [],
      inheritableByWorkers: false,
      whoCanAsk: {
        policy: 'owner_only',
        allowlist: [],
      },
      enabled: true,
      createdAt: '2026-11-30T00:00:00Z',
      updatedAt: '2026-11-30T00:00:00Z',
    };

    const base = createMockTransport([], [weixinBinding]);
    const call = vi.fn(
      async (command: string, args: Record<string, unknown> = {}) => {
        if (command === 'weixin_get_qrcode') {
          return {
            qrcode_id: 'qr-bot-1',
            qrcode_url: 'https://ilinkai.weixin.qq.com/qr/1',
            qrcode_img_content: 'data:image/png;base64,AAAA',
          };
        }
        if (command === 'weixin_check_qrcode') {
          return {
            status: 'confirmed',
            bot_token: 'wx-token-from-qr',
          };
        }
        return base.call(command, args);
      }
    );
    const transport: BackendTransport = {
      environment: 'desktop',
      call: call as BackendTransport['call'],
    };

    const user = userEvent.setup();
    renderWithProviders(
      <BotConnectorsTab botId="bot-release" botName="Release Bot" />,
      transport
    );

    await user.click(await screen.findByText('Personal WeChat'));
    const channelDialog = await screen.findByRole('dialog');

    // Test Send is unsupported for Bot V2 bindings and must remain hidden
    expect(
      within(channelDialog).queryByRole('button', { name: /test/i })
    ).not.toBeInTheDocument();

    const scanBtn = within(channelDialog).getByRole('button', {
      name: /scan wechat qr/i,
    });
    await user.click(scanBtn);

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('weixin_get_qrcode', {});
    });

    const qrDialog = await screen.findByTestId('bot-weixin-qr-dialog');
    expect(
      within(qrDialog).getByText('Link WeChat iLink')
    ).toBeInTheDocument();
    await waitFor(() => {
      expect(qrDialog.querySelector('img')).toHaveAttribute(
        'src',
        'data:image/png;base64,AAAA'
      );
    });

    // Polling interval checks QR status with Bot V2 channel_id and closes on confirmed
    await waitFor(
      () => {
        expect(call).toHaveBeenCalledWith('weixin_check_qrcode', {
          request: {
            channel_id: 'bot-im:bot-release:weixin-personal',
            qrcode: 'qr-bot-1',
          },
        });
      },
      { timeout: 4000 }
    );

    await waitFor(() => {
      expect(
        screen.queryByTestId('bot-weixin-qr-dialog')
      ).not.toBeInTheDocument();
    });
    expect(
      within(channelDialog).getByRole('button', { name: /^remove$/i })
    ).toBeInTheDocument();
  });
});

describe('botConnectorAdapters', () => {
  it('maps stdio MCP metadata and stores secret env vars under env.<KEY> without leaking into configJson', () => {
    const prepared = prepareBotMcpBindingPayload({
      serverId: 'brave-search',
      spec: {
        command: '  uvx  ',
        args: ['brave-mcp', '--strict'],
        cwd: '  /srv/mcp/brave  ',
        env: {
          BRAVE_CUSTOM_CRED: 'brv_secret_123',
          GITHUB_TOKEN: 'ghp_secret_456',
          NODE_ENV: 'production',
        },
      },
      entry: {
        id: 'brave-search',
        providerId: 'official_registry',
        serverId: 'brave-search',
        name: 'Brave Search',
        description: 'Web search',
        category: 'developer_tools',
        kind: 'mcp',
        requiresApiKey: {
          key: 'BRAVE_KEY',
          label: 'Brave Key',
          envKey: 'BRAVE_CUSTOM_CRED',
        },
      },
      option: {
        id: 'uvx',
        protocol: 'stdio',
        label: 'uvx',
        description: null,
        spec: {},
        parameters: [
          {
            key: 'EXTRA_SECRET',
            label: 'Extra Secret',
            description: null,
            required: false,
            secret: true,
            kind: 'string',
            default_value: null,
            placeholder: null,
            enum_values: [],
            location: 'env',
          },
          {
            key: 'env.LOG_LEVEL',
            label: 'Log Level',
            description: null,
            required: false,
            secret: false,
            kind: 'string',
            default_value: null,
            placeholder: null,
            enum_values: [],
            location: 'env',
          },
        ],
      },
      parameterValues: {
        BRAVE_KEY: 'brv_secret_123',
        EXTRA_SECRET: 'extra_shh',
        'env.LOG_LEVEL': 'info',
      },
    });

    expect(prepared.bindingId).toBe('brave-search');
    expect(prepared.configJson).toEqual({
      transport: 'stdio',
      type: 'stdio',
      command: 'uvx',
      args: ['brave-mcp', '--strict'],
      cwd: '/srv/mcp/brave',
      env: {
        NODE_ENV: 'production',
        LOG_LEVEL: 'info',
      },
      displayName: 'Brave Search',
      marketplaceServerId: 'brave-search',
      marketplaceProviderId: 'official_registry',
      installOptionId: 'uvx',
    });
    expect(prepared.secretPayload).toEqual({
      'env.BRAVE_CUSTOM_CRED': 'brv_secret_123',
      'env.GITHUB_TOKEN': 'ghp_secret_456',
      'env.EXTRA_SECRET': 'extra_shh',
    });
    expect(JSON.stringify(prepared.configJson)).not.toContain('brv_secret_123');
    expect(JSON.stringify(prepared.configJson)).not.toContain('ghp_secret_456');
    expect(JSON.stringify(prepared.configJson)).not.toContain('extra_shh');
  });

  it('maps HTTP MCP secret headers under headers.<HEADER> and preserves static headers', () => {
    const prepared = prepareBotMcpBindingPayload({
      serverId: 'linear-http',
      spec: {
        type: 'http',
        url: 'https://mcp.linear.app/mcp',
        headers: {
          Authorization: 'Bearer lin_secret_1',
          'X-API-Key': 'lin_key_2',
          'X-Workspace': 'engineering',
        },
      },
      entry: {
        id: 'linear-http',
        providerId: 'official_registry',
        serverId: 'linear-http',
        name: 'Linear',
        description: 'Linear MCP',
        category: 'developer_tools',
        kind: 'mcp',
        remote: true,
        requiresApiKey: {
          key: 'LINEAR_KEY',
          label: 'Linear Key',
          headerKey: 'X-Linear-Auth',
        },
      },
      option: {
        id: 'remote-http',
        protocol: 'http',
        label: 'HTTP',
        description: null,
        spec: {},
        parameters: [
          {
            key: 'headers.X-Audit-Token',
            label: 'Audit Token',
            description: null,
            required: false,
            secret: true,
            kind: 'string',
            default_value: null,
            placeholder: null,
            enum_values: [],
            location: 'header',
          },
          {
            key: 'headers.X-Region',
            label: 'Region',
            description: null,
            required: false,
            secret: false,
            kind: 'string',
            default_value: null,
            placeholder: null,
            enum_values: [],
            location: 'header',
          },
        ],
      },
      parameterValues: {
        LINEAR_KEY: 'lin_header_3',
        'headers.X-Audit-Token': 'audit_secret_4',
        'headers.X-Region': 'us-west',
      },
    });

    expect(prepared.configJson).toEqual({
      transport: 'http',
      type: 'http',
      url: 'https://mcp.linear.app/mcp',
      headers: {
        'X-Workspace': 'engineering',
        'X-Region': 'us-west',
      },
      displayName: 'Linear',
      marketplaceServerId: 'linear-http',
      marketplaceProviderId: 'official_registry',
      installOptionId: 'remote-http',
    });
    expect(prepared.secretPayload).toEqual({
      'headers.Authorization': 'Bearer lin_secret_1',
      'headers.X-API-Key': 'lin_key_2',
      'headers.X-Linear-Auth': 'lin_header_3',
      'headers.X-Audit-Token': 'audit_secret_4',
    });
    expect(JSON.stringify(prepared.configJson)).not.toContain('lin_secret_1');
    expect(JSON.stringify(prepared.configJson)).not.toContain('lin_key_2');
    expect(JSON.stringify(prepared.configJson)).not.toContain('lin_header_3');
    expect(JSON.stringify(prepared.configJson)).not.toContain('audit_secret_4');
  });

  it('preserves unrelated binding fields in MCP and IM policy payload builders', () => {
    const mcpBinding: BotConnectorBindingRecord = {
      id: 'b-1',
      ownerKind: 'bot',
      ownerId: 'bot-1',
      bindingId: 'fs',
      connectorKind: 'mcp_server',
      accountId: 'acc-9',
      configJson: { transport: 'stdio', command: 'npx', args: ['-y', 'fs'] },
      allowedTools: ['read_file'],
      inheritableByWorkers: false,
      whoCanAsk: null,
      enabled: true,
      createdAt: '2026-11-30T00:00:00Z',
      updatedAt: '2026-11-30T00:00:00Z',
    };

    expect(
      buildMcpPolicyUpsertPayload(mcpBinding, {
        inheritableByWorkers: true,
        allowedTools: [' read_file ', 'write_file', 'read_file'],
      })
    ).toEqual({
      ownerKind: 'bot',
      ownerId: 'bot-1',
      bindingId: 'fs',
      connectorKind: 'mcp_server',
      accountId: 'acc-9',
      configJson: { transport: 'stdio', command: 'npx', args: ['-y', 'fs'] },
      allowedTools: ['read_file', 'write_file'],
      inheritableByWorkers: true,
      whoCanAsk: null,
      enabled: true,
    });

    const imBinding: BotConnectorBindingRecord = {
      id: 'b-2',
      ownerKind: 'bot',
      ownerId: 'bot-1',
      bindingId: 'feishu-main',
      connectorKind: 'im_channel',
      accountId: 'acc-fs',
      configJson: { name: 'Main', kind: 'feishu', app_id: 'cli_123' },
      allowedTools: [],
      inheritableByWorkers: false,
      whoCanAsk: { policy: 'owner_only', allowlist: [] },
      enabled: true,
      createdAt: '2026-11-30T00:00:00Z',
      updatedAt: '2026-11-30T00:00:00Z',
    };

    expect(
      buildImChannelPolicyUpsertPayload(imBinding, {
        policy: 'allowlist_with_approval',
        ownerIds: ['ou_owner'],
        allowlist: ['ou_a', 'ou_b', 'ou_a'],
      })
    ).toEqual({
      ownerKind: 'bot',
      ownerId: 'bot-1',
      bindingId: 'feishu-main',
      connectorKind: 'im_channel',
      accountId: 'acc-fs',
      configJson: {
        name: 'Main',
        kind: 'feishu',
        app_id: 'cli_123',
        ownerIds: ['ou_owner'],
        authorized_senders: ['ou_a', 'ou_b'],
      },
      allowedTools: [],
      inheritableByWorkers: false,
      whoCanAsk: {
        policy: 'allowlist_with_approval',
        allowlist: ['ou_a', 'ou_b'],
      },
      enabled: true,
    });
  });

  it('deletes all 6 legacy owner keys on IM policy save and cleans authorized_senders outside allowlist modes', () => {
    const legacyImBinding: BotConnectorBindingRecord = {
      id: 'b-legacy',
      ownerKind: 'bot',
      ownerId: 'bot-1',
      bindingId: 'tg-legacy',
      connectorKind: 'im_channel',
      accountId: 'acc-tg',
      configJson: {
        name: 'Legacy TG',
        kind: 'telegram',
        chat_id: '-1001',
        ownerIds: ['o1'],
        owner_ids: ['o2'],
        ownerId: 'o3',
        owner_id: 'o4',
        ownerSenderIds: ['o5'],
        owner_sender_ids: ['o6'],
        authorized_senders: ['stale_user'],
      },
      allowedTools: [],
      inheritableByWorkers: false,
      whoCanAsk: { policy: 'allowlist', allowlist: ['stale_user'] },
      enabled: true,
      createdAt: '2026-11-30T00:00:00Z',
      updatedAt: '2026-11-30T00:00:00Z',
    };

    // 1. Revoking all owners deletes all 6 legacy keys and cleans authorized_senders in owner_only.
    const revoked = buildImChannelPolicyUpsertPayload(legacyImBinding, {
      policy: 'owner_only',
      ownerIds: [],
      allowlist: [],
    });
    expect(revoked.configJson).toEqual({
      name: 'Legacy TG',
      kind: 'telegram',
      chat_id: '-1001',
    });

    // 2. Replacing owners deletes all 5 legacy alias keys and writes only canonical ownerIds.
    const replaced = buildImChannelPolicyUpsertPayload(legacyImBinding, {
      policy: 'allowlist',
      ownerIds: ['canonical_owner'],
      allowlist: ['friend_1'],
    });
    expect(replaced.configJson).toEqual({
      name: 'Legacy TG',
      kind: 'telegram',
      chat_id: '-1001',
      ownerIds: ['canonical_owner'],
      authorized_senders: ['friend_1'],
    });

    // 3. Switching to open cleans authorized_senders and legacy owner keys.
    const opened = buildImChannelPolicyUpsertPayload(legacyImBinding, {
      policy: 'open',
      ownerIds: [],
      allowlist: [],
    });
    expect(opened.configJson).toEqual({
      name: 'Legacy TG',
      kind: 'telegram',
      chat_id: '-1001',
    });
    expect(opened.whoCanAsk).toEqual({ policy: 'open', allowlist: [] });
  });

  it('preserves existing whoCanAsk.policy and allowlist in buildBotImChannelBindingConfig', () => {
    const baseDraft = {
      ...emptyChannelDraft(),
      name: 'Ops TG',
      kind: 'telegram',
      chat_id: '-100999',
    };

    const makeBinding = (
      policy: 'open' | 'owner_only' | 'allowlist' | 'allowlist_with_approval',
      allowlist: string[]
    ): BotConnectorBindingRecord => ({
      id: `b-${policy}`,
      ownerKind: 'bot',
      ownerId: 'bot-1',
      bindingId: `tg-${policy}`,
      connectorKind: 'im_channel',
      accountId: 'acc-tg',
      configJson: { name: 'Ops TG', kind: 'telegram', owner_ids: ['U_OWN'] },
      allowedTools: [],
      inheritableByWorkers: false,
      whoCanAsk: { policy, allowlist },
      enabled: true,
      createdAt: '2026-11-30T00:00:00Z',
      updatedAt: '2026-11-30T00:00:00Z',
    });

    // 1. Existing open policy must NEVER flip to allowlist even if senders are present.
    const openResult = buildBotImChannelBindingConfig(
      { ...baseDraft, authorized_senders: 'U_1\nU_2' },
      makeBinding('open', [])
    );
    expect(openResult.whoCanAsk).toEqual({ policy: 'open', allowlist: [] });
    expect(openResult.configJson.authorized_senders).toBeUndefined();
    expect(openResult.configJson.ownerIds).toEqual(['U_OWN']);

    // 2. Existing owner_only policy must NEVER flip to allowlist even if senders are present.
    const ownerOnlyResult = buildBotImChannelBindingConfig(
      { ...baseDraft, authorized_senders: 'U_1' },
      makeBinding('owner_only', [])
    );
    expect(ownerOnlyResult.whoCanAsk).toEqual({
      policy: 'owner_only',
      allowlist: [],
    });
    expect(ownerOnlyResult.configJson.authorized_senders).toBeUndefined();

    // 3. Existing allowlist must NOT be silently wiped when draft.authorized_senders is empty.
    const allowlistPreserved = buildBotImChannelBindingConfig(
      { ...baseDraft, authorized_senders: '' },
      makeBinding('allowlist', ['U_KEEP_1', 'U_KEEP_2'])
    );
    expect(allowlistPreserved.whoCanAsk).toEqual({
      policy: 'allowlist',
      allowlist: ['U_KEEP_1', 'U_KEEP_2'],
    });
    expect(allowlistPreserved.configJson.authorized_senders).toEqual([
      'U_KEEP_1',
      'U_KEEP_2',
    ]);

    // 4. Existing allowlist_with_approval preserves policy and syncs updated senders.
    const approvalUpdated = buildBotImChannelBindingConfig(
      { ...baseDraft, authorized_senders: 'U_NEW_1, U_NEW_2' },
      makeBinding('allowlist_with_approval', ['U_OLD'])
    );
    expect(approvalUpdated.whoCanAsk).toEqual({
      policy: 'allowlist_with_approval',
      allowlist: ['U_NEW_1', 'U_NEW_2'],
    });
    expect(approvalUpdated.configJson.authorized_senders).toEqual([
      'U_NEW_1',
      'U_NEW_2',
    ]);
  });
});
