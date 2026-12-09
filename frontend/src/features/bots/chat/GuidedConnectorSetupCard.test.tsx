import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type {
  BotConnectorBindingRecord,
  BotConnectorOffer,
  ConnectorOAuthStartResponse,
  ConnectorOAuthStatusResponse,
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
  parseGoogleOAuthClientJson,
  parseGuidedProviderId,
} from '../connectors/guidedConnectorProviders';
import { GuidedConnectorSetupCard } from './GuidedConnectorSetupCard';

function makeOffer(provider: string, offerId = 'offer-guided-1'): BotConnectorOffer {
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
      builtin_provider: provider,
      provider,
      accountLabel,
    },
    allowedTools: [],
    inheritableByWorkers: false,
    whoCanAsk: null,
    enabled: true,
    createdAt: '2026-12-07T00:00:00Z',
    updatedAt: '2026-12-07T00:00:00Z',
  };
}

describe('GuidedConnectorSetupCard', () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it('parses Google OAuth client JSON in installed, web, and flat formats', () => {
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

    expect(
      parseGoogleOAuthClientJson(
        JSON.stringify({
          web: {
            client_id: 'web-id.apps.googleusercontent.com',
            client_secret: 'web-secret',
          },
        })
      )
    ).toEqual({
      clientId: 'web-id.apps.googleusercontent.com',
      clientSecret: 'web-secret',
    });

    expect(parseGoogleOAuthClientJson('not json')).toBeNull();
    expect(parseGuidedProviderId('Google-Workspace')).toBe('google');
    expect(parseGuidedProviderId('gmail')).toBe('google');
    expect(parseGuidedProviderId('slack')).toBe('slack');
    expect(parseGuidedProviderId('linear')).toBe('linear');
    expect(parseGuidedProviderId('GitHub')).toBe('github');
    expect(parseGuidedProviderId('unknown')).toBeNull();
  });

  it('walks through Google 3-step visual flow, imports client_secret.json, and completes OAuth polling', async () => {
    await i18n.changeLanguage('zh-CN');
    const user = userEvent.setup();
    const googleBinding = makeBinding('google', 'alice@example.com');
    let pollCount = 0;

    const call = vi.fn(
      async (command: string, _args: Record<string, unknown> = {}) => {
        if (command === 'bot_v2.connector_oauth_start') {
          const res: ConnectorOAuthStartResponse = {
            sessionId: 'oauth-sess-1',
            provider: 'google',
            authorizeUrl:
              'https://accounts.google.com/o/oauth2/v2/auth?client_id=test-client',
            redirectUri: 'http://127.0.0.1:43821/oauth/callback',
            expiresAt: '2026-12-07T01:00:00Z',
          };
          return res;
        }
        if (command === 'bot_v2.connector_oauth_status') {
          pollCount += 1;
          const res: ConnectorOAuthStatusResponse = {
            sessionId: 'oauth-sess-1',
            provider: 'google',
            status: 'completed',
            error: null,
            accountLabel: 'alice@example.com',
            binding: googleBinding,
          };
          return res;
        }
        throw new Error(`Unexpected command: ${command}`);
      }
    );

    const transport: BackendTransport = { environment: 'desktop', call };
    const onConnected = vi.fn();
    const onSendAssistMessage = vi.fn();

    render(
      <BackendTransportProvider transport={transport}>
        <GuidedConnectorSetupCard
          offer={makeOffer('google')}
          providerId="google"
          botName="Master"
          suggestedConfig={{
            redirectUri: 'http://127.0.0.1:43821/oauth/callback',
          }}
          onConnected={onConnected}
          onSendAssistMessage={onSendAssistMessage}
        />
      </BackendTransportProvider>
    );

    // Step 1 of 3
    expect(screen.getByText('要如何设置？')).toBeInTheDocument();
    expect(screen.getByText('由 Master 替你点击完成')).toBeInTheDocument();

    await user.click(screen.getByTestId('guided-mode-assist'));
    expect(screen.getByTestId('guided-step1-summary')).toHaveTextContent(
      '你选择了“帮我完成”'
    );

    // Step 2 of 3
    expect(screen.getByTestId('guided-step2-card')).toBeInTheDocument();
    expect(screen.getByTestId('guided-service-gmail')).toHaveAttribute(
      'aria-checked',
      'true'
    );
    expect(screen.getByTestId('guided-service-calendar')).toHaveAttribute(
      'aria-checked',
      'false'
    );

    await user.click(screen.getByTestId('guided-service-calendar'));
    expect(screen.getByTestId('guided-service-calendar')).toHaveAttribute(
      'aria-checked',
      'true'
    );

    await user.click(screen.getByTestId('guided-step2-continue'));
    expect(screen.getByTestId('guided-step2-summary')).toHaveTextContent(
      '已选择：Gmail、Google 日历'
    );

    // Step 3 of 3 — Bot assist trigger opens Dimo browser and sends prompt
    expect(screen.getByTestId('guided-step3-card')).toBeInTheDocument();
    await user.click(screen.getByTestId('guided-assist-start'));
    expect(browserMocks.requestBrowserTabOpen).toHaveBeenCalledWith({
      url: 'https://console.cloud.google.com/apis/credentials',
    });
    expect(onSendAssistMessage).toHaveBeenCalledTimes(1);
    expect(onSendAssistMessage.mock.calls[0]?.[0]).toContain(
      'http://127.0.0.1:43821/oauth/callback'
    );
    expect(onSendAssistMessage.mock.calls[0]?.[0]).toContain('Google Calendar API');

    // Paste Google client_secret.json directly into Client ID field
    const jsonPayload = JSON.stringify({
      installed: {
        client_id: 'my-google-client.apps.googleusercontent.com',
        client_secret: 'my-google-secret',
      },
    });
    const clientIdInput = screen.getByTestId('guided-client-id-input');
    await user.click(clientIdInput);
    await user.paste(jsonPayload);

    expect(clientIdInput).toHaveValue(
      'my-google-client.apps.googleusercontent.com'
    );
    expect(screen.getByTestId('guided-client-secret-input')).toHaveValue(
      'my-google-secret'
    );

    // Start OAuth flow
    await user.click(screen.getByTestId('guided-oauth-submit'));

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.connector_oauth_start',
        expect.objectContaining({
          botId: 'bot-master',
          offerId: 'offer-guided-1',
          provider: 'google',
          clientId: 'my-google-client.apps.googleusercontent.com',
          clientSecret: 'my-google-secret',
          selectedServices: ['gmail', 'calendar'],
        })
      );
    });

    // Polling resolves to connected state
    await waitFor(
      () => {
        expect(pollCount).toBeGreaterThanOrEqual(1);
        expect(onConnected).toHaveBeenCalledWith(googleBinding);
        expect(
          screen.getByTestId('guided-connector-connected-google')
        ).toHaveTextContent('alice@example.com');
      },
      { timeout: 4000 }
    );
  });

  it('connects GitHub directly via API Token tab', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const ghBinding = makeBinding('github', '@octocat');

    const call = vi.fn(
      async (command: string, _args: Record<string, unknown> = {}) => {
        if (command === 'bot_v2.connector_token_connect') {
          const res: ConnectorTokenConnectResponse = {
            provider: 'github',
            accountLabel: '@octocat',
            binding: ghBinding,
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
          offer={makeOffer('github', 'offer-gh-1')}
          providerId="github"
          botName="Master"
          onConnected={onConnected}
        />
      </BackendTransportProvider>
    );

    await user.click(screen.getByTestId('guided-mode-guide_external'));
    await user.click(screen.getByTestId('guided-step2-continue'));

    await user.click(screen.getByTestId('guided-auth-tab-token'));
    await user.type(
      screen.getByTestId('guided-token-input'),
      'ghp_test_token_12345'
    );
    await user.click(screen.getByTestId('guided-token-submit'));

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.connector_token_connect',
        expect.objectContaining({
          botId: 'bot-master',
          offerId: 'offer-gh-1',
          provider: 'github',
          token: 'ghp_test_token_12345',
          selectedServices: ['repo_read', 'issues_prs'],
        })
      );
      expect(onConnected).toHaveBeenCalledWith(ghBinding);
    });

    expect(
      screen.getByTestId('guided-connector-connected-github')
    ).toHaveTextContent('@octocat');
  });
});
