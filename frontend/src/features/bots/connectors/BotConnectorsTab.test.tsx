import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { HotkeysProvider } from 'react-hotkeys-hook';
import type {
  BotConnectorBindingRecord,
  ConnectorAccountRecord,
} from 'shared/types';
import { describe, expect, it, vi } from 'vitest';

import i18n from '@/i18n';
import {
  BackendTransportProvider,
  type BackendTransport,
} from '@/lib/transport';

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
            status: (args.status as ConnectorAccountRecord['status']) ?? 'active',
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
            configJson: (args.configJson as BotConnectorBindingRecord['configJson']) ?? {},
            allowedTools: (args.allowedTools as string[]) ?? [],
            inheritableByWorkers: Boolean(args.inheritableByWorkers),
            whoCanAsk:
              (args.whoCanAsk as BotConnectorBindingRecord['whoCanAsk']) ?? null,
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
  const seedAccounts: ConnectorAccountRecord[] = [
    {
      id: 'acc-feishu-1',
      provider: 'feishu',
      label: 'On-Call Feishu App',
      vaultKey: 'feishu/oncall-app',
      authKind: 'app_secret',
      status: 'active',
      createdAt: '2026-11-30T00:00:00Z',
      updatedAt: '2026-11-30T00:00:00Z',
    },
  ];

  const seedBindings: BotConnectorBindingRecord[] = [
    {
      id: 'bind-gh',
      ownerKind: 'bot',
      ownerId: 'bot-release',
      bindingId: 'github-mcp',
      connectorKind: 'mcp_server',
      accountId: null,
      configJson: { endpoint: 'https://mcp.github.local' },
      allowedTools: ['issues_list'],
      inheritableByWorkers: false,
      whoCanAsk: null,
      enabled: true,
      createdAt: '2026-11-30T00:00:00Z',
      updatedAt: '2026-11-30T00:00:00Z',
    },
  ];

  it('upserts a per-Bot IM connector binding with inheritableByWorkers and WhoCanAsk policy', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const { transport, call } = createMockTransport(seedAccounts, seedBindings);

    renderWithProviders(
      <BotConnectorsTab botId="bot-release" botName="Release Bot" />,
      transport
    );

    expect(await screen.findByText('github-mcp')).toBeInTheDocument();
    expect(screen.getByText('Bot only')).toBeInTheDocument();

    const imSection = screen.getByRole('region', { name: 'Messaging Channels' });
    await user.click(within(imSection).getByRole('button', { name: /Add/i }));

    const dialog = await screen.findByRole('dialog');
    await user.type(
      within(dialog).getByLabelText(/connector id/i),
      'feishu-oncall'
    );
    await user.selectOptions(
      within(dialog).getByLabelText(/saved account/i),
      'acc-feishu-1'
    );
    await user.selectOptions(
      within(dialog).getByLabelText(/platform/i),
      'feishu'
    );
    await user.type(
      within(dialog).getByLabelText(/allowed tools/i),
      'reply_thread, add_reaction'
    );
    await user.click(
      within(dialog).getByLabelText(/allow workers to inherit/i)
    );
    await user.selectOptions(
      within(dialog).getByLabelText(/who can message/i),
      'allowlist_with_approval'
    );
    await user.type(
      within(dialog).getByLabelText(/allowed sender ids/i),
      'ou_alice, ou_bob'
    );

    await user.click(
      within(dialog).getByRole('button', { name: /add connector/i })
    );

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.connector_binding_upsert',
        expect.objectContaining({
          ownerKind: 'bot',
          ownerId: 'bot-release',
          bindingId: 'feishu-oncall',
          connectorKind: 'im_channel',
          accountId: 'acc-feishu-1',
          allowedTools: ['reply_thread', 'add_reaction'],
          inheritableByWorkers: true,
          whoCanAsk: {
            policy: 'allowlist_with_approval',
            allowlist: ['ou_alice', 'ou_bob'],
          },
          enabled: true,
        })
      );
    });

    expect(await screen.findByText('feishu-oncall')).toBeInTheDocument();
    expect(screen.getByText('Shared with workers')).toBeInTheDocument();
    expect(
      screen.getByText(/Who can message: Allowed senders \+ approval \(2\)/)
    ).toBeInTheDocument();
  });

  it('manages Host Vault accounts without ever displaying saved secrets back in plaintext', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const { transport, call } = createMockTransport(seedAccounts, seedBindings);

    renderWithProviders(<BotConnectorsTab botId="bot-release" />, transport);

    await user.click(
      await screen.findByRole('button', { name: /accounts \(1\)/i })
    );

    const dialog = await screen.findByRole('dialog');
    expect(within(dialog).getByText('On-Call Feishu App')).toBeInTheDocument();
    expect(within(dialog).getByText('feishu/oncall-app')).toBeInTheDocument();
    expect(within(dialog).getByText('Write-only')).toBeInTheDocument();

    const secretField = within(dialog).getByLabelText(
      /secret value/i
    ) as HTMLInputElement;
    expect(secretField.type).toBe('password');

    await user.clear(within(dialog).getByLabelText('Provider'));
    await user.type(within(dialog).getByLabelText('Provider'), 'github');
    await user.type(
      within(dialog).getByLabelText(/account label/i),
      'Release PAT'
    );
    await user.type(secretField, 'ghp_super_secret_token_123');
    await user.click(
      within(dialog).getByRole('button', { name: /save account/i })
    );

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.connector_account_save',
        expect.objectContaining({
          provider: 'github',
          label: 'Release PAT',
          secretPayload: { secret: 'ghp_super_secret_token_123' },
        })
      );
    });

    expect(await within(dialog).findByText('Release PAT')).toBeInTheDocument();
    expect(secretField.value).toBe('');
    expect(
      within(dialog).queryByText('ghp_super_secret_token_123')
    ).not.toBeInTheDocument();
  });

  it('confirms and deletes a bound connector strictly for the current Bot', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const { transport, call } = createMockTransport(seedAccounts, seedBindings);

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
});
