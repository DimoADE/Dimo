import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { HotkeysProvider } from 'react-hotkeys-hook';
import { MemoryRouter } from 'react-router-dom';
import type { BotRecord, GroupSpaceV2Record } from 'shared/types';
import { beforeEach, describe, expect, it, vi } from 'vitest';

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
        case 'bot_v2.items_list':
          return [];
        case 'bot_v2.chat_ensure':
          return {
            botId: String(args.botId ?? 'bot-release'),
            conversationId: 'conv-bot-release',
            sessionId: null,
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
        case 'group_v2.get': {
          const found = groups.find((g) => g.id === args.groupId);
          return found ? { group: found, memberships: [] } : null;
        }
        case 'group_v2.items_list':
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
});
