import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { HotkeysProvider } from 'react-hotkeys-hook';
import type {
  AgentSessionControlsSnapshot,
  BotRecord,
  WorkspaceTopologySnapshot,
} from 'shared/types';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import i18n from '@/i18n';
import {
  BackendTransportProvider,
  type BackendTransport,
} from '@/lib/transport';

const sessionControlsMocks = vi.hoisted(() => ({
  loadAgentSessionControlsCatalog: vi.fn(
    async (): Promise<AgentSessionControlsSnapshot | null> => ({
      current_mode: 'default',
      modes: [{ id: 'default', label: 'Default' }],
      config_options: [
        {
          key: 'model',
          label: 'Model',
          category: 'model',
          value: 'claude-sonnet-4-5',
          choices: [
            { value: 'claude-sonnet-4-5', label: 'Claude Sonnet 4.5' },
            { value: 'claude-opus-4-1', label: 'Claude Opus 4.1' },
          ],
        },
      ],
    })
  ),
}));

vi.mock('@/features/agents/sessionControlsQuery', async (importOriginal) => {
  const actual =
    await importOriginal<
      typeof import('@/features/agents/sessionControlsQuery')
    >();
  return {
    ...actual,
    loadAgentSessionControlsCatalog:
      sessionControlsMocks.loadAgentSessionControlsCatalog,
  };
});

import { BotCustomizePanel } from './BotCustomizePanel';

const TOPOLOGY: WorkspaceTopologySnapshot = {
  generatedAt: '2026-11-30T00:00:00Z',
  hosts: [
    { environmentId: 'local', label: 'Local', isLocal: true, online: true },
  ],
  agents: [
    {
      agentId: 'claude-code',
      displayName: 'Claude Code',
      available: true,
      defaultModel: 'claude-sonnet-4-5',
    },
  ],
  projects: [],
};

const BOT: BotRecord = {
  id: 'bot-alpha',
  slug: 'release-ops',
  name: 'Release Ops',
  homePath: '/tmp/.dimo/bots/release-ops',
  defaultAgentId: 'claude-code',
  defaultModel: 'claude-sonnet-4-5',
  avatarJson: null,
  status: 'active',
  createdAt: '2026-11-29T00:00:00Z',
  updatedAt: '2026-11-30T00:00:00Z',
};

function renderCustomizePanel(
  bot: BotRecord,
  call: BackendTransport['call'],
  options?: {
    renderConnectors?: () => React.ReactNode;
    onStatusChange?: (nextStatus: BotRecord['status']) => void;
  }
) {
  const queryClient = new QueryClient({
    defaultOptions: {
      queries: { retry: false },
      mutations: { retry: false },
    },
  });
  const transport: BackendTransport = {
    environment: 'desktop',
    call,
    listen: vi.fn(async () => () => {}),
  };

  return render(
    <HotkeysProvider initiallyActiveScopes={['dialog', 'kanban', 'projects']}>
      <BackendTransportProvider transport={transport}>
        <QueryClientProvider client={queryClient}>
          <BotCustomizePanel
            bot={bot}
            onStatusChange={options?.onStatusChange ?? vi.fn()}
            onOpenDelete={vi.fn()}
            renderConnectors={options?.renderConnectors}
          />
        </QueryClientProvider>
      </BackendTransportProvider>
    </HotkeysProvider>
  );
}

describe('BotCustomizePanel', () => {
  beforeEach(async () => {
    vi.clearAllMocks();
    window.localStorage.clear();
    await i18n.changeLanguage('en');
  });

  it('splits Basic Info and Connectors via SegmentedControl, omits extra form title/defaultModel/persona inputs, and syncs live session config on save', async () => {
    const call = vi.fn(async (command: string) => {
      switch (command) {
        case 'bot_v2.workspace_topology':
          return TOPOLOGY;
        case 'bot_v2.update':
          return { ...BOT, name: 'Release Captain' };
        case 'bot_v2.chat_ensure':
          return {
            botId: 'bot-alpha',
            conversationId: 'conv-alpha-1',
            sessionId: 'sess-alpha-1',
          };
        case 'conversation_set_session_mode':
        case 'conversation_set_session_config_option':
          return {};
        default:
          return [];
      }
    });

    renderCustomizePanel(BOT, call, {
      renderConnectors: () => (
        <div data-testid="mock-connectors-slot">Connectors content</div>
      ),
    });

    // SegmentedControl splits Basic Info and Connectors
    expect(
      screen.getByRole('radio', { name: 'Basic Info' })
    ).toBeInTheDocument();
    expect(
      screen.getByRole('radio', { name: 'Connectors' })
    ).toBeInTheDocument();

    // Basic Info tab active by default; Connectors hidden
    expect(
      screen.getByTestId('bot-customize-profile-form')
    ).toBeInTheDocument();
    expect(
      screen.queryByTestId('mock-connectors-slot')
    ).not.toBeInTheDocument();

    // No extra form title, no standalone Default model input, no Persona & Instructions textarea
    expect(screen.queryByText(/appearance & persona/i)).not.toBeInTheDocument();
    expect(screen.queryByLabelText(/default model/i)).not.toBeInTheDocument();
    expect(
      screen.queryByLabelText(/persona & instructions/i)
    ).not.toBeInTheDocument();

    // Session configuration auto-loads for the selected Agent
    expect(
      screen.getByTestId('bot-customize-session-config')
    ).toBeInTheDocument();
    await waitFor(() => {
      expect(
        sessionControlsMocks.loadAgentSessionControlsCatalog
      ).toHaveBeenCalledWith('claude-code');
    });

    // Save button lives in the top-right header (not at bottom of form) and persists selected model + live session options
    const header = screen.getByTestId('bot-customize-header');
    const profileForm = screen.getByTestId('bot-customize-profile-form');
    const saveButton = screen.getByTestId('bot-customize-save-button');
    expect(header.contains(saveButton)).toBe(true);
    expect(profileForm.contains(saveButton)).toBe(false);

    fireEvent.change(screen.getByLabelText(/^name$/i), {
      target: { value: 'Release Captain' },
    });
    fireEvent.click(saveButton);

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.update', {
        botId: 'bot-alpha',
        request: expect.objectContaining({
          name: 'Release Captain',
          defaultAgentId: 'claude-code',
          defaultModel: 'claude-sonnet-4-5',
        }),
      });
    });

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.chat_ensure', {
        botId: 'bot-alpha',
      });
      expect(call).toHaveBeenCalledWith('conversation_set_session_mode', {
        request: {
          conversationId: 'conv-alpha-1',
          modeId: 'default',
        },
      });
      expect(call).toHaveBeenCalledWith(
        'conversation_set_session_config_option',
        {
          request: {
            conversationId: 'conv-alpha-1',
            key: 'model',
            value: 'claude-sonnet-4-5',
          },
        }
      );
    });
    expect(window.localStorage.getItem('dimo.bot.sessionConfig.v1')).toBeNull();

    // Switching to Connectors segment shows Connectors and hides Basic Info form & top-right Save button
    fireEvent.click(screen.getByRole('radio', { name: 'Connectors' }));
    expect(screen.getByTestId('mock-connectors-slot')).toBeInTheDocument();
    expect(
      screen.queryByTestId('bot-customize-profile-form')
    ).not.toBeInTheDocument();
    expect(
      screen.queryByTestId('bot-customize-save-button')
    ).not.toBeInTheDocument();
  });

  it('supports inline SOUL.md loading and direct saving', async () => {
    const call = vi.fn(
      async (command: string, args?: Record<string, unknown>) => {
        switch (command) {
          case 'bot_v2.workspace_topology':
            return TOPOLOGY;
          case 'bot_v2.home_read_file':
            return {
              relativePath: String(args?.relativePath ?? 'SOUL.md'),
              content: '# Release Ops\nBe concise.',
              sha256: 'sha-1',
              sizeBytes: 25,
            };
          case 'bot_v2.home_write_file':
            return {
              relativePath: String(args?.relativePath ?? 'SOUL.md'),
              content: String(args?.content ?? ''),
              sha256: 'sha-2',
              sizeBytes: String(args?.content ?? '').length,
            };
          default:
            return [];
        }
      }
    );

    renderCustomizePanel(BOT, call);

    expect(
      screen.getByTestId('bot-customize-soul-section')
    ).toBeInTheDocument();
    expect(
      screen.queryByRole('textbox', { name: 'SOUL.md content' })
    ).not.toBeInTheDocument();

    fireEvent.click(screen.getByTestId('bot-customize-soul-toggle'));

    const soulEditor = await screen.findByRole('textbox', {
      name: 'SOUL.md content',
    });
    await waitFor(() => {
      expect(soulEditor).toHaveValue('# Release Ops\nBe concise.');
    });

    fireEvent.change(soulEditor, {
      target: { value: '# Release Ops\nAlways verify CI before release.' },
    });
    fireEvent.click(screen.getByTestId('bot-customize-soul-save'));

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.home_write_file', {
        botId: 'bot-alpha',
        relativePath: 'SOUL.md',
        content: '# Release Ops\nAlways verify CI before release.',
      });
    });
    expect(await screen.findByText('SOUL.md saved')).toBeInTheDocument();
  });

  it('displays status banner with 1-click resume/activate when bot is paused or archived', async () => {
    const onStatusChange = vi.fn();
    const call = vi.fn(async (command: string) => {
      if (command === 'bot_v2.workspace_topology') return TOPOLOGY;
      return [];
    });

    const { rerender } = renderCustomizePanel(
      { ...BOT, defaultAgentId: null, defaultModel: null, status: 'paused' },
      call,
      { onStatusChange }
    );

    const pausedBanner = screen.getByTestId('bot-customize-status-banner');
    expect(pausedBanner).toHaveTextContent(/paused/i);
    fireEvent.click(screen.getByTestId('bot-customize-status-resume'));
    expect(onStatusChange).toHaveBeenCalledWith('active');

    onStatusChange.mockClear();
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    const transport: BackendTransport = {
      environment: 'desktop',
      call,
      listen: vi.fn(async () => () => {}),
    };
    rerender(
      <HotkeysProvider initiallyActiveScopes={['dialog', 'kanban', 'projects']}>
        <BackendTransportProvider transport={transport}>
          <QueryClientProvider client={queryClient}>
            <BotCustomizePanel
              bot={{
                ...BOT,
                defaultAgentId: null,
                defaultModel: null,
                status: 'archived',
              }}
              onStatusChange={onStatusChange}
              onOpenDelete={vi.fn()}
            />
          </QueryClientProvider>
        </BackendTransportProvider>
      </HotkeysProvider>
    );

    const archivedBanner = screen.getByTestId('bot-customize-status-banner');
    expect(archivedBanner).toHaveTextContent(/archived/i);
    const activateButton = screen.getByTestId('bot-customize-status-resume');
    expect(activateButton).toHaveTextContent(/activate bot/i);
    fireEvent.click(activateButton);
    expect(onStatusChange).toHaveBeenCalledWith('active');
  });

  it('hides session configuration until an Agent is selected', async () => {
    const call = vi.fn(async (command: string) => {
      if (command === 'bot_v2.workspace_topology') return TOPOLOGY;
      return [];
    });

    renderCustomizePanel(
      { ...BOT, defaultAgentId: null, defaultModel: null },
      call
    );

    expect(
      screen.queryByTestId('bot-customize-session-config')
    ).not.toBeInTheDocument();
    expect(
      sessionControlsMocks.loadAgentSessionControlsCatalog
    ).not.toHaveBeenCalled();
  });

  it('hydrates mode and non-model session options from the active conversation timeline while keeping bot.defaultModel authoritative', async () => {
    const timelineModule = await import(
      '@/features/conversation/useConversationTimeline'
    );
    const timelineSpy = vi
      .spyOn(timelineModule, 'useConversationTimeline')
      .mockImplementation((conversationId) => ({
        timeline: [],
        items: [],
        sideRows: [],
        agentId: conversationId ? 'claude-code' : null,
        controlsAgentId: conversationId ? 'claude-code' : null,
        currentTurnId: null,
        steeringSupported: false,
        deliveryChannel: 'none',
        forkSessionSupported: false,
        loading: false,
        error: null,
        lastSequence: 0n,
        sessionModes: conversationId
          ? {
              current: 'plan',
              modes: [
                { id: 'default', label: 'Default' },
                { id: 'plan', label: 'Plan' },
              ],
            }
          : { current: null, modes: [] },
        sessionConfigOptions: conversationId
          ? [
              {
                key: 'model',
                label: 'Model',
                category: 'model',
                value: 'claude-opus-4-1',
                choices: [
                  { value: 'claude-sonnet-4-5', label: 'Claude Sonnet 4.5' },
                  { value: 'claude-opus-4-1', label: 'Claude Opus 4.1' },
                ],
              },
              {
                key: 'thought_level',
                label: 'Reasoning effort',
                category: 'thought_level',
                value: 'high',
                choices: [
                  { value: 'medium', label: 'Medium' },
                  { value: 'high', label: 'High' },
                ],
              },
            ]
          : [],
        sessionGoal: null,
        asyncTasks: [],
        promptSuggestion: null,
        goalControl: vi.fn(),
        stopAsyncTask: vi.fn(),
        clearPromptSuggestion: vi.fn(),
        sendOptimisticTurn: vi.fn(),
        removeOptimisticTurn: vi.fn(),
        refresh: vi.fn(),
        resetAndReload: vi.fn(),
        reconnectAndReload: vi.fn(),
        rebindAndReload: vi.fn(),
        cancel: vi.fn(),
        respondPermission: vi.fn(),
        respondQuestion: vi.fn(),
        hasEarlier: false,
        loadOlder: vi.fn(),
        olderTurnsPrependEpoch: 0,
        userTurnsBeforeOffset: 0,
        sessionBindReady: true,
        connecting: false,
        connectingSince: null,
        handoffPending: false,
      }));

    try {
      sessionControlsMocks.loadAgentSessionControlsCatalog.mockResolvedValueOnce(
        {
          current_mode: 'default',
          modes: [
            { id: 'default', label: 'Default' },
            { id: 'plan', label: 'Plan' },
          ],
          config_options: [
            {
              key: 'model',
              label: 'Model',
              category: 'model',
              value: 'claude-opus-4-1',
              choices: [
                { value: 'claude-sonnet-4-5', label: 'Claude Sonnet 4.5' },
                { value: 'claude-opus-4-1', label: 'Claude Opus 4.1' },
              ],
            },
            {
              key: 'thought_level',
              label: 'Reasoning effort',
              category: 'thought_level',
              value: 'medium',
              choices: [
                { value: 'medium', label: 'Medium' },
                { value: 'high', label: 'High' },
              ],
            },
          ],
        }
      );

      const call = vi.fn(async (command: string) => {
        switch (command) {
          case 'bot_v2.workspace_topology':
            return TOPOLOGY;
          case 'bot_v2.chat_list_sessions':
            return [
              {
                conversationId: 'conv-live-1',
                name: 'Active Chat',
                isActive: true,
                createdAt: '2026-11-30T00:00:00Z',
                updatedAt: '2026-11-30T00:00:00Z',
                messageCount: 4,
              },
            ];
          case 'bot_v2.update':
            return BOT;
          case 'bot_v2.chat_ensure':
            return {
              botId: 'bot-alpha',
              conversationId: 'conv-live-1',
              sessionId: 'sess-live-1',
            };
          case 'conversation_set_session_mode':
          case 'conversation_set_session_config_option':
            return {};
          default:
            return [];
        }
      });

      renderCustomizePanel(BOT, call);

      // Helper note clarifies model vs active-session scope
      expect(
        screen.getByTestId('bot-customize-session-config-hint')
      ).toHaveTextContent(
        /model is saved as the bot default; mode and other options apply to the active session/i
      );

      // Must read active conversation via chat_list_sessions without calling chat_ensure on mount
      await waitFor(() => {
        expect(call).toHaveBeenCalledWith('bot_v2.chat_list_sessions', {
          botId: 'bot-alpha',
        });
      });
      expect(call).not.toHaveBeenCalledWith(
        'bot_v2.chat_ensure',
        expect.anything()
      );

      await waitFor(() => {
        expect(timelineSpy).toHaveBeenCalledWith('conv-live-1', {
          active: true,
        });
      });

      // Saving preserves hydrated mode ('plan'), hydrated non-model option ('high'), and bot.defaultModel ('claude-sonnet-4-5')
      fireEvent.click(screen.getByRole('button', { name: /save changes/i }));

      await waitFor(() => {
        expect(call).toHaveBeenCalledWith('conversation_set_session_mode', {
          request: {
            conversationId: 'conv-live-1',
            modeId: 'plan',
          },
        });
        expect(call).toHaveBeenCalledWith(
          'conversation_set_session_config_option',
          {
            request: {
              conversationId: 'conv-live-1',
              key: 'thought_level',
              value: 'high',
            },
          }
        );
        expect(call).toHaveBeenCalledWith(
          'conversation_set_session_config_option',
          {
            request: {
              conversationId: 'conv-live-1',
              key: 'model',
              value: 'claude-sonnet-4-5',
            },
          }
        );
      });
    } finally {
      timelineSpy.mockRestore();
    }
  });
});
