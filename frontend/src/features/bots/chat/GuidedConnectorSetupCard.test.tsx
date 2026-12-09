import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type {
  BotConnectorBindingRecord,
  BotConnectorOffer,
  ConnectorOAuthStatusResponse,
  ConnectorProviderProbeResponse,
  ConnectorQuickConnectResponse,
  ConnectorTokenConnectResponse,
} from 'shared/types';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import i18n from '@/i18n';
import {
  BackendTransportProvider,
  type BackendTransport,
} from '@/lib/transport';

const browserMocks = vi.hoisted(() => ({
  requestBrowserTabOpen: vi.fn(() => true),
  openExternalUrl: vi.fn(async () => undefined),
}));

vi.mock('@/features/host-browser/openBrowserTab', () => ({
  requestBrowserTabOpen: browserMocks.requestBrowserTabOpen,
}));

vi.mock('@/lib/desktopShell', () => ({
  openExternalUrl: browserMocks.openExternalUrl,
}));

import {
  classifySlackConfigToken,
  matchesDirectTokenPrefix,
  parseGoogleOAuthClientJson,
  parseGuidedProviderId,
} from '../connectors/guidedConnectorProviders';
import { GuidedConnectorSetupCard } from './GuidedConnectorSetupCard';

function makeOffer(
  provider: string,
  offerId = 'offer-guided-1'
): BotConnectorOffer {
  return {
    offerId,
    botId: 'bot-master',
    connectorKind: 'mcp_server',
    provider,
    suggestedBindingId: provider.toLowerCase(),
    reason: `Connect ${provider}`,
    suggestedAccountId: null,
    suggestedAllowedTools: [],
    inheritableByWorkers: false,
  };
}

function makeBinding(
  provider: string,
  accountLabel: string
): BotConnectorBindingRecord {
  return {
    id: `bind-${provider}`,
    ownerKind: 'bot',
    ownerId: 'bot-master',
    bindingId: provider,
    connectorKind: 'mcp_server',
    accountId: `acc-${provider}`,
    configJson: {
      transport: 'builtin_provider',
      provider,
      accountLabel,
    },
    allowedTools: ['*'],
    inheritableByWorkers: false,
    whoCanAsk: null,
    enabled: true,
    createdAt: '2026-12-09T00:00:00Z',
    updatedAt: '2026-12-09T00:00:00Z',
  };
}

function makeProbe(
  provider: string,
  overrides: Partial<ConnectorProviderProbeResponse> = {}
): ConnectorProviderProbeResponse {
  return {
    provider,
    ghCliInstalled: false,
    detectedAccountLabel: null,
    reusableAccountId: null,
    reusableAccountLabel: null,
    hasSavedSlackConfigToken: false,
    supportsAutoOauth: provider === 'linear',
    botConnectedLabel: null,
    ...overrides,
  };
}

describe('GuidedConnectorSetupCard', () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it('parses Google client JSON and classifies Slack/direct tokens accurately', () => {
    expect(
      parseGoogleOAuthClientJson(
        JSON.stringify({
          installed: {
            client_id: 'desktop-id.apps.googleusercontent.com',
            client_secret: 'desktop-secret',
          },
        })
      )
    ).toEqual({
      clientId: 'desktop-id.apps.googleusercontent.com',
      clientSecret: 'desktop-secret',
    });

    expect(parseGoogleOAuthClientJson('not json')).toBeNull();
    expect(parseGuidedProviderId('Google-Workspace')).toBe('google');
    expect(parseGuidedProviderId('slack')).toBe('slack');
    expect(parseGuidedProviderId('linear')).toBe('linear');
    expect(parseGuidedProviderId('GitHub')).toBe('github');
    expect(parseGuidedProviderId('unknown')).toBeNull();

    expect(classifySlackConfigToken('xoxe-1-MyRefreshToken123456')).toBe(
      'refresh'
    );
    expect(classifySlackConfigToken('xoxe.xoxp-1-MyAccessToken123456')).toBe(
      'access'
    );
    expect(classifySlackConfigToken('xoxb-123456')).toBeNull();

    expect(matchesDirectTokenPrefix('github', 'ghp_1234567890abcdef')).toBe(
      true
    );
    expect(matchesDirectTokenPrefix('linear', 'lin_api_1234567890')).toBe(true);
    expect(matchesDirectTokenPrefix('slack', 'xoxb-1234567890')).toBe(true);
  });

  it('connects GitHub in 1 click using detected local gh CLI login with zero Client ID/Secret fields', async () => {
    await i18n.changeLanguage('zh-CN');
    const user = userEvent.setup();
    const ghBinding = makeBinding('github', '@octocat');

    const call = vi.fn(
      async (command: string, args: Record<string, unknown> = {}) => {
        if (command === 'bot_v2.connector_provider_probe') {
          return makeProbe('github', {
            ghCliInstalled: true,
            detectedAccountLabel: '@octocat',
          });
        }
        if (command === 'bot_v2.connector_quick_connect') {
          expect(args.action).toBe('github_gh_cli');
          expect(args.provider).toBe('github');
          const res: ConnectorQuickConnectResponse = {
            provider: 'github',
            status: 'completed',
            sessionId: null,
            authorizeUrl: null,
            userCode: null,
            accountLabel: '@octocat',
            binding: ghBinding,
            errorCode: null,
            error: null,
          };
          return res;
        }
        throw new Error(`Unexpected command: ${command}`);
      }
    );

    const transport: BackendTransport = { environment: 'desktop', call };
    const onConnected = vi.fn();

    render(
      <BackendTransportProvider transport={transport}>
        <GuidedConnectorSetupCard
          offer={makeOffer('github')}
          providerId="github"
          botName="Master"
          onConnected={onConnected}
        />
      </BackendTransportProvider>
    );

    const connectBtn = await screen.findByTestId('github-gh-cli-connect-btn');
    expect(connectBtn).toHaveTextContent('@octocat');
    // Zero manual Client ID or Client Secret inputs exist anywhere in the card.
    expect(screen.queryByPlaceholderText(/client/i)).toBeNull();

    await user.click(connectBtn);

    await screen.findByTestId('guided-connector-connected-github');
    expect(onConnected).toHaveBeenCalledWith(ghBinding);
  });

  it('starts GitHub browser device login when gh CLI is installed but signed out, shows one-time code, and completes via polling', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const ghBinding = makeBinding('github', '@dev-user');

    const call = vi.fn(
      async (command: string, args: Record<string, unknown> = {}) => {
        if (command === 'bot_v2.connector_provider_probe') {
          return makeProbe('github', {
            ghCliInstalled: true,
            detectedAccountLabel: null,
          });
        }
        if (command === 'bot_v2.connector_quick_connect') {
          expect(args.action).toBe('github_device_login');
          const res: ConnectorQuickConnectResponse = {
            provider: 'github',
            status: 'pending_device',
            sessionId: 'gh-dev-sess-1',
            authorizeUrl: 'https://github.com/login/device',
            userCode: 'A1B2-C3D4',
            accountLabel: null,
            binding: null,
            errorCode: null,
            error: null,
          };
          return res;
        }
        if (command === 'bot_v2.connector_oauth_status') {
          const res: ConnectorOAuthStatusResponse = {
            sessionId: 'gh-dev-sess-1',
            provider: 'github',
            status: 'completed',
            accountLabel: '@dev-user',
            binding: ghBinding,
            error: null,
          };
          return res;
        }
        throw new Error(`Unexpected command: ${command}`);
      }
    );

    const transport: BackendTransport = { environment: 'desktop', call };
    const onConnected = vi.fn();

    render(
      <BackendTransportProvider transport={transport}>
        <GuidedConnectorSetupCard
          offer={makeOffer('github')}
          providerId="github"
          botName="Master"
          onConnected={onConnected}
        />
      </BackendTransportProvider>
    );

    const loginBtn = await screen.findByTestId('github-device-login-btn');
    await user.click(loginBtn);

    expect(await screen.findByTestId('github-device-code')).toHaveTextContent(
      'A1B2-C3D4'
    );
    expect(browserMocks.requestBrowserTabOpen).toHaveBeenCalledWith({
      url: 'https://github.com/login/device',
    });

    await waitFor(
      () => {
        expect(onConnected).toHaveBeenCalledWith(ghBinding);
      },
      { timeout: 4000 }
    );
  });

  it('connects Linear in 1 click via OAuth 2.1 DCR with zero Client ID/Secret inputs', async () => {
    await i18n.changeLanguage('zh-CN');
    const user = userEvent.setup();
    const linearBinding = makeBinding('linear', 'alice@linear.app');

    const call = vi.fn(
      async (command: string, args: Record<string, unknown> = {}) => {
        if (command === 'bot_v2.connector_provider_probe') {
          return makeProbe('linear', { supportsAutoOauth: true });
        }
        if (command === 'bot_v2.connector_quick_connect') {
          expect(args.action).toBe('linear_auto_oauth');
          const res: ConnectorQuickConnectResponse = {
            provider: 'linear',
            status: 'pending_browser',
            sessionId: 'lin-sess-1',
            authorizeUrl:
              'https://mcp.linear.app/authorize?client_id=dcr_123&response_type=code',
            userCode: null,
            accountLabel: null,
            binding: null,
            errorCode: null,
            error: null,
          };
          return res;
        }
        if (command === 'bot_v2.connector_oauth_status') {
          const res: ConnectorOAuthStatusResponse = {
            sessionId: 'lin-sess-1',
            provider: 'linear',
            status: 'completed',
            accountLabel: 'alice@linear.app',
            binding: linearBinding,
            error: null,
          };
          return res;
        }
        throw new Error(`Unexpected command: ${command}`);
      }
    );

    const transport: BackendTransport = { environment: 'desktop', call };
    const onConnected = vi.fn();

    render(
      <BackendTransportProvider transport={transport}>
        <GuidedConnectorSetupCard
          offer={makeOffer('linear')}
          providerId="linear"
          botName="Master"
          onConnected={onConnected}
        />
      </BackendTransportProvider>
    );

    const connectBtn = await screen.findByTestId('linear-auto-oauth-btn');
    expect(screen.queryByPlaceholderText(/client/i)).toBeNull();

    await user.click(connectBtn);
    await screen.findByTestId('guided-oauth-waiting-linear');
    expect(browserMocks.requestBrowserTabOpen).toHaveBeenCalledWith({
      url: 'https://mcp.linear.app/authorize?client_id=dcr_123&response_type=code',
    });

    await waitFor(
      () => {
        expect(onConnected).toHaveBeenCalledWith(linearBinding);
      },
      { timeout: 4000 }
    );
  });

  it('catches Slack xoxe.xoxp- access token mistake and auto-submits valid xoxe-1- refresh token on paste', async () => {
    await i18n.changeLanguage('zh-CN');
    const slackBinding = makeBinding('slack', 'Acme Workspace (@bot)');

    const call = vi.fn(
      async (command: string, args: Record<string, unknown> = {}) => {
        if (command === 'bot_v2.connector_provider_probe') {
          return makeProbe('slack', { hasSavedSlackConfigToken: false });
        }
        if (command === 'bot_v2.connector_quick_connect') {
          expect(args.action).toBe('slack_manifest_oauth');
          expect(args.configToken).toBe('xoxe-1-ValidRefreshToken987654');
          const res: ConnectorQuickConnectResponse = {
            provider: 'slack',
            status: 'pending_browser',
            sessionId: 'slack-sess-1',
            authorizeUrl: 'https://slack.com/oauth/v2/authorize?client_id=123',
            userCode: null,
            accountLabel: null,
            binding: null,
            errorCode: null,
            error: null,
          };
          return res;
        }
        if (command === 'bot_v2.connector_oauth_status') {
          const res: ConnectorOAuthStatusResponse = {
            sessionId: 'slack-sess-1',
            provider: 'slack',
            status: 'completed',
            accountLabel: 'Acme Workspace (@bot)',
            binding: slackBinding,
            error: null,
          };
          return res;
        }
        throw new Error(`Unexpected command: ${command}`);
      }
    );

    const transport: BackendTransport = { environment: 'desktop', call };
    const onConnected = vi.fn();

    render(
      <BackendTransportProvider transport={transport}>
        <GuidedConnectorSetupCard
          offer={makeOffer('slack')}
          providerId="slack"
          botName="Master"
          onConnected={onConnected}
        />
      </BackendTransportProvider>
    );

    const input = await screen.findByTestId('slack-config-token-input');

    // Paste Access Token by mistake -> shows Orca-aligned mistake warning without calling backend.
    fireEvent.paste(input, {
      clipboardData: { getData: () => 'xoxe.xoxp-1-WrongAccessToken123' },
    });
    expect(
      await screen.findByTestId('slack-access-token-warning')
    ).toBeInTheDocument();
    expect(call).not.toHaveBeenCalledWith(
      'bot_v2.connector_quick_connect',
      expect.anything()
    );

    // Paste valid Refresh Token -> auto-submits immediately and opens Slack install page.
    fireEvent.paste(input, {
      clipboardData: { getData: () => 'xoxe-1-ValidRefreshToken987654' },
    });

    await screen.findByTestId('guided-oauth-waiting-slack');
    expect(browserMocks.requestBrowserTabOpen).toHaveBeenCalledWith({
      url: 'https://slack.com/oauth/v2/authorize?client_id=123',
    });

    await waitFor(
      () => {
        expect(onConnected).toHaveBeenCalledWith(slackBinding);
      },
      { timeout: 4000 }
    );
  });

  it('offers 1-click Slack app creation when Host Vault has a saved config token, and supports collapsed token fallback', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const slackBinding = makeBinding('slack', 'Saved Team');

    const call = vi.fn(
      async (command: string, args: Record<string, unknown> = {}) => {
        if (command === 'bot_v2.connector_provider_probe') {
          return makeProbe('slack', {
            hasSavedSlackConfigToken: true,
            reusableAccountId: 'acct-slack-1',
            reusableAccountLabel: 'Saved Team',
          });
        }
        if (command === 'bot_v2.connector_token_connect') {
          expect(args.token).toBe('xoxb-direct-bot-token');
          const res: ConnectorTokenConnectResponse = {
            provider: 'slack',
            accountLabel: 'Saved Team',
            binding: slackBinding,
          };
          return res;
        }
        throw new Error(`Unexpected command: ${command}`);
      }
    );

    const transport: BackendTransport = { environment: 'desktop', call };
    const onConnected = vi.fn();

    render(
      <BackendTransportProvider transport={transport}>
        <GuidedConnectorSetupCard
          offer={makeOffer('slack')}
          providerId="slack"
          botName="Master"
          onConnected={onConnected}
        />
      </BackendTransportProvider>
    );

    // Both 1-click saved config token button and 1-click reusable account shortcut appear.
    expect(
      await screen.findByTestId('slack-saved-manifest-connect-btn')
    ).toBeInTheDocument();
    expect(
      screen.getByTestId('guided-reuse-account-btn-slack')
    ).toBeInTheDocument();

    // Collapsed token fallback expands on click and connects cleanly.
    expect(
      screen.queryByTestId('guided-token-fallback-form-slack')
    ).toBeNull();
    await user.click(screen.getByTestId('guided-toggle-token-fallback-slack'));
    await user.type(
      screen.getByTestId('guided-direct-token-input-slack'),
      'xoxb-direct-bot-token'
    );
    await user.click(screen.getByTestId('guided-direct-token-submit-slack'));

    await screen.findByTestId('guided-connector-connected-slack');
    expect(onConnected).toHaveBeenCalledWith(slackBinding);
  });
});
