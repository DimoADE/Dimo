import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { HotkeysProvider } from 'react-hotkeys-hook';
import type {
  BotConnectorBindingRecord,
  BotRecord,
  ConnectorAccountRecord,
} from 'shared/types';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import i18n from '@/i18n';
import {
  BackendTransportProvider,
  type BackendTransport,
} from '@/lib/transport';

import { ConnectorMigrationModal } from '../ConnectorMigrationModal';

const SAMPLE_BOTS: BotRecord[] = [
  {
    id: 'bot-ops',
    slug: 'ops-captain',
    name: 'Ops Captain',
    homePath: '/home/user/.dimo/bots/ops-captain',
    defaultAgentId: 'claude_code',
    defaultModel: 'claude-sonnet-4-5',
    status: 'active',
    createdAt: '2026-11-30T00:00:00Z',
    updatedAt: '2026-11-30T00:00:00Z',
  },
  {
    id: 'bot-qa',
    slug: 'qa-analyst',
    name: 'QA Analyst',
    homePath: '/home/user/.dimo/bots/qa-analyst',
    defaultAgentId: 'codex',
    defaultModel: 'gpt-5',
    status: 'active',
    createdAt: '2026-11-30T00:00:00Z',
    updatedAt: '2026-11-30T00:00:00Z',
  },
];

const SAMPLE_ACCOUNTS: ConnectorAccountRecord[] = [
  {
    id: 'acc-gh-1',
    provider: 'github',
    label: 'Work GitHub',
    vaultKey: 'dimo:connector:github:acc-gh-1',
    authKind: 'oauth',
    status: 'active',
    createdAt: '2026-11-30T00:00:00Z',
    updatedAt: '2026-11-30T00:00:00Z',
  },
  {
    id: 'acc-feishu-1',
    provider: 'feishu',
    label: 'On-Call Feishu',
    vaultKey: 'dimo:connector:feishu:acc-feishu-1',
    authKind: 'app_secret',
    status: 'active',
    createdAt: '2026-11-30T00:00:00Z',
    updatedAt: '2026-11-30T00:00:00Z',
  },
];

function createMockTransport(shouldFail = false) {
  const call = vi.fn(
    async (command: string, args: Record<string, unknown> = {}) => {
      if (command === 'bot_v2.connector_binding_upsert') {
        if (shouldFail) {
          throw new Error('Vault binding failed');
        }
        const record: BotConnectorBindingRecord = {
          id: `bind-${String(args.ownerId)}-${String(args.bindingId)}`,
          ownerKind: 'bot',
          ownerId: String(args.ownerId),
          bindingId: String(args.bindingId),
          connectorKind:
            args.connectorKind as BotConnectorBindingRecord['connectorKind'],
          accountId: (args.accountId as string | null) ?? null,
          configJson:
            (args.configJson as BotConnectorBindingRecord['configJson']) ?? {},
          allowedTools: (args.allowedTools as string[]) ?? [],
          inheritableByWorkers: Boolean(args.inheritableByWorkers),
          whoCanAsk:
            (args.whoCanAsk as BotConnectorBindingRecord['whoCanAsk']) ?? null,
          enabled: Boolean(args.enabled),
          createdAt: '2026-11-30T00:00:00Z',
          updatedAt: '2026-11-30T00:00:00Z',
        };
        return record;
      }
      throw new Error(`Unexpected command: ${command}`);
    }
  );

  const transport: BackendTransport = {
    environment: 'desktop',
    call,
  };
  return { transport, call };
}

function renderWithProviders(ui: React.ReactNode, transport: BackendTransport) {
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

describe('ConnectorMigrationModal', () => {
  beforeEach(async () => {
    await i18n.changeLanguage('en');
  });

  it('renders migrated accounts and existing Bots with checkboxes unchecked by default', async () => {
    const { transport } = createMockTransport();

    renderWithProviders(
      <ConnectorMigrationModal
        open={true}
        onOpenChange={vi.fn()}
        bots={SAMPLE_BOTS}
        accounts={SAMPLE_ACCOUNTS}
      />,
      transport
    );

    const dialog = await screen.findByRole('dialog');
    expect(
      within(dialog).getByText('Choose Connectors to Keep')
    ).toBeInTheDocument();
    expect(within(dialog).getByText('Work GitHub')).toBeInTheDocument();
    expect(within(dialog).getByText('On-Call Feishu')).toBeInTheDocument();
    expect(within(dialog).getByText('MCP Tool')).toBeInTheDocument();
    expect(within(dialog).getByText('Messaging Channel')).toBeInTheDocument();

    const checkboxes = within(dialog).getAllByRole('checkbox');
    expect(checkboxes).toHaveLength(4);
    for (const checkbox of checkboxes) {
      expect(checkbox).toHaveAttribute('aria-checked', 'false');
    }

    expect(
      within(dialog).getByRole('button', { name: 'Confirm selection' })
    ).toBeDisabled();
  });

  it('submits selected per-Bot connector bindings via bot_v2.connector_binding_upsert', async () => {
    const user = userEvent.setup();
    const { transport, call } = createMockTransport();
    const onOpenChange = vi.fn();
    const onCompleted = vi.fn();

    renderWithProviders(
      <ConnectorMigrationModal
        open={true}
        onOpenChange={onOpenChange}
        bots={SAMPLE_BOTS}
        accounts={SAMPLE_ACCOUNTS}
        onCompleted={onCompleted}
      />,
      transport
    );

    const dialog = await screen.findByRole('dialog');
    const githubSection = within(dialog).getByRole('region', {
      name: 'Work GitHub',
    });
    const feishuSection = within(dialog).getByRole('region', {
      name: 'On-Call Feishu',
    });

    await user.click(
      within(githubSection).getByRole('checkbox', { name: /Ops Captain/i })
    );
    await user.click(
      within(feishuSection).getByRole('checkbox', { name: /QA Analyst/i })
    );

    const applyButton = within(dialog).getByRole('button', {
      name: 'Apply 2 binding(s)',
    });
    expect(applyButton).toBeEnabled();
    await user.click(applyButton);

    await waitFor(() => {
      expect(call).toHaveBeenCalledTimes(2);
    });

    expect(call).toHaveBeenCalledWith(
      'bot_v2.connector_binding_upsert',
      expect.objectContaining({
        ownerKind: 'bot',
        ownerId: 'bot-ops',
        bindingId: 'github-work-github',
        connectorKind: 'mcp_server',
        accountId: 'acc-gh-1',
        inheritableByWorkers: false,
        whoCanAsk: null,
        enabled: true,
      })
    );

    expect(call).toHaveBeenCalledWith(
      'bot_v2.connector_binding_upsert',
      expect.objectContaining({
        ownerKind: 'bot',
        ownerId: 'bot-qa',
        bindingId: 'feishu-on-call-feishu',
        connectorKind: 'im_channel',
        accountId: 'acc-feishu-1',
        inheritableByWorkers: false,
        whoCanAsk: { policy: 'owner_only', allowlist: [] },
        enabled: true,
      })
    );

    expect(onCompleted).toHaveBeenCalledWith(2);
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });

  it('allows skipping and dismissing cleanly without invoking binding mutations', async () => {
    const user = userEvent.setup();
    const { transport, call } = createMockTransport();
    const onOpenChange = vi.fn();
    const onSkip = vi.fn();

    renderWithProviders(
      <ConnectorMigrationModal
        open={true}
        onOpenChange={onOpenChange}
        bots={SAMPLE_BOTS}
        accounts={SAMPLE_ACCOUNTS}
        onSkip={onSkip}
      />,
      transport
    );

    const dialog = await screen.findByRole('dialog');
    await user.click(
      within(dialog).getByRole('button', { name: 'Skip for now' })
    );

    expect(call).not.toHaveBeenCalled();
    expect(onSkip).toHaveBeenCalledTimes(1);
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });

  it('shows an accessible error banner and stays open if a binding call fails', async () => {
    const user = userEvent.setup();
    const { transport } = createMockTransport(true);
    const onOpenChange = vi.fn();

    renderWithProviders(
      <ConnectorMigrationModal
        open={true}
        onOpenChange={onOpenChange}
        bots={SAMPLE_BOTS}
        accounts={SAMPLE_ACCOUNTS}
      />,
      transport
    );

    const dialog = await screen.findByRole('dialog');
    await user.click(
      within(dialog).getByRole('button', { name: 'Select all' })
    );
    await user.click(
      within(dialog).getByRole('button', { name: 'Apply 4 binding(s)' })
    );

    expect(await within(dialog).findByRole('alert')).toHaveTextContent(
      'Vault binding failed'
    );
    expect(onOpenChange).not.toHaveBeenCalledWith(false);
  });
});
