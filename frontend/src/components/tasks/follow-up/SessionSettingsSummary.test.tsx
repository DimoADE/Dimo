import { fireEvent, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import type { AgentSessionConfigOption } from 'shared/types';
import { SessionSettingsSummary } from './SessionSettingsSummary';

const OPTIONS: AgentSessionConfigOption[] = [
  {
    key: 'model',
    label: 'Model',
    category: 'model',
    value: 'terra',
    choices: [
      { value: 'terra', label: '5.6 Terra' },
      { value: 'sol', label: '5.6 Sol' },
    ],
  },
  {
    key: 'fast_mode',
    label: 'Fast',
    value: false,
  },
  {
    key: 'reasoning_effort',
    label: '推理强度',
    category: 'thought_level',
    value: 'high',
    choices: [
      { value: 'medium', label: '中' },
      { value: 'high', label: '高' },
    ],
  },
];

const CODEX_FAST_OPTION: AgentSessionConfigOption = {
  key: 'fast-mode',
  label: 'Fast mode',
  category: 'model_config',
  value: 'off',
  choices: [
    { value: 'off', label: 'Off' },
    { value: 'on', label: 'On' },
  ],
};

describe('SessionSettingsSummary', () => {
  it('shows one mode control when Codex advertises equivalent session and config modes', async () => {
    const user = userEvent.setup();
    render(
      <SessionSettingsSummary
        sessionModes={{
          current: 'agent',
          modes: [
            { id: 'read-only', label: 'Read-only' },
            { id: 'agent', label: 'Agent' },
            { id: 'agent-full-access', label: '完全访问' },
          ],
        }}
        options={[
          {
            key: 'mode',
            label: 'Mode',
            category: 'mode',
            value: 'agent',
            choices: [
              { value: 'read-only', label: 'Read-only' },
              { value: 'agent', label: 'Agent' },
              { value: 'agent-full-access', label: '完全访问' },
            ],
          },
        ]}
        pending={{}}
        onSelectMode={vi.fn()}
        onSelectConfigOption={vi.fn()}
      />
    );

    expect(
      screen.getByRole('button', { name: '本次会话: Agent' })
    ).toBeInTheDocument();

    await user.click(screen.getByTestId('session-settings-summary'));
    expect(screen.getByText('会话模式')).toBeInTheDocument();
    expect(screen.queryByText('Mode')).not.toBeInTheDocument();
  });

  it('puts only Name and Reasoning Effort into the visible pill while keeping full settings in aria-label', () => {
    render(
      <SessionSettingsSummary
        agentIcon="claude_code"
        sessionModes={{
          current: 'plan',
          modes: [{ id: 'plan', label: 'Plan' }],
        }}
        options={[
          ...OPTIONS,
          {
            key: 'sandbox_network',
            label: 'Network',
            value: 'enabled',
            choices: [
              { value: 'disabled', label: 'Disabled' },
              { value: 'enabled', label: 'Enabled' },
            ],
          },
        ]}
        pending={{}}
        onSelectMode={vi.fn()}
        onSelectConfigOption={vi.fn()}
      />
    );

    const trigger = screen.getByRole('button', {
      name: '本次会话: Plan · 5.6 Terra · 高 · Enabled',
    });
    expect(trigger).toBeInTheDocument();
    expect(trigger).toHaveTextContent('5.6 Terra · 高');
    expect(trigger).not.toHaveTextContent('Plan');
    expect(trigger).not.toHaveTextContent('Enabled');
  });

  it('includes the active permission mode in the visible summary only when showPermissionInSummary is enabled', () => {
    const { rerender } = render(
      <SessionSettingsSummary
        sessionModes={{
          current: 'yolo',
          modes: [
            { id: 'ask', label: 'Ask' },
            { id: 'yolo', label: 'YOLO' },
          ],
        }}
        options={[
          ...OPTIONS,
          {
            key: 'sandbox_network',
            label: 'Network',
            value: 'enabled',
            choices: [
              { value: 'disabled', label: 'Disabled' },
              { value: 'enabled', label: 'Enabled' },
            ],
          },
        ]}
        pending={{}}
        onSelectMode={vi.fn()}
        onSelectConfigOption={vi.fn()}
        showPermissionInSummary
      />
    );

    const trigger = screen.getByTestId('session-settings-summary');
    expect(trigger).toHaveTextContent('YOLO · 5.6 Terra · 高');
    expect(trigger).not.toHaveTextContent('Enabled');

    rerender(
      <SessionSettingsSummary
        options={[
          ...OPTIONS,
          {
            key: 'approval_policy',
            label: 'Approval policy',
            category: 'permission',
            value: 'on-request',
            choices: [
              { value: 'on-request', label: 'On Request' },
              { value: 'never', label: 'Never' },
            ],
          },
        ]}
        pending={{}}
        onSelectConfigOption={vi.fn()}
        showPermissionInSummary
      />
    );

    expect(screen.getByTestId('session-settings-summary')).toHaveTextContent(
      'On Request · 5.6 Terra · 高'
    );
  });

  it('moves the Fast indicator onto the model or agent name without widening the summary', async () => {
    const user = userEvent.setup();
    const { container, rerender } = render(
      <SessionSettingsSummary
        options={[OPTIONS[0], CODEX_FAST_OPTION, OPTIONS[2]]}
        pending={{ 'fast-mode': 'on' }}
        onSelectConfigOption={vi.fn()}
      />
    );

    expect(
      screen.getByRole('button', {
        name: '本次会话: 5.6 Terra · 高 · Fast',
      })
    ).toBeInTheDocument();
    expect(screen.getByText('5.6 Terra')).toHaveClass(
      'composer-fast-model-flow'
    );
    expect(screen.getByTestId('session-settings-summary')).toHaveTextContent(
      '5.6 Terra · 高'
    );
    expect(container.querySelector('.lucide-zap')).not.toBeInTheDocument();

    await user.click(screen.getByTestId('session-settings-summary'));
    expect(screen.getByRole('switch', { name: 'Fast mode' })).toHaveAttribute(
      'aria-checked',
      'true'
    );

    rerender(
      <SessionSettingsSummary
        agentIcon="codex"
        options={[CODEX_FAST_OPTION, OPTIONS[2]]}
        pending={{ 'fast-mode': 'on' }}
        onSelectConfigOption={vi.fn()}
      />
    );
    expect(screen.getByText('Codex')).toHaveClass('composer-fast-model-flow');
    expect(screen.getByTestId('session-settings-summary')).toHaveTextContent(
      'Codex · 高'
    );
    expect(
      screen.getByTestId('session-settings-summary')
    ).not.toHaveTextContent('Fast');
  });

  it('opens option rows into hover flyout lists on hover and toggles Fast in place', async () => {
    const user = userEvent.setup();
    const onSelectConfigOption = vi.fn();
    render(
      <SessionSettingsSummary
        options={OPTIONS}
        pending={{}}
        onSelectConfigOption={onSelectConfigOption}
      />
    );

    await user.click(screen.getByRole('button', { name: /本次会话/ }));
    await user.hover(screen.getByText('Model'));
    await user.click(await screen.findByRole('menuitem', { name: '5.6 Sol' }));
    expect(onSelectConfigOption).toHaveBeenCalledWith('model', 'sol');

    await user.hover(screen.getByText('推理强度'));
    await user.click(await screen.findByRole('menuitem', { name: '中' }));
    expect(onSelectConfigOption).toHaveBeenCalledWith(
      'reasoning_effort',
      'medium'
    );

    await user.click(screen.getByRole('switch', { name: 'Fast' }));
    expect(onSelectConfigOption).toHaveBeenCalledWith('fast_mode', 'true');
  });

  it('toggles Codex string-valued Fast mode in place', async () => {
    const user = userEvent.setup();
    const onSelectConfigOption = vi.fn();
    render(
      <SessionSettingsSummary
        options={[OPTIONS[0], CODEX_FAST_OPTION]}
        pending={{}}
        onSelectConfigOption={onSelectConfigOption}
      />
    );

    await user.click(screen.getByRole('button', { name: /本次会话/ }));
    await user.click(screen.getByText('Fast mode'));

    expect(onSelectConfigOption).toHaveBeenCalledWith('fast-mode', 'on');
  });

  it('hides Codex collaboration mode and leaves it at the runtime default', () => {
    const onSelectConfigOption = vi.fn();
    render(
      <SessionSettingsSummary
        options={[
          {
            key: 'collaboration_mode',
            label: 'Collaboration mode',
            category: 'other',
            value: 'default',
            choices: [
              { value: 'default', label: 'Default' },
              { value: 'plan', label: 'Plan' },
            ],
          },
        ]}
        pending={{}}
        onSelectConfigOption={onSelectConfigOption}
      />
    );

    expect(
      screen.queryByTestId('session-settings-summary')
    ).not.toBeInTheDocument();
    expect(screen.queryByText('Collaboration mode')).not.toBeInTheDocument();
    expect(onSelectConfigOption).not.toHaveBeenCalled();
  });

  it('keeps advertised Max and Ultra distinct from Extra High', () => {
    render(
      <SessionSettingsSummary
        options={[
          {
            key: 'reasoning_effort',
            label: 'Reasoning effort',
            category: 'thought_level',
            value: 'ultra',
            choices: [
              { value: 'xhigh', label: 'Extra High' },
              { value: 'max', label: 'Max' },
              { value: 'ultra', label: 'Ultra' },
            ],
          },
        ]}
        pending={{}}
        onSelectConfigOption={vi.fn()}
      />
    );

    expect(screen.getByTestId('session-settings-summary')).toHaveAttribute(
      'aria-label',
      '本次会话: Ultra'
    );
  });

  it('keeps Agent-advertised default and high effort labels distinct', () => {
    render(
      <SessionSettingsSummary
        options={[
          {
            key: 'reasoning_effort',
            label: 'Reasoning effort',
            category: 'thought_level',
            value: 'default',
            choices: [
              { value: 'low', label: 'Low' },
              { value: 'high', label: 'High' },
              { value: 'default', label: 'Default' },
            ],
          },
        ]}
        pending={{}}
        onSelectConfigOption={vi.fn()}
      />
    );

    expect(screen.getByTestId('session-settings-summary')).toHaveAttribute(
      'aria-label',
      '本次会话: 默认'
    );
  });

  it('shows Agent full access as the compact 完全访问 label in the secondary mode list', async () => {
    const user = userEvent.setup();
    const onSelectMode = vi.fn();
    render(
      <SessionSettingsSummary
        sessionModes={{
          current: 'default',
          modes: [
            { id: 'default', label: 'Agent' },
            {
              id: 'bypassPermissions',
              label: 'Agent (Full Access)',
            },
          ],
        }}
        options={[]}
        pending={{}}
        onSelectMode={onSelectMode}
      />
    );

    await user.click(screen.getByRole('button', { name: '本次会话: Agent' }));
    await user.click(screen.getByText('会话模式'));
    await user.click(await screen.findByRole('menuitem', { name: '完全访问' }));

    expect(onSelectMode).toHaveBeenCalledWith('bypassPermissions');
  });

  it('renders the icon-only left AgentRail with a right detail card and closes hover flyouts when switching agents', async () => {
    const user = userEvent.setup();
    const onChangeExecutorProfile = vi.fn();
    render(
      <SessionSettingsSummary
        options={OPTIONS}
        pending={{}}
        onSelectConfigOption={vi.fn()}
        agentRail={{
          profiles: {},
          effectiveExecutorProfile: { executor: 'claude_code', variant: null },
          onChangeExecutorProfile,
          selectableAgents: [
            {
              agentId: 'claude_code',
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
          ],
        }}
      />
    );

    expect(screen.queryByRole('radiogroup')).not.toBeInTheDocument();

    await user.click(screen.getByTestId('session-settings-summary'));
    expect(
      screen.getByRole('radiogroup', { name: '切换 Agent' })
    ).toBeInTheDocument();
    const layeredShell = screen.getByTestId('session-settings-layered-shell');
    const railContainer = screen.getByTestId('session-settings-agent-rail');
    const detailCard = screen.getByTestId('session-settings-detail-card');
    const outerPopover = layeredShell.closest(
      '[data-floating-layer="popover"]'
    );
    expect(outerPopover).toHaveClass(
      'rounded-lg',
      'border',
      'border-border/80',
      'bg-popover'
    );
    expect(outerPopover).not.toHaveClass('border-2');
    expect(layeredShell).toHaveClass('flex', 'min-h-[9.5rem]', 'items-stretch');
    expect(railContainer).toHaveClass(
      'max-h-[min(214px,var(--radix-popover-content-available-height,214px))]',
      'overflow-y-auto',
      '[scrollbar-width:none]',
      '[&::-webkit-scrollbar]:hidden'
    );
    expect(railContainer).toHaveAttribute('data-overlay-scrollbar', 'off');
    expect(railContainer.parentElement).toHaveClass(
      'w-11',
      'border-r',
      'border-border/70',
      'bg-muted'
    );
    expect(detailCard).toHaveClass('bg-popover', 'flex-col');
    expect(within(detailCard).getByText('Claude Code')).toBeInTheDocument();
    expect(within(detailCard).getByText('Model')).toBeInTheDocument();

    await user.hover(within(detailCard).getByText('Model'));
    const solItem = await screen.findByRole('menuitem', { name: '5.6 Sol' });
    expect(solItem).toBeInTheDocument();
    expect(
      solItem.closest('[data-session-settings-submenu="true"]')
    ).toHaveClass('z-[10001]');

    // Dragging vertically inside the Agent rail scrolls it without accidentally switching Agents.
    railContainer.scrollTop = 20;
    fireEvent.pointerDown(railContainer, { button: 0, clientY: 100 });
    fireEvent.pointerMove(window, { clientY: 60 });
    expect(railContainer.scrollTop).toBe(60);
    fireEvent.pointerUp(window, { clientY: 60 });
    fireEvent.click(screen.getByRole('radio', { name: 'Codex' }));
    expect(onChangeExecutorProfile).not.toHaveBeenCalled();

    await user.click(screen.getByRole('radio', { name: 'Codex' }));
    expect(onChangeExecutorProfile).toHaveBeenCalledWith({
      executor: 'codex',
      variant: null,
    });
    expect(
      screen.queryByRole('menuitem', { name: '5.6 Sol' })
    ).not.toBeInTheDocument();
    expect(within(detailCard).getByText('Model')).toBeInTheDocument();
    expect(
      screen.getByRole('radiogroup', { name: '切换 Agent' })
    ).toBeInTheDocument();
  });

  it('stays mounted with the selected agent name when an agent advertises no session options', async () => {
    const user = userEvent.setup();
    render(
      <SessionSettingsSummary
        options={[]}
        pending={{}}
        agentRail={{
          profiles: {},
          effectiveExecutorProfile: { executor: 'codex', variant: null },
          onChangeExecutorProfile: vi.fn(),
          selectableAgents: [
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
          ],
        }}
      />
    );

    expect(
      screen.getByRole('button', { name: '本次会话: Codex' })
    ).toBeInTheDocument();

    await user.click(screen.getByTestId('session-settings-summary'));
    expect(screen.getByText('使用默认配置')).toBeInTheDocument();
    expect(screen.queryByText('下一条输入的上下文')).not.toBeInTheDocument();
  });

  it('renders a borderless summary trigger and keeps Agent switching enabled even when persona metadata is present', async () => {
    const user = userEvent.setup();
    const onChangeExecutorProfile = vi.fn();

    render(
      <SessionSettingsSummary
        options={OPTIONS}
        pending={{}}
        onSelectConfigOption={vi.fn()}
        dropdownAlign="end"
        persona={{
          name: '架构师小A',
          agentName: 'claude_code',
        }}
        agentRail={{
          profiles: {},
          effectiveExecutorProfile: {
            executor: 'CLAUDE_CODE' as never,
            variant: null,
          },
          onChangeExecutorProfile,
          selectableAgents: [
            {
              agentId: 'claude_code',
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
          ],
        }}
      />
    );

    const trigger = screen.getByTestId('session-settings-summary');
    expect(trigger).not.toHaveClass('raised-control');
    expect(trigger).not.toHaveAttribute('data-raised-selector');
    expect(trigger).toHaveClass('border-0', 'h-8', 'text-sm');
    expect(trigger.querySelector('.h-\\[18px\\].w-\\[18px\\]')).not.toBeNull();

    await user.click(trigger);

    const rail = screen.getByRole('radiogroup');
    expect(
      within(rail).getByRole('radio', { name: 'Claude Code' })
    ).toHaveAttribute('aria-checked', 'true');

    await user.click(within(rail).getByRole('radio', { name: 'Codex' }));
    expect(onChangeExecutorProfile).toHaveBeenCalledWith({
      executor: 'codex',
      variant: null,
    });
  });

  it('stays mounted when the only advertised control is an off boolean toggle', async () => {
    const user = userEvent.setup();
    const onSelectConfigOption = vi.fn();

    render(
      <SessionSettingsSummary
        options={[
          {
            key: 'fast_mode',
            label: 'Fast',
            value: false,
          },
        ]}
        pending={{}}
        onSelectConfigOption={onSelectConfigOption}
      />
    );

    const trigger = screen.getByTestId('session-settings-summary');
    expect(trigger).toBeInTheDocument();

    await user.click(trigger);
    await user.click(screen.getByText('Fast'));
    expect(onSelectConfigOption).toHaveBeenCalledWith('fast_mode', 'true');
  });

  it('renders the Instance selector row above session config only when >= 2 instances exist', async () => {
    const user = userEvent.setup();
    const onSelectInstance = vi.fn();

    const { rerender } = render(
      <SessionSettingsSummary
        options={OPTIONS}
        pending={{}}
        onSelectConfigOption={vi.fn()}
        providerInstanceConfig={{
          selectedInstanceId: 'local',
          options: [
            {
              instanceId: 'local',
              agentId: 'claude_code',
              displayName: '本地实例',
              isDefault: true,
              isLocal: true,
              raw: null,
            },
          ],
          onSelectInstance,
        }}
      />
    );

    await user.click(screen.getByTestId('session-settings-summary'));
    expect(
      screen.queryByTestId('session-settings-instance-trigger')
    ).not.toBeInTheDocument();

    rerender(
      <SessionSettingsSummary
        options={OPTIONS}
        pending={{}}
        onSelectConfigOption={vi.fn()}
        providerInstanceConfig={{
          selectedInstanceId: 'local',
          options: [
            {
              instanceId: 'local',
              agentId: 'claude_code',
              displayName: '本地实例',
              isDefault: true,
              isLocal: true,
              raw: null,
            },
            {
              instanceId: 'claude-work',
              agentId: 'claude_code',
              displayName: 'Work Instance',
              isDefault: false,
              isLocal: false,
              raw: {
                instanceId: 'claude-work',
                agentId: 'claude-code',
                displayName: 'Work Instance',
                authMode: { mode: 'ApiKey' },
                isDefault: false,
              },
            },
          ],
          onSelectInstance,
        }}
      />
    );

    const instanceTrigger = screen.getByTestId(
      'session-settings-instance-trigger'
    );
    const modelRow = screen.getByText('Model');
    expect(
      instanceTrigger.compareDocumentPosition(modelRow) &
        Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();

    await user.click(instanceTrigger);
    const workOption = await screen.findByTestId(
      'session-settings-instance-option-claude-work'
    );
    fireEvent.click(workOption);
    expect(onSelectInstance).toHaveBeenCalledWith('claude-work');
  });

  it('opens provider/model catalogs as a hover provider list, then that provider’s models on hover', async () => {
    const user = userEvent.setup();
    const onSelectConfigOption = vi.fn();
    render(
      <SessionSettingsSummary
        options={[
          {
            key: 'model',
            label: 'Model',
            category: 'model',
            value: 'google/gemini-2.5-flash',
            choices: [
              {
                value: 'google/gemini-2.5-flash',
                label: 'google/Gemini 2.5 Flash',
              },
              {
                value: 'google/gemini-2.5-pro',
                label: 'google/Gemini 2.5 Pro',
              },
              { value: 'opencode/beam-free', label: 'opencode/Beam Free' },
              {
                value: 'dimo-modelrouter/deepseek-v4-pro',
                label: 'dimo-modelrouter/deepseek-v4-pro',
              },
            ],
          },
        ]}
        pending={{}}
        onSelectConfigOption={onSelectConfigOption}
      />
    );

    await user.click(screen.getByRole('button', { name: /本次会话/ }));
    await user.hover(screen.getByText('Model'));

    expect(
      await screen.findByTestId('model-provider-google')
    ).toBeInTheDocument();
    expect(screen.getByTestId('model-provider-opencode')).toBeInTheDocument();
    expect(
      screen.getByTestId('model-provider-dimo-modelrouter')
    ).toBeInTheDocument();
    expect(
      screen.queryByRole('menuitem', { name: 'Gemini 2.5 Flash' })
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole('menuitem', { name: 'google/Gemini 2.5 Flash' })
    ).not.toBeInTheDocument();

    await user.hover(screen.getByTestId('model-provider-google'));

    const flash = await screen.findByRole('menuitem', {
      name: 'Gemini 2.5 Flash',
    });
    expect(
      screen.getByRole('menuitem', { name: 'Gemini 2.5 Pro' })
    ).toBeInTheDocument();
    expect(
      screen.queryByRole('menuitem', { name: 'Beam Free' })
    ).not.toBeInTheDocument();

    await user.click(flash);
    expect(onSelectConfigOption).toHaveBeenCalledWith(
      'model',
      'google/gemini-2.5-flash'
    );
  });
});
