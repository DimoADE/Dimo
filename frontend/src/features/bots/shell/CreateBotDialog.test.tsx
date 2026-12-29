import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/react';
import { HotkeysProvider } from 'react-hotkeys-hook';
import type { AgentSessionControlsSnapshot, BotRecord } from 'shared/types';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import i18n from '@/i18n';
import {
  BackendTransportProvider,
  type BackendTransport,
} from '@/lib/transport';
import type { SelectableAgent } from '@/features/agents/useSelectableAgents';

const mocks = vi.hoisted(() => ({
  selectableAgents: [] as SelectableAgent[],
  defaultExecutor: 'CODEX' as string | null,
  loadAgentSessionControlsCatalog:
    vi.fn<
      (
        agentType: string | null | undefined
      ) => Promise<AgentSessionControlsSnapshot | null>
    >(),
  sessionDefaults:
    vi.fn<
      (agentId: string) => Promise<{ values?: Record<string, unknown> } | null>
    >(),
  refreshCapabilityCatalog: vi.fn<(agentId: string) => Promise<boolean>>(),
}));

vi.mock('@/components/ConfigProvider', () => ({
  useOptionalUserSystem: () =>
    mocks.defaultExecutor
      ? {
          config: {
            executor_profile: {
              executor: mocks.defaultExecutor,
            },
          },
        }
      : null,
}));

vi.mock('@/features/agents/useSelectableAgents', () => ({
  useSelectableAgents: () => mocks.selectableAgents,
}));

vi.mock('@/features/agents/sessionControlsQuery', async (importOriginal) => {
  const actual =
    await importOriginal<
      typeof import('@/features/agents/sessionControlsQuery')
    >();
  return {
    ...actual,
    loadAgentSessionControlsCatalog: (agentType: string | null | undefined) =>
      mocks.loadAgentSessionControlsCatalog(agentType),
  };
});

vi.mock('@/features/agents/api', () => ({
  agentsApi: {
    sessionDefaults: (agentId: string) => mocks.sessionDefaults(agentId),
    refreshCapabilityCatalog: (agentId: string) =>
      mocks.refreshCapabilityCatalog(agentId),
  },
}));

import { CreateBotDialog } from './CreateBotDialog';

const AGENTS_FIXTURE: SelectableAgent[] = [
  {
    agentId: 'codex',
    displayName: 'Codex',
    iconLight: null,
    iconDark: null,
    iconSvg: null,
    enabled: true,
    lifecycle: 'ready',
    runnable: true,
    settingsFeatures: [],
  },
  {
    agentId: 'claude-code',
    displayName: 'Claude Code',
    iconLight: null,
    iconDark: null,
    iconSvg: null,
    enabled: true,
    lifecycle: 'ready',
    runnable: true,
    settingsFeatures: [],
  },
  {
    agentId: 'gemini',
    displayName: 'Gemini CLI',
    iconLight: null,
    iconDark: null,
    iconSvg: null,
    enabled: true,
    lifecycle: 'uninstalled',
    runnable: false,
    settingsFeatures: [],
  },
  {
    agentId: 'opencode',
    displayName: 'OpenCode',
    iconLight: null,
    iconDark: null,
    iconSvg: null,
    enabled: false,
    lifecycle: 'ready',
    runnable: false,
    settingsFeatures: [],
  },
];

const CODEX_CATALOG: AgentSessionControlsSnapshot = {
  current_mode: 'auto',
  modes: [
    { id: 'auto', label: 'Auto' },
    { id: 'read-only', label: 'Read Only' },
  ],
  config_options: [
    {
      key: 'model',
      label: 'Model',
      category: 'model',
      value: 'gpt-5-codex',
      choices: [
        { value: 'gpt-5-codex', label: 'GPT-5 Codex' },
        { value: 'gpt-5.4', label: 'GPT-5.4' },
      ],
    },
    {
      key: 'reasoning_effort',
      label: 'Reasoning',
      category: 'thought_level',
      value: 'medium',
      choices: [
        { value: 'medium', label: 'Medium' },
        { value: 'high', label: 'High' },
      ],
    },
  ],
};

const CLAUDE_CATALOG: AgentSessionControlsSnapshot = {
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
      value: 'claude-sonnet-4-5',
      choices: [
        { value: 'claude-sonnet-4-5', label: 'Claude Sonnet 4.5' },
        { value: 'claude-opus-4-1', label: 'Claude Opus 4.1' },
      ],
    },
  ],
};

function renderDialog(
  call: BackendTransport['call'],
  options?: {
    open?: boolean;
    onOpenChange?: (open: boolean) => void;
    onCreated?: (bot: BotRecord) => void;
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
          <CreateBotDialog
            open={options?.open ?? true}
            onOpenChange={options?.onOpenChange ?? vi.fn()}
            onCreated={options?.onCreated}
          />
        </QueryClientProvider>
      </BackendTransportProvider>
    </HotkeysProvider>
  );
}

describe('CreateBotDialog', () => {
  beforeEach(async () => {
    vi.clearAllMocks();
    await i18n.changeLanguage('en');
    mocks.selectableAgents = AGENTS_FIXTURE;
    mocks.defaultExecutor = 'CODEX';
    mocks.sessionDefaults.mockResolvedValue({ values: {} });
    mocks.refreshCapabilityCatalog.mockResolvedValue(true);
    mocks.loadAgentSessionControlsCatalog.mockImplementation(async (agent) => {
      if (agent === 'codex') return CODEX_CATALOG;
      if (agent === 'claude-code' || agent === 'claude_code') {
        return CLAUDE_CATALOG;
      }
      return null;
    });
  });

  it('lists only enabled installed agents, selects the global default directly without redundant default-agent copy, and shows its session config', async () => {
    mocks.sessionDefaults.mockResolvedValueOnce({
      values: { model: 'gpt-5.4', reasoning_effort: 'high' },
    });

    const call = vi.fn(async () => ({}));
    renderDialog(call);

    const agentCombobox = screen.getByRole('combobox', { name: 'Agent' });
    await waitFor(() => {
      expect(agentCombobox).toHaveAttribute('data-value', 'codex');
      expect(agentCombobox).toHaveTextContent('Codex');
    });

    // No redundant "Default agent" option or helper copy
    expect(
      screen.queryByTestId('create-bot-global-default-hint')
    ).not.toBeInTheDocument();
    expect(screen.queryByText(/default agent/i)).not.toBeInTheDocument();

    // Open Agent dropdown: only enabled & installed agents (Codex, Claude Code) appear
    fireEvent.click(agentCombobox);
    const listbox = await screen.findByRole('listbox', { name: 'Agent' });
    const optionTexts = within(listbox)
      .getAllByRole('option')
      .map((node) => node.textContent?.trim());
    expect(optionTexts).toEqual(['Codex', 'Claude Code']);
    expect(within(listbox).queryByText('Gemini CLI')).not.toBeInTheDocument();
    expect(within(listbox).queryByText('OpenCode')).not.toBeInTheDocument();

    // Close dropdown
    fireEvent.keyDown(agentCombobox, { key: 'Escape' });

    // Session configuration renders directly below Agent without a redundant "Session configuration" label
    const sessionConfigSection = screen.getByTestId(
      'create-bot-session-config'
    );
    expect(screen.queryByText('Session configuration')).not.toBeInTheDocument();
    await waitFor(() => {
      expect(mocks.loadAgentSessionControlsCatalog).toHaveBeenCalledWith(
        'codex'
      );
      expect(mocks.sessionDefaults).toHaveBeenCalledWith('codex');
      const summaryTrigger = within(sessionConfigSection).getByTestId(
        'session-settings-summary'
      );
      expect(summaryTrigger).toHaveTextContent('Auto');
      expect(summaryTrigger).toHaveTextContent('GPT-5.4');
      expect(summaryTrigger).toHaveTextContent('High');
    });
    expect(
      within(sessionConfigSection).queryByTestId('session-control-model')
    ).not.toBeInTheDocument();
  });

  it('updates session config when switching agents, including auto-discovering uncached agent catalogs', async () => {
    let claudeDiscovered = false;
    mocks.loadAgentSessionControlsCatalog.mockImplementation(async (agent) => {
      if (agent === 'codex') return CODEX_CATALOG;
      if (agent === 'claude-code' || agent === 'claude_code') {
        return claudeDiscovered ? CLAUDE_CATALOG : null;
      }
      return null;
    });
    mocks.refreshCapabilityCatalog.mockImplementation(async (agentId) => {
      if (agentId === 'claude_code') {
        claudeDiscovered = true;
        return true;
      }
      return false;
    });

    const call = vi.fn(async () => ({}));
    renderDialog(call);

    const sessionConfigSection = await screen.findByTestId(
      'create-bot-session-config'
    );
    await waitFor(() => {
      expect(
        within(sessionConfigSection).getByText('GPT-5 Codex')
      ).toBeInTheDocument();
    });

    // Switch to Claude Code
    const agentCombobox = screen.getByRole('combobox', { name: 'Agent' });
    fireEvent.click(agentCombobox);
    const listbox = await screen.findByRole('listbox', { name: 'Agent' });
    fireEvent.click(
      within(listbox).getByRole('option', { name: /Claude Code/ })
    );

    await waitFor(() => {
      expect(agentCombobox).toHaveAttribute('data-value', 'claude-code');
      expect(mocks.refreshCapabilityCatalog).toHaveBeenCalledWith(
        'claude_code'
      );
      expect(
        within(sessionConfigSection).getByText('Claude Sonnet 4.5')
      ).toBeInTheDocument();
    });
    expect(
      within(sessionConfigSection).queryByText('GPT-5 Codex')
    ).not.toBeInTheDocument();
  });

  it('submits resolved defaultAgentId, defaultModel, initial session config, and preferredLanguage atomically in bot_v2.create', async () => {
    await i18n.changeLanguage('zh-CN');
    mocks.sessionDefaults.mockResolvedValueOnce({
      values: {
        mode: 'read-only',
        model: 'gpt-5.4',
        reasoning_effort: 'high',
      },
    });

    const createdBot: BotRecord = {
      id: 'bot-new',
      slug: 'release-bot',
      name: 'Release Bot',
      homePath: '/tmp/.dimo/bots/release-bot',
      defaultAgentId: 'codex',
      defaultModel: 'gpt-5.4',
      avatarJson: null,
      status: 'active',
      createdAt: '2026-12-07T00:00:00Z',
      updatedAt: '2026-12-07T00:00:00Z',
    };

    const call = vi.fn(async (command: string) => {
      switch (command) {
        case 'bot_v2.create':
          return createdBot;
        default:
          return [];
      }
    });
    const onCreated = vi.fn();
    const onOpenChange = vi.fn();

    renderDialog(call, { onCreated, onOpenChange });

    const sessionConfigSection = await screen.findByTestId(
      'create-bot-session-config'
    );
    await waitFor(() => {
      expect(
        within(sessionConfigSection).getByText('GPT-5.4')
      ).toBeInTheDocument();
    });

    fireEvent.change(screen.getByLabelText(/名称|name/i), {
      target: { value: 'Release Bot' },
    });
    fireEvent.click(
      screen.getByRole('button', { name: /创建助手|create bot/i })
    );

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.create', {
        request: expect.objectContaining({
          name: 'Release Bot',
          defaultAgentId: 'codex',
          defaultModel: 'gpt-5.4',
          initialSessionMode: 'read-only',
          initialSessionConfig: {
            model: 'gpt-5.4',
            reasoning_effort: 'high',
          },
          preferredLanguage: 'zh-CN',
        }),
      });
    });

    expect(call).not.toHaveBeenCalledWith(
      'bot_v2.chat_ensure',
      expect.anything()
    );
    expect(call).not.toHaveBeenCalledWith(
      'conversation_set_session_mode',
      expect.anything()
    );
    expect(call).not.toHaveBeenCalledWith(
      'conversation_set_session_config_option',
      expect.anything()
    );

    expect(onCreated).toHaveBeenCalledWith(createdBot);
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });
});
