import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { HotkeysProvider } from 'react-hotkeys-hook';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { BotRecord, WorkspaceTopologySnapshot } from 'shared/types';
import { CanvasPanelHeaderSlotContext } from '@/components/kanban/canvas/CanvasPanelHeaderSlotContext';
import i18n from '@/i18n';
import {
  BackendTransportProvider,
  type BackendTransport,
} from '@/lib/transport';

import {
  BotSidebarList,
  BotWorkbenchShell,
  DeleteBotDialog,
  FloatingGlassCapsule,
} from './index';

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
  hosts: [
    { environmentId: 'local', label: 'Local', isLocal: true, online: true },
  ],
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
    expect(
      screen.getByTestId('bot-needs-you-badge-bot-alpha')
    ).toHaveTextContent('2');
    expect(screen.queryByTestId('bot-running-badge-bot-beta')).toBeNull();
    expect(
      screen.getByTestId('bot-needs-you-badge-bot-beta')
    ).toHaveTextContent('1');

    // Open New Bot dialog and submit (no manual folder name / slug input)
    fireEvent.click(screen.getByRole('button', { name: /new bot/i }));
    const nameInput = await screen.findByLabelText(/^name$/i);
    fireEvent.change(nameInput, { target: { value: 'Docs Keeper' } });
    expect(screen.queryByLabelText(/folder name/i)).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: /create bot/i }));

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.create', {
        request: expect.objectContaining({
          name: 'Docs Keeper',
          slug: null,
        }),
      });
    });

    expect(onBotCreated).toHaveBeenCalledWith(createdBot);
    expect(onSelectBot).toHaveBeenCalledWith(createdBot);
  });

  it('expands the centered glass capsule across sections and renders slot overrides', async () => {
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
      if (command === 'bot_v2.workspace_topology') {
        return TOPOLOGY;
      }
      if (command === 'bot_v2.home_read_file') {
        return { path: 'SOUL.md', content: '# Soul', sha256: 'abc' };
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
        renderConnectorsTab={({ bot }) => (
          <div>Connectors slot for {bot.slug}</div>
        )}
        renderAutomationsTab={({ bot }) => (
          <div>Automations slot for {bot.slug}</div>
        )}
      />
    );

    const capsule = screen.getByTestId('bot-glass-capsule');
    expect(capsule).toHaveAttribute('data-expanded', 'false');
    expect(screen.getByTestId('bot-glass-capsule-trigger')).toHaveAttribute(
      'aria-label',
      'Open Release Ops menu'
    );
    const capsuleTitle = screen.getByTestId('bot-glass-capsule-title');
    expect(capsuleTitle).toHaveTextContent('Release Ops');
    expect(
      capsuleTitle.style.getPropertyValue('--bot-capsule-accent')
    ).not.toBe('');

    // Expand glass capsule by clicking avatar
    fireEvent.click(screen.getByTestId('bot-glass-capsule-trigger'));
    expect(capsule).toHaveAttribute('data-expanded', 'true');

    // Tasks -> Automations slot (default)
    fireEvent.click(screen.getByTestId('bot-glass-capsule-tab-tasks'));
    expect(
      screen.getByText('Automations slot for release-ops')
    ).toBeInTheDocument();

    // Files -> Bot Home files directly (no Memory sub-tab)
    fireEvent.click(screen.getByTestId('bot-glass-capsule-tab-files'));
    expect(screen.getByText('Files slot for release-ops')).toBeInTheDocument();
    expect(screen.queryByText('Memory')).not.toBeInTheDocument();

    // Customize -> Basic Info by default, switch to Connectors segment
    fireEvent.click(screen.getByTestId('bot-glass-capsule-tab-customize'));
    fireEvent.click(screen.getByRole('radio', { name: 'Connectors' }));
    expect(
      screen.getByText('Connectors slot for release-ops')
    ).toBeInTheDocument();

    // Clicking avatar returns to conversation and collapses capsule
    fireEvent.click(screen.getByTestId('bot-glass-capsule-trigger'));
    expect(capsule).toHaveAttribute('data-expanded', 'false');
  });

  it('wires all real capsule sections by default without render override props', async () => {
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
        case 'bot_v2.home_read_file':
          return { path: 'SOUL.md', content: '# Release Ops', sha256: 'abc' };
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

    fireEvent.click(screen.getByTestId('bot-glass-capsule-trigger'));

    // Tasks -> Automations (default) + Worker
    fireEvent.click(screen.getByTestId('bot-glass-capsule-tab-tasks'));
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.automations_list',
        expect.objectContaining({ botId: 'bot-alpha' })
      );
    });

    fireEvent.click(screen.getByRole('radio', { name: /^Worker/ }));
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.items_list',
        expect.objectContaining({ botId: 'bot-alpha' })
      );
    });

    // Files -> Bot Home files directly (no Memory sub-tab)
    fireEvent.click(screen.getByTestId('bot-glass-capsule-tab-files'));
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.home_list_files',
        expect.objectContaining({ botId: 'bot-alpha' })
      );
    });
    expect(screen.queryByText('Memory')).not.toBeInTheDocument();

    // Details -> Session & Token Usage
    fireEvent.click(screen.getByTestId('bot-glass-capsule-tab-details'));
    expect(await screen.findByTestId('bot-details-panel')).toBeInTheDocument();

    // Customize -> Basic Info (default) + Connectors
    fireEvent.click(screen.getByTestId('bot-glass-capsule-tab-customize'));
    fireEvent.click(
      await screen.findByRole('radio', { name: 'Connectors' })
    );
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.connector_bindings_list',
        expect.objectContaining({ ownerId: 'bot-alpha' })
      );
    });
  });

  it('supports editing and deleting a bot from the Customize capsule section', async () => {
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
        case 'bot_v2.home_read_file':
          return { path: 'SOUL.md', content: '# Release Ops', sha256: 'abc' };
        case 'bot_v2.connector_accounts_list':
          return [];
        case 'bot_v2.connector_bindings_list':
          return [];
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

    // Open Customize section in the glass capsule
    fireEvent.click(screen.getByTestId('bot-glass-capsule-trigger'));
    fireEvent.click(screen.getByTestId('bot-glass-capsule-tab-customize'));

    const editName = await screen.findByLabelText(/^name$/i);
    fireEvent.change(editName, { target: { value: 'Release Captain' } });
    fireEvent.click(screen.getByRole('button', { name: /save changes/i }));

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.update', {
        botId: 'bot-alpha',
        request: expect.objectContaining({ name: 'Release Captain' }),
      });
    });

    // Click Delete bot button in Lifecycle card and opt into deleting home folder
    fireEvent.click(screen.getByRole('button', { name: /^delete bot$/i }));

    const deleteHomeCheckbox = await screen.findByRole('checkbox');
    fireEvent.click(deleteHomeCheckbox);
    const confirmDeleteButtons = screen.getAllByRole('button', {
      name: /^delete bot$/i,
    });
    fireEvent.click(confirmDeleteButtons[confirmDeleteButtons.length - 1]);

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.delete', {
        botId: 'bot-alpha',
        deleteHomeDir: true,
      });
    });
    expect(onBotDeleted).toHaveBeenCalledWith('bot-alpha');
  });

  it('renders accessible tab labels, tab-label spans, and status pill classes on FloatingGlassCapsule', () => {
    const onSelectSection = vi.fn();
    const { rerender } = render(
      <FloatingGlassCapsule
        title="Triage Bot"
        status="paused"
        avatar={<span data-testid="capsule-avatar" />}
        activeSection="tasks"
        tasksBadgeCount={2}
        onSelectSection={onSelectSection}
        testId="narrow-capsule"
      />
    );

    const statusPill = screen.getByTestId('narrow-capsule-status-pill');
    expect(statusPill).toHaveClass('bot-glass-capsule-status-pill');

    const expectedTabs: Array<{ id: string; label: string }> = [
      { id: 'tasks', label: i18n.t('bots:capsule.tasks') },
      { id: 'files', label: i18n.t('bots:capsule.files') },
      { id: 'details', label: i18n.t('bots:capsule.details') },
      { id: 'customize', label: i18n.t('bots:capsule.customize') },
    ];

    for (const { id, label } of expectedTabs) {
      const tab = screen.getByTestId(`narrow-capsule-tab-${id}`);
      expect(tab).toHaveAttribute('title', label);
      expect(tab).toHaveAttribute('aria-label', label);
      const labelSpan = tab.querySelector('.bot-glass-capsule-tab-label');
      expect(labelSpan).not.toBeNull();
      expect(labelSpan).toHaveTextContent(label);
    }

    rerender(
      <FloatingGlassCapsule
        title="Triage Bot"
        status="archived"
        avatar={<span data-testid="capsule-avatar" />}
        activeSection="files"
        onSelectSection={onSelectSection}
        testId="narrow-capsule"
      />
    );

    expect(screen.getByTestId('narrow-capsule-status-pill')).toHaveClass(
      'bot-glass-capsule-status-pill'
    );
  });

  it('portals FloatingGlassCapsule into the canvas node header slot expanded by default and keeps it open across outside clicks', () => {
    const onSelectSection = vi.fn();
    const headerSlot = document.createElement('div');
    headerSlot.setAttribute('data-testid', 'canvas-space-header-slot');
    document.body.appendChild(headerSlot);

    try {
      const { rerender } = render(
        <CanvasPanelHeaderSlotContext.Provider value={headerSlot}>
          <FloatingGlassCapsule
            title="安娜"
            avatar={<span data-testid="header-avatar" />}
            activeSection={null}
            onSelectSection={onSelectSection}
            testId="canvas-bot-capsule"
          />
        </CanvasPanelHeaderSlotContext.Provider>
      );

      const capsule = within(headerSlot).getByTestId('canvas-bot-capsule');
      expect(capsule).toHaveAttribute('data-placement', 'header');
      expect(capsule).toHaveAttribute('data-expanded', 'true');
      expect(capsule).toHaveClass('is-in-header', 'nodrag', 'nopan');
      expect(
        within(headerSlot).getByTestId('canvas-bot-capsule-tab-tasks')
      ).toBeInTheDocument();
      expect(
        within(headerSlot).getByTestId('canvas-bot-capsule-tab-customize')
      ).toBeInTheDocument();

      // Clicking outside in chat must not collapse the header capsule.
      fireEvent.mouseDown(document.body);
      expect(capsule).toHaveAttribute('data-expanded', 'true');

      // Selecting and deselecting a tab keeps the header capsule expanded.
      fireEvent.click(
        within(headerSlot).getByTestId('canvas-bot-capsule-tab-tasks')
      );
      expect(onSelectSection).toHaveBeenCalledWith('tasks');

      rerender(
        <CanvasPanelHeaderSlotContext.Provider value={headerSlot}>
          <FloatingGlassCapsule
            title="安娜"
            avatar={<span data-testid="header-avatar" />}
            activeSection="tasks"
            onSelectSection={onSelectSection}
            testId="canvas-bot-capsule"
          />
        </CanvasPanelHeaderSlotContext.Provider>
      );
      fireEvent.click(
        within(headerSlot).getByTestId('canvas-bot-capsule-tab-tasks')
      );
      expect(onSelectSection).toHaveBeenLastCalledWith(null);

      rerender(
        <CanvasPanelHeaderSlotContext.Provider value={headerSlot}>
          <FloatingGlassCapsule
            title="安娜"
            avatar={<span data-testid="header-avatar" />}
            activeSection={null}
            onSelectSection={onSelectSection}
            testId="canvas-bot-capsule"
          />
        </CanvasPanelHeaderSlotContext.Provider>
      );
      expect(capsule).toHaveAttribute('data-expanded', 'true');

      // Explicit avatar click while in chat toggles collapse/expand.
      fireEvent.click(
        within(headerSlot).getByTestId('canvas-bot-capsule-trigger')
      );
      expect(capsule).toHaveAttribute('data-expanded', 'false');
      fireEvent.click(
        within(headerSlot).getByTestId('canvas-bot-capsule-trigger')
      );
      expect(capsule).toHaveAttribute('data-expanded', 'true');
    } finally {
      headerSlot.remove();
    }
  });

  it('DeleteBotDialog warns with affected group list when bot belongs to groups and prunes caches on confirm', async () => {
    const groupA = {
      id: 'group-a',
      slug: 'backend-squad',
      name: 'Backend Squad',
      homePath: '/home/.dimo/groups/backend-squad',
      governanceMode: 'lead_coordinated' as const,
      tagHue: null,
      status: 'active' as const,
      createdAt: '2026-11-30T00:00:00Z',
      updatedAt: '2026-11-30T00:00:00Z',
    };
    const groupB = {
      id: 'group-b',
      slug: 'release-room',
      name: 'Release Room',
      homePath: '/home/.dimo/groups/release-room',
      governanceMode: 'peer_round_robin' as const,
      tagHue: null,
      status: 'active' as const,
      createdAt: '2026-11-30T00:00:00Z',
      updatedAt: '2026-11-30T00:00:00Z',
    };
    const groupC = {
      id: 'group-c',
      slug: 'unrelated-group',
      name: 'Unrelated Group',
      homePath: '/home/.dimo/groups/unrelated-group',
      governanceMode: 'lead_coordinated' as const,
      tagHue: null,
      status: 'active' as const,
      createdAt: '2026-11-30T00:00:00Z',
      updatedAt: '2026-11-30T00:00:00Z',
    };

    const deletedBotIds = new Set<string>();
    const filterDeleted = <T extends { botId: string }>(members: T[]) =>
      members.filter((m) => !deletedBotIds.has(m.botId));

    const call = vi.fn(
      async (command: string, args: Record<string, unknown> = {}) => {
        switch (command) {
          case 'group_v2.list':
            return [groupA, groupB, groupC];
          case 'group_v2.get':
            if (args.groupId === 'group-a') {
              return {
                group: groupA,
                memberships: filterDeleted([
                  {
                    id: 'm-1',
                    groupId: 'group-a',
                    botId: 'bot-alpha',
                    role: 'lead',
                    createdAt: '2026-11-30T00:00:00Z',
                    updatedAt: '2026-11-30T00:00:00Z',
                  },
                  {
                    id: 'm-2',
                    groupId: 'group-a',
                    botId: 'bot-beta',
                    role: 'member',
                    createdAt: '2026-11-30T00:00:00Z',
                    updatedAt: '2026-11-30T00:00:00Z',
                  },
                ]),
              };
            }
            if (args.groupId === 'group-b') {
              return {
                group: groupB,
                memberships: filterDeleted([
                  {
                    id: 'm-3',
                    groupId: 'group-b',
                    botId: 'bot-alpha',
                    role: 'member',
                    createdAt: '2026-11-30T00:00:00Z',
                    updatedAt: '2026-11-30T00:00:00Z',
                  },
                ]),
              };
            }
            return {
              group: groupC,
              memberships: filterDeleted([
                {
                  id: 'm-4',
                  groupId: 'group-c',
                  botId: 'bot-beta',
                  role: 'lead',
                  createdAt: '2026-11-30T00:00:00Z',
                  updatedAt: '2026-11-30T00:00:00Z',
                },
              ]),
            };
          case 'bot_v2.delete':
            deletedBotIds.add(String(args.botId));
            return true;
          default:
            return [];
        }
      }
    );

    const transport: BackendTransport = {
      environment: 'desktop',
      call,
      listen: vi.fn(async () => () => {}),
    };

    const onOpenChange = vi.fn();
    const onDeleted = vi.fn();
    const { queryClient, renderWithProviders } = createTestWrapper(transport);
    queryClient.setQueryData(['bot_v2', 'bots'], BOTS);

    renderWithProviders(
      <DeleteBotDialog
        bot={BOTS[0]}
        open
        onOpenChange={onOpenChange}
        onDeleted={onDeleted}
      />
    );

    const warning = await screen.findByTestId('delete-bot-group-warning');
    expect(warning).toHaveTextContent(i18n.t('bots:deleteDialog.inGroupsWarning'));
    expect(
      screen.getByTestId('delete-bot-group-item-group-a')
    ).toHaveTextContent('Backend Squad');
    expect(
      screen.getByTestId('delete-bot-group-item-group-b')
    ).toHaveTextContent('Release Room');
    expect(
      screen.queryByTestId('delete-bot-group-item-group-c')
    ).not.toBeInTheDocument();

    // Cancel must not delete the bot
    fireEvent.click(screen.getByRole('button', { name: /^cancel$/i }));
    expect(onOpenChange).toHaveBeenCalledWith(false);
    expect(call).not.toHaveBeenCalledWith('bot_v2.delete', expect.anything());

    // Confirming deletes the bot and immediately prunes bot & group caches
    fireEvent.click(screen.getByRole('button', { name: /^delete bot$/i }));
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.delete', {
        botId: 'bot-alpha',
        deleteHomeDir: false,
      });
    });
    expect(onDeleted).toHaveBeenCalledWith('bot-alpha');

    const cachedBots = queryClient.getQueryData<BotRecord[]>([
      'bot_v2',
      'bots',
    ]);
    expect(cachedBots?.map((b) => b.id)).toEqual(['bot-beta']);

    await waitFor(() => {
      const cachedGroupA = queryClient.getQueryData<{
        memberships: Array<{ botId: string }>;
      }>(['group_v2', 'detail', 'group-a']);
      expect(cachedGroupA?.memberships.map((m) => m.botId)).toEqual([
        'bot-beta',
      ]);
    });
  });
});
