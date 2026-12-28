import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import {
  EditorType,
  SoundFile,
  type BotConnectorBindingRecord,
  type BotRecord,
  type Config,
  type ConnectorAccountRecord,
} from 'shared/types';

import {
  BackendTransportProvider,
  type BackendTransport,
} from '@/lib/transport';
import { renderWithQueryClient } from '@/test/QueryClientHarness';
import { usesSolidHostChrome } from '@/utils/platform';

import { BotsSettings } from './BotsSettings';

const agentManagementApiMock = vi.hoisted(() => ({
  bar: vi.fn(),
}));

const agentsApiMock = vi.hoisted(() => ({
  refreshCapabilityCatalog: vi.fn(),
  capabilityCatalog: vi.fn(),
  capabilityCatalogFresh: vi.fn(),
}));

const userSystemMock = vi.hoisted(() => ({
  useUserSystem: vi.fn(),
}));

vi.mock('@/features/agent-management/api', () => ({
  agentManagementApi: agentManagementApiMock,
}));

vi.mock('@/features/agents/api', () => ({
  agentsApi: agentsApiMock,
}));

vi.mock('@/features/agents/sessionControlsQuery', async (importOriginal) => {
  const actual =
    await importOriginal<
      typeof import('@/features/agents/sessionControlsQuery')
    >();
  return {
    ...actual,
    loadAgentSessionControlsCatalog: () => agentsApiMock.capabilityCatalog(),
  };
});

vi.mock('@/components/ConfigProvider', () => userSystemMock);

function makeConfig(overrides: Partial<Config> = {}): Config {
  return {
    editor: {
      editor_type: EditorType.VS_CODE,
      custom_command: null,
      remote_ssh_host: null,
      remote_ssh_user: null,
    },
    default_terminal_shell: null,
    notifications: {
      sound_enabled: true,
      push_enabled: true,
      sound_file: SoundFile.ABSTRACT_SOUND1,
      notify_when: 'unfocused',
    },
    prompt_enhancement_enabled: false,
    prompt_enhancement_model: null,
    prompt_enhancement_agent_id: '',
    prompt_enhancement_mode: null,
    prompt_enhancement_session_config: {},
    prompt_enhancement_prompt: null,
    compact_context_enabled: false,
    previous_session_continuation_enabled: false,
    auto_pr_description_enabled: false,
    pr_description_agent_id: '',
    pr_description_mode: null,
    pr_description_session_config: {},
    pr_description_prompt: null,
    github: {
      pat: null,
      oauth_token: null,
      username: null,
      primary_email: null,
      default_pr_base: 'main',
    },
    analytics_enabled: false,
    workspace_dir: null,
    worktree_auto_cleanup_enabled: false,
    worktree_auto_cleanup_days: 7,
    worktree_protect_uncommitted: true,
    worktree_protect_unpushed: true,
    worktree_protect_unmerged: true,
    worktree_protect_active_sessions: true,
    git_branch_prefix: '',
    multi_project_auto_select_limit: 16,
    multi_project_allow_primary_checkout: true,
    multi_project_keep_unmerged_branch: true,
    show_release_notes: false,
    auto_update_enabled: true,
    send_message_shortcut: 'Enter',
    message_send_mode: 'queue',
    collaboration_message_send_mode: null,
    executor_profile: { executor: 'CLAUDE_CODE', variant: null },
    agent_profiles: {},
    multi_agent_enabled: true,
    multi_agent_depth_limit: 3,
    multi_agent_completed_cache_max_mb: 128,
    multi_agent_conversation_list_default_days: 7,
    multi_agent_delay_max_hours: 24,
    multi_agent_agent_defaults: {},
    files_changed_collapsed: false,
    ai_message_collapsed: false,
    hide_model_thinking: false,
    preview_font_size: 'medium',
    markdown_preview_mode: 'source',
    git_path: null,
    git_commit_reminder_enabled: false,
    git_commit_reminder_mode: 'line_threshold',
    git_commit_reminder_threshold: 200,
    remote_client_hosts: [],
    mcp_exposure_mode: 'auto',
    agent_tooling_mode: 'hybrid_cli_first',
    ...overrides,
  } as Config;
}

interface RenderBotsOptions {
  configOverrides?: Partial<Config>;
  accounts?: ConnectorAccountRecord[];
  bots?: BotRecord[];
  bindingsByBotId?: Record<string, BotConnectorBindingRecord[]>;
  onSaveAccount?: (payload: Record<string, unknown>) => ConnectorAccountRecord;
}

function renderBotsSettings(options: RenderBotsOptions = {}) {
  const {
    configOverrides = {},
    accounts = [],
    bots = [],
    bindingsByBotId = {},
    onSaveAccount,
  } = options;
  const updateAndSaveConfig = vi.fn().mockResolvedValue(true);
  userSystemMock.useUserSystem.mockReturnValue({
    config: makeConfig(configOverrides),
    loading: false,
    environment: { os_type: 'windows' },
    updateAndSaveConfig,
  });

  const callMock = vi.fn(
    async (command: string, args?: Record<string, unknown>) => {
      if (command === 'bot_v2.connector_accounts_list') {
        return accounts;
      }
      if (command === 'bot_v2.list') {
        return bots;
      }
      if (command === 'bot_v2.connector_bindings_list') {
        const ownerId = String(args?.ownerId ?? '');
        return bindingsByBotId[ownerId] ?? [];
      }
      if (command === 'bot_v2.connector_account_save') {
        if (onSaveAccount) return onSaveAccount(args ?? {});
        return {
          id: String(args?.id ?? 'acc-saved'),
          provider: String(args?.provider ?? 'github'),
          label: String(args?.label ?? 'Updated'),
          vaultKey: 'vault.acc-saved',
          authKind:
            (args?.authKind as ConnectorAccountRecord['authKind']) ?? 'oauth',
          status:
            (args?.status as ConnectorAccountRecord['status']) ?? 'active',
          createdAt: '2026-12-01T00:00:00Z',
          updatedAt: '2026-12-12T00:00:00Z',
        } satisfies ConnectorAccountRecord;
      }
      return null;
    }
  );

  const transport: BackendTransport = {
    environment: 'desktop',
    call: callMock as BackendTransport['call'],
    capabilities: vi.fn().mockResolvedValue({
      server_version: '1.0.0',
      protocol_version: '1.0',
      minimum_client_version: '0.1.0',
      capabilities: ['application.call'],
    }),
  };

  renderWithQueryClient(
    <BackendTransportProvider transport={transport}>
      <BotsSettings />
    </BackendTransportProvider>
  );

  return { updateAndSaveConfig, callMock };
}

describe('BotsSettings', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    HTMLElement.prototype.hasPointerCapture = vi.fn(() => false);
    HTMLElement.prototype.releasePointerCapture = vi.fn();
    HTMLElement.prototype.scrollIntoView = vi.fn();
    localStorage.removeItem('dimo:hide-bot-sessions');
    localStorage.removeItem('dimo:bot-tool-call-display');
    agentManagementApiMock.bar.mockResolvedValue([
      {
        agent_id: 'opencode',
        display_name: 'OpenCode',
        enabled: true,
        retired: false,
        lifecycle: 'ready',
      },
    ]);
    agentsApiMock.capabilityCatalog.mockResolvedValue({
      modes: [{ id: 'code', label: 'Code' }],
      current_mode: 'code',
      config_options: [
        {
          key: 'model',
          label: 'Model',
          description: null,
          category: 'model',
          value: 'gpt-5',
          choices: [
            { value: 'gpt-5', label: 'GPT-5', description: null },
            { value: 'gpt-4o', label: 'GPT-4o', description: null },
          ],
        },
      ],
    });
  });

  it('toggles Bots enabled switch immediately and reveals Assistant Templates, plus toggles Hide Bot sessions', async () => {
    const user = userEvent.setup();
    const { updateAndSaveConfig } = renderBotsSettings({
      configOverrides: { multi_agent_enabled: false },
    });

    expect(
      screen.getByText('开启 Bots 功能后可管理助手模板。')
    ).toBeInTheDocument();

    const enableSwitch = await screen.findByRole('switch', {
      name: '启用 Bots',
    });
    await user.click(enableSwitch);

    await waitFor(() => {
      expect(updateAndSaveConfig).toHaveBeenCalledWith({
        multi_agent_enabled: true,
      });
    });
    expect(await screen.findByText('OpenCode · 默认配置')).toBeInTheDocument();

    const hideSwitch = screen.getByRole('switch', { name: '隐藏 Bot 会话' });
    expect(hideSwitch).not.toBeChecked();
    await user.click(hideSwitch);
    expect(hideSwitch).toBeChecked();
    expect(localStorage.getItem('dimo:hide-bot-sessions')).toBe('true');

    const toolDisplayTrigger = screen.getByRole('combobox', {
      name: '工具调用显示方式',
    });
    expect(toolDisplayTrigger).toHaveTextContent('精简');
    await user.click(toolDisplayTrigger);
    await user.click(screen.getByRole('option', { name: '完整' }));
    expect(toolDisplayTrigger).toHaveTextContent('完整');
    expect(localStorage.getItem('dimo:bot-tool-call-display')).toBe('full');
  });

  it('renders Assistant Templates with template copy and allows editing default Agent presets', async () => {
    const user = userEvent.setup();
    const { updateAndSaveConfig } = renderBotsSettings({
      configOverrides: { multi_agent_enabled: true },
    });

    expect(
      screen.getByRole('heading', { name: '助手模板' })
    ).toBeInTheDocument();
    expect(
      screen.getByTestId('custom-roles-header-create-btn')
    ).toHaveTextContent('新建模板');

    const defaultRow = await screen.findByTestId(
      'custom-role-row-default-agent:opencode'
    );
    expect(defaultRow).toBeInTheDocument();
    expect(
      screen.queryByRole('button', {
        name: '删除模板 OpenCode · 默认配置',
      })
    ).not.toBeInTheDocument();

    await user.click(
      screen.getByRole('button', { name: '编辑模板 OpenCode · 默认配置' })
    );
    const overlay = await screen.findByTestId('custom-role-modal-overlay');
    expect(overlay.style.backdropFilter).toBe(
      usesSolidHostChrome() ? '' : 'blur(16px)'
    );
    expect(
      await screen.findByRole('dialog', { name: '编辑模板' })
    ).toBeInTheDocument();

    const nameInput = screen.getByRole('textbox', { name: '模板名称' });
    expect(nameInput).toHaveValue('OpenCode · 默认配置');
    expect(nameInput).toBeDisabled();
    expect(
      screen.getByRole('combobox', { name: '选择模板 Agent' })
    ).toHaveAttribute('aria-disabled', 'true');

    const personaInput = screen.getByRole('textbox', { name: '人设（可选）' });
    await user.type(personaInput, '专注于严谨架构审查');
    await user.click(screen.getByRole('button', { name: '保存' }));

    await waitFor(() => {
      expect(updateAndSaveConfig).toHaveBeenCalledWith(
        expect.objectContaining({
          multi_agent_agent_defaults: {
            opencode: {
              mode_id: 'code',
              config_values: { model: 'gpt-5' },
            },
          },
        })
      );
    });
    expect(screen.getByText('专注于严谨架构审查')).toBeInTheDocument();
  });

  it('displays Agent connection error card in New Template modal when loading session controls fails', async () => {
    const user = userEvent.setup();
    agentsApiMock.capabilityCatalog.mockRejectedValue(
      new Error("Executable `opencode` was not found in the system's PATH")
    );
    renderBotsSettings({ configOverrides: { multi_agent_enabled: true } });

    await user.click(await screen.findByRole('button', { name: '新建模板' }));
    expect(
      await screen.findByTestId('session-creation-status-card')
    ).toBeInTheDocument();
  });

  it('shows empty state when no external Bot connections are configured', async () => {
    renderBotsSettings({ accounts: [], bots: [] });

    expect(
      await screen.findByTestId('bots-external-connections-empty')
    ).toBeInTheDocument();
    expect(screen.getByText('尚未配置外部连接')).toBeInTheDocument();
  });

  it('lists configured Google and GitHub external connections with bound Bots, services, and editing support', async () => {
    const user = userEvent.setup();
    const accounts: ConnectorAccountRecord[] = [
      {
        id: 'acc-google-1',
        provider: 'google',
        label: 'alice@gmail.com',
        vaultKey: 'vault.google.acc-google-1',
        authKind: 'oauth',
        status: 'active',
        createdAt: '2026-12-01T00:00:00Z',
        updatedAt: '2026-12-10T00:00:00Z',
      },
      {
        id: 'acc-github-1',
        provider: 'github',
        label: '@octocat',
        vaultKey: 'vault.github.acc-github-1',
        authKind: 'oauth',
        status: 'active',
        createdAt: '2026-12-02T00:00:00Z',
        updatedAt: '2026-12-11T00:00:00Z',
      },
    ];
    const bots = [
      { id: 'bot-ops', name: '运维助手' },
      { id: 'bot-code', name: '代码审查' },
    ] as unknown as BotRecord[];

    const bindingsByBotId: Record<string, BotConnectorBindingRecord[]> = {
      'bot-ops': [
        {
          id: 'bind-1',
          ownerKind: 'bot',
          ownerId: 'bot-ops',
          bindingId: 'google',
          connectorKind: 'mcp_server',
          accountId: 'acc-google-1',
          configJson: {
            provider: 'google',
            selectedServices: ['gmail', 'calendar'],
            accountLabel: 'alice@gmail.com',
          },
          allowedTools: ['*'],
          inheritableByWorkers: false,
          whoCanAsk: null,
          enabled: true,
          createdAt: '2026-12-01T00:00:00Z',
          updatedAt: '2026-12-10T00:00:00Z',
        },
      ],
      'bot-code': [
        {
          id: 'bind-2',
          ownerKind: 'bot',
          ownerId: 'bot-code',
          bindingId: 'github',
          connectorKind: 'mcp_server',
          accountId: 'acc-github-1',
          configJson: {
            provider: 'github',
            selectedServices: ['repo_read', 'issues_prs'],
            accountLabel: '@octocat',
          },
          allowedTools: ['*'],
          inheritableByWorkers: false,
          whoCanAsk: null,
          enabled: true,
          createdAt: '2026-12-02T00:00:00Z',
          updatedAt: '2026-12-11T00:00:00Z',
        },
      ],
    };

    const { callMock } = renderBotsSettings({
      accounts,
      bots,
      bindingsByBotId,
    });

    const list = await screen.findByTestId('bots-external-connections-list');
    const googleRow = within(list).getByTestId(
      'bot-external-connection-account:acc-google-1'
    );
    await waitFor(() => {
      expect(googleRow).toHaveTextContent('运维助手');
    });
    expect(googleRow).toHaveTextContent('Google');
    expect(googleRow).toHaveTextContent('alice@gmail.com');
    expect(googleRow).toHaveTextContent('Gmail');
    expect(googleRow).toHaveTextContent('Google Calendar');

    const githubRow = within(list).getByTestId(
      'bot-external-connection-account:acc-github-1'
    );
    await waitFor(() => {
      expect(githubRow).toHaveTextContent('代码审查');
    });
    expect(githubRow).toHaveTextContent('GitHub');
    expect(githubRow).toHaveTextContent('@octocat');
    expect(githubRow).toHaveTextContent('Repositories & Files');
    expect(githubRow).toHaveTextContent('Issues & Pull Requests');

    await user.click(within(githubRow).getByRole('button', { name: '编辑' }));
    const dialog = await screen.findByRole('dialog');
    const labelInput = within(dialog).getByLabelText('账号名称');
    await user.clear(labelInput);
    await user.type(labelInput, '团队 GitHub');
    await user.click(within(dialog).getByRole('button', { name: '保存账号' }));

    await waitFor(() => {
      expect(callMock).toHaveBeenCalledWith(
        'bot_v2.connector_account_save',
        expect.objectContaining({
          id: 'acc-github-1',
          provider: 'github',
          label: '团队 GitHub',
          authKind: 'oauth',
          status: 'active',
        })
      );
    });
  });
});
