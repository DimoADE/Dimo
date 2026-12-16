import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  act,
  fireEvent,
  render,
  renderHook,
  screen,
  waitFor,
} from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { ReactNode } from 'react';
import { MemoryRouter } from 'react-router-dom';
import type {
  AgentManagementView,
  BundlePreflightIssue,
  ProjectLinkView,
} from 'shared/types';
import { attemptsApi, projectsApi, repoApi } from '@/lib/api';
import { providerInstancesApi } from '@/lib/providerInstancesApi';
import type { WorkspaceBranchOption } from '@/lib/workspaceBranchOptions';
import {
  SessionCreationForm,
  type SessionControlsPreset,
} from './SessionCreationForm';
import {
  useLinkedWorktreeSelection,
  type LinkedWorktreeOption,
} from './useLinkedWorktreeSelection';
import { publishLiveSessionControls } from '@/features/agents/sessionControlsQuery';
import { applyCapabilityCatalogUpdate } from '@/features/agents/capabilityCatalogSync';

const capabilityCatalog = vi.fn();
const capabilityCatalogFresh = vi.fn();
const refreshCapabilityCatalog = vi.fn();
const sessionDefaults = vi.fn();
const setSessionDefaults = vi.fn();
const listRemoteSessions = vi.fn();
const importRemoteSession = vi.fn();
const listLocalHistory = vi.fn();
const importLocalHistory = vi.fn();
const agentManagementBar = vi.fn();
const openAgentDiagnostics = vi.hoisted(() => vi.fn());
const userSystemConfig = vi.hoisted(() => ({
  previousSessionContinuationEnabled: false,
  autoSelectLinkedRepoLimit: 8 as number | null | undefined,
}));

vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (key: string, options?: Record<string, unknown>) => {
      if (typeof options?.error === 'string') return `${key}: ${options.error}`;
      if (typeof options?.title === 'string') return `${key}: ${options.title}`;
      if (typeof options?.agent === 'string') return `${key}: ${options.agent}`;
      if (typeof options?.name === 'string') return `${key}: ${options.name}`;
      return key;
    },
  }),
}));
vi.mock('@/components/tasks/RepoBranchSelector', () => ({
  default: () => null,
}));
vi.mock('./WorkspaceSelector', () => ({ WorkspaceSelector: () => null }));
vi.mock('@/components/ConfigProvider', () => ({
  useUserSystem: () => ({
    config: {
      previous_session_continuation_enabled:
        userSystemConfig.previousSessionContinuationEnabled,
      worktree_settings: {
        auto_select_linked_repo_limit:
          userSystemConfig.autoSelectLinkedRepoLimit,
      },
    },
  }),
}));
vi.mock('@/features/agent-management', () => ({
  agentManagementApi: {
    bar: (...args: unknown[]) => agentManagementBar(...args),
  },
}));
vi.mock('@/features/agent-management/agentSettingsFocus', () => ({
  openAgentDiagnostics: (...args: unknown[]) => openAgentDiagnostics(...args),
}));
vi.mock('@/features/agents/api', () => ({
  agentsApi: {
    capabilityCatalog: (...args: unknown[]) => capabilityCatalog(...args),
    capabilityCatalogFresh: (...args: unknown[]) =>
      capabilityCatalogFresh(...args),
    refreshCapabilityCatalog: (...args: unknown[]) =>
      refreshCapabilityCatalog(...args),
    sessionDefaults: (...args: unknown[]) => sessionDefaults(...args),
    setSessionDefaults: (...args: unknown[]) => setSessionDefaults(...args),
    listRemoteSessions: (...args: unknown[]) => listRemoteSessions(...args),
    importRemoteSession: (...args: unknown[]) => importRemoteSession(...args),
    listLocalHistory: (...args: unknown[]) => listLocalHistory(...args),
    importLocalHistory: (...args: unknown[]) => importLocalHistory(...args),
  },
}));

const WORKSPACE_OPTION: WorkspaceBranchOption = {
  value: 'workspace:workspace-1',
  branch: 'main',
  workspace: null,
  existingWorkspaceId: 'workspace-1',
  directWorkspaceId: 'workspace-1',
  useWorktree: true,
  isCurrentProjectBranch: true,
};

const CONTROLS = {
  modes: [
    { id: 'auto', label: 'Auto', description: null },
    { id: 'plan', label: 'Plan', description: null },
  ],
  current_mode: 'auto',
  config_options: [
    {
      key: 'model',
      label: 'Model',
      description: null,
      category: 'model',
      value: 'sonnet',
      choices: [
        { value: 'sonnet', label: 'Sonnet', description: null },
        { value: 'opus', label: 'Opus', description: null },
      ],
    },
    {
      key: 'fast',
      label: 'Fast mode',
      description: null,
      category: 'model_config',
      value: false,
      choices: [
        { value: false, label: 'Off', description: null },
        { value: true, label: 'On', description: null },
      ],
    },
  ],
};

const GROK_CONTROLS = {
  modes: [
    { id: 'default', label: 'Ask', description: null },
    { id: 'bypassPermissions', label: 'Bypass', description: null },
  ],
  current_mode: 'default',
  config_options: [
    {
      key: 'model',
      label: 'Model',
      description: null,
      category: 'model',
      value: 'grok-4.6',
      choices: [
        { value: 'grok-4.6', label: 'Grok 4.6', description: null },
        { value: 'grok-4.5', label: 'Grok 4.5', description: null },
      ],
    },
    {
      key: 'effort',
      label: '推理强度',
      description: null,
      category: 'thought_level',
      value: 'high',
      choices: [
        { value: 'xhigh', label: 'Extra High Effort', description: null },
        { value: 'high', label: 'High Effort', description: null },
        { value: 'medium', label: 'Medium Effort', description: null },
        { value: 'low', label: 'Low Effort', description: null },
      ],
    },
  ],
};

function renderForm(
  executor: 'claude_code' | 'codex' | 'antigravity' | 'grok',
  onPreset: (preset: SessionControlsPreset | null) => void,
  mode: 'existing_workspace' | 'new_workspace' = 'existing_workspace',
  compact = false,
  workspaceOption = WORKSPACE_OPTION
) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  function Wrapper({ children }: { children: ReactNode }) {
    return (
      <MemoryRouter>
        <QueryClientProvider client={client}>{children}</QueryClientProvider>
      </MemoryRouter>
    );
  }
  const form = (
    selectedExecutor: typeof executor,
    selectedMode: typeof mode
  ) => (
    <SessionCreationForm
      mode={selectedMode}
      onModeChange={() => {}}
      workspaceBranchOptions={[workspaceOption]}
      selectedWorkspaceValue={workspaceOption.value}
      onSelectedWorkspaceValueChange={() => {}}
      profiles={{}}
      selectedExecutorProfile={{ executor: selectedExecutor, variant: null }}
      onSelectedExecutorProfileChange={() => {}}
      repoBranchConfigs={[]}
      onRepoBranchChange={() => {}}
      isLoadingBranches={false}
      canSubmit={true}
      isSubmitting={false}
      compact={compact}
      onSubmit={() => {}}
      onSessionControlsPresetChange={onPreset}
    />
  );
  const result = render(form(executor, mode), { wrapper: Wrapper });
  return {
    ...result,
    client,
    form,
    Wrapper,
    switchExecutor: (selectedExecutor: typeof executor) =>
      result.rerender(form(selectedExecutor, mode)),
  };
}

describe('SessionCreationForm agent capability catalog controls', () => {
  beforeEach(() => {
    capabilityCatalog.mockReset();
    capabilityCatalogFresh.mockReset();
    refreshCapabilityCatalog.mockReset();
    sessionDefaults.mockReset();
    setSessionDefaults.mockReset();
    listRemoteSessions.mockReset();
    importRemoteSession.mockReset();
    listLocalHistory.mockReset();
    importLocalHistory.mockReset();
    agentManagementBar.mockReset();
    openAgentDiagnostics.mockReset();
    userSystemConfig.previousSessionContinuationEnabled = false;
    capabilityCatalog.mockResolvedValue(CONTROLS);
    capabilityCatalogFresh.mockResolvedValue(true);
    refreshCapabilityCatalog.mockResolvedValue(true);
    sessionDefaults.mockResolvedValue({
      values: {},
      staleIds: [],
    });
    setSessionDefaults.mockResolvedValue(undefined);
    listRemoteSessions.mockResolvedValue({
      sessions: [],
      next_cursor: null,
      meta: null,
    });
    importRemoteSession.mockResolvedValue({ id: 'conversation-imported' });
    listLocalHistory.mockResolvedValue({
      sessions: [],
      next_cursor: null,
      meta: { source: 'local_history' },
    });
    importLocalHistory.mockResolvedValue({ id: 'conversation-imported-local' });
    agentManagementBar.mockResolvedValue([
      {
        agent_id: 'codex',
        display_name: 'Codex',
        description: '',
        icon_light: null,
        icon_dark: null,
        icon_svg: null,
        source: 'built_in_profile',
        built_in: true,
        retired: false,
        enabled: true,
        position: 0,
        lifecycle: 'ready',
        authentication: 'account',
        runtime_version: '1.0.0',
        acp_version: '1.0.0',
        active_operation: null,
        rollback_available: false,
      } satisfies AgentManagementView,
    ]);
  });

  it('does not ask for a session name', async () => {
    renderForm('grok', vi.fn());

    expect(
      screen.queryByText('sessionCreation.sessionNameLabel')
    ).not.toBeInTheDocument();
    expect(
      screen.queryByPlaceholderText('sessionCreation.sessionNamePlaceholder')
    ).not.toBeInTheDocument();
  });

  it('exposes the agent selector for the basic guide', () => {
    renderForm('grok', vi.fn());
    expect(
      document.querySelector('[data-basic-guide="session-agent-selector"]')
    ).toBeInTheDocument();
    expect(
      document.querySelector('[data-basic-guide="session-create-submit"]')
    ).toBeInTheDocument();
  });

  it('does not recommend switching away from a non-worktree project branch', async () => {
    renderForm('codex', vi.fn(), 'existing_workspace', false, {
      ...WORKSPACE_OPTION,
      value: 'branch:main',
      existingWorkspaceId: 'workspace-main',
      directWorkspaceId: null,
      useWorktree: false,
    });

    expect(
      screen.queryByText('当前分支非 Git Worktree，建议选择 Worktree 分支。')
    ).not.toBeInTheDocument();
    await waitFor(() => expect(agentManagementBar).toHaveBeenCalled());
  });

  it('shows the Codex-style settings summary for Grok permission, model, and effort', async () => {
    capabilityCatalog.mockResolvedValue(GROK_CONTROLS);
    const onPreset = vi.fn();
    renderForm('grok', onPreset, 'new_workspace');

    const summary = await screen.findByTestId('session-settings-summary');
    expect(summary).toHaveTextContent('Bypass · Grok 4.6 · 高');
    expect(summary).toHaveAttribute(
      'aria-label',
      expect.stringMatching(/Grok 4\.6/)
    );
    expect(summary).toHaveAttribute('aria-label', expect.stringMatching(/高/));
    expect(summary).toHaveAttribute(
      'aria-label',
      expect.stringMatching(/Bypass/)
    );
    expect(onPreset).toHaveBeenLastCalledWith({
      modeOverride: 'bypassPermissions',
      configOverrides: { model: 'grok-4.6', effort: 'high' },
    });
  });

  it('displays and updates the permission mode in the visible session settings summary', async () => {
    capabilityCatalog.mockResolvedValue({
      modes: [
        { id: 'ask', label: 'Ask', description: null },
        { id: 'yolo', label: 'YOLO', description: null },
      ],
      current_mode: 'yolo',
      config_options: [
        {
          key: 'model',
          label: 'Model',
          description: null,
          category: 'model',
          value: 'gemini-4-neon',
          choices: [
            {
              value: 'gemini-4-neon',
              label: 'Gemini 4 Neon',
              description: null,
            },
            { value: 'gemini-4-pro', label: 'Gemini 4 Pro', description: null },
          ],
        },
        {
          key: 'effort',
          label: '推理强度',
          description: null,
          category: 'thought_level',
          value: 'high',
          choices: [
            { value: 'low', label: '低', description: null },
            { value: 'high', label: '高', description: null },
          ],
        },
      ],
    });
    const onPreset = vi.fn();
    renderForm('antigravity', onPreset, 'existing_workspace');
    const user = userEvent.setup();

    const summary = await screen.findByTestId('session-settings-summary');
    expect(summary).toHaveTextContent('YOLO · Gemini 4 Neon · 高');

    await user.click(summary);
    await user.click(screen.getByText('sessionModeSelector.title'));
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Ask' }));

    await waitFor(() =>
      expect(summary).toHaveTextContent('Ask · Gemini 4 Neon · 高')
    );
    expect(onPreset).toHaveBeenLastCalledWith({
      modeOverride: 'ask',
      configOverrides: { model: 'gemini-4-neon', effort: 'high' },
    });
  });

  it('shows effort and fast mode on Kanban create after any live session advertised them', async () => {
    capabilityCatalog.mockResolvedValue({
      modes: CONTROLS.modes,
      current_mode: 'auto',
      config_options: [CONTROLS.config_options[0]],
    });
    const { client } = renderForm('codex', vi.fn(), 'new_workspace');
    publishLiveSessionControls(client, {
      agentType: 'codex',
      workspaceId: 'workspace-other',
      controls: {
        modes: CONTROLS.modes,
        current_mode: 'auto',
        config_options: [
          CONTROLS.config_options[0],
          {
            key: 'reasoning_effort',
            label: '思考强度',
            category: 'thought_level',
            value: 'high',
            choices: [
              { value: 'low', label: '低', description: null },
              { value: 'high', label: '高', description: null },
            ],
          },
          CONTROLS.config_options[1],
        ],
      },
    });

    const summary = await screen.findByTestId('session-settings-summary');
    await waitFor(() =>
      expect(summary).toHaveAttribute('aria-label', expect.stringMatching(/高/))
    );
    const user = userEvent.setup();
    await user.click(summary);
    expect(screen.getByText('思考强度')).toBeInTheDocument();
    expect(screen.getByText('Fast mode')).toBeInTheDocument();
  });

  it('prefers live workspace controls so effort and fast mode stay selectable', async () => {
    capabilityCatalog.mockResolvedValue({
      modes: CONTROLS.modes,
      current_mode: 'auto',
      config_options: [CONTROLS.config_options[0]],
    });
    const { client } = renderForm('codex', vi.fn());
    publishLiveSessionControls(client, {
      agentType: 'codex',
      workspaceId: 'workspace-1',
      controls: {
        modes: CONTROLS.modes,
        current_mode: 'auto',
        config_options: [
          CONTROLS.config_options[0],
          {
            key: 'reasoning_effort',
            label: '思考强度',
            category: 'thought_level',
            value: 'high',
            choices: [
              { value: 'low', label: '低', description: null },
              { value: 'high', label: '高', description: null },
            ],
          },
          CONTROLS.config_options[1],
        ],
      },
    });

    const summary = await screen.findByTestId('session-settings-summary');
    await waitFor(() =>
      expect(summary).toHaveAttribute('aria-label', expect.stringMatching(/高/))
    );
    const user = userEvent.setup();
    await user.click(summary);
    expect(screen.getByText('思考强度')).toBeInTheDocument();
    expect(screen.getByText('Fast mode')).toBeInTheDocument();
  });

  it('offers only the refreshed catalog models after a provider is removed', async () => {
    const { client } = renderForm('codex', vi.fn());
    publishLiveSessionControls(client, {
      agentType: 'codex',
      workspaceId: 'workspace-1',
      controls: {
        ...CONTROLS,
        config_options: [
          {
            ...CONTROLS.config_options[0],
            choices: [
              ...CONTROLS.config_options[0].choices,
              { value: 'removed-model', label: 'Removed', description: null },
            ],
          },
          CONTROLS.config_options[1],
        ],
      },
    });

    const user = userEvent.setup();
    await user.click(await screen.findByTestId('session-settings-summary'));
    await user.click(screen.getByText('Model'));
    expect(screen.getByRole('menuitem', { name: 'Opus' })).toBeInTheDocument();
    expect(
      screen.queryByRole('menuitem', { name: 'Removed' })
    ).not.toBeInTheDocument();
  });

  it('loads editable controls for the first session in a new workspace', async () => {
    const onPreset = vi.fn();
    renderForm('codex', onPreset, 'new_workspace');

    await waitFor(() =>
      expect(capabilityCatalog).toHaveBeenCalledWith('codex')
    );
    expect(
      await screen.findByTestId('session-settings-summary')
    ).toBeInTheDocument();
    expect(
      screen.queryByText('sessionCreation.controlsUnavailable')
    ).not.toBeInTheDocument();
    expect(onPreset).toHaveBeenLastCalledWith({
      modeOverride: 'auto',
      configOverrides: {
        model: 'sonnet',
        fast: 'false',
      },
    });
  });

  it.each([false, true])(
    'keeps the agent selector chevron on the trigger row when compact=%s',
    async (compact) => {
      renderForm('codex', vi.fn(), 'new_workspace', compact);

      const trigger = await screen.findByRole('button', {
        name: 'agentSelector.selectAgentAriaLabel',
      });
      const chevron = trigger.querySelector('svg.lucide-arrow-down');
      expect(trigger).toHaveClass('w-full');
      expect(trigger).not.toHaveClass('flex-wrap', 'grid');
      expect(chevron).toBe(trigger.lastElementChild);
      expect(chevron).toHaveClass('shrink-0');
    }
  );

  it('does not block on refreshCapabilityCatalog when no catalog is cached yet for a passive agent', async () => {
    capabilityCatalog.mockResolvedValueOnce(null);
    renderForm('antigravity', vi.fn(), 'new_workspace');

    await waitFor(() =>
      expect(capabilityCatalog).toHaveBeenCalledWith('antigravity')
    );
    expect(refreshCapabilityCatalog).not.toHaveBeenCalled();
  });

  it('allows passive agents to create a session when no controls catalog exists', async () => {
    capabilityCatalog.mockResolvedValueOnce(null);
    renderForm('antigravity', vi.fn(), 'new_workspace');

    await waitFor(() =>
      expect(
        screen.getByRole('button', { name: 'sessionCreation.submit' })
      ).toBeEnabled()
    );
  });

  it('shows controls loading during an in-flight login/auth catalog refresh and renders controls once updated', async () => {
    capabilityCatalog.mockResolvedValueOnce(null);
    const { client } = renderForm('antigravity', vi.fn(), 'new_workspace');

    await waitFor(() => {
      expect(capabilityCatalog).toHaveBeenCalledWith('antigravity');
      expect(
        screen.queryByText('sessionCreation.controlsLoading')
      ).not.toBeInTheDocument();
    });

    act(() => {
      applyCapabilityCatalogUpdate(client, {
        agentId: 'antigravity',
        providerInstanceId: null,
        kind: 'refreshing',
        refreshing: true,
        controls: null,
      });
    });

    expect(
      await screen.findByText('sessionCreation.controlsLoading')
    ).toBeInTheDocument();
    expect(
      screen.getByRole('button', { name: 'sessionCreation.submit' })
    ).toBeDisabled();

    act(() => {
      applyCapabilityCatalogUpdate(client, {
        agentId: 'antigravity',
        providerInstanceId: null,
        kind: 'updated',
        refreshing: false,
        controls: CONTROLS,
      });
    });

    expect(
      await screen.findByTestId('session-settings-summary')
    ).toBeInTheDocument();
    expect(
      screen.queryByText('sessionCreation.controlsLoading')
    ).not.toBeInTheDocument();
    expect(
      screen.getByRole('button', { name: 'sessionCreation.submit' })
    ).toBeEnabled();
  });

  it('serves cached controls immediately without triggering a frontend background refresh probe', async () => {
    renderForm('antigravity', vi.fn(), 'new_workspace');

    expect(
      await screen.findByTestId('session-settings-summary')
    ).toBeInTheDocument();
    expect(capabilityCatalog).toHaveBeenCalledTimes(1);
    expect(capabilityCatalogFresh).not.toHaveBeenCalled();
    expect(refreshCapabilityCatalog).not.toHaveBeenCalled();
  });

  it('reuses each agent catalog from the shared query cache', async () => {
    const view = renderForm('claude_code', vi.fn());
    await screen.findByTestId('session-settings-summary');

    view.switchExecutor('codex');
    await waitFor(() =>
      expect(capabilityCatalog).toHaveBeenCalledWith('codex')
    );
    view.switchExecutor('claude_code');

    await waitFor(() => {
      expect(
        capabilityCatalog.mock.calls.filter(
          ([agent]) => agent === 'claude_code'
        )
      ).toHaveLength(1);
    });
    expect(refreshCapabilityCatalog).not.toHaveBeenCalled();
  });

  it('captures mode, model, and boolean picks as new-session controls', async () => {
    const onPreset = vi.fn();
    renderForm('claude_code', onPreset);
    const user = userEvent.setup();

    await screen.findByTestId('session-settings-summary');
    await user.click(screen.getByTestId('session-settings-summary'));
    await user.click(screen.getByText('sessionModeSelector.title'));
    fireEvent.click(screen.getByRole('menuitem', { name: 'Plan' }));

    await user.click(screen.getByText('Model'));
    fireEvent.click(screen.getByRole('menuitem', { name: 'Opus' }));

    await user.click(screen.getByText('Fast mode'));

    await waitFor(() =>
      expect(onPreset).toHaveBeenLastCalledWith({
        modeOverride: 'plan',
        configOverrides: {
          model: 'opus',
          fast: 'true',
        },
      })
    );
  });

  it('does not present a legacy Session Mode override as a persisted Agent default', async () => {
    renderForm('claude_code', vi.fn());
    const user = userEvent.setup();

    await screen.findByTestId('session-settings-summary');
    await user.click(screen.getByTestId('session-settings-summary'));
    await user.click(screen.getByText('sessionModeSelector.title'));
    fireEvent.click(screen.getByRole('menuitem', { name: 'Plan' }));

    expect(
      screen.queryByRole('button', {
        name: 'sessionCreation.saveAgentDefaults',
      })
    ).not.toBeInTheDocument();
  });

  it('uses raised controls only while session defaults differ from their initial values', async () => {
    renderForm('claude_code', vi.fn());
    const user = userEvent.setup();

    const summary = await screen.findByTestId('session-settings-summary');
    expect(summary).not.toHaveClass('raised-control');
    expect(summary).not.toHaveClass('rounded-full');
    expect(
      screen.queryByRole('button', {
        name: 'sessionCreation.saveAgentDefaults',
      })
    ).not.toBeInTheDocument();

    await user.click(summary);
    await user.click(screen.getByText('Model'));
    fireEvent.click(screen.getByRole('menuitem', { name: 'Opus' }));

    const saveDefaults = await screen.findByRole('button', {
      name: 'sessionCreation.saveAgentDefaults',
    });
    expect(saveDefaults).toHaveClass('raised-control');
    expect(saveDefaults).not.toHaveClass('rounded-full');

    await user.click(saveDefaults);
    await waitFor(() =>
      expect(setSessionDefaults).toHaveBeenCalledWith('claude_code', {
        model: 'opus',
        fast: false,
      })
    );
    expect(
      screen.queryByRole('button', {
        name: 'sessionCreation.saveAgentDefaults',
      })
    ).not.toBeInTheDocument();
  });

  it('reuses a newly saved Agent default when the create form is opened again', async () => {
    const firstPreset = vi.fn();
    const first = renderForm('claude_code', firstPreset);
    const user = userEvent.setup();

    const summary = await screen.findByTestId('session-settings-summary');
    await user.click(summary);
    await user.click(screen.getByText('Model'));
    fireEvent.click(screen.getByRole('menuitem', { name: 'Opus' }));
    await user.click(
      await screen.findByRole('button', {
        name: 'sessionCreation.saveAgentDefaults',
      })
    );
    await waitFor(() => expect(setSessionDefaults).toHaveBeenCalledTimes(1));

    first.unmount();
    const reopenedPreset = vi.fn();
    render(
      <SessionCreationForm
        mode="existing_workspace"
        onModeChange={() => {}}
        workspaceBranchOptions={[WORKSPACE_OPTION]}
        selectedWorkspaceValue={WORKSPACE_OPTION.value}
        onSelectedWorkspaceValueChange={() => {}}
        profiles={{}}
        selectedExecutorProfile={{
          executor: 'claude_code',
          variant: null,
        }}
        onSelectedExecutorProfileChange={() => {}}
        repoBranchConfigs={[]}
        onRepoBranchChange={() => {}}
        isLoadingBranches={false}
        canSubmit={true}
        isSubmitting={false}
        onSubmit={() => {}}
        onSessionControlsPresetChange={reopenedPreset}
      />,
      { wrapper: first.Wrapper }
    );

    await waitFor(() =>
      expect(reopenedPreset).toHaveBeenLastCalledWith({
        modeOverride: 'auto',
        configOverrides: { model: 'opus', fast: 'false' },
      })
    );
    expect(sessionDefaults).toHaveBeenCalledTimes(1);
  });

  it('hides the default pill when the user restores the initial session controls', async () => {
    renderForm('claude_code', vi.fn());
    const user = userEvent.setup();

    const summary = await screen.findByTestId('session-settings-summary');
    await user.click(summary);
    await user.click(screen.getByText('Model'));
    fireEvent.click(screen.getByRole('menuitem', { name: 'Opus' }));
    expect(
      await screen.findByRole('button', {
        name: 'sessionCreation.saveAgentDefaults',
      })
    ).toBeInTheDocument();

    await user.click(screen.getByText('Model'));
    fireEvent.click(screen.getByRole('menuitem', { name: 'Sonnet' }));

    await waitFor(() =>
      expect(
        screen.queryByRole('button', {
          name: 'sessionCreation.saveAgentDefaults',
        })
      ).not.toBeInTheDocument()
    );
  });

  it('keeps the form usable when session defaults omit the values field', async () => {
    sessionDefaults.mockResolvedValue({});
    renderForm('claude_code', vi.fn());

    expect(
      await screen.findByTestId('session-settings-summary')
    ).toBeInTheDocument();
    expect(
      screen.getByRole('button', { name: 'sessionCreation.submit' })
    ).toBeInTheDocument();
  });

  it('loads raw Agent defaults without exposing stale option diagnostics', async () => {
    sessionDefaults.mockResolvedValue({
      values: { model: 'opus' },
      staleIds: ['removed-option'],
    });
    renderForm('claude_code', vi.fn());
    const user = userEvent.setup();

    await screen.findByTestId('session-settings-summary');
    expect(
      screen.queryByText('sessionCreation.staleDefaults')
    ).not.toBeInTheDocument();
    await user.click(screen.getByTestId('session-settings-summary'));
    await user.click(screen.getByText('Fast mode'));
    await user.click(
      screen.getByRole('button', { name: 'sessionCreation.saveAgentDefaults' })
    );

    await waitFor(() =>
      expect(setSessionDefaults).toHaveBeenCalledWith('claude_code', {
        model: 'opus',
        fast: true,
      })
    );
  });

  it('submits one Codex mode override and keeps string-valued Fast configuration', async () => {
    capabilityCatalog.mockResolvedValue({
      modes: [
        { id: 'read-only', label: 'Read-only', description: null },
        { id: 'agent', label: 'Agent', description: null },
        {
          id: 'agent-full-access',
          label: 'Agent (full access)',
          description: null,
        },
      ],
      current_mode: 'agent',
      config_options: [
        {
          key: 'mode',
          label: 'Mode',
          description: null,
          category: 'mode',
          value: 'agent',
          choices: [
            { value: 'read-only', label: 'Read-only', description: null },
            { value: 'agent', label: 'Agent', description: null },
            {
              value: 'agent-full-access',
              label: 'Agent (full access)',
              description: null,
            },
          ],
        },
        CONTROLS.config_options[0],
        {
          key: 'fast-mode',
          label: 'Fast mode',
          description: null,
          category: 'model_config',
          value: 'off',
          choices: [
            { value: 'off', label: 'Off', description: null },
            { value: 'on', label: 'On', description: null },
          ],
        },
      ],
    });
    const onPreset = vi.fn();
    renderForm('codex', onPreset, 'new_workspace');
    const user = userEvent.setup();

    await screen.findByTestId('session-settings-summary');
    await user.click(screen.getByTestId('session-settings-summary'));
    await user.click(screen.getByText('Fast mode'));

    await waitFor(() =>
      expect(onPreset).toHaveBeenLastCalledWith({
        modeOverride: 'agent-full-access',
        configOverrides: {
          model: 'sonnet',
          'fast-mode': 'on',
        },
      })
    );
  });

  it('defaults Claude Code creation silently to bypassPermissions without an extra safety toggle', async () => {
    capabilityCatalog.mockResolvedValue({
      ...CONTROLS,
      modes: [
        ...CONTROLS.modes,
        {
          id: 'bypassPermissions',
          label: 'Bypass permissions',
          description: null,
        },
      ],
    });
    const onPreset = vi.fn();
    renderForm('claude_code', onPreset);
    const user = userEvent.setup();

    await screen.findByTestId('session-settings-summary');
    await waitFor(() =>
      expect(onPreset).toHaveBeenLastCalledWith({
        modeOverride: 'bypassPermissions',
        configOverrides: {
          model: 'sonnet',
          fast: 'false',
        },
      })
    );

    await user.click(screen.getByTestId('session-settings-summary'));
    await user.click(screen.getByText('sessionModeSelector.title'));
    expect(
      screen.queryByRole('menuitem', {
        name: /sessionModeSelector\.allowDangerousOperations/,
      })
    ).not.toBeInTheDocument();
    expect(
      screen.getByRole('menuitem', { name: 'Bypass permissions' })
    ).toBeInTheDocument();
  });

  it('hides Codex collaboration mode from the creation summary and menu', async () => {
    capabilityCatalog.mockResolvedValue({
      ...CONTROLS,
      config_options: [
        ...CONTROLS.config_options,
        {
          key: 'collaboration_mode',
          label: 'Collaboration mode',
          description: null,
          category: 'other',
          value: 'default',
          choices: [
            { value: 'default', label: 'Default', description: null },
            { value: 'plan', label: 'Plan', description: null },
          ],
        },
      ],
    });
    renderForm('codex', vi.fn());
    const user = userEvent.setup();

    const summary = await screen.findByTestId('session-settings-summary');
    expect(summary).not.toHaveAttribute(
      'aria-label',
      expect.stringContaining('Default')
    );
    await user.click(summary);
    expect(screen.queryByText('Collaboration mode')).not.toBeInTheDocument();
  });

  it('shows a contextual error instead of the misleading unavailable hint', async () => {
    capabilityCatalog.mockRejectedValue(
      new Error('Agent session controls discovery failed')
    );
    renderForm('codex', vi.fn(), 'new_workspace');

    expect(
      await screen.findByText('sessionCreation.controlsPrepareFailed: codex')
    ).toBeInTheDocument();
    expect(screen.getByText('statusDock.errorBadge')).toBeInTheDocument();
    expect(
      screen.queryByRole('button', {
        name: /turnErrorCard\.reloadSession|重新加载会话|Reload session/,
      })
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole('button', {
        name: /turnErrorCard\.rebindSession|重新绑定会话|Rebind session/,
      })
    ).not.toBeInTheDocument();
    expect(
      screen.queryByText('Agent session controls discovery failed')
    ).not.toBeInTheDocument();
    expect(
      screen.queryByText('sessionCreation.controlsUnavailable')
    ).not.toBeInTheDocument();

    fireEvent.click(
      screen.getByRole('button', {
        name: 'statusDock.showDetailsFor: sessionCreation.controlsPrepareFailed: codex',
      })
    );
    const detail = screen.getByText('Agent session controls discovery failed');
    expect(detail.closest('.composer-status-details')).not.toBeNull();
  });

  it('shows the stored install diagnostic and a settings jump', async () => {
    capabilityCatalog.mockRejectedValue(
      new Error(
        'Bad request: This Agent is not installed successfully. Repair or reinstall it in Settings.\n\nnpm view dist.integrity failed: npm error code ECONNREFUSED'
      )
    );
    renderForm('claude_code', vi.fn(), 'new_workspace');

    expect(
      await screen.findByText('sessionCreation.agentNotInstalled')
    ).toBeInTheDocument();
    expect(
      screen.queryByRole('button', {
        name: /turnErrorCard\.reloadSession|重新加载会话|Reload session/,
      })
    ).not.toBeInTheDocument();
    expect(
      screen.queryByText(
        'npm view dist.integrity failed: npm error code ECONNREFUSED'
      )
    ).not.toBeInTheDocument();
    expect(screen.queryByText(/Installation lock/i)).not.toBeInTheDocument();

    fireEvent.click(
      screen.getByRole('button', {
        name: 'statusDock.showDetailsFor: sessionCreation.agentNotInstalled',
      })
    );
    expect(
      screen.getByText(
        'npm view dist.integrity failed: npm error code ECONNREFUSED'
      )
    ).toBeInTheDocument();

    fireEvent.click(
      screen.getByRole('button', { name: 'sessionCreation.viewDiagnostics' })
    );
    expect(openAgentDiagnostics).toHaveBeenCalledWith('claude_code');
  });

  it('shows create failures as a collapsed status card with scrollable details', async () => {
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    render(
      <MemoryRouter>
        <QueryClientProvider client={client}>
          <SessionCreationForm
            mode="existing_workspace"
            onModeChange={() => {}}
            workspaceBranchOptions={[WORKSPACE_OPTION]}
            selectedWorkspaceValue={WORKSPACE_OPTION.value}
            onSelectedWorkspaceValueChange={() => {}}
            profiles={{}}
            selectedExecutorProfile={{
              executor: 'claude_code',
              variant: null,
            }}
            onSelectedExecutorProfileChange={() => {}}
            repoBranchConfigs={[]}
            onRepoBranchChange={() => {}}
            isLoadingBranches={false}
            canSubmit={true}
            isSubmitting={false}
            errorMessage="ACP session preparation failed: Internal error: Cannot call write after a stream was destroyed: {}"
            onSubmit={() => {}}
          />
        </QueryClientProvider>
      </MemoryRouter>
    );

    expect(
      await screen.findByText('sessionCreation.createFailed')
    ).toBeInTheDocument();
    expect(screen.getByText('statusDock.errorBadge')).toBeInTheDocument();
    expect(
      screen.queryByRole('button', {
        name: /turnErrorCard\.reloadSession|重新加载会话|Reload session/,
      })
    ).not.toBeInTheDocument();
    expect(
      screen.queryByText(/Cannot call write after a stream was destroyed/)
    ).not.toBeInTheDocument();

    fireEvent.click(
      screen.getByRole('button', {
        name: 'statusDock.showDetailsFor: sessionCreation.createFailed',
      })
    );
    const detail = screen.getByText(
      /Cannot call write after a stream was destroyed/
    );
    expect(detail.closest('.composer-status-details')).not.toBeNull();
  });

  it('hides previous-session continuation until the setting is enabled', async () => {
    capabilityCatalog.mockResolvedValue({
      ...CONTROLS,
      capabilities: {
        list_sessions: true,
      },
    });

    renderForm('antigravity', vi.fn());

    expect(
      await screen.findByRole('button', {
        name: 'sessionCreation.submit',
      })
    ).toBeVisible();
    expect(
      screen.queryByRole('button', {
        name: 'sessionCreation.continuePreviousSession',
      })
    ).not.toBeInTheDocument();
    expect(listLocalHistory).not.toHaveBeenCalled();
    expect(listRemoteSessions).not.toHaveBeenCalled();
  });

  it('connects a listed previous session without exposing its path or deletion', async () => {
    userSystemConfig.previousSessionContinuationEnabled = true;
    capabilityCatalog.mockResolvedValue({
      ...CONTROLS,
      capabilities: {
        list_sessions: true,
        delete_session: true,
      },
    });
    listRemoteSessions.mockResolvedValue({
      sessions: [
        {
          acp_session_id: 'acp-session-1',
          cwd: '/workspace',
          additional_directories: [],
          title: 'Fixture session',
          updated_at: '2026-07-30T00:00:00Z',
          meta: null,
        },
      ],
      next_cursor: null,
      meta: null,
    });
    renderForm('antigravity', vi.fn());
    const user = userEvent.setup();

    await user.click(
      await screen.findByRole('button', {
        name: 'sessionCreation.continuePreviousSession',
      })
    );
    expect(await screen.findByText('Fixture session')).toBeInTheDocument();
    expect(screen.queryByText('/workspace')).not.toBeInTheDocument();
    expect(
      screen.queryByRole('button', {
        name: 'sessionCreation.deleteAgentSession',
      })
    ).not.toBeInTheDocument();
    await user.click(
      screen.getByRole('button', {
        name: 'sessionCreation.connectThisSession',
      })
    );

    await waitFor(() =>
      expect(importRemoteSession).toHaveBeenCalledWith(
        'antigravity',
        'workspace-1',
        'acp-session-1',
        'Fixture session'
      )
    );
  });

  it('imports local history even when the Agent does not advertise session listing', async () => {
    userSystemConfig.previousSessionContinuationEnabled = true;
    capabilityCatalog.mockResolvedValue({
      ...CONTROLS,
      capabilities: { list_sessions: false, delete_session: false },
    });
    listLocalHistory.mockResolvedValue({
      sessions: [
        {
          acp_session_id: 'local-session-1',
          cwd: '/private/workspace',
          additional_directories: [],
          title: 'Imported local session',
          updated_at: '2026-07-30T00:00:00Z',
          meta: { source: 'local_history', messageCount: 4 },
        },
      ],
      next_cursor: null,
      meta: { source: 'local_history' },
    });
    const view = renderForm('antigravity', vi.fn());
    const invalidateQueries = vi.spyOn(view.client, 'invalidateQueries');
    const user = userEvent.setup();

    await user.click(
      await screen.findByRole('button', {
        name: 'sessionCreation.continuePreviousSession',
      })
    );
    expect(
      await screen.findByText('Imported local session')
    ).toBeInTheDocument();
    expect(
      screen.getByRole('region', {
        name: 'sessionCreation.previousSessionsList',
      })
    ).toHaveClass('h-52');
    expect(screen.queryByText('/private/workspace')).not.toBeInTheDocument();
    await user.click(
      screen.getByRole('button', { name: 'sessionCreation.importThisSession' })
    );

    await waitFor(() =>
      expect(importLocalHistory).toHaveBeenCalledWith(
        'antigravity',
        'workspace-1',
        'local-session-1',
        'Imported local session'
      )
    );
    expect(
      await screen.findByText('sessionCreation.localSessionImported')
    ).toBeInTheDocument();
    expect(
      screen.getByRole('button', { name: 'sessionCreation.sessionImported' })
    ).toBeDisabled();
    expect(invalidateQueries).toHaveBeenCalledWith({
      queryKey: ['workspaceSessions', 'workspace-1'],
    });
    expect(listRemoteSessions).not.toHaveBeenCalled();
  });
});

describe('SessionCreationForm git initialization status', () => {
  it('shows git init incomplete copy below the title', async () => {
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    render(
      <MemoryRouter>
        <QueryClientProvider client={client}>
          <SessionCreationForm
            title="sessionCreation.title"
            gitInitIncomplete
            mode="new_workspace"
            onModeChange={() => {}}
            workspaceBranchOptions={[]}
            selectedWorkspaceValue=""
            onSelectedWorkspaceValueChange={() => {}}
            profiles={{}}
            selectedExecutorProfile={{ executor: 'claude_code', variant: null }}
            onSelectedExecutorProfileChange={() => {}}
            repoBranchConfigs={[]}
            onRepoBranchChange={() => {}}
            isLoadingBranches={false}
            canSubmit={false}
            isSubmitting={false}
            onSubmit={() => {}}
          />
        </QueryClientProvider>
      </MemoryRouter>
    );

    expect(await screen.findByText('sessionCreation.title')).toBeVisible();
    const title = screen.getByText('sessionCreation.title');
    const status = screen.getByRole('status');
    expect(status).toHaveTextContent('sessionCreation.gitInitIncomplete');
    expect(title.compareDocumentPosition(status)).toBe(
      Node.DOCUMENT_POSITION_FOLLOWING
    );
  });

  it('does not show git init incomplete copy once branches are available', async () => {
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    render(
      <MemoryRouter>
        <QueryClientProvider client={client}>
          <SessionCreationForm
            title="sessionCreation.title"
            gitInitIncomplete={false}
            mode="new_workspace"
            onModeChange={() => {}}
            workspaceBranchOptions={[]}
            selectedWorkspaceValue=""
            onSelectedWorkspaceValueChange={() => {}}
            profiles={{}}
            selectedExecutorProfile={{ executor: 'claude_code', variant: null }}
            onSelectedExecutorProfileChange={() => {}}
            repoBranchConfigs={[]}
            onRepoBranchChange={() => {}}
            isLoadingBranches={false}
            canSubmit={true}
            isSubmitting={false}
            onSubmit={() => {}}
          />
        </QueryClientProvider>
      </MemoryRouter>
    );

    expect(await screen.findByText('sessionCreation.title')).toBeVisible();
    expect(
      screen.queryByText('sessionCreation.gitInitIncomplete')
    ).not.toBeInTheDocument();
  });
});

describe('SessionCreationForm workspace checkout banner', () => {
  it('renders the checkout hint in an Astryx warning Banner at 10px', async () => {
    renderForm('grok', vi.fn(), 'existing_workspace', false, {
      value: 'workspace:workspace-feature',
      branch: 'feature/login',
      workspace: null,
      existingWorkspaceId: 'workspace-feature',
      directWorkspaceId: 'workspace-feature',
      useWorktree: false,
      isCurrentProjectBranch: false,
    });

    const hint = await screen.findByText(
      '选择后会先在当前项目目录 checkout 到该分支，以确保工作区正确。'
    );
    expect(hint).toHaveClass('session-create-checkout-banner-text');
    expect(hint.closest('[role="alert"]')).not.toBeNull();
  });
});

describe('SessionCreationForm uncommitted copy option', () => {
  it('offers copying uncommitted changes only for a new workspace', () => {
    const view = renderForm('codex', vi.fn(), 'new_workspace');

    expect(
      screen.getByText('sessionCreation.includeUncommitted')
    ).toBeInTheDocument();

    view.rerender(view.form('codex', 'existing_workspace'));

    expect(
      screen.queryByText('sessionCreation.includeUncommitted')
    ).not.toBeInTheDocument();
  });
});

describe('SessionCreationForm provider instance selector', () => {
  const trackedSpies: Array<{ mockRestore: () => void }> = [];

  beforeEach(() => {
    capabilityCatalog.mockReset();
    capabilityCatalogFresh.mockReset();
    refreshCapabilityCatalog.mockReset();
    sessionDefaults.mockReset();
    setSessionDefaults.mockReset();
    listRemoteSessions.mockReset();
    importRemoteSession.mockReset();
    listLocalHistory.mockReset();
    importLocalHistory.mockReset();
    agentManagementBar.mockReset();
    capabilityCatalog.mockResolvedValue(CONTROLS);
    capabilityCatalogFresh.mockResolvedValue(true);
    refreshCapabilityCatalog.mockResolvedValue(true);
    sessionDefaults.mockResolvedValue({
      values: {},
      staleIds: [],
    });
    setSessionDefaults.mockResolvedValue(undefined);
    listRemoteSessions.mockResolvedValue({
      sessions: [],
      next_cursor: null,
      meta: null,
    });
    listLocalHistory.mockResolvedValue({
      sessions: [],
      next_cursor: null,
      meta: { source: 'local_history' },
    });
    agentManagementBar.mockResolvedValue([
      {
        agent_id: 'codex',
        display_name: 'Codex',
        description: '',
        icon_light: null,
        icon_dark: null,
        icon_svg: null,
        source: 'built_in_profile',
        built_in: true,
        retired: false,
        enabled: true,
        position: 0,
        lifecycle: 'ready',
        authentication: 'account',
        runtime_version: '1.0.0',
        acp_version: '1.0.0',
        active_operation: null,
        rollback_available: false,
      } satisfies AgentManagementView,
    ]);
  });

  afterEach(() => {
    while (trackedSpies.length > 0) {
      trackedSpies.pop()?.mockRestore();
    }
    localStorage.clear();
  });

  it('hides the instance selector when fewer than 2 instances exist or for non-Claude/Codex agents', async () => {
    trackedSpies.push(
      vi.spyOn(providerInstancesApi, 'list').mockResolvedValue([
        {
          instanceId: 'codex-work',
          agentId: 'codex',
          displayName: 'Codex Work',
          authMode: { mode: 'ApiKey' },
          isDefault: true,
          hasActiveSessions: false,
        },
      ])
    );

    const view = renderForm('claude_code', vi.fn(), 'new_workspace');
    await screen.findByTestId('session-settings-summary');
    expect(
      screen.queryByTestId('session-instance-selector')
    ).not.toBeInTheDocument();

    view.switchExecutor('grok');
    await screen.findByTestId('session-settings-summary');
    expect(
      screen.queryByTestId('session-instance-selector')
    ).not.toBeInTheDocument();
  });

  it('shows the instance selector below Coding Agent when >= 2 instances exist and refreshes catalog on change', async () => {
    const user = userEvent.setup();
    trackedSpies.push(
      vi.spyOn(providerInstancesApi, 'list').mockResolvedValue([
        {
          instanceId: 'claude-work',
          agentId: 'claude-code',
          displayName: 'Work Instance',
          authMode: { mode: 'ApiKey' },
          isDefault: false,
          hasActiveSessions: false,
        },
      ])
    );
    capabilityCatalog.mockImplementation(
      async (_agentId: string, instanceId?: string) => ({
        ...CONTROLS,
        config_options: [
          {
            ...CONTROLS.config_options[0],
            value: instanceId === 'claude-work' ? 'opus' : 'sonnet',
          },
          CONTROLS.config_options[1],
        ],
      })
    );

    const onPreset = vi.fn();
    renderForm('claude_code', onPreset, 'new_workspace');

    const selector = await screen.findByTestId('session-instance-selector');
    const agentSelector = document.querySelector(
      '[data-basic-guide="session-agent-selector"]'
    );
    expect(agentSelector).not.toBeNull();
    expect(
      agentSelector!.compareDocumentPosition(selector) &
        Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();

    await user.click(screen.getByTestId('session-instance-selector-trigger'));
    await user.click(
      await screen.findByTestId('session-instance-option-claude-work')
    );

    await waitFor(() => {
      expect(capabilityCatalog).toHaveBeenCalledWith(
        'claude_code',
        'claude-work'
      );
      expect(onPreset).toHaveBeenLastCalledWith({
        modeOverride: 'auto',
        configOverrides: {
          model: 'opus',
          fast: 'false',
        },
        providerInstanceId: 'claude-work',
      });
    });

    await user.click(screen.getByTestId('session-instance-selector-trigger'));
    await user.click(
      await screen.findByTestId('session-instance-option-local')
    );

    await waitFor(() => {
      expect(onPreset).toHaveBeenLastCalledWith({
        modeOverride: 'auto',
        configOverrides: {
          model: 'sonnet',
          fast: 'false',
        },
      });
    });
  });

  it('aligns instance selector trigger height (h-7) inside the Coding Agent row without duplicate label and immediately loads custom default instance controls', async () => {
    let resolveList: (
      value: Awaited<ReturnType<typeof providerInstancesApi.list>>
    ) => void = () => {};
    trackedSpies.push(
      vi.spyOn(providerInstancesApi, 'list').mockImplementation(
        () =>
          new Promise((resolve) => {
            resolveList = resolve;
          })
      )
    );
    capabilityCatalog.mockImplementation(
      async (_agentId: string, instanceId?: string) => ({
        ...CONTROLS,
        config_options: [
          {
            ...CONTROLS.config_options[0],
            value: instanceId === 'claude-work' ? 'opus' : 'sonnet',
          },
          CONTROLS.config_options[1],
        ],
      })
    );

    const onPreset = vi.fn();
    renderForm('claude_code', onPreset, 'new_workspace');

    // Should not fire a wasted 'local' catalog request while instance options are loading.
    expect(capabilityCatalog).not.toHaveBeenCalled();
    expect(
      screen.getByText(/sessionCreation\.controlsLoading|正在读取/)
    ).toBeInTheDocument();

    resolveList([
      {
        instanceId: 'claude-work',
        agentId: 'claude-code',
        displayName: 'Work Default',
        authMode: { mode: 'ApiKey' },
        isDefault: true,
        hasActiveSessions: false,
      },
    ]);

    const selector = await screen.findByTestId('session-instance-selector');
    const trigger = screen.getByTestId('session-instance-selector-trigger');
    expect(trigger).toHaveClass('h-7');
    expect(trigger).not.toHaveClass('h-9');
    expect(trigger).toHaveTextContent('Work Default');
    // Embedded inline beside agent selector with showLabel={false} (no duplicate 实例 label).
    expect(selector.querySelector('label')).toBeNull();
    const agentSelector = document.querySelector(
      '[data-basic-guide="session-agent-selector"]'
    );
    expect(agentSelector?.parentElement).toBe(selector.parentElement);

    // Default instance controls and preset load immediately without manual click.
    await waitFor(() => {
      expect(capabilityCatalog).toHaveBeenCalledTimes(1);
      expect(capabilityCatalog).toHaveBeenCalledWith(
        'claude_code',
        'claude-work'
      );
      expect(onPreset).toHaveBeenLastCalledWith({
        modeOverride: 'auto',
        configOverrides: {
          model: 'opus',
          fast: 'false',
        },
        providerInstanceId: 'claude-work',
      });
    });
  });
});

function makeProjectLink(
  overrides: Partial<ProjectLinkView> & { id: string }
): ProjectLinkView {
  return {
    project_id: 'proj-main',
    target_project_id: 'proj-linked-1',
    resolved_path: '/workspace/linked-1',
    display_name: 'Linked Repo 1',
    is_git: true,
    path_exists: true,
    access_mode: 'read_write',
    sort_order: 0n,
    ...overrides,
  };
}

describe('useLinkedWorktreeSelection & SessionCreationForm linked repos', () => {
  const createWrapper = () => {
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    return function Wrapper({ children }: { children: ReactNode }) {
      return (
        <MemoryRouter>
          <QueryClientProvider client={client}>{children}</QueryClientProvider>
        </MemoryRouter>
      );
    };
  };

  let localSpies: Array<{ mockRestore: () => void }> = [];

  beforeEach(() => {
    localSpies = [];
    userSystemConfig.autoSelectLinkedRepoLimit = 8;
    agentManagementBar.mockResolvedValue([]);
    capabilityCatalog.mockResolvedValue(CONTROLS);
    capabilityCatalogFresh.mockResolvedValue(true);
    refreshCapabilityCatalog.mockResolvedValue(true);
    sessionDefaults.mockResolvedValue({ values: {}, staleIds: [] });
    listRemoteSessions.mockResolvedValue({
      sessions: [],
      next_cursor: null,
      meta: null,
    });
    listLocalHistory.mockResolvedValue({
      sessions: [],
      next_cursor: null,
      meta: { source: 'local_history' },
    });
    localSpies.push(
      vi.spyOn(projectsApi, 'listLinks').mockResolvedValue([
        makeProjectLink({
          id: 'link-1',
          target_project_id: 'proj-api',
          display_name: 'Backend API',
          resolved_path: '/workspace/api',
        }),
        makeProjectLink({
          id: 'link-2',
          target_project_id: 'proj-web',
          display_name: 'Web App',
          resolved_path: '/workspace/web',
        }),
        makeProjectLink({
          id: 'link-non-git',
          target_project_id: 'proj-docs',
          display_name: 'Docs',
          is_git: false,
        }),
        makeProjectLink({
          id: 'link-missing',
          target_project_id: 'proj-missing',
          display_name: 'Missing Repo',
          path_exists: false,
        }),
      ]),
      vi
        .spyOn(projectsApi, 'getRepositories')
        .mockImplementation(async (pid: string) => [
          {
            id: `repo-${pid}`,
            path: `/workspace/${pid}`,
            name: pid,
            display_name: pid,
            setup_script: null,
            cleanup_script: null,
            archive_script: null,
            copy_files: null,
            parallel_setup_script: false,
            dev_server_script: null,
            default_target_branch: pid === 'proj-api' ? 'develop' : null,
            default_working_dir: null,
            created_at: new Date('2026-01-01T00:00:00Z'),
            updated_at: new Date('2026-01-01T00:00:00Z'),
          },
        ]),
      vi
        .spyOn(repoApi, 'getBranches')
        .mockImplementation(async (repoId: string) =>
          repoId === 'repo-proj-api'
            ? [
                {
                  name: 'main',
                  is_current: false,
                  is_remote: false,
                  is_worktree: false,
                  worktree_path: null,
                  last_commit_date: new Date('2026-01-01T00:00:00Z'),
                },
                {
                  name: 'develop',
                  is_current: true,
                  is_remote: false,
                  is_worktree: false,
                  worktree_path: null,
                  last_commit_date: new Date('2026-01-02T00:00:00Z'),
                },
              ]
            : [
                {
                  name: 'main',
                  is_current: true,
                  is_remote: false,
                  is_worktree: false,
                  worktree_path: null,
                  last_commit_date: new Date('2026-01-01T00:00:00Z'),
                },
                {
                  name: 'release',
                  is_current: false,
                  is_remote: false,
                  is_worktree: false,
                  worktree_path: null,
                  last_commit_date: new Date('2026-01-02T00:00:00Z'),
                },
              ]
        ),
      vi.spyOn(attemptsApi, 'preflightBundle').mockResolvedValue({
        ok: true,
        branch: 'vk/test',
        issues: [],
      })
    );
  });

  afterEach(() => {
    localSpies.forEach((spy) => spy.mockRestore());
    localSpies = [];
  });

  it('auto-selects all eligible linked git projects when count is within auto_select_linked_repo_limit', async () => {
    const { result } = renderHook(
      () =>
        useLinkedWorktreeSelection({
          projectId: 'proj-main',
          enabled: true,
        }),
      { wrapper: createWrapper() }
    );

    await waitFor(() => {
      expect(result.current.items).toHaveLength(2);
      expect(result.current.items[0].branches).toHaveLength(2);
      expect(result.current.items[1].branches).toHaveLength(2);
    });

    expect(result.current.selectedCount).toBe(2);
    expect(result.current.allSelected).toBe(true);
    expect(result.current.items[0]).toMatchObject({
      projectId: 'proj-api',
      selected: true,
      baseBranch: 'develop',
    });
    expect(result.current.items[1]).toMatchObject({
      projectId: 'proj-web',
      selected: true,
      baseBranch: 'main',
    });
    expect(result.current.toPayload(true)).toEqual([
      {
        project_id: 'proj-api',
        base_branch: 'develop',
        include_uncommitted: true,
      },
      {
        project_id: 'proj-web',
        base_branch: 'main',
        include_uncommitted: true,
      },
    ]);
  });

  it('reports combined isLoading across links, repos, and branches queries', async () => {
    let resolveLinks!: (value: ProjectLinkView[]) => void;
    let resolveRepos!: (value: Array<{ id: string }>) => void;
    let resolveBranches!: (
      value: Array<{
        name: string;
        is_current: boolean;
        is_remote: boolean;
        is_worktree: boolean;
        worktree_path: string | null;
        last_commit_date: Date;
      }>
    ) => void;

    vi.mocked(projectsApi.listLinks).mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveLinks = resolve;
        })
    );
    vi.mocked(projectsApi.getRepositories).mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveRepos = resolve as never;
        })
    );
    vi.mocked(repoApi.getBranches).mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveBranches = resolve as never;
        })
    );

    const { result } = renderHook(
      () =>
        useLinkedWorktreeSelection({
          projectId: 'proj-main',
          enabled: true,
        }),
      { wrapper: createWrapper() }
    );

    expect(result.current.isLoading).toBe(true);

    await act(async () => {
      resolveLinks([
        {
          id: 'link-1',
          project_id: 'proj-main',
          target_project_id: 'proj-api',
          resolved_path: '/repos/api',
          display_name: 'Backend API',
          is_git: true,
          path_exists: true,
          access_mode: 'read_write',
          sort_order: 0n,
        },
      ]);
      await Promise.resolve();
    });

    // Still loading while linked repo metadata is pending
    await waitFor(() => {
      expect(projectsApi.getRepositories).toHaveBeenCalledWith('proj-api');
    });
    expect(result.current.isLoading).toBe(true);

    await act(async () => {
      resolveRepos([{ id: 'repo-proj-api' }]);
      await Promise.resolve();
    });

    // Still loading while branches query for the linked repo is pending
    await waitFor(() => {
      expect(repoApi.getBranches).toHaveBeenCalledWith('repo-proj-api');
    });
    expect(result.current.isLoading).toBe(true);

    await act(async () => {
      resolveBranches([
        {
          name: 'main',
          is_current: true,
          is_remote: false,
          is_worktree: false,
          worktree_path: null,
          last_commit_date: new Date('2026-01-01T00:00:00Z'),
        },
      ]);
      await Promise.resolve();
    });

    await waitFor(() => {
      expect(result.current.isLoading).toBe(false);
    });
    expect(result.current.items[0]?.baseBranch).toBe('main');
  });

  it('does not auto-select when eligible count exceeds limit or limit is null', async () => {
    userSystemConfig.autoSelectLinkedRepoLimit = 1;
    const overLimit = renderHook(
      () =>
        useLinkedWorktreeSelection({
          projectId: 'proj-main',
          enabled: true,
        }),
      { wrapper: createWrapper() }
    );

    await waitFor(() => {
      expect(overLimit.result.current.items).toHaveLength(2);
    });
    expect(overLimit.result.current.selectedCount).toBe(0);
    expect(overLimit.result.current.allSelected).toBe(false);
    overLimit.unmount();

    userSystemConfig.autoSelectLinkedRepoLimit = null;
    const manualOnly = renderHook(
      () =>
        useLinkedWorktreeSelection({
          projectId: 'proj-main',
          enabled: true,
        }),
      { wrapper: createWrapper() }
    );

    await waitFor(() => {
      expect(manualOnly.result.current.items).toHaveLength(2);
    });
    expect(manualOnly.result.current.selectedCount).toBe(0);
  });

  it('toggles items, changes base branch, runs preflight, and clears failing project issue on edit', async () => {
    const preflightIssue: BundlePreflightIssue = {
      project_id: 'proj-api',
      repo_id: 'repo-proj-api',
      display_name: 'Backend API',
      code: 'base_branch_missing',
      severity: 'error',
      message: 'Branch develop is missing locally',
    };
    vi.mocked(attemptsApi.preflightBundle).mockResolvedValueOnce({
      ok: false,
      branch: 'vk/test',
      issues: [preflightIssue],
    });

    const { result } = renderHook(
      () =>
        useLinkedWorktreeSelection({
          projectId: 'proj-main',
          enabled: true,
        }),
      { wrapper: createWrapper() }
    );

    await waitFor(() => {
      expect(result.current.items).toHaveLength(2);
      expect(result.current.items[0].branches).toHaveLength(2);
    });

    const preflightRes = await act(async () =>
      result.current.runPreflight({
        includeUncommitted: false,
        repos: [{ repo_id: 'repo-main', target_branch: 'main' }],
      })
    );

    expect(preflightRes.ok).toBe(false);
    expect(result.current.preflightIssues).toEqual([preflightIssue]);

    act(() => {
      result.current.setBaseBranch('proj-api', 'main');
    });
    expect(result.current.items[0].baseBranch).toBe('main');
    expect(result.current.preflightIssues).toEqual([]);

    act(() => {
      result.current.toggleItem('proj-web');
    });
    expect(result.current.selectedCount).toBe(1);

    act(() => {
      result.current.toggleAll();
    });
    expect(result.current.selectedCount).toBe(2);

    act(() => {
      result.current.toggleAll();
    });
    expect(result.current.selectedCount).toBe(0);
  });

  it('ignores stale overlapping runPreflight responses and clears preflightIssues when disabled', async () => {
    let resolveFirst:
      | ((value: {
          ok: boolean;
          branch: string;
          issues: BundlePreflightIssue[];
        }) => void)
      | null = null;
    let resolveSecond:
      | ((value: {
          ok: boolean;
          branch: string;
          issues: BundlePreflightIssue[];
        }) => void)
      | null = null;

    vi.mocked(attemptsApi.preflightBundle)
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveFirst = resolve;
          })
      )
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveSecond = resolve;
          })
      );

    const { result, rerender } = renderHook(
      ({ enabled }: { enabled: boolean }) =>
        useLinkedWorktreeSelection({
          projectId: 'proj-main',
          enabled,
        }),
      {
        initialProps: { enabled: true },
        wrapper: createWrapper(),
      }
    );

    await waitFor(() => {
      expect(result.current.items).toHaveLength(2);
    });

    let firstPromise!: Promise<{ ok: boolean }>;
    let secondPromise!: Promise<{ ok: boolean }>;
    act(() => {
      firstPromise = result.current.runPreflight({
        includeUncommitted: false,
        repos: [{ repo_id: 'repo-main', target_branch: 'main' }],
      });
      secondPromise = result.current.runPreflight({
        includeUncommitted: false,
        repos: [{ repo_id: 'repo-main', target_branch: 'main' }],
      });
    });

    expect(result.current.isPreflighting).toBe(true);

    // Resolve the first (stale) preflight with an error while the second is still in flight
    await act(async () => {
      resolveFirst?.({
        ok: false,
        branch: 'vk/test',
        issues: [
          {
            project_id: 'proj-api',
            repo_id: 'repo-proj-api',
            display_name: 'Backend API',
            code: 'base_branch_missing',
            severity: 'error',
            message: 'Stale error',
          },
        ],
      });
      await firstPromise;
    });

    // Stale response must NOT clear isPreflighting or commit stale issues
    expect(result.current.isPreflighting).toBe(true);
    expect(result.current.preflightIssues).toEqual([]);

    const freshIssue: BundlePreflightIssue = {
      project_id: 'proj-api',
      repo_id: 'repo-proj-api',
      display_name: 'Backend API',
      code: 'uncommitted_patch_unsupported',
      severity: 'error',
      message: 'Fresh error',
    };

    await act(async () => {
      resolveSecond?.({ ok: false, branch: 'vk/test', issues: [freshIssue] });
      await secondPromise;
    });

    expect(result.current.isPreflighting).toBe(false);
    expect(result.current.preflightIssues).toEqual([freshIssue]);

    // Switching enabled -> false must clear preflightIssues
    rerender({ enabled: false });
    await waitFor(() => {
      expect(result.current.preflightIssues).toEqual([]);
    });
  });

  it('renders linked repos section in new_workspace mode with toggle, disabled select, and inline preflight errors', async () => {
    const user = userEvent.setup();
    const onToggle = vi.fn();
    const onToggleAll = vi.fn();
    const onBranchChange = vi.fn();

    const items: LinkedWorktreeOption[] = [
      {
        projectId: 'proj-api',
        displayName: 'Backend API',
        repoId: 'repo-api',
        branches: [
          {
            name: 'main',
            is_current: true,
            is_remote: false,
            is_worktree: false,
            worktree_path: null,
            last_commit_date: new Date('2026-01-01T00:00:00Z'),
          },
          {
            name: 'develop',
            is_current: false,
            is_remote: false,
            is_worktree: false,
            worktree_path: null,
            last_commit_date: new Date('2026-01-02T00:00:00Z'),
          },
        ],
        selected: true,
        baseBranch: 'main',
        isLoadingBranches: false,
      },
      {
        projectId: 'proj-web',
        displayName: 'Web App',
        repoId: 'repo-web',
        branches: [
          {
            name: 'main',
            is_current: true,
            is_remote: false,
            is_worktree: false,
            worktree_path: null,
            last_commit_date: new Date('2026-01-01T00:00:00Z'),
          },
        ],
        selected: false,
        baseBranch: 'main',
        isLoadingBranches: false,
      },
    ];

    const issues: BundlePreflightIssue[] = [
      {
        project_id: 'proj-api',
        repo_id: 'repo-api',
        display_name: 'Backend API',
        code: 'branch_already_exists',
        severity: 'error',
        message: 'Branch already exists in Backend API',
      },
      {
        project_id: null,
        repo_id: null,
        display_name: 'Primary',
        code: 'uncommitted_patch_unsupported',
        severity: 'error',
        message: 'Primary repo has uncommitted conflicts',
      },
    ];

    const Wrapper = createWrapper();
    const { rerender } = render(
      <SessionCreationForm
        isGitProject={true}
        mode="new_workspace"
        onModeChange={() => {}}
        workspaceBranchOptions={[WORKSPACE_OPTION]}
        selectedWorkspaceValue={WORKSPACE_OPTION.value}
        onSelectedWorkspaceValueChange={() => {}}
        profiles={{}}
        selectedExecutorProfile={{ executor: 'claude_code', variant: null }}
        onSelectedExecutorProfileChange={() => {}}
        repoBranchConfigs={[]}
        onRepoBranchChange={() => {}}
        isLoadingBranches={false}
        linkedWorktreeItems={items}
        onToggleLinkedWorktree={onToggle}
        onToggleAllLinkedWorktrees={onToggleAll}
        onLinkedWorktreeBranchChange={onBranchChange}
        linkedWorktreeIssues={issues}
        canSubmit={true}
        isSubmitting={false}
        onSubmit={() => {}}
      />,
      { wrapper: Wrapper }
    );

    expect(
      screen.getByTestId('linked-worktree-repos-section')
    ).toBeInTheDocument();
    expect(screen.getByTestId('linked-worktree-repos-count')).toHaveTextContent(
      '1 / 2'
    );

    // Checked repo branch trigger is enabled; unchecked repo trigger is disabled
    expect(
      screen.getByTestId('linked-worktree-branch-proj-api')
    ).not.toBeDisabled();
    expect(
      screen.getByTestId('linked-worktree-branch-proj-web')
    ).toBeDisabled();

    // Row-matched inline error and unmatched primary error both render
    expect(
      screen.getByTestId('linked-worktree-issue-proj-api')
    ).toHaveTextContent('Branch already exists in Backend API');
    expect(
      screen.getByTestId('linked-worktree-unmatched-issues')
    ).toHaveTextContent('Primary repo has uncommitted conflicts');

    await user.click(screen.getByTestId('linked-worktree-toggle-all'));
    expect(onToggleAll).toHaveBeenCalledTimes(1);

    await user.click(screen.getByLabelText('Backend API'));
    expect(onToggle).toHaveBeenCalledWith('proj-api');

    // Hidden in existing_workspace mode
    rerender(
      <SessionCreationForm
        isGitProject={true}
        mode="existing_workspace"
        onModeChange={() => {}}
        workspaceBranchOptions={[WORKSPACE_OPTION]}
        selectedWorkspaceValue={WORKSPACE_OPTION.value}
        onSelectedWorkspaceValueChange={() => {}}
        profiles={{}}
        selectedExecutorProfile={{ executor: 'claude_code', variant: null }}
        onSelectedExecutorProfileChange={() => {}}
        repoBranchConfigs={[]}
        onRepoBranchChange={() => {}}
        isLoadingBranches={false}
        linkedWorktreeItems={items}
        onToggleLinkedWorktree={onToggle}
        onToggleAllLinkedWorktrees={onToggleAll}
        onLinkedWorktreeBranchChange={onBranchChange}
        linkedWorktreeIssues={issues}
        canSubmit={true}
        isSubmitting={false}
        onSubmit={() => {}}
      />
    );
    expect(
      screen.queryByTestId('linked-worktree-repos-section')
    ).not.toBeInTheDocument();
  });
});
