import { createElement } from 'react';
import { render, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import {
  EditorType,
  SoundFile,
  ThemeMode,
  type AgentManagementView,
  type Config,
  type Environment,
} from 'shared/types';

import { agentManagementApi } from '@/features/agent-management';
import {
  configApi,
  frontendPreferencesApi,
  hostClientApi,
  hostTunnelApi,
  webServiceApi,
} from '@/lib/api';
import {
  configureBackendTransport,
  fallbackDesktopTransport,
} from '@/lib/backendTransport';
import { getBackendTransport } from '@/lib/transport';

import {
  ACCOUNT_TOKEN_STORAGE_KEY,
  AccountError,
  DESKTOP_SHARED_ACCOUNT_OWNER_KEY,
  DESKTOP_SHARED_ACCOUNT_TOKEN_KEY,
  accountApi,
  resolveProfileBoundAccount,
} from './account';
import {
  ACCOUNT_HOST_CONFIGS_STORAGE_KEY,
  AccountHostConfigSyncBridge,
  extractPortableUserConfig,
  importHostConfigToCurrentHost,
  mergePortableUserConfigOntoTarget,
  reconcileRemoteHostAccount,
  removeSavedAccountHostConfig,
  resetAccountHostConfigsForTests,
  syncAccountHostConfigs,
  syncCurrentHostRelayLease,
  type AccountHostConfigSnapshot,
} from './accountHostConfigs';
import { resetAccountOverviewCache } from './useDimoAccount';

vi.mock('@/components/ConfigProvider', () => ({
  useUserSystem: () => ({ config: null, loading: true }),
}));

vi.mock('@/lib/transport', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/transport')>();
  return {
    ...actual,
    getBackendTransport: vi.fn(() => ({
      environment: 'desktop' as const,
      call: vi.fn(),
      listen: vi.fn(async () => () => {}),
    })),
  };
});

function makeEnvironment(overrides: Partial<Environment> = {}): Environment {
  return {
    os_type: 'Windows',
    os_version: '11',
    os_architecture: 'x86_64',
    bitness: '64-bit',
    ...overrides,
  };
}

function makeConfig(overrides: Partial<Config> = {}): Config {
  return {
    config_version: 'v8',
    theme: ThemeMode.DARK,
    executor_profile: {
      executor: 'CLAUDE_CODE',
      variant: null,
      model: null,
      fast_mode: null,
    },
    disclaimer_acknowledged: true,
    onboarding_acknowledged: true,
    notifications: {
      sound_enabled: true,
      push_enabled: true,
      sound_file: SoundFile.ABSTRACT_SOUND1,
      notify_when: 'unfocused',
    },
    editor: {
      editor_type: EditorType.VS_CODE,
      custom_command: 'C:\\Tools\\editor.exe',
      remote_ssh_host: null,
      remote_ssh_user: null,
    },
    github: {
      pat: 'ghp_secret_local_token',
      oauth_token: 'gho_secret_oauth',
      username: 'local-gh-user',
      primary_email: 'local@example.com',
      default_pr_base: 'main',
    },
    workspace_dir: 'C:\\Users\\local\\workspaces',
    last_app_version: '0.4.4',
    show_release_notes: true,
    language: 'ZH_HANS',
    git_branch_prefix: 'feat/',
    pr_auto_description_enabled: false,
    pr_auto_description_prompt: null,
    pr_auto_description_agent_id: '',
    pr_auto_description_mode: null,
    pr_auto_description_session_config: {},
    commit_reminder_enabled: false,
    commit_reminder_mode: 'smart',
    commit_reminder_line_threshold: 200,
    send_message_shortcut: 'Enter',
    prompt_enhancement_enabled: false,
    prompt_enhancement_model: '',
    prompt_enhancement_agent_id: '',
    prompt_enhancement_mode: null,
    prompt_enhancement_session_config: {},
    prompt_enhancement_prompt: null,
    compact_context_enabled: false,
    default_terminal_shell: 'pwsh.exe',
    files_changed_default_collapsed: false,
    ai_message_default_collapsed: false,
    hide_model_thinking: false,
    previous_session_continuation_enabled: false,
    continue_conversations_after_restart: true,
    auto_update_enabled: true,
    crash_reports_enabled: false,
    link_open_behavior: 'ExternalBrowser',
    multi_agent_enabled: true,
    multi_agent_depth_limit: 3,
    multi_agent_completed_cache_max_mb: 128,
    multi_agent_conversation_list_default_days: 7,
    multi_agent_delay_max_hours: 24,
    multi_agent_agent_defaults: {},
    mcp_exposure_mode: 'auto',
    agent_tooling_mode: 'hybrid_cli_first',
    message_send_mode: 'queue',
    collaboration_message_send_mode: null,
    worktree_settings: {
      auto_select_linked_repo_limit: 8,
      allow_primary_checkout_access: false,
      keep_unmerged_branches_on_cleanup: true,
      auto_cleanup_completed_enabled: true,
      auto_cleanup_inactive_enabled: true,
      auto_cleanup_inactive_days: 3,
      protect_uncommitted_changes: true,
    },
    ...overrides,
  };
}

function makeAgent(
  agentId: string,
  displayName: string,
  enabled: boolean,
  position: number,
  builtIn = true
): AgentManagementView {
  return {
    agent_id: agentId,
    display_name: displayName,
    description: `${displayName} agent`,
    icon_light: null,
    icon_dark: null,
    icon_svg: null,
    source: builtIn ? 'built_in_profile' : 'official_registry',
    built_in: builtIn,
    retired: false,
    enabled,
    position,
    lifecycle: 'ready',
    authentication: 'not_required',
    runtime_version: '1.0.0',
    acp_version: '1.0.0',
    active_operation: null,
    rollback_available: false,
  };
}

describe('accountHostConfigs', () => {
  const testUser = {
    displayName: '谢麟阁',
    username: 'xielinge',
    email: 'xielinge@vibex.dev',
  };

  beforeEach(() => {
    window.localStorage.clear();
    resetAccountOverviewCache();
    resetAccountHostConfigsForTests();
    vi.restoreAllMocks();
    vi.mocked(getBackendTransport).mockReturnValue({
      environment: 'desktop',
      call: vi.fn(),
      listen: vi.fn(async () => () => {}),
    });
  });

  it('strips non-portable credentials/paths and protects OS-specific shell/editor paths across OSes', () => {
    const macConfig = makeConfig({
      theme: ThemeMode.LIGHT,
      send_message_shortcut: 'ModifierEnter',
      compact_context_enabled: true,
      default_terminal_shell: '/bin/zsh',
      editor: {
        editor_type: EditorType.CUSTOM,
        custom_command: '/Applications/Zed.app/Contents/MacOS/cli',
        remote_ssh_host: null,
        remote_ssh_user: null,
      },
      workspace_dir: '/Users/alice/projects',
    });

    const portable = extractPortableUserConfig(macConfig);
    expect('workspace_dir' in portable).toBe(false);
    expect('github' in portable).toBe(false);
    expect('config_version' in portable).toBe(false);
    expect(portable.send_message_shortcut).toBe('ModifierEnter');
    expect(portable.compact_context_enabled).toBe(true);

    const windowsTarget = makeConfig({
      theme: ThemeMode.DARK,
      default_terminal_shell: 'pwsh.exe',
      workspace_dir: 'D:\\DimoWorktrees',
    });
    const mergedCrossOs = mergePortableUserConfigOntoTarget({
      targetConfig: windowsTarget,
      targetEnvironment: makeEnvironment({ os_type: 'Windows' }),
      sourceUserConfig: portable,
      sourceOsType: 'macOS',
    });

    expect(mergedCrossOs.theme).toBe(ThemeMode.LIGHT);
    expect(mergedCrossOs.send_message_shortcut).toBe('ModifierEnter');
    expect(mergedCrossOs.compact_context_enabled).toBe(true);
    // Preserves target Host's local workspace_dir, github credentials, and Windows shell/custom binary path
    expect(mergedCrossOs.workspace_dir).toBe('D:\\DimoWorktrees');
    expect(mergedCrossOs.github.pat).toBe('ghp_secret_local_token');
    expect(mergedCrossOs.default_terminal_shell).toBe('pwsh.exe');
    expect(mergedCrossOs.editor.editor_type).toBe(EditorType.CUSTOM);
    expect(mergedCrossOs.editor.custom_command).toBe('C:\\Tools\\editor.exe');

    // Same-OS migration applies default_terminal_shell and custom_command directly
    const mergedSameOs = mergePortableUserConfigOntoTarget({
      targetConfig: windowsTarget,
      targetEnvironment: makeEnvironment({ os_type: 'macOS' }),
      sourceUserConfig: portable,
      sourceOsType: 'macOS',
    });
    expect(mergedSameOs.default_terminal_shell).toBe('/bin/zsh');
    expect(mergedSameOs.editor.custom_command).toBe(
      '/Applications/Zed.app/Contents/MacOS/cli'
    );
  });

  it('automatically associates current Host settings and Agent enablement on login and merges remote snapshots', async () => {
    window.localStorage.setItem('dimo:ui-zoom', '1.15');
    window.localStorage.setItem('dimo:accent-color', 'indigo');
    window.localStorage.setItem(
      'dimo:kanban-canvas',
      JSON.stringify({ viewport: { x: 40, y: 80 } })
    );

    vi.spyOn(webServiceApi, 'getStatus').mockResolvedValue({
      running: false,
      port: 17891,
      address: null,
      token_configured: false,
      started_at: null,
      message: null,
      host_id: 'win-workstation-01',
    });

    vi.spyOn(configApi, 'getConfig').mockResolvedValue({
      config: makeConfig({ hide_model_thinking: true }),
      environment: makeEnvironment({
        os_type: 'Windows',
        os_architecture: 'x86_64',
      }),
      capabilities: {},
      executors: {},
    });

    vi.spyOn(agentManagementApi, 'bar').mockResolvedValue([
      makeAgent('CLAUDE_CODE', 'Claude Code', true, 0),
      makeAgent('CODEX', 'Codex', true, 1),
      makeAgent('GEMINI', 'Gemini CLI', false, 2),
    ]);

    const macBookSnapshot: AccountHostConfigSnapshot = {
      schemaVersion: 1,
      accountKey: 'xielinge',
      hostId: 'host:macbook-pro-m4',
      hostName: 'MacBook Pro M4',
      kind: 'ssh',
      osType: 'macOS',
      osArch: 'aarch64',
      updatedAt: '2026-11-10T10:00:00.000Z',
      fingerprint: 'v1_macbook',
      dimoSettings: {
        userConfig: { send_message_shortcut: 'ModifierEnter' },
        frontendPreferences: { ui_zoom: 1.25 },
      },
      agents: [
        {
          agentId: 'CLAUDE_CODE',
          displayName: 'Claude Code',
          enabled: true,
          position: 0,
          builtIn: true,
        },
      ],
    };

    const listCloudSpy = vi
      .spyOn(accountApi, 'listHostConfigs')
      .mockResolvedValue({ hosts: [macBookSnapshot] });
    const saveCloudSpy = vi
      .spyOn(accountApi, 'saveHostConfig')
      .mockRejectedValue(new AccountError('unsupported'));

    const synced = await syncAccountHostConfigs(testUser);

    expect(listCloudSpy).toHaveBeenCalledTimes(1);
    expect(saveCloudSpy).toHaveBeenCalledTimes(1);
    expect(synced).toHaveLength(2);
    expect(synced[0]?.hostId).toBe('host:win-workstation-01');
    expect(synced[0]?.dimoSettings.userConfig.hide_model_thinking).toBe(true);
    expect('github' in (synced[0]?.dimoSettings.userConfig ?? {})).toBe(false);
    expect(synced[0]?.dimoSettings.frontendPreferences.ui_zoom).toBe(1.15);
    expect(synced[0]?.dimoSettings.frontendPreferences.accent_color).toBe(
      'indigo'
    );
    // Project-transient kanban_canvas is excluded
    expect(
      'kanban_canvas' in (synced[0]?.dimoSettings.frontendPreferences ?? {})
    ).toBe(false);
    expect(synced[0]?.agents).toEqual([
      expect.objectContaining({ agentId: 'CLAUDE_CODE', enabled: true }),
      expect.objectContaining({ agentId: 'CODEX', enabled: true }),
      expect.objectContaining({ agentId: 'GEMINI', enabled: false }),
    ]);
    expect(synced[1]?.hostId).toBe('host:macbook-pro-m4');

    // Second sync with identical state skips redundant cloud push via fingerprint deduplication
    saveCloudSpy.mockClear();
    await syncAccountHostConfigs(testUser);
    expect(saveCloudSpy).not.toHaveBeenCalled();

    // Removing the other Host records a tombstone so stale cloud snapshots do not resurrect it
    vi.spyOn(accountApi, 'deleteHostConfig').mockResolvedValue({ ok: true });
    await removeSavedAccountHostConfig({
      user: testUser,
      hostId: 'host:macbook-pro-m4',
    });
    const afterRemove = await syncAccountHostConfigs(testUser);
    expect(afterRemove.map((h) => h.hostId)).toEqual([
      'host:win-workstation-01',
    ]);
    expect(
      window.localStorage.getItem(ACCOUNT_HOST_CONFIGS_STORAGE_KEY)
    ).toBeTruthy();
  });

  it('imports Dimo settings and Agent enablement/order onto the current Host without failing fast on missing Agents', async () => {
    vi.spyOn(webServiceApi, 'getStatus').mockResolvedValue({
      running: false,
      port: 17891,
      address: null,
      token_configured: false,
      started_at: null,
      message: null,
      host_id: 'target-linux-devbox',
    });

    const currentConfig = makeConfig({
      theme: ThemeMode.DARK,
      send_message_shortcut: 'Enter',
      compact_context_enabled: false,
      workspace_dir: '/home/dev/workspaces',
      default_terminal_shell: '/bin/bash',
    });

    vi.spyOn(configApi, 'getConfig').mockResolvedValue({
      config: currentConfig,
      environment: makeEnvironment({
        os_type: 'Linux',
        os_architecture: 'x86_64',
      }),
      capabilities: {},
      executors: {},
    });
    const saveConfigSpy = vi
      .spyOn(configApi, 'saveConfig')
      .mockImplementation(async (next) => next);

    vi.spyOn(agentManagementApi, 'bar').mockResolvedValue([
      makeAgent('CLAUDE_CODE', 'Claude Code', true, 0),
      makeAgent('CODEX', 'Codex', false, 1),
      makeAgent('GEMINI', 'Gemini CLI', true, 2),
    ]);
    const setEnabledSpy = vi
      .spyOn(agentManagementApi, 'setEnabled')
      .mockImplementation(async (agentId, enabled) =>
        makeAgent(agentId, agentId, enabled, 0)
      );
    const reorderSpy = vi
      .spyOn(agentManagementApi, 'reorder')
      .mockResolvedValue([]);

    vi.spyOn(accountApi, 'listHostConfigs').mockRejectedValue(
      new AccountError('unsupported')
    );
    vi.spyOn(accountApi, 'saveHostConfig').mockRejectedValue(
      new AccountError('unsupported')
    );

    const sourceSnapshot: AccountHostConfigSnapshot = {
      schemaVersion: 1,
      accountKey: 'xielinge',
      hostId: 'host:studio-mac',
      hostName: 'Studio Mac Ultra',
      kind: 'remote',
      osType: 'macOS',
      osArch: 'aarch64',
      updatedAt: '2026-11-11T08:00:00.000Z',
      fingerprint: 'v1_studio_mac',
      dimoSettings: {
        userConfig: {
          theme: ThemeMode.LIGHT,
          send_message_shortcut: 'ModifierEnter',
          compact_context_enabled: true,
          default_terminal_shell: '/opt/homebrew/bin/fish',
        },
        frontendPreferences: {
          ui_zoom: 1.2,
          mono_font: 'jetbrains-mono',
        },
      },
      agents: [
        {
          agentId: 'CODEX',
          displayName: 'Codex',
          enabled: true,
          position: 0,
          builtIn: true,
        },
        {
          agentId: 'CLAUDE_CODE',
          displayName: 'Claude Code',
          enabled: true,
          position: 1,
          builtIn: true,
        },
        {
          agentId: 'GEMINI',
          displayName: 'Gemini CLI',
          enabled: false,
          position: 2,
          builtIn: true,
        },
        {
          agentId: 'vendor.custom-acp',
          displayName: 'Custom ACP',
          enabled: true,
          position: 3,
          builtIn: false,
        },
      ],
    };

    const result = await importHostConfigToCurrentHost({
      user: testUser,
      source: sourceSnapshot,
      options: {
        includeSettings: true,
        includeAgents: true,
      },
    });

    expect(result).toEqual({
      appliedSettings: true,
      updatedAgentsCount: 2,
      skippedMissingAgentIds: ['vendor.custom-acp'],
      failedAgentIds: [],
    });

    expect(saveConfigSpy).toHaveBeenCalledTimes(1);
    const savedArg = saveConfigSpy.mock.calls[0]?.[0];
    expect(savedArg?.theme).toBe(ThemeMode.LIGHT);
    expect(savedArg?.send_message_shortcut).toBe('ModifierEnter');
    expect(savedArg?.compact_context_enabled).toBe(true);
    expect(savedArg?.workspace_dir).toBe('/home/dev/workspaces');
    expect(savedArg?.default_terminal_shell).toBe('/bin/bash');

    expect(window.localStorage.getItem('dimo:ui-zoom')).toBe('1.2');
    expect(window.localStorage.getItem('dimo:mono-font')).toBe(
      'jetbrains-mono'
    );

    // Only CODEX (false -> true) and GEMINI (true -> false) needed setEnabled calls
    expect(setEnabledSpy).toHaveBeenCalledTimes(2);
    expect(setEnabledSpy).toHaveBeenCalledWith('CODEX', true);
    expect(setEnabledSpy).toHaveBeenCalledWith('GEMINI', false);

    // Bar order updated to match source Host order for installed Agents
    expect(reorderSpy).toHaveBeenCalledWith(['CODEX', 'CLAUDE_CODE', 'GEMINI']);
  });

  it('only refreshes owner details for the current bound Host and never copies a token', async () => {
    const profile = {
      id: 'prof-bob',
      host_id: 'host-bob',
      origin: 'https://bob.test',
    };
    const get = vi.spyOn(frontendPreferencesApi, 'get').mockResolvedValue({});
    const update = vi
      .spyOn(frontendPreferencesApi, 'update')
      .mockResolvedValue({});
    const overview = vi.spyOn(accountApi, 'overviewWithToken');
    window.localStorage.setItem(ACCOUNT_TOKEN_STORAGE_KEY, 'local-token');
    await reconcileRemoteHostAccount(profile);
    expect(get).not.toHaveBeenCalled();
    expect(update).not.toHaveBeenCalled();

    vi.mocked(getBackendTransport).mockReturnValue({
      environment: 'remote-desktop',
      origin: profile.origin,
      call: vi.fn(),
    });
    vi.spyOn(hostClientApi, 'status').mockResolvedValue({
      connected: true,
      profile: {
        ...profile,
        connected: true,
        name: 'Bob',
        last_connected_at: null,
        needs_token: false,
        has_credential: true,
      },
      profiles: [],
    });
    const owner = { username: 'bob', displayName: 'Bob', avatarUrl: null };
    get.mockResolvedValue({
      [DESKTOP_SHARED_ACCOUNT_TOKEN_KEY]: 'other-token',
      [DESKTOP_SHARED_ACCOUNT_OWNER_KEY]: { ...owner, userId: 'private-id' },
    });
    await reconcileRemoteHostAccount({ ...profile, id: 'other' });
    expect(get).not.toHaveBeenCalled();
    await reconcileRemoteHostAccount(profile);
    expect(resolveProfileBoundAccount(profile)).toEqual(owner);
    expect(overview).not.toHaveBeenCalled();
    expect(localStorage.getItem(ACCOUNT_TOKEN_STORAGE_KEY)).toBe('local-token');
    get.mockRejectedValueOnce(new Error('offline'));
    await reconcileRemoteHostAccount(profile);
    expect(resolveProfileBoundAccount(profile)).toEqual(owner);
    get.mockResolvedValue({});
    await reconcileRemoteHostAccount(profile);
    expect(resolveProfileBoundAccount(profile)).toBeNull();
    expect(update).not.toHaveBeenCalled();
    expect(await syncCurrentHostRelayLease()).toBe(false);
    const list = vi.spyOn(accountApi, 'listHostConfigs');
    await syncAccountHostConfigs(testUser);
    expect(list).not.toHaveBeenCalled();
  });

  it('refreshes only the bound account display on remote changes and reconnects while signed out locally', async () => {
    let reconnected: ((generation: number) => void) | undefined;
    const stop = vi.fn();
    vi.mocked(getBackendTransport).mockReturnValue({
      environment: 'remote-desktop',
      call: vi.fn(),
      onReconnected: (callback) => {
        reconnected = callback;
        return stop;
      },
    });
    const profile = {
      id: 'profile-b',
      host_id: 'node-b',
      name: 'B',
      origin: 'https://b.test',
      connected: true,
      last_connected_at: null,
      needs_token: false,
      has_credential: true,
    };
    vi.spyOn(hostClientApi, 'status').mockResolvedValue({
      connected: true,
      profile,
      profiles: [profile],
    });
    const lease = vi
      .spyOn(hostTunnelApi, 'setAccountLease')
      .mockRejectedValue(new Error('unexpected local lease call'));
    const prefs = vi
      .spyOn(frontendPreferencesApi, 'get')
      .mockResolvedValue({
        [DESKTOP_SHARED_ACCOUNT_OWNER_KEY]: { username: 'alice' },
      });
    const view = render(createElement(AccountHostConfigSyncBridge));
    try {
      await waitFor(() =>
        expect(resolveProfileBoundAccount(profile)?.username).toBe('alice')
      );
      prefs.mockResolvedValue({
        [DESKTOP_SHARED_ACCOUNT_OWNER_KEY]: { username: 'bob' },
      });
      window.dispatchEvent(new Event('dimo://settings-file-changed'));
      await waitFor(() =>
        expect(resolveProfileBoundAccount(profile)?.username).toBe('bob')
      );
      prefs.mockResolvedValue({});
      reconnected?.(2);
      await waitFor(() =>
        expect(resolveProfileBoundAccount(profile)).toBeNull()
      );
      expect(lease).not.toHaveBeenCalled();
    } finally {
      view.unmount();
      configureBackendTransport(fallbackDesktopTransport);
    }
    expect(stop).toHaveBeenCalledOnce();
  });

  it('skips redundant relay lease minting on repeated syncs while >15m remain and renews on explicit syncCurrentHostRelayLease or near-expiry', async () => {
    window.localStorage.setItem(ACCOUNT_TOKEN_STORAGE_KEY, 'vbx_user_token_1');
    vi.spyOn(webServiceApi, 'getStatus').mockResolvedValue({
      running: true,
      port: 17891,
      address: '127.0.0.1:17891',
      token_configured: true,
      started_at: '2026-11-19T00:00:00Z',
      message: null,
      host_id: 'mac-studio-01',
    });
    vi.spyOn(configApi, 'getConfig').mockResolvedValue({
      config: makeConfig(),
      environment: makeEnvironment({
        os_type: 'macOS',
        os_architecture: 'aarch64',
      }),
      capabilities: {},
      executors: {},
    });
    vi.spyOn(agentManagementApi, 'bar').mockResolvedValue([]);
    vi.spyOn(accountApi, 'listHostConfigs').mockRejectedValue(
      new AccountError('unsupported')
    );
    vi.spyOn(accountApi, 'saveHostConfig').mockRejectedValue(
      new AccountError('unsupported')
    );
    const setLeaseSpy = vi
      .spyOn(hostTunnelApi, 'setAccountLease')
      .mockResolvedValue({
        enabled: true,
        saved: [],
        active_id: 'auto-quick-tunnel',
        pending: null,
        relay_state: 'connected',
        last_error: null,
      });

    let nowSeconds = Math.floor(Date.now() / 1000);
    const issueLeaseSpy = vi
      .spyOn(accountApi, 'issueRelayLease')
      .mockImplementation(async () => ({
        leaseToken: 'vbx_rly_v1.payload.sig',
        expiresAt: nowSeconds + 3600,
        relayHost: 'dimo-ai.com',
        relayPort: 443,
        tenantOrigin: 'https://dimo-ai.com/t/mac-studio-01',
        hostId: 'mac-studio-01',
        leaseVersion: 1,
      }));

    await syncAccountHostConfigs(testUser);
    expect(issueLeaseSpy).toHaveBeenCalledTimes(1);
    expect(setLeaseSpy).toHaveBeenCalledTimes(1);

    // Subsequent window-focus / preference syncs within the >15m window must NOT re-mint
    await syncAccountHostConfigs(testUser);
    await syncAccountHostConfigs(testUser);
    expect(issueLeaseSpy).toHaveBeenCalledTimes(1);

    // Explicit renewal (6-hour timer or HostTunnelPanel toggle) forces refresh
    await syncCurrentHostRelayLease();
    expect(issueLeaseSpy).toHaveBeenCalledTimes(2);

    // When <=15 minutes remain, syncAccountHostConfigs renews automatically
    issueLeaseSpy.mockResolvedValueOnce({
      leaseToken: 'vbx_rly_v1.short.sig',
      expiresAt: Math.floor(Date.now() / 1000) + 600,
      relayHost: 'dimo-ai.com',
      relayPort: 443,
      tenantOrigin: 'https://dimo-ai.com/t/mac-studio-01',
      hostId: 'mac-studio-01',
      leaseVersion: 2,
    });
    await syncCurrentHostRelayLease();
    expect(issueLeaseSpy).toHaveBeenCalledTimes(3);

    nowSeconds = Math.floor(Date.now() / 1000);
    await syncAccountHostConfigs(testUser);
    expect(issueLeaseSpy).toHaveBeenCalledTimes(4);
    expect(issueLeaseSpy).toHaveBeenLastCalledWith({
      hostId: 'host:mac-studio-01',
      hostName: 'Local Host',
      osType: 'macOS',
      osArch: 'aarch64',
    });
  });

  it('reports real hostname and stable machine fingerprint, pushes on agent toggle, and never overwrites agents with empty list on transient error', async () => {
    const machineFp = 'b'.repeat(64);
    vi.spyOn(webServiceApi, 'getStatus').mockResolvedValue({
      running: true,
      port: 17899,
      address: '127.0.0.1:17899',
      token_configured: true,
      started_at: '2026-11-24T00:00:00Z',
      message: null,
      host_id: 'stable-uuid-1234',
      host_name: 'DEV-WORKSTATION',
      machine_fingerprint: machineFp,
    });
    vi.spyOn(configApi, 'getConfig').mockResolvedValue({
      config: makeConfig(),
      environment: makeEnvironment({
        os_type: 'Windows',
        os_architecture: 'x86_64',
      }),
      capabilities: {},
      executors: {},
    });

    const invalidateSpy = vi.spyOn(agentManagementApi, 'invalidateBarCache');
    const barSpy = vi
      .spyOn(agentManagementApi, 'bar')
      .mockResolvedValueOnce([
        makeAgent('CLAUDE_CODE', 'Claude Code', true, 0),
        makeAgent('CODEX', 'Codex', false, 1),
      ])
      .mockResolvedValueOnce([
        makeAgent('CLAUDE_CODE', 'Claude Code', true, 0),
        makeAgent('CODEX', 'Codex', true, 1),
      ])
      .mockRejectedValueOnce(new Error('transient rpc failure'));

    vi.spyOn(accountApi, 'listHostConfigs').mockResolvedValue({ hosts: [] });
    const saveCloudSpy = vi
      .spyOn(accountApi, 'saveHostConfig')
      .mockResolvedValue({ ok: true });

    const first = await syncAccountHostConfigs(testUser);
    expect(invalidateSpy).toHaveBeenCalledTimes(1);
    expect(first[0]?.hostId).toBe('host:stable-uuid-1234');
    expect(first[0]?.hostName).toBe('DEV-WORKSTATION');
    expect(first[0]?.fingerprint).toBe(machineFp);
    expect(first[0]?.agents.find((a) => a.agentId === 'CODEX')?.enabled).toBe(
      false
    );
    expect(saveCloudSpy).toHaveBeenCalledTimes(1);

    // Toggling CODEX enabled must still trigger a cloud push even though machine fingerprint stays constant
    saveCloudSpy.mockClear();
    const second = await syncAccountHostConfigs(testUser);
    expect(invalidateSpy).toHaveBeenCalledTimes(2);
    expect(second[0]?.fingerprint).toBe(machineFp);
    expect(second[0]?.agents.find((a) => a.agentId === 'CODEX')?.enabled).toBe(
      true
    );
    expect(saveCloudSpy).toHaveBeenCalledTimes(1);
    const pushedSnapshot = saveCloudSpy.mock.calls[0]?.[0] as
      | AccountHostConfigSnapshot
      | undefined;
    expect(pushedSnapshot?.agents).toEqual([
      expect.objectContaining({ agentId: 'CLAUDE_CODE', enabled: true }),
      expect.objectContaining({ agentId: 'CODEX', enabled: true }),
    ]);

    // Transient bar() failure must not wipe existing synced agents with []
    saveCloudSpy.mockClear();
    const third = await syncAccountHostConfigs(testUser);
    expect(barSpy).toHaveBeenCalledTimes(3);
    expect(third[0]?.agents).toHaveLength(2);
    expect(saveCloudSpy).not.toHaveBeenCalled();
  });

  it('prunes non-current hosts deleted on the cloud instead of re-uploading them, and never overwrites other cloud hosts with stale local copies', async () => {
    const staleLocalHostSnapshot: AccountHostConfigSnapshot = {
      schemaVersion: 1,
      accountKey: 'xielinge',
      hostId: 'host:legacy-duplicate-local-host',
      hostName: 'Local Host',
      kind: 'local',
      osType: 'Windows',
      osArch: 'x86_64',
      updatedAt: '2026-11-20T08:00:00.000Z',
      fingerprint: 'v1_legacy_local',
      dimoSettings: {
        userConfig: { theme: ThemeMode.DARK },
        frontendPreferences: {},
      },
      agents: [],
    };
    const staleCachedMacSnapshot: AccountHostConfigSnapshot = {
      schemaVersion: 1,
      accountKey: 'xielinge',
      hostId: 'host:macbook-air',
      hostName: 'MacBook Air (stale local)',
      kind: 'local',
      osType: 'macOS',
      osArch: 'aarch64',
      updatedAt: '2026-11-25T12:00:00.000Z',
      fingerprint: 'v1_mac_stale',
      dimoSettings: {
        userConfig: { theme: ThemeMode.DARK },
        frontendPreferences: {},
      },
      agents: [],
    };
    const authoritativeCloudMacSnapshot: AccountHostConfigSnapshot = {
      ...staleCachedMacSnapshot,
      hostName: 'MacBook Air',
      updatedAt: '2026-11-24T12:00:00.000Z',
      fingerprint: 'v1_mac_cloud',
      dimoSettings: {
        userConfig: { theme: ThemeMode.LIGHT },
        frontendPreferences: {},
      },
    };

    window.localStorage.setItem(
      ACCOUNT_HOST_CONFIGS_STORAGE_KEY,
      JSON.stringify({
        version: 1,
        accounts: {
          xielinge: {
            hosts: {
              [staleLocalHostSnapshot.hostId]: staleLocalHostSnapshot,
              [staleCachedMacSnapshot.hostId]: staleCachedMacSnapshot,
            },
            deleted: {},
          },
        },
      })
    );

    vi.spyOn(webServiceApi, 'getStatus').mockResolvedValue({
      running: true,
      port: 17891,
      address: '127.0.0.1:17891',
      token_configured: true,
      started_at: '2026-11-24T00:00:00Z',
      message: null,
      host_id: 'current-pc-uuid',
      host_name: 'MY-DESKTOP',
    });
    vi.spyOn(configApi, 'getConfig').mockResolvedValue({
      config: makeConfig(),
      environment: makeEnvironment({
        os_type: 'Windows',
        os_architecture: 'x86_64',
      }),
      capabilities: {},
      executors: {},
    });
    vi.spyOn(agentManagementApi, 'bar').mockResolvedValue([
      makeAgent('CLAUDE_CODE', 'Claude Code', true, 0),
    ]);

    // Cloud no longer has `host:legacy-duplicate-local-host` (deleted on dimo-ai.com/account/security)
    vi.spyOn(accountApi, 'listHostConfigs').mockResolvedValue({
      hosts: [authoritativeCloudMacSnapshot],
    });
    const saveCloudSpy = vi
      .spyOn(accountApi, 'saveHostConfig')
      .mockResolvedValue({ ok: true });

    const first = await syncAccountHostConfigs(testUser);

    // First-time registration pushes ONLY the current host, never the deleted or remote host
    expect(saveCloudSpy).toHaveBeenCalledTimes(1);
    expect(
      (saveCloudSpy.mock.calls[0]?.[0] as AccountHostConfigSnapshot)?.hostId
    ).toBe('host:current-pc-uuid');

    // Deleted host is pruned from returned list and persisted localStorage; cloud copy wins for MacBook
    expect(first.map((item) => item.hostId)).toEqual([
      'host:current-pc-uuid',
      'host:macbook-air',
    ]);
    expect(first[1]?.hostName).toBe('MacBook Air');
    expect(first[1]?.dimoSettings.userConfig.theme).toBe(ThemeMode.LIGHT);

    const persistedRaw = window.localStorage.getItem(
      ACCOUNT_HOST_CONFIGS_STORAGE_KEY
    );
    expect(persistedRaw).toBeTruthy();
    const persisted = JSON.parse(persistedRaw!) as {
      accounts: Record<string, { hosts: Record<string, unknown> }>;
    };
    expect(
      Object.keys(persisted.accounts.xielinge?.hosts ?? {}).sort()
    ).toEqual(['host:current-pc-uuid', 'host:macbook-air']);

    // Subsequent sync (e.g. window focus) must not re-upload anything
    saveCloudSpy.mockClear();
    const second = await syncAccountHostConfigs(testUser);
    expect(second.map((item) => item.hostId)).toEqual([
      'host:current-pc-uuid',
      'host:macbook-air',
    ]);
    expect(saveCloudSpy).not.toHaveBeenCalled();
  });

  it('preserves cached non-current hosts when cloud fetch fails (offline safety) and syncs offline local edits once back online', async () => {
    const cachedMacSnapshot: AccountHostConfigSnapshot = {
      schemaVersion: 1,
      accountKey: 'xielinge',
      hostId: 'host:mac-studio',
      hostName: 'Mac Studio',
      kind: 'local',
      osType: 'macOS',
      osArch: 'aarch64',
      updatedAt: '2026-11-20T10:00:00.000Z',
      fingerprint: 'v1_mac_studio',
      dimoSettings: {
        userConfig: { theme: ThemeMode.LIGHT },
        frontendPreferences: {},
      },
      agents: [],
    };
    const initialCloudCurrent: AccountHostConfigSnapshot = {
      schemaVersion: 1,
      accountKey: 'xielinge',
      hostId: 'host:win-laptop',
      hostName: 'WIN-LAPTOP',
      kind: 'local',
      osType: 'Windows',
      osArch: 'x86_64',
      updatedAt: '2026-11-20T09:00:00.000Z',
      fingerprint: 'v1_win_old',
      dimoSettings: {
        userConfig: extractPortableUserConfig(
          makeConfig({ theme: ThemeMode.DARK })
        ),
        frontendPreferences: {},
      },
      agents: [
        {
          agentId: 'CLAUDE_CODE',
          displayName: 'Claude Code',
          enabled: true,
          position: 0,
          builtIn: true,
        },
      ],
    };

    window.localStorage.setItem(
      ACCOUNT_HOST_CONFIGS_STORAGE_KEY,
      JSON.stringify({
        version: 1,
        accounts: {
          xielinge: {
            hosts: {
              [cachedMacSnapshot.hostId]: cachedMacSnapshot,
              [initialCloudCurrent.hostId]: initialCloudCurrent,
            },
            deleted: {},
          },
        },
      })
    );

    vi.spyOn(webServiceApi, 'getStatus').mockResolvedValue({
      running: true,
      port: 17891,
      address: '127.0.0.1:17891',
      token_configured: true,
      started_at: '2026-11-24T00:00:00Z',
      message: null,
      host_id: 'win-laptop',
      host_name: 'WIN-LAPTOP',
    });
    vi.spyOn(configApi, 'getConfig').mockResolvedValue({
      config: makeConfig({ theme: ThemeMode.LIGHT }),
      environment: makeEnvironment({
        os_type: 'Windows',
        os_architecture: 'x86_64',
      }),
      capabilities: {},
      executors: {},
    });
    vi.spyOn(agentManagementApi, 'bar').mockResolvedValue([
      makeAgent('CLAUDE_CODE', 'Claude Code', true, 0),
    ]);

    const listCloudSpy = vi
      .spyOn(accountApi, 'listHostConfigs')
      .mockRejectedValueOnce(new AccountError('network'))
      .mockResolvedValueOnce({
        hosts: [initialCloudCurrent, cachedMacSnapshot],
      });
    const saveCloudSpy = vi
      .spyOn(accountApi, 'saveHostConfig')
      .mockRejectedValueOnce(new AccountError('network'))
      .mockResolvedValueOnce({ ok: true });

    // Offline sync: keeps cached Mac Studio locally and captures the local theme edit
    const offlineResult = await syncAccountHostConfigs(testUser);
    expect(offlineResult.map((item) => item.hostId)).toEqual([
      'host:win-laptop',
      'host:mac-studio',
    ]);
    expect(saveCloudSpy).toHaveBeenCalledTimes(1);

    // Back online: local cache already matches captured state, yet cloud still has DARK -> pushes LIGHT edit
    saveCloudSpy.mockClear();
    const onlineResult = await syncAccountHostConfigs(testUser);
    expect(listCloudSpy).toHaveBeenCalledTimes(2);
    expect(onlineResult.map((item) => item.hostId)).toEqual([
      'host:win-laptop',
      'host:mac-studio',
    ]);
    expect(saveCloudSpy).toHaveBeenCalledTimes(1);
    const pushed = saveCloudSpy.mock.calls[0]?.[0] as AccountHostConfigSnapshot;
    expect(pushed.hostId).toBe('host:win-laptop');
    expect(pushed.dimoSettings.userConfig.theme).toBe(ThemeMode.LIGHT);
  });

  it('never persists, uploads, or mints a relay lease for synthetic fallback host:local-desktop identity', async () => {
    window.localStorage.setItem(ACCOUNT_TOKEN_STORAGE_KEY, 'vbx_user_token_1');
    vi.spyOn(webServiceApi, 'getStatus').mockRejectedValue(
      new Error('sidecar starting up')
    );
    vi.spyOn(configApi, 'getConfig').mockResolvedValue({
      config: makeConfig(),
      environment: makeEnvironment(),
      capabilities: {},
      executors: {},
    });
    vi.spyOn(agentManagementApi, 'bar').mockResolvedValue([
      makeAgent('CLAUDE_CODE', 'Claude Code', true, 0),
    ]);
    vi.spyOn(accountApi, 'listHostConfigs').mockResolvedValue({ hosts: [] });
    const saveCloudSpy = vi
      .spyOn(accountApi, 'saveHostConfig')
      .mockResolvedValue({ ok: true });
    const issueLeaseSpy = vi.spyOn(accountApi, 'issueRelayLease');

    await syncAccountHostConfigs(testUser);
    expect(saveCloudSpy).not.toHaveBeenCalled();
    expect(issueLeaseSpy).not.toHaveBeenCalled();
    expect(await syncCurrentHostRelayLease()).toBe(false);
    expect(issueLeaseSpy).not.toHaveBeenCalled();

    const persistedRaw = window.localStorage.getItem(
      ACCOUNT_HOST_CONFIGS_STORAGE_KEY
    );
    const persisted = persistedRaw
      ? (JSON.parse(persistedRaw) as {
          accounts: Record<string, { hosts: Record<string, unknown> }>;
        })
      : null;
    expect(
      Object.keys(persisted?.accounts.xielinge?.hosts ?? {})
    ).not.toContain('host:local-desktop');
  });

  it('stops automatic relay lease retries after host_revoked and allows explicit manual retry', async () => {
    window.localStorage.setItem(ACCOUNT_TOKEN_STORAGE_KEY, 'vbx_user_token_1');
    vi.spyOn(webServiceApi, 'getStatus').mockResolvedValue({
      running: true,
      port: 17891,
      address: '127.0.0.1:17891',
      token_configured: true,
      started_at: '2026-11-24T00:00:00Z',
      message: null,
      host_id: 'revoked-host-01',
      host_name: 'REVOKED-PC',
    });
    vi.spyOn(configApi, 'getConfig').mockResolvedValue({
      config: makeConfig(),
      environment: makeEnvironment(),
      capabilities: {},
      executors: {},
    });
    vi.spyOn(agentManagementApi, 'bar').mockResolvedValue([]);
    vi.spyOn(accountApi, 'listHostConfigs').mockResolvedValue({ hosts: [] });
    vi.spyOn(accountApi, 'saveHostConfig').mockResolvedValue({ ok: true });
    const setLeaseSpy = vi
      .spyOn(hostTunnelApi, 'setAccountLease')
      .mockResolvedValue({
        enabled: false,
        saved: [],
        active_id: null,
        pending: null,
        relay_state: 'idle',
        last_error: null,
      });
    const issueLeaseSpy = vi
      .spyOn(accountApi, 'issueRelayLease')
      .mockRejectedValueOnce(new AccountError('host_revoked'))
      .mockResolvedValueOnce({
        leaseToken: 'vbx_rly_v1.recovered.sig',
        expiresAt: Math.floor(Date.now() / 1000) + 3600,
        relayHost: 'dimo-ai.com',
        relayPort: 443,
        tenantOrigin: 'https://dimo-ai.com/t/revoked-host-01',
        hostId: 'revoked-host-01',
        leaseVersion: 2,
      });

    // Initial sync receives host_revoked -> clears stored lease and records terminal failure
    await syncAccountHostConfigs(testUser);
    expect(issueLeaseSpy).toHaveBeenCalledTimes(1);
    expect(setLeaseSpy).toHaveBeenCalledWith(null);

    // Subsequent automatic syncs/renewals must NOT spin in a re-registration loop
    expect(
      await syncCurrentHostRelayLease({ force: true, automatic: true })
    ).toBe(false);
    await syncAccountHostConfigs(testUser, { forceSaveCurrent: true });
    expect(issueLeaseSpy).toHaveBeenCalledTimes(1);

    // Explicit manual renewal still works once user re-enables/retries
    expect(await syncCurrentHostRelayLease()).toBe(true);
    expect(issueLeaseSpy).toHaveBeenCalledTimes(2);
  });

  it('persists host_revoked from live host-tunnel-lease-rejected across power-resume/online/restarts and clears only on manual reconnect success', async () => {
    window.localStorage.setItem(ACCOUNT_TOKEN_STORAGE_KEY, 'vbx_user_token_1');
    const listeners = new Map<string, (payload: unknown) => void>();
    configureBackendTransport({
      environment: 'desktop',
      call: vi.fn(),
      listen: vi.fn(async (eventName, cb) => {
        listeners.set(eventName, cb as (payload: unknown) => void);
        return () => {
          listeners.delete(eventName);
        };
      }),
    });
    vi.spyOn(accountApi, 'overview').mockResolvedValue({
      user: testUser,
    } as never);
    vi.spyOn(webServiceApi, 'getStatus').mockResolvedValue({
      running: true,
      port: 17891,
      address: '127.0.0.1:17891',
      token_configured: true,
      started_at: '2026-11-24T00:00:00Z',
      message: null,
      host_id: 'live-revoked-host',
      host_name: 'WORK-PC',
    });
    let currentTheme = ThemeMode.DARK;
    vi.spyOn(configApi, 'getConfig').mockImplementation(async () => ({
      config: makeConfig({ theme: currentTheme }),
      environment: makeEnvironment(),
      capabilities: {},
      executors: {},
    }));
    vi.spyOn(agentManagementApi, 'bar').mockResolvedValue([
      makeAgent('CLAUDE_CODE', 'Claude Code', true, 0),
    ]);
    vi.spyOn(accountApi, 'listHostConfigs').mockResolvedValue({ hosts: [] });
    const saveCloudSpy = vi
      .spyOn(accountApi, 'saveHostConfig')
      .mockResolvedValue({ ok: true });
    vi.spyOn(hostTunnelApi, 'setAccountLease').mockResolvedValue({
      enabled: true,
      saved: [],
      active_id: 'auto-quick-tunnel',
      pending: null,
      relay_state: 'connected',
      last_error: null,
    });
    const issueLeaseSpy = vi
      .spyOn(accountApi, 'issueRelayLease')
      .mockResolvedValue({
        leaseToken: 'vbx_rly_v1.live.sig',
        expiresAt: Math.floor(Date.now() / 1000) + 3600,
        relayHost: 'dimo-ai.com',
        relayPort: 443,
        tenantOrigin: 'https://dimo-ai.com/t/live-revoked-host',
        hostId: 'live-revoked-host',
        leaseVersion: 1,
      });

    await syncAccountHostConfigs(testUser);
    expect(issueLeaseSpy).toHaveBeenCalledTimes(1);
    saveCloudSpy.mockClear();

    const view = render(createElement(AccountHostConfigSyncBridge));
    try {
      await waitFor(() =>
        expect(listeners.has('host-tunnel-lease-rejected')).toBe(true)
      );
      listeners.get('host-tunnel-lease-rejected')?.({
        ts: 1_700_000_000,
        reason: 'host_revoked',
      });

      await waitFor(() => {
        const persisted = JSON.parse(
          window.localStorage.getItem(ACCOUNT_HOST_CONFIGS_STORAGE_KEY) || '{}'
        ) as {
          accounts?: Record<
            string,
            { revokedHosts?: Record<string, { reason: string }> }
          >;
        };
        expect(
          persisted.accounts?.xielinge?.revokedHosts?.['host:live-revoked-host']
            ?.reason
        ).toBe('host_revoked');
      });

      // Automatic triggers (power resume, online, visibilitychange) must NOT re-mint
      listeners.get('system-power-resumed')?.(undefined);
      window.dispatchEvent(new Event('online'));
      document.dispatchEvent(new Event('visibilitychange'));
      expect(
        await syncCurrentHostRelayLease({ force: true, automatic: true })
      ).toBe(false);
      expect(issueLeaseSpy).toHaveBeenCalledTimes(1);
    } finally {
      view.unmount();
      configureBackendTransport(fallbackDesktopTransport);
    }

    // Simulate app restart (clear in-memory state while keeping localStorage)
    resetAccountHostConfigsForTests();
    currentTheme = ThemeMode.LIGHT;
    expect(
      await syncCurrentHostRelayLease({ force: true, automatic: true })
    ).toBe(false);
    await syncAccountHostConfigs(testUser);
    expect(saveCloudSpy).not.toHaveBeenCalled();
    expect(issueLeaseSpy).toHaveBeenCalledTimes(1);

    // Failed manual reconnect must NOT clear persisted tombstone
    issueLeaseSpy.mockRejectedValueOnce(new AccountError('network'));
    expect(await syncCurrentHostRelayLease()).toBe(false);
    expect(
      await syncCurrentHostRelayLease({ force: true, automatic: true })
    ).toBe(false);

    // Successful explicit manual reconnect clears tombstone and restores auto-sync
    expect(await syncCurrentHostRelayLease()).toBe(true);
    expect(issueLeaseSpy).toHaveBeenCalledTimes(3);
    const afterReconnect = JSON.parse(
      window.localStorage.getItem(ACCOUNT_HOST_CONFIGS_STORAGE_KEY) || '{}'
    ) as {
      accounts?: Record<string, { revokedHosts?: Record<string, unknown> }>;
    };
    expect(afterReconnect.accounts?.xielinge?.revokedHosts).toBeUndefined();
  });

  it('persists deleted_on_cloud tombstone across restarts, blocks background pushes/renewals, and auto-clears when cloud lists the host again', async () => {
    window.localStorage.setItem(ACCOUNT_TOKEN_STORAGE_KEY, 'vbx_user_token_1');
    const existingConfig = makeConfig({ theme: ThemeMode.DARK });
    const existingSnapshot: AccountHostConfigSnapshot = {
      schemaVersion: 1,
      accountKey: 'xielinge',
      hostId: 'host:deleted-cloud-pc',
      hostName: 'DELETED-CLOUD-PC',
      kind: 'local',
      osType: 'Windows',
      osArch: 'x86_64',
      updatedAt: '2026-11-24T00:00:00.000Z',
      fingerprint: 'a'.repeat(64),
      dimoSettings: {
        userConfig: extractPortableUserConfig(existingConfig),
        frontendPreferences: {},
      },
      agents: [
        {
          agentId: 'CLAUDE_CODE',
          displayName: 'Claude Code',
          enabled: true,
          position: 0,
          builtIn: true,
        },
      ],
    };
    window.localStorage.setItem(
      ACCOUNT_HOST_CONFIGS_STORAGE_KEY,
      JSON.stringify({
        version: 1,
        accounts: {
          xielinge: {
            hosts: { [existingSnapshot.hostId]: existingSnapshot },
            deleted: {},
          },
        },
      })
    );

    vi.spyOn(webServiceApi, 'getStatus').mockResolvedValue({
      running: true,
      port: 17891,
      address: '127.0.0.1:17891',
      token_configured: true,
      started_at: '2026-11-24T00:00:00Z',
      message: null,
      host_id: 'deleted-cloud-pc',
      host_name: 'DELETED-CLOUD-PC',
      machine_fingerprint: 'a'.repeat(64),
    });
    let currentTheme = ThemeMode.DARK;
    vi.spyOn(configApi, 'getConfig').mockImplementation(async () => ({
      config: makeConfig({ theme: currentTheme }),
      environment: makeEnvironment(),
      capabilities: {},
      executors: {},
    }));
    vi.spyOn(agentManagementApi, 'bar').mockResolvedValue([
      makeAgent('CLAUDE_CODE', 'Claude Code', true, 0),
    ]);
    const listCloudSpy = vi
      .spyOn(accountApi, 'listHostConfigs')
      .mockResolvedValue({ hosts: [] });
    const saveCloudSpy = vi
      .spyOn(accountApi, 'saveHostConfig')
      .mockResolvedValue({ ok: true });
    const setLeaseSpy = vi
      .spyOn(hostTunnelApi, 'setAccountLease')
      .mockResolvedValue({
        enabled: false,
        saved: [],
        active_id: null,
        pending: null,
        relay_state: 'idle',
        last_error: null,
      });
    const issueLeaseSpy = vi
      .spyOn(accountApi, 'issueRelayLease')
      .mockResolvedValue({
        leaseToken: 'vbx_rly_v1.restored.sig',
        expiresAt: Math.floor(Date.now() / 1000) + 3600,
        relayHost: 'dimo-ai.com',
        relayPort: 443,
        tenantOrigin: 'https://dimo-ai.com/t/deleted-cloud-pc',
        hostId: 'deleted-cloud-pc',
        leaseVersion: 2,
      });

    // Cloud no longer lists previously synced host -> records deleted_on_cloud tombstone and drops local lease
    await syncAccountHostConfigs(testUser);
    expect(saveCloudSpy).not.toHaveBeenCalled();
    expect(issueLeaseSpy).not.toHaveBeenCalled();
    expect(setLeaseSpy).toHaveBeenCalledWith(null);

    // After app restart + local config edit, background sync & automatic timers still do not recreate host
    resetAccountHostConfigsForTests();
    currentTheme = ThemeMode.LIGHT;
    await syncAccountHostConfigs(testUser);
    expect(saveCloudSpy).not.toHaveBeenCalled();
    expect(issueLeaseSpy).not.toHaveBeenCalled();
    expect(
      await syncCurrentHostRelayLease({ force: true, automatic: true })
    ).toBe(false);
    expect(issueLeaseSpy).not.toHaveBeenCalled();

    // Once cloud lists the host again, tombstone lifts automatically and sync/lease resume
    listCloudSpy.mockResolvedValue({ hosts: [existingSnapshot] });
    await syncAccountHostConfigs(testUser);
    expect(saveCloudSpy).toHaveBeenCalledTimes(1);
    expect(issueLeaseSpy).toHaveBeenCalledTimes(1);
    const persisted = JSON.parse(
      window.localStorage.getItem(ACCOUNT_HOST_CONFIGS_STORAGE_KEY) || '{}'
    ) as {
      accounts?: Record<string, { revokedHosts?: Record<string, unknown> }>;
    };
    expect(persisted.accounts?.xielinge?.revokedHosts).toBeUndefined();
  });

  it('scopes revocation tombstones per account and clears them on account switch or sign-out', async () => {
    window.localStorage.setItem(ACCOUNT_TOKEN_STORAGE_KEY, 'vbx_user_token_1');
    const secondUser = {
      displayName: 'Bob',
      username: 'bob',
      email: 'bob@vibex.dev',
    };
    vi.spyOn(webServiceApi, 'getStatus').mockResolvedValue({
      running: true,
      port: 17891,
      address: '127.0.0.1:17891',
      token_configured: true,
      started_at: '2026-11-24T00:00:00Z',
      message: null,
      host_id: 'shared-laptop',
      host_name: 'SHARED-LAPTOP',
    });
    vi.spyOn(configApi, 'getConfig').mockResolvedValue({
      config: makeConfig(),
      environment: makeEnvironment(),
      capabilities: {},
      executors: {},
    });
    vi.spyOn(agentManagementApi, 'bar').mockResolvedValue([
      makeAgent('CLAUDE_CODE', 'Claude Code', true, 0),
    ]);
    vi.spyOn(accountApi, 'listHostConfigs').mockResolvedValue({ hosts: [] });
    vi.spyOn(accountApi, 'saveHostConfig').mockResolvedValue({ ok: true });
    vi.spyOn(hostTunnelApi, 'setAccountLease').mockResolvedValue({
      enabled: true,
      saved: [],
      active_id: 'auto-quick-tunnel',
      pending: null,
      relay_state: 'connected',
      last_error: null,
    });
    const issueLeaseSpy = vi
      .spyOn(accountApi, 'issueRelayLease')
      .mockRejectedValueOnce(new AccountError('host_revoked'))
      .mockResolvedValue({
        leaseToken: 'vbx_rly_v1.ok.sig',
        expiresAt: Math.floor(Date.now() / 1000) + 3600,
        relayHost: 'dimo-ai.com',
        relayPort: 443,
        tenantOrigin: 'https://dimo-ai.com/t/shared-laptop',
        hostId: 'shared-laptop',
        leaseVersion: 1,
      });

    // User A gets host_revoked -> persisted under User A
    await syncAccountHostConfigs(testUser);
    expect(
      await syncCurrentHostRelayLease({ force: true, automatic: true })
    ).toBe(false);

    // Switching to User B is unaffected and clears User A's tombstone
    await syncAccountHostConfigs(secondUser);
    expect(issueLeaseSpy).toHaveBeenCalledTimes(2);

    // Revoking User B then signing out clears User B's tombstone so signing back in succeeds
    issueLeaseSpy.mockRejectedValueOnce(new AccountError('host_revoked'));
    await syncCurrentHostRelayLease();
    expect(
      await syncCurrentHostRelayLease({ force: true, automatic: true })
    ).toBe(false);
    await syncAccountHostConfigs(null);
    expect(
      await syncCurrentHostRelayLease({
        force: true,
        automatic: true,
        accountKey: 'bob',
      })
    ).toBe(true);
  });
});
