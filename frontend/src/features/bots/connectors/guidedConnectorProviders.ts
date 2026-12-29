export type GuidedConnectorProviderId =
  | 'google'
  | 'slack'
  | 'linear'
  | 'github';

export type SlackConfigTokenKind = 'refresh' | 'access' | null;

export function classifySlackConfigToken(raw: string): SlackConfigTokenKind {
  const trimmed = raw.trim();
  if (trimmed.startsWith('xoxe.xoxp-') || trimmed.startsWith('xoxe.xoxb-')) {
    return 'access';
  }
  if (trimmed.startsWith('xoxe-') && trimmed.length >= 16) {
    return 'refresh';
  }
  return null;
}

export function matchesDirectTokenPrefix(
  providerId: GuidedConnectorProviderId,
  raw: string
): boolean {
  const trimmed = raw.trim();
  if (trimmed.length < 12) return false;
  switch (providerId) {
    case 'github':
      return (
        trimmed.startsWith('ghp_') ||
        trimmed.startsWith('github_pat_') ||
        trimmed.startsWith('gho_') ||
        trimmed.startsWith('ghu_')
      );
    case 'linear':
      return trimmed.startsWith('lin_api_');
    case 'slack':
      return trimmed.startsWith('xoxb-') || trimmed.startsWith('xoxp-');
    case 'google':
      return false;
  }
}

export interface GuidedConnectorServiceOption {
  id: string;
  labelKey: string;
  defaultLabel: string;
  descriptionKey: string;
  defaultDescription: string;
  defaultSelected: boolean;
  /** Optional direct console URL to enable the underlying API (e.g. Google Cloud API Library). */
  apiEnableUrl?: string;
  apiEnableLabel?: string;
}

export interface GuidedConnectorProviderMeta {
  id: GuidedConnectorProviderId;
  displayName: string;
  consoleUrl: string;
  consoleLabelKey: string;
  defaultConsoleLabel: string;
  tokenConsoleUrl?: string;
  supportsDirectToken: boolean;
  clientSecretRequired: boolean;
  supportsGoogleJsonImport: boolean;
  services: readonly GuidedConnectorServiceOption[];
  /** Always-enabled API links shown in Step 3 (e.g. Google People API for contacts). */
  alwaysRequiredApis?: ReadonlyArray<{ label: string; url: string }>;
  step2NoteKey?: string;
  defaultStep2Note?: string;
  tokenPlaceholder?: string;
  tokenHintKey?: string;
  defaultTokenHint?: string;
}

export const DEFAULT_LOCAL_OAUTH_REDIRECT_URI =
  'http://127.0.0.1:43821/oauth/callback';

export const GUIDED_CONNECTOR_PROVIDERS: readonly GuidedConnectorProviderMeta[] =
  [
    {
      id: 'google',
      displayName: 'Google',
      consoleUrl: 'https://console.cloud.google.com/apis/credentials',
      consoleLabelKey: 'chat.guidedConnector.console.google',
      defaultConsoleLabel: 'Google Cloud Console',
      supportsDirectToken: false,
      clientSecretRequired: true,
      supportsGoogleJsonImport: true,
      alwaysRequiredApis: [
        {
          label: 'People API (Contacts)',
          url: 'https://console.cloud.google.com/apis/library/people.googleapis.com',
        },
      ],
      services: [
        {
          id: 'gmail',
          labelKey: 'chat.guidedConnector.services.google.gmail.label',
          defaultLabel: 'Gmail',
          descriptionKey:
            'chat.guidedConnector.services.google.gmail.description',
          defaultDescription:
            'Search and read emails, draft replies, and send with your approval',
          defaultSelected: true,
          apiEnableUrl:
            'https://console.cloud.google.com/apis/library/gmail.googleapis.com',
          apiEnableLabel: 'Gmail API',
        },
        {
          id: 'calendar',
          labelKey: 'chat.guidedConnector.services.google.calendar.label',
          defaultLabel: 'Google Calendar',
          descriptionKey:
            'chat.guidedConnector.services.google.calendar.description',
          defaultDescription: 'View, create, and adjust calendar events',
          defaultSelected: false,
          apiEnableUrl:
            'https://console.cloud.google.com/apis/library/calendar-json.googleapis.com',
          apiEnableLabel: 'Calendar API',
        },
        {
          id: 'drive',
          labelKey: 'chat.guidedConnector.services.google.drive.label',
          defaultLabel: 'Drive, Docs & Sheets',
          descriptionKey:
            'chat.guidedConnector.services.google.drive.description',
          defaultDescription: 'Find, read, and edit Drive files, Docs & Sheets',
          defaultSelected: false,
          apiEnableUrl:
            'https://console.cloud.google.com/apis/library/drive.googleapis.com',
          apiEnableLabel: 'Drive / Docs / Sheets API',
        },
      ],
      step2NoteKey: 'chat.guidedConnector.googleContactsNote',
      defaultStep2Note:
        'Regardless of selection, I can look up contacts by name. You can add more services anytime.',
    },
    {
      id: 'slack',
      displayName: 'Slack',
      consoleUrl: 'https://api.slack.com/apps',
      consoleLabelKey: 'chat.guidedConnector.console.slack',
      defaultConsoleLabel: 'Slack API Apps',
      tokenConsoleUrl: 'https://api.slack.com/apps',
      supportsDirectToken: true,
      clientSecretRequired: true,
      supportsGoogleJsonImport: false,
      services: [
        {
          id: 'channels_read',
          labelKey: 'chat.guidedConnector.services.slack.channelsRead.label',
          defaultLabel: 'Channels & History',
          descriptionKey:
            'chat.guidedConnector.services.slack.channelsRead.description',
          defaultDescription:
            'List channels, browse members, and read conversation history',
          defaultSelected: true,
        },
        {
          id: 'chat_write',
          labelKey: 'chat.guidedConnector.services.slack.chatWrite.label',
          defaultLabel: 'Post Messages',
          descriptionKey:
            'chat.guidedConnector.services.slack.chatWrite.description',
          defaultDescription: 'Send messages and thread replies to channels',
          defaultSelected: true,
        },
        {
          id: 'search',
          labelKey: 'chat.guidedConnector.services.slack.search.label',
          defaultLabel: 'Workspace Search',
          descriptionKey:
            'chat.guidedConnector.services.slack.search.description',
          defaultDescription:
            'Search messages across accessible Slack channels',
          defaultSelected: false,
        },
      ],
      tokenPlaceholder: 'xoxb-... or xoxp-...',
      tokenHintKey: 'chat.guidedConnector.tokenHint.slack',
      defaultTokenHint:
        'Paste a Slack Bot Token (xoxb-) or User Token (xoxp-) from your Slack App OAuth & Permissions page.',
    },
    {
      id: 'linear',
      displayName: 'Linear',
      consoleUrl: 'https://linear.app/settings/api/applications',
      consoleLabelKey: 'chat.guidedConnector.console.linear',
      defaultConsoleLabel: 'Linear OAuth Applications',
      tokenConsoleUrl: 'https://linear.app/settings/account/security',
      supportsDirectToken: true,
      clientSecretRequired: true,
      supportsGoogleJsonImport: false,
      services: [
        {
          id: 'read',
          labelKey: 'chat.guidedConnector.services.linear.read.label',
          defaultLabel: 'Read Issues & Teams',
          descriptionKey:
            'chat.guidedConnector.services.linear.read.description',
          defaultDescription:
            'Search issues, inspect issue details, and list Linear teams',
          defaultSelected: true,
        },
        {
          id: 'write',
          labelKey: 'chat.guidedConnector.services.linear.write.label',
          defaultLabel: 'Create & Update Issues',
          descriptionKey:
            'chat.guidedConnector.services.linear.write.description',
          defaultDescription: 'Create issues, update fields, and add comments',
          defaultSelected: true,
        },
      ],
      tokenPlaceholder: 'lin_api_...',
      tokenHintKey: 'chat.guidedConnector.tokenHint.linear',
      defaultTokenHint:
        'Create a Personal API Key in Linear Settings → Account → Security & Access.',
    },
    {
      id: 'github',
      displayName: 'GitHub',
      consoleUrl: 'https://github.com/settings/developers',
      consoleLabelKey: 'chat.guidedConnector.console.github',
      defaultConsoleLabel: 'GitHub Developer Settings',
      tokenConsoleUrl:
        'https://github.com/settings/tokens/new?scopes=repo,read:user,workflow',
      supportsDirectToken: true,
      clientSecretRequired: true,
      supportsGoogleJsonImport: false,
      services: [
        {
          id: 'repo_read',
          labelKey: 'chat.guidedConnector.services.github.repoRead.label',
          defaultLabel: 'Repositories & Files',
          descriptionKey:
            'chat.guidedConnector.services.github.repoRead.description',
          defaultDescription: 'List repositories and read files from branches',
          defaultSelected: true,
        },
        {
          id: 'issues_prs',
          labelKey: 'chat.guidedConnector.services.github.issuesPrs.label',
          defaultLabel: 'Issues & Pull Requests',
          descriptionKey:
            'chat.guidedConnector.services.github.issuesPrs.description',
          defaultDescription:
            'Search, inspect, create issues, list PRs, and post comments',
          defaultSelected: true,
        },
        {
          id: 'actions',
          labelKey: 'chat.guidedConnector.services.github.actions.label',
          defaultLabel: 'GitHub Actions',
          descriptionKey:
            'chat.guidedConnector.services.github.actions.description',
          defaultDescription: 'Inspect CI workflow runs and statuses',
          defaultSelected: false,
        },
      ],
      tokenPlaceholder: 'ghp_... or github_pat_...',
      tokenHintKey: 'chat.guidedConnector.tokenHint.github',
      defaultTokenHint:
        'Create a Personal Access Token (classic or fine-grained) in GitHub Developer Settings.',
    },
  ];

const PROVIDER_MAP: Record<
  GuidedConnectorProviderId,
  GuidedConnectorProviderMeta
> = {
  google: GUIDED_CONNECTOR_PROVIDERS[0],
  slack: GUIDED_CONNECTOR_PROVIDERS[1],
  linear: GUIDED_CONNECTOR_PROVIDERS[2],
  github: GUIDED_CONNECTOR_PROVIDERS[3],
};

export function parseGuidedProviderId(
  raw: string | null | undefined
): GuidedConnectorProviderId | null {
  if (!raw) return null;
  const norm = raw.trim().toLowerCase();
  if (
    norm === 'google' ||
    norm === 'google-workspace' ||
    norm === 'google_workspace' ||
    norm === 'gmail' ||
    norm === 'google-calendar' ||
    norm === 'google-drive'
  ) {
    return 'google';
  }
  if (norm === 'slack') return 'slack';
  if (norm === 'linear') return 'linear';
  if (norm === 'github' || norm === 'gh') return 'github';
  return null;
}

export function getGuidedProviderMeta(
  providerId: GuidedConnectorProviderId
): GuidedConnectorProviderMeta {
  return PROVIDER_MAP[providerId];
}

export function getDefaultSelectedServices(
  providerId: GuidedConnectorProviderId
): string[] {
  return PROVIDER_MAP[providerId].services
    .filter((service) => service.defaultSelected)
    .map((service) => service.id);
}

export interface ParsedGoogleOAuthClient {
  clientId: string;
  clientSecret: string;
}

/**
 * Parses Google Cloud OAuth `client_secret_*.json` (both "installed" Desktop App and "web" formats).
 */
export function parseGoogleOAuthClientJson(
  raw: string
): ParsedGoogleOAuthClient | null {
  const trimmed = raw.trim();
  if (!trimmed.startsWith('{')) return null;
  try {
    const parsed = JSON.parse(trimmed) as Record<string, unknown>;
    const candidate =
      (parsed.installed && typeof parsed.installed === 'object'
        ? (parsed.installed as Record<string, unknown>)
        : null) ??
      (parsed.web && typeof parsed.web === 'object'
        ? (parsed.web as Record<string, unknown>)
        : null) ??
      parsed;
    const clientId =
      typeof candidate.client_id === 'string'
        ? candidate.client_id.trim()
        : typeof candidate.clientId === 'string'
          ? candidate.clientId.trim()
          : '';
    const clientSecret =
      typeof candidate.client_secret === 'string'
        ? candidate.client_secret.trim()
        : typeof candidate.clientSecret === 'string'
          ? candidate.clientSecret.trim()
          : '';
    if (!clientId) return null;
    return { clientId, clientSecret };
  } catch {
    return null;
  }
}
