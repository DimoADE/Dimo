import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { HotkeysProvider } from 'react-hotkeys-hook';
import { MemoryRouter } from 'react-router-dom';
import type { BotRecord, GroupSpaceV2Record } from 'shared/types';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { setSupervisorBotId } from '@/features/bots/api/botAvatarStore';
import i18n from '@/i18n';
import {
  BackendTransportProvider,
  type BackendTransport,
} from '@/lib/transport';
import { PANEL_IDS } from '@/stores/useLayoutStore';
import WorkspaceBotsDockPanel from './WorkspaceBotsDockPanel';
import WorkspaceCollaborationStagePanel, {
  type WorkspaceCollaborationStageParams,
} from './WorkspaceCollaborationStagePanel';

const openOrFocusPanelMock = vi.fn();
const openSessionTabMock = vi.fn();

vi.mock('@/contexts/PanelActionsContext', () => ({
  useOptionalPanelActionsContext: () => ({
    openOrFocusPanel: openOrFocusPanelMock,
    openSessionTab: openSessionTabMock,
  }),
}));

const MOCK_BOT: BotRecord = {
  id: 'bot-release',
  slug: 'release-manager',
  name: 'Release Manager',
  homePath: '~/.dimo/bots/release-manager',
  defaultAgentId: 'claude-code',
  defaultModel: null,
  status: 'active',
  createdAt: '2026-11-30T00:00:00Z',
  updatedAt: '2026-11-30T00:00:00Z',
};

const MOCK_GROUP: GroupSpaceV2Record = {
  id: 'grp-release',
  slug: 'release-squad',
  name: 'Release Squad',
  homePath: '~/.dimo/groups/release-squad',
  governanceMode: 'lead_coordinated',
  status: 'active',
  createdAt: '2026-11-30T00:00:00Z',
  updatedAt: '2026-11-30T00:00:00Z',
};

function createTransport(bots: BotRecord[], groups: GroupSpaceV2Record[]) {
  const call = vi.fn(
    async (command: string, args: Record<string, unknown> = {}) => {
      switch (command) {
        case 'bot_v2.list':
          return bots;
        case 'bot_v2.update': {
          const botId = String(args.botId ?? 'bot-release');
          const req = (args.request ?? {}) as Record<string, unknown>;
          const existing = bots.find((b) => b.id === botId) ?? MOCK_BOT;
          return {
            ...existing,
            name: (req.name as string | null | undefined) ?? existing.name,
            avatarJson:
              req.avatarJson !== undefined
                ? (req.avatarJson as string | null)
                : existing.avatarJson,
            isSupervisor:
              req.isSupervisor !== undefined
                ? Boolean(req.isSupervisor)
                : existing.isSupervisor,
          };
        }
        case 'bot_v2.delete':
          return { deleted: true, botId: args.botId };
        case 'bot_v2.items_list':
          return [];
        case 'bot_v2.chat_ensure':
          return {
            botId: String(args.botId ?? 'bot-release'),
            conversationId: 'conv-bot-release',
            sessionId: 'conv-bot-release',
          };
        case 'bot_v2.chat_list_sessions':
          return [];
        case 'bot_v2.chat_new_session':
          return {
            botId: String(args.botId ?? 'bot-release'),
            conversationId: 'conv-bot-release-new',
            sessionId: 'conv-bot-release-new',
          };
        case 'conversation_detail':
          return { timeline: { rows: [] } };
        case 'bot_v2.workspace_topology':
          return { generatedAt: '', hosts: [], projects: [], agents: [] };
        case 'bot_v2.migration_status':
          return {
            needsConnectorInheritanceSelection: false,
            migratedBotCount: 0,
            migratedAccountCount: 0,
          };
        case 'bot_v2.connector_accounts_list':
        case 'bot_v2.connector_bindings_list':
          return [];
        case 'group_v2.list':
          return groups;
        case 'group_v2.delete':
          return { deleted: true, groupId: args.groupId };
        case 'group_v2.get': {
          const found = groups.find((g) => g.id === args.groupId);
          return found ? { group: found, memberships: [] } : null;
        }
        case 'group_v2.items_list':
        case 'group_v2.chat_list':
          return [];
        default:
          return null;
      }
    }
  );

  const transport: BackendTransport = {
    environment: 'desktop',
    call: call as BackendTransport['call'],
    listen: vi.fn(async () => () => {}),
  };

  return { transport, call };
}

function renderWithProviders(
  ui: React.ReactElement,
  transport: BackendTransport
) {
  const queryClient = new QueryClient({
    defaultOptions: {
      queries: { retry: false },
      mutations: { retry: false },
    },
  });

  return render(
    <QueryClientProvider client={queryClient}>
      <BackendTransportProvider transport={transport}>
        <HotkeysProvider>
          <MemoryRouter>{ui}</MemoryRouter>
        </HotkeysProvider>
      </BackendTransportProvider>
    </QueryClientProvider>
  );
}

describe('WorkspaceBotsDockPanel & WorkspaceCollaborationStagePanel', () => {
  beforeEach(async () => {
    openOrFocusPanelMock.mockReset();
    openSessionTabMock.mockReset();
    window.localStorage.removeItem('dimo.botV2.supervisorBotId');
    window.localStorage.removeItem(
      'dimo.collaboration.contactChrome.global-bot-v2'
    );
    window.localStorage.setItem('dimo.botV2.masterBootstrapped', '1');
    setSupervisorBotId(null);
    await i18n.changeLanguage('en');
  });

  it('portals CreateBotDialog directly into document.body outside the narrow dock container', async () => {
    const user = userEvent.setup();
    const { transport } = createTransport([], []);
    const { container } = renderWithProviders(
      <div data-testid="narrow-sidebar" style={{ width: 240 }}>
        <WorkspaceBotsDockPanel />
      </div>,
      transport
    );

    const createBtn = await screen.findByRole('button', {
      name: /Create your first bot/i,
    });
    expect(container.querySelector('.settings-surface')).toBeNull();
    expect(container.querySelector('select')).toBeNull();

    await user.click(createBtn);

    const dialog = await screen.findByRole('dialog');
    expect(container.contains(dialog)).toBe(false);
    expect(document.body.contains(dialog)).toBe(true);
  });

  it('opens the selected bot or group in the wide collaboration stage panel', async () => {
    const user = userEvent.setup();
    const { transport } = createTransport([MOCK_BOT], [MOCK_GROUP]);
    renderWithProviders(<WorkspaceBotsDockPanel />, transport);

    const botRow = await screen.findByTestId(`dock-bot-row-${MOCK_BOT.id}`);
    await user.click(botRow);

    expect(openOrFocusPanelMock).toHaveBeenCalledWith(
      PANEL_IDS.COLLABORATION_SPACE,
      MOCK_BOT.name,
      {
        targetType: 'bot',
        botId: MOCK_BOT.id,
        spaceId: null,
        initialSection: null,
        initialTaskCreateKind: null,
      }
    );

    const groupRow = await screen.findByTestId(
      `dock-group-row-${MOCK_GROUP.id}`
    );
    await user.click(groupRow);

    expect(openOrFocusPanelMock).toHaveBeenCalledWith(
      PANEL_IDS.COLLABORATION_SPACE,
      MOCK_GROUP.name,
      {
        targetType: 'group',
        spaceId: MOCK_GROUP.id,
        botId: null,
      }
    );
  });

  it('switches WorkspaceCollaborationStagePanel between frameless Bot and Group stages with glass capsules', async () => {
    const { transport } = createTransport([MOCK_BOT], [MOCK_GROUP]);
    let paramListener: ((next: WorkspaceCollaborationStageParams) => void) | null =
      null;

    const mockApi = {
      onDidParametersChange: vi.fn(
        (cb: (next: WorkspaceCollaborationStageParams) => void) => {
          paramListener = cb;
          return { dispose: vi.fn() };
        }
      ),
      updateParameters: vi.fn(),
    };

    renderWithProviders(
      <WorkspaceCollaborationStagePanel
        params={{ targetType: 'bot', botId: MOCK_BOT.id, spaceId: null }}
        api={mockApi as never}
      />,
      transport
    );

    const stage = await screen.findByTestId(
      'workspace-collaboration-stage-panel'
    );
    expect(stage.getAttribute('data-stage-mode')).toBe('bot');
    expect(await screen.findByTestId('global-bots-workbench')).toBeTruthy();
    expect(await screen.findByTestId('bot-glass-capsule')).toHaveAttribute(
      'data-expanded',
      'false'
    );
    // Frameless inside Dockview tab: no nested bordered card shell or sidebar
    expect(
      screen.getByTestId('bot-workbench-shell').className
    ).not.toContain('rounded-lg');
    expect(stage.querySelector('aside')).toBeNull();

    await act(async () => {
      paramListener?.({
        targetType: 'group',
        spaceId: MOCK_GROUP.id,
        botId: null,
      });
    });

    await waitFor(() => {
      expect(stage.getAttribute('data-stage-mode')).toBe('group');
    });
    expect(await screen.findByTestId('global-group-workbench')).toBeTruthy();
    expect(await screen.findByTestId('group-glass-capsule')).toHaveAttribute(
      'data-expanded',
      'false'
    );
    expect(stage.querySelector('aside')).toBeNull();
  });

  it('supports promoting a Bot to the Supervisor slot and stepping down via context menu', async () => {
    const user = userEvent.setup();
    const { transport } = createTransport([MOCK_BOT], [MOCK_GROUP]);
    renderWithProviders(<WorkspaceBotsDockPanel />, transport);

    const slot = await screen.findByTestId('collaboration-supervisor-slot');
    expect(slot).toHaveAttribute('data-supervisor-empty', 'true');

    const botRow = await screen.findByTestId(`dock-bot-row-${MOCK_BOT.id}`);
    fireEvent.contextMenu(botRow);

    await user.click(
      await screen.findByRole('menuitem', { name: /Set as supervisor/i })
    );

    const supervisorButton = await screen.findByTestId(
      'collaboration-supervisor-button'
    );
    expect(supervisorButton).toHaveTextContent(MOCK_BOT.name);
    expect(screen.queryByTestId(`dock-bot-row-${MOCK_BOT.id}`)).toBeNull();

    // Right-click supervisor slot to step down
    fireEvent.contextMenu(supervisorButton);
    await user.click(
      await screen.findByRole('menuitem', { name: /Step down as supervisor/i })
    );

    await waitFor(() => {
      expect(
        screen.getByTestId('collaboration-supervisor-slot')
      ).toHaveAttribute('data-supervisor-empty', 'true');
    });
    expect(
      await screen.findByTestId(`dock-bot-row-${MOCK_BOT.id}`)
    ).toBeTruthy();
  });

  it('filters the dock list by type (groups vs bots) via the Filter & Sort popover', async () => {
    const user = userEvent.setup();
    const { transport } = createTransport([MOCK_BOT], [MOCK_GROUP]);
    renderWithProviders(<WorkspaceBotsDockPanel />, transport);

    await screen.findByTestId(`dock-bot-row-${MOCK_BOT.id}`);
    await screen.findByTestId(`dock-group-row-${MOCK_GROUP.id}`);

    await user.click(screen.getByTestId('collaboration-filter-button'));
    await user.click(await screen.findByTestId('collaboration-filter-type'));

    // First click on Type filters to Groups only
    await waitFor(() => {
      expect(screen.queryByTestId(`dock-bot-row-${MOCK_BOT.id}`)).toBeNull();
    });
    expect(
      screen.getByTestId(`dock-group-row-${MOCK_GROUP.id}`)
    ).toBeTruthy();

    // Second click on Type toggles to Bots only
    await user.click(screen.getByTestId('collaboration-filter-type'));
    await waitFor(() => {
      expect(
        screen.queryByTestId(`dock-group-row-${MOCK_GROUP.id}`)
      ).toBeNull();
    });
    expect(screen.getByTestId(`dock-bot-row-${MOCK_BOT.id}`)).toBeTruthy();

    // Reset back to active time shows both
    await user.click(screen.getByTestId('collaboration-filter-activity'));
    expect(
      await screen.findByTestId(`dock-group-row-${MOCK_GROUP.id}`)
    ).toBeTruthy();
    expect(screen.getByTestId(`dock-bot-row-${MOCK_BOT.id}`)).toBeTruthy();
  });

  it('deletes selected bots and groups in Batch Delete mode', async () => {
    const user = userEvent.setup();
    const { transport, call } = createTransport([MOCK_BOT], [MOCK_GROUP]);
    renderWithProviders(<WorkspaceBotsDockPanel />, transport);

    await screen.findByTestId(`dock-bot-row-${MOCK_BOT.id}`);
    await screen.findByTestId(`dock-group-row-${MOCK_GROUP.id}`);

    await user.click(screen.getByTestId('collaboration-batch-delete-button'));

    await user.click(screen.getByTestId(`dock-bot-row-${MOCK_BOT.id}`));
    await user.click(screen.getByTestId(`dock-group-row-${MOCK_GROUP.id}`));

    await user.click(screen.getByRole('button', { name: 'Delete' }));

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.delete', {
        botId: MOCK_BOT.id,
        deleteHomeDir: false,
      });
      expect(call).toHaveBeenCalledWith('group_v2.delete', {
        groupId: MOCK_GROUP.id,
        deleteHomeDir: false,
      });
    });
  });

  it('auto-creates the default Master Bot and promotes it into the Supervisor slot once', async () => {
    window.localStorage.removeItem('dimo.botV2.masterBootstrapped');
    const createdMaster: BotRecord = {
      id: 'bot-master',
      slug: 'master',
      name: 'Master',
      homePath: '~/.dimo/bots/master',
      defaultAgentId: 'claude_code',
      defaultModel: null,
      status: 'active',
      createdAt: '2026-12-01T00:00:00Z',
      updatedAt: '2026-12-01T00:00:00Z',
    };
    const botStore: BotRecord[] = [MOCK_BOT];
    const call = vi.fn(
      async (command: string, args: Record<string, unknown> = {}) => {
        if (command === 'bot_v2.list') return [...botStore];
        if (command === 'bot_v2.create') {
          botStore.push(createdMaster);
          return createdMaster;
        }
        if (command === 'group_v2.list') return [];
        if (command === 'bot_v2.items_list') return [];
        if (command === 'bot_v2.migration_status') {
          return {
            needsConnectorInheritanceSelection: false,
            migratedBotCount: 0,
            migratedAccountCount: 0,
          };
        }
        return args ? [] : [];
      }
    );
    const transport: BackendTransport = {
      environment: 'desktop',
      call: call as BackendTransport['call'],
      listen: vi.fn(async () => () => {}),
    };

    renderWithProviders(<WorkspaceBotsDockPanel />, transport);

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.create',
        expect.objectContaining({
          request: expect.objectContaining({
            name: 'Master',
            slug: 'master',
          }),
        })
      );
    });

    const supervisorButton = await screen.findByTestId(
      'collaboration-supervisor-button'
    );
    expect(supervisorButton).toHaveTextContent('Master');
    expect(window.localStorage.getItem('dimo.botV2.masterBootstrapped')).toBe(
      '1'
    );
  });

  it('starts a new conversation from the Bot context menu and persists supervisor flag to backend', async () => {
    const user = userEvent.setup();
    const { transport, call } = createTransport([MOCK_BOT], [MOCK_GROUP]);
    renderWithProviders(<WorkspaceBotsDockPanel />, transport);

    const botRow = await screen.findByTestId(`dock-bot-row-${MOCK_BOT.id}`);
    fireEvent.contextMenu(botRow);

    await user.click(
      await screen.findByRole('menuitem', { name: /New conversation/i })
    );

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.chat_new_session', {
        botId: MOCK_BOT.id,
      });
    });
    expect(openOrFocusPanelMock).toHaveBeenCalledWith(
      PANEL_IDS.COLLABORATION_SPACE,
      MOCK_BOT.name,
      {
        targetType: 'bot',
        botId: MOCK_BOT.id,
        spaceId: null,
        initialSection: null,
        initialTaskCreateKind: null,
        sectionNonce: expect.any(Number),
      }
    );

    // Promote bot to supervisor and assert backend persistence of isSupervisor: true
    fireEvent.contextMenu(botRow);
    await user.click(
      await screen.findByRole('menuitem', { name: /Set as supervisor/i })
    );

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.update', {
        botId: MOCK_BOT.id,
        request: expect.objectContaining({
          isSupervisor: true,
        }),
      });
    });
  });

  it('displays latest chat message preview beneath Bot name instead of Agent or Model name', async () => {
    const botWithPreview: BotRecord = {
      ...MOCK_BOT,
      id: 'bot-with-preview',
      name: 'Preview Bot',
      defaultAgentId: 'claude_code',
      defaultModel: 'claude-sonnet-4-5',
      lastMessagePreview: '已完成构建验证，准备发布',
      lastMessageAt: '2026-12-01T01:00:00Z',
    };
    const botWithoutPreview: BotRecord = {
      ...MOCK_BOT,
      id: 'bot-no-preview',
      slug: 'silent-bot',
      name: 'Silent Bot',
      defaultAgentId: 'claude_code',
      defaultModel: 'claude-sonnet-4-5',
      lastMessagePreview: null,
      lastMessageAt: null,
    };

    const { transport } = createTransport(
      [botWithPreview, botWithoutPreview],
      []
    );
    renderWithProviders(<WorkspaceBotsDockPanel />, transport);

    expect(
      await screen.findByTestId(`dock-bot-last-message-${botWithPreview.id}`)
    ).toHaveTextContent('已完成构建验证，准备发布');

    const silentRow = await screen.findByTestId(
      `dock-bot-row-${botWithoutPreview.id}`
    );
    expect(
      screen.queryByTestId(`dock-bot-last-message-${botWithoutPreview.id}`)
    ).toBeNull();
    expect(silentRow).not.toHaveTextContent('claude-sonnet-4-5');
    expect(silentRow).not.toHaveTextContent('Claude Code');
  });

  it('closes the collaboration stage dockview tab when deleting the last bot and skips redundant sidebar queries', async () => {
    const user = userEvent.setup();
    const { transport, call } = createTransport([MOCK_BOT], []);
    const mockApi = {
      onDidParametersChange: vi.fn(() => ({ dispose: vi.fn() })),
      updateParameters: vi.fn(),
      setTitle: vi.fn(),
      close: vi.fn(),
    };

    renderWithProviders(
      <WorkspaceCollaborationStagePanel
        params={{
          targetType: 'bot',
          botId: MOCK_BOT.id,
          spaceId: null,
          initialSection: 'customize',
        }}
        api={mockApi as never}
      />,
      transport
    );

    const deleteTrigger = await screen.findByRole('button', {
      name: /^delete bot$/i,
    });

    // When migration is not needed and sidebar is hidden, connector accounts list is not fetched eagerly
    expect(call).not.toHaveBeenCalledWith(
      'bot_v2.connector_accounts_list',
      expect.anything()
    );

    await user.click(deleteTrigger);

    const confirmButtons = await screen.findAllByRole('button', {
      name: /^delete bot$/i,
    });
    await user.click(confirmButtons[confirmButtons.length - 1]);

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.delete', {
        botId: MOCK_BOT.id,
        deleteHomeDir: false,
      });
      expect(mockApi.close).toHaveBeenCalledTimes(1);
    });
    expect(mockApi.updateParameters).not.toHaveBeenCalled();
  });

  it('enables Open in Workspace for worker timelines when targetProjectId is null and skips badge queries for non-active bots', async () => {
    const user = userEvent.setup();
    const otherBot: BotRecord = {
      ...MOCK_BOT,
      id: 'bot-other',
      slug: 'other-bot',
      name: 'Other Bot',
    };
    const call = vi.fn(
      async (command: string, args: Record<string, unknown> = {}) => {
        switch (command) {
          case 'bot_v2.list':
            return [MOCK_BOT, otherBot];
          case 'bot_v2.items_list':
            if (args.botId === MOCK_BOT.id) {
              return [
                {
                  id: 'item-no-proj',
                  botId: MOCK_BOT.id,
                  groupId: null,
                  parentItemId: null,
                  title: 'Ad-hoc workspace task',
                  summary: null,
                  status: 'working',
                  priority: 'normal',
                  sourceKind: 'user',
                  sourceRef: null,
                  needsYouReason: null,
                  needsYouPayload: null,
                  waitingUntil: null,
                  waitingEventTopic: null,
                  version: 1,
                  createdAt: '2026-11-30T00:00:00Z',
                  updatedAt: '2026-11-30T00:00:00Z',
                  workers: [
                    {
                      id: 'worker-no-proj',
                      itemId: 'item-no-proj',
                      botId: MOCK_BOT.id,
                      delegationRunId: 'del-1',
                      conversationId: 'conv-worker-null-proj',
                      roleLabel: 'Ad-hoc Worker',
                      targetEnvironmentId: null,
                      targetProjectId: null,
                      worktreeStrategy: 'none',
                      worktreePath: null,
                      gitBranch: null,
                      agentId: 'claude-code',
                      modelId: null,
                      status: 'running',
                      progressPhase: 'Working',
                      resultSummary: null,
                      errorMessage: null,
                      handedOverAt: null,
                      createdAt: '2026-11-30T00:00:00Z',
                      updatedAt: '2026-11-30T00:00:00Z',
                      finishedAt: null,
                    },
                  ],
                },
              ];
            }
            return [];
          case 'conversation_detail':
            return {
              summary: {
                id: 'conv-worker-null-proj',
                workspace_id: 'ws-null-proj',
              },
              timeline: { rows: [] },
            };
          case 'bot_v2.chat_ensure':
            return {
              botId: String(args.botId ?? MOCK_BOT.id),
              conversationId: 'conv-bot-release',
              sessionId: 'conv-bot-release',
            };
          case 'bot_v2.chat_list_sessions':
          case 'bot_v2.automations_list':
          case 'group_v2.list':
            return [];
          case 'bot_v2.migration_status':
            return {
              needsConnectorInheritanceSelection: false,
              migratedBotCount: 0,
              migratedAccountCount: 0,
            };
          default:
            return null;
        }
      }
    );
    const transport: BackendTransport = {
      environment: 'desktop',
      call: call as BackendTransport['call'],
      listen: vi.fn(async () => () => {}),
    };

    renderWithProviders(
      <WorkspaceCollaborationStagePanel
        params={{
          targetType: 'bot',
          botId: MOCK_BOT.id,
          spaceId: null,
          initialSection: 'tasks',
          initialSelectedItemId: 'item-no-proj',
        }}
      />,
      transport
    );

    const workerRow = await screen.findByTestId(
      'worker-session-row-worker-no-proj'
    );
    const openTimelineBtn = within(workerRow).getByRole('button', {
      name: /ad-hoc workspace task/i,
    });
    // Badge queries for non-active bots must not run when sidebar is hidden
    expect(call).not.toHaveBeenCalledWith(
      'bot_v2.items_list',
      expect.objectContaining({ botId: 'bot-other' })
    );

    await user.click(openTimelineBtn);

    const openWorkspaceBtn = await screen.findByTestId(
      'worker-timeline-open-workspace'
    );
    await user.click(openWorkspaceBtn);

    expect(openSessionTabMock).toHaveBeenCalledWith({
      sessionId: 'conv-worker-null-proj',
      workspaceId: 'ws-null-proj',
    });
  });
});

