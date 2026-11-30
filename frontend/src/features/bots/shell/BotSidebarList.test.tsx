import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { HotkeysProvider } from 'react-hotkeys-hook';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { BotRecord, WorkspaceTopologySnapshot } from 'shared/types';
import i18n from '@/i18n';
import {
  BackendTransportProvider,
  type BackendTransport,
} from '@/lib/transport';

import { BotSidebarList, BotWorkbenchShell } from './index';

const BOTS: BotRecord[] = [
  {
    id: 'bot-alpha',
    slug: 'release-ops',
    name: 'Release Ops',
    homePath: '/home/.dimo/bots/release-ops',
    defaultAgentId: 'claude-code',
    defaultModel: 'sonnet-4',
    status: 'active',
    createdAt: '2026-11-30T00:00:00Z',
    updatedAt: '2026-11-30T00:00:00Z',
  },
  {
    id: 'bot-beta',
    slug: 'triage-bot',
    name: 'Triage Bot',
    homePath: '/home/.dimo/bots/triage-bot',
    defaultAgentId: 'codex',
    defaultModel: 'gpt-5',
    status: 'paused',
    createdAt: '2026-11-30T00:00:00Z',
    updatedAt: '2026-11-30T00:00:00Z',
  },
];

const TOPOLOGY: WorkspaceTopologySnapshot = {
  generatedAt: '2026-11-30T00:00:00Z',
  hosts: [{ environmentId: 'local', label: 'Local', isLocal: true, online: true }],
  projects: [],
  agents: [
    {
      agentId: 'claude-code',
      displayName: 'Claude Code',
      available: true,
      defaultModel: 'sonnet-4',
    },
  ],
};

function createTestWrapper(transport: BackendTransport) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return {
    queryClient,
    renderWithProviders: (ui: React.ReactElement) =>
      render(
        <HotkeysProvider>
          <QueryClientProvider client={queryClient}>
            <BackendTransportProvider transport={transport}>
              {ui}
            </BackendTransportProvider>
          </QueryClientProvider>
        </HotkeysProvider>
      ),
  };
}

describe('BotSidebarList & BotWorkbenchShell', () => {
  beforeEach(async () => {
    await i18n.changeLanguage('en');
  });

  it('renders global bot badges for running workers and Needs You counts, and creates a new bot', async () => {
    const createdBot: BotRecord = {
      id: 'bot-new',
      slug: 'docs-keeper',
      name: 'Docs Keeper',
      homePath: '/home/.dimo/bots/docs-keeper',
      defaultAgentId: 'claude-code',
      defaultModel: 'sonnet-4',
      status: 'active',
      createdAt: '2026-11-30T01:00:00Z',
      updatedAt: '2026-11-30T01:00:00Z',
    };

    const call = vi.fn(async (command: string) => {
      if (command === 'bot_v2.list') return BOTS;
      if (command === 'bot_v2.workspace_topology') return TOPOLOGY;
      if (command === 'bot_v2.create') return createdBot;
      return [];
    });

    const transport: BackendTransport = {
      environment: 'desktop',
      call,
      listen: vi.fn(async () => () => {}),
    };

    const onSelectBot = vi.fn();
    const onBotCreated = vi.fn();
    const { renderWithProviders } = createTestWrapper(transport);

    renderWithProviders(
      <BotSidebarList
        selectedBotId="bot-alpha"
        countsByBotId={{
          'bot-alpha': { runningWorkers: 3, needsYouItems: 2 },
          'bot-beta': { runningWorkers: 0, needsYouItems: 1 },
        }}
        onSelectBot={onSelectBot}
        onBotCreated={onBotCreated}
      />
    );

    expect(await screen.findByText('Release Ops')).toBeInTheDocument();
    expect(screen.getByTestId('bot-running-badge-bot-alpha')).toHaveTextContent(
      '3'
    );
    expect(screen.getByTestId('bot-needs-you-badge-bot-alpha')).toHaveTextContent(
      '2'
    );
    expect(screen.queryByTestId('bot-running-badge-bot-beta')).toBeNull();
    expect(screen.getByTestId('bot-needs-you-badge-bot-beta')).toHaveTextContent(
      '1'
    );

    // Open New Bot dialog and submit
    fireEvent.click(screen.getByRole('button', { name: /new bot/i }));
    const nameInput = await screen.findByLabelText(/^name$/i);
    fireEvent.change(nameInput, { target: { value: 'Docs Keeper' } });

    const slugInput = screen.getByLabelText(/folder name/i) as HTMLInputElement;
    expect(slugInput.value).toBe('docs-keeper');

    fireEvent.click(screen.getByRole('button', { name: /create bot/i }));

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.create', {
        request: expect.objectContaining({
          name: 'Docs Keeper',
          slug: 'docs-keeper',
        }),
      });
    });

    expect(onBotCreated).toHaveBeenCalledWith(createdBot);
    expect(onSelectBot).toHaveBeenCalledWith(createdBot);
  });

  it('switches across all 6 workbench tabs and renders slot overrides', async () => {
    const call = vi.fn(async (command: string) => {
      if (command === 'bot_v2.chat_ensure') {
        return {
          botId: 'bot-alpha',
          conversationId: 'conv-alpha',
          sessionId: null,
        };
      }
      if (command === 'conversation_detail') {
        return { timeline: { rows: [] } };
      }
      if (command === 'bot_v2.items_list') {
        return { items: [], workers: [] };
      }
      return [];
    });

    const transport: BackendTransport = {
      environment: 'desktop',
      call,
      listen: vi.fn(async () => () => {}),
    };

    const { renderWithProviders } = createTestWrapper(transport);

    renderWithProviders(
      <BotWorkbenchShell
        bot={BOTS[0]}
        renderFilesTab={({ bot }) => <div>Files slot for {bot.slug}</div>}
        renderMemoryTab={({ bot }) => <div>Memory slot for {bot.slug}</div>}
        renderConnectorsTab={({ bot }) => (
          <div>Connectors slot for {bot.slug}</div>
        )}
        renderAutomationsTab={({ bot }) => (
          <div>Automations slot for {bot.slug}</div>
        )}
      />
    );

    expect(
      screen.getByRole('heading', { name: 'Release Ops' })
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole('tab', { name: /home files/i }));
    expect(screen.getByText('Files slot for release-ops')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('tab', { name: /memory/i }));
    expect(screen.getByText('Memory slot for release-ops')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('tab', { name: /connectors/i }));
    expect(
      screen.getByText('Connectors slot for release-ops')
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole('tab', { name: /automations/i }));
    expect(
      screen.getByText('Automations slot for release-ops')
    ).toBeInTheDocument();
  });

  it('wires all 6 real tab modules by default without render override props', async () => {
    const call = vi.fn(async (command: string) => {
      switch (command) {
        case 'bot_v2.chat_ensure':
          return {
            botId: 'bot-alpha',
            conversationId: 'conv-alpha',
            sessionId: null,
          };
        case 'conversation_detail':
          return { timeline: { rows: [] } };
        case 'bot_v2.items_list':
          return { items: [], workers: [] };
        case 'bot_v2.workspace_topology':
          return TOPOLOGY;
        case 'bot_v2.home_list_files':
          return [];
        case 'bot_v2.memory_get':
          return {
            botId: 'bot-alpha',
            soulMarkdown: '',
            memoryMarkdown: '',
            memorySha256: '',
            memoryLineCount: 0,
            topicFiles: [],
            journalFiles: [],
          };
        case 'bot_v2.memory_tidy_history':
          return [];
        case 'bot_v2.memory_readd_guard_list':
          return [];
        case 'bot_v2.connector_accounts_list':
          return [];
        case 'bot_v2.connector_bindings_list':
          return [];
        case 'bot_v2.automations_list':
          return [];
        default:
          return [];
      }
    });

    const transport: BackendTransport = {
      environment: 'desktop',
      call,
      listen: vi.fn(async () => () => {}),
    };

    const { renderWithProviders } = createTestWrapper(transport);
    renderWithProviders(<BotWorkbenchShell bot={BOTS[0]} />);

    expect(
      screen.getByRole('heading', { name: 'Release Ops' })
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole('tab', { name: /items/i }));
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.items_list',
        expect.objectContaining({ botId: 'bot-alpha' })
      );
    });

    fireEvent.click(screen.getByRole('tab', { name: /home files/i }));
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.home_list_files',
        expect.objectContaining({ botId: 'bot-alpha' })
      );
    });

    fireEvent.click(screen.getByRole('tab', { name: /memory/i }));
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.memory_get',
        expect.objectContaining({ botId: 'bot-alpha' })
      );
    });

    fireEvent.click(screen.getByRole('tab', { name: /connectors/i }));
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.connector_bindings_list',
        expect.objectContaining({ ownerId: 'bot-alpha' })
      );
    });

    fireEvent.click(screen.getByRole('tab', { name: /automations/i }));
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.automations_list',
        expect.objectContaining({ botId: 'bot-alpha' })
      );
    });
  });

  it('supports editing and deleting a bot from the header actions menu', async () => {
    const call = vi.fn(async (command: string) => {
      switch (command) {
        case 'bot_v2.chat_ensure':
          return {
            botId: 'bot-alpha',
            conversationId: 'conv-alpha',
            sessionId: null,
          };
        case 'conversation_detail':
          return { timeline: { rows: [] } };
        case 'bot_v2.items_list':
          return { items: [], workers: [] };
        case 'bot_v2.workspace_topology':
          return TOPOLOGY;
        case 'bot_v2.update':
          return { ...BOTS[0], name: 'Release Captain' };
        case 'bot_v2.delete':
          return true;
        default:
          return [];
      }
    });

    const transport: BackendTransport = {
      environment: 'desktop',
      call,
      listen: vi.fn(async () => () => {}),
    };

    const onBotDeleted = vi.fn();
    const { renderWithProviders } = createTestWrapper(transport);
    renderWithProviders(
      <BotWorkbenchShell bot={BOTS[0]} onBotDeleted={onBotDeleted} />
    );

    // Open Edit bot dialog
    fireEvent.pointerDown(screen.getByTestId('bot-actions-trigger'));
    fireEvent.click(await screen.findByText('Edit bot'));

    const editName = await screen.findByLabelText(/^name$/i);
    fireEvent.change(editName, { target: { value: 'Release Captain' } });
    fireEvent.click(screen.getByRole('button', { name: /save changes/i }));

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.update', {
        botId: 'bot-alpha',
        request: expect.objectContaining({ name: 'Release Captain' }),
      });
    });

    // Open Delete bot dialog and opt into deleting home folder
    fireEvent.pointerDown(screen.getByTestId('bot-actions-trigger'));
    fireEvent.click(await screen.findByText('Delete bot'));

    const deleteHomeCheckbox = await screen.findByRole('checkbox');
    fireEvent.click(deleteHomeCheckbox);
    fireEvent.click(screen.getByRole('button', { name: /^delete bot$/i }));

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.delete', {
        botId: 'bot-alpha',
        deleteHomeDir: true,
      });
    });
    expect(onBotDeleted).toHaveBeenCalledWith('bot-alpha');
  });
});
