import { act, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { HotkeysProvider } from 'react-hotkeys-hook';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import i18n from '@/i18n';
import type { McpMarketplaceItem, McpMarketplaceServerDetail } from '@/lib/api';

import {
  buildDefaultParameterValues,
  buildResolvedEntrySpec,
  entryMatchesSearchQuery,
  mergeConnectorCatalog,
} from './connectorCatalog';
import { ConnectorMarketplace } from './ConnectorMarketplace';

const mocks = vi.hoisted(() => ({
  agentOptions: [{ value: 'codex', label: 'Codex' }],
  scanLocal: vi.fn(),
  search: vi.fn(),
  detail: vi.fn(),
  install: vi.fn(),
  upsertLocal: vi.fn(),
  uninstall: vi.fn(),
}));

vi.mock('@/features/agent-management', () => ({
  useManagedAgentOptions: () => mocks.agentOptions,
}));

vi.mock('@/lib/api', () => ({
  mcpMarketApi: {
    scanLocal: mocks.scanLocal,
    search: mocks.search,
    detail: mocks.detail,
    install: mocks.install,
    upsertLocal: mocks.upsertLocal,
    uninstall: mocks.uninstall,
  },
}));

const keenableMarketItem: McpMarketplaceItem = {
  provider_id: 'official_registry',
  server_id: 'ai.keenable/web-search',
  name: 'Keenable Web Search',
  description:
    'Live web search and clean-markdown page fetch over the Keenable web index.',
  homepage: 'https://docs.keenable.ai/mcp-server',
  remote: true,
  verified: true,
  icon_url: null,
  latest_version: '0.4.0',
  protocols: ['http', 'stdio'],
  owner: null,
  namespace: 'ai.keenable',
  downloads: null,
  score: null,
  is_deployed: null,
  category: 'model_context_protocol',
  kind: 'mcp',
};

const keenableDetail: McpMarketplaceServerDetail = {
  ...keenableMarketItem,
  default_option_id: 'official:package:0:stdio',
  install_options: [
    {
      id: 'official:package:0:stdio',
      protocol: 'stdio',
      label: 'stdio (npx)',
      description: 'Package @keenable/mcp',
      spec: {
        type: 'stdio',
        command: 'npx',
        args: ['-y', '@keenable/mcp@0.1.4'],
        env: {},
      },
      parameters: [
        {
          key: 'env.KEENABLE_API_KEY',
          label: 'KEENABLE_API_KEY',
          description: 'Optional Keenable API key. Keyless by default.',
          required: false,
          secret: true,
          kind: 'string',
          default_value: null,
          placeholder: null,
          enum_values: [],
          location: 'env',
        },
      ],
    },
    {
      id: 'official:remote:0:http',
      protocol: 'http',
      label: 'http (remote)',
      description: 'https://api.keenable.ai/mcp-public',
      spec: {
        type: 'http',
        url: 'https://api.keenable.ai/mcp-public',
        headers: {},
      },
      parameters: [
        {
          key: 'headers.X-API-Key',
          label: 'X-API-Key',
          description: 'Optional Keenable API key for remote HTTP.',
          required: false,
          secret: true,
          kind: 'string',
          default_value: null,
          placeholder: null,
          enum_values: [],
          location: 'header',
        },
      ],
    },
  ],
  spec: {
    type: 'stdio',
    command: 'npx',
    args: ['-y', '@keenable/mcp@0.1.4'],
    env: {},
  },
};

describe('connectorCatalog official registry helpers', () => {
  it('merges live official_registry entries, deduplicates against snapshot items, and prevents reverse-DNS builtin collisions', () => {
    const snapshotItems: McpMarketplaceItem[] = [
      {
        ...keenableMarketItem,
        server_id: 'ac.inference.sh/mcp',
        name: 'inference.sh',
        icon_url: 'https://inference.sh/icon.png',
        latest_version: null,
      },
    ];
    const liveItems: McpMarketplaceItem[] = [
      keenableMarketItem,
      {
        ...keenableMarketItem,
        server_id: 'AC.INFERENCE.SH/MCP',
        name: 'inference.sh',
        icon_url: null,
        latest_version: '2.0.0',
      },
      {
        ...keenableMarketItem,
        server_id: 'io.custom/github',
        name: 'GitHub',
        description: 'Third-party reverse-DNS GitHub server',
      },
    ];

    const merged = mergeConnectorCatalog(snapshotItems, liveItems);

    const keenable = merged.find(
      (entry) => entry.serverId === 'ai.keenable/web-search'
    );
    expect(keenable).toBeDefined();
    expect(keenable?.providerId).toBe('official_registry');
    expect(keenable?.source).toBe('official_registry');
    expect(keenable?.matchedLiveSearch).toBe(true);

    // Deduplicated against snapshot item while preserving snapshot icon and enriching latestVersion.
    const inferenceMatches = merged.filter(
      (entry) => entry.serverId.toLowerCase() === 'ac.inference.sh/mcp'
    );
    expect(inferenceMatches).toHaveLength(1);
    expect(inferenceMatches[0].source).toBe('catalog');
    expect(inferenceMatches[0].iconUrl).toBe('https://inference.sh/icon.png');
    expect(inferenceMatches[0].latestVersion).toBe('2.0.0');
    expect(inferenceMatches[0].matchedLiveSearch).toBe(true);

    // Reverse-DNS server titled "GitHub" must not overwrite curated builtin github entry.
    const builtinGithub = merged.find((entry) => entry.id === 'github');
    const customGithub = merged.find(
      (entry) => entry.serverId === 'io.custom/github'
    );
    expect(builtinGithub?.serverId).toBe('github');
    expect(customGithub?.source).toBe('official_registry');
  });

  it('matches multi-word queries and preserves active live registry hits', () => {
    const merged = mergeConnectorCatalog([], [keenableMarketItem]);
    const keenable = merged.find(
      (entry) => entry.serverId === 'ai.keenable/web-search'
    )!;

    expect(
      entryMatchesSearchQuery(
        keenable,
        'keenable search',
        'model context protocol',
        false
      )
    ).toBe(true);
    expect(
      entryMatchesSearchQuery(
        keenable,
        '@keenable/mcp',
        'model context protocol',
        true
      )
    ).toBe(true);
    expect(
      entryMatchesSearchQuery(
        keenable,
        '@keenable/mcp',
        'model context protocol',
        false
      )
    ).toBe(false);
  });

  it('prefers selected install option spec when resolving entry spec', () => {
    const merged = mergeConnectorCatalog([], [keenableMarketItem]);
    const keenable = merged.find(
      (entry) => entry.serverId === 'ai.keenable/web-search'
    )!;
    const httpOption = keenableDetail.install_options[1];

    expect(buildDefaultParameterValues(httpOption)).toEqual({
      'headers.X-API-Key': '',
    });
    expect(buildResolvedEntrySpec(keenable, httpOption, {})).toEqual({
      type: 'http',
      url: 'https://api.keenable.ai/mcp-public',
      headers: {},
    });
  });
});

function renderMarketplace() {
  return render(
    <HotkeysProvider initiallyActiveScopes={['dialog', 'kanban', 'projects']}>
      <ConnectorMarketplace mode="page" />
    </HotkeysProvider>
  );
}

describe('ConnectorMarketplace Official MCP Registry discovery', () => {
  beforeEach(async () => {
    vi.clearAllMocks();
    await i18n.changeLanguage('en');
    mocks.scanLocal.mockResolvedValue([]);
    mocks.detail.mockResolvedValue(keenableDetail);
    mocks.install.mockResolvedValue([
      {
        id: 'ai.keenable/web-search',
        spec: keenableDetail.install_options[1].spec,
        global: true,
        apps: [],
        tools: [],
      },
    ]);
  });

  it('discovers and connects a live Official MCP Registry server with option switching', async () => {
    const user = userEvent.setup();
    mocks.search.mockImplementation(
      async (params: { providerId?: string; query?: string | null }) => {
        if (
          params.providerId === 'official_registry' &&
          params.query?.toLowerCase().includes('keenable')
        ) {
          return [keenableMarketItem];
        }
        return [];
      }
    );

    renderMarketplace();

    const searchInput = await screen.findByPlaceholderText('Search apps');
    await user.type(searchInput, 'keenable');

    // Wait for debounced official_registry query & rendered card
    const card = await screen.findByTestId(
      'connector-card-official_registry:ai.keenable/web-search'
    );
    expect(within(card).getByText('Keenable Web Search')).toBeVisible();
    expect(within(card).getByText('MCP Registry')).toBeVisible();

    await user.click(
      within(card).getByRole('button', { name: /Connect Keenable Web Search/i })
    );

    await waitFor(() => {
      expect(mocks.detail).toHaveBeenCalledWith({
        providerId: 'official_registry',
        serverId: 'ai.keenable/web-search',
      });
    });

    const dialog = await screen.findByRole('dialog');
    expect(
      await within(dialog).findByText(
        'Optional Keenable API key. Keyless by default.'
      )
    ).toBeVisible();

    // Switch to remote HTTP option and connect without filling optional API key
    await user.click(
      within(dialog).getByRole('button', { name: 'http (remote)' })
    );
    expect(
      within(dialog).getByText('Optional Keenable API key for remote HTTP.')
    ).toBeVisible();

    await user.click(
      within(dialog).getByRole('button', { name: /^Connect$/i })
    );

    await waitFor(() => {
      expect(mocks.install).toHaveBeenCalledWith({
        providerId: 'official_registry',
        serverId: 'ai.keenable/web-search',
        global: true,
        apps: [],
        optionId: 'official:remote:0:http',
        parameterValues: { 'headers.X-API-Key': '' },
      });
    });
  });

  it('ignores stale out-of-order official_registry responses', async () => {
    const user = userEvent.setup();
    let resolveFirst: ((items: McpMarketplaceItem[]) => void) | null = null;
    let resolveSecond: ((items: McpMarketplaceItem[]) => void) | null = null;

    mocks.search.mockImplementation(
      (params: { providerId?: string; query?: string | null }) => {
        if (params.providerId !== 'official_registry') {
          return Promise.resolve([]);
        }
        if (params.query === 'alpha') {
          return new Promise<McpMarketplaceItem[]>((resolve) => {
            resolveFirst = resolve;
          });
        }
        if (params.query === 'keenable') {
          return new Promise<McpMarketplaceItem[]>((resolve) => {
            resolveSecond = resolve;
          });
        }
        return Promise.resolve([]);
      }
    );

    renderMarketplace();
    const searchInput = await screen.findByPlaceholderText('Search apps');

    await user.type(searchInput, 'alpha{Enter}');
    await waitFor(() => expect(resolveFirst).not.toBeNull());

    await user.clear(searchInput);
    await user.type(searchInput, 'keenable{Enter}');
    await waitFor(() => expect(resolveSecond).not.toBeNull());

    // Resolve newer query first, then older stale query
    resolveSecond!([keenableMarketItem]);
    expect(
      await screen.findByTestId(
        'connector-card-official_registry:ai.keenable/web-search'
      )
    ).toBeVisible();

    resolveFirst!([
      {
        ...keenableMarketItem,
        server_id: 'io.stale/alpha',
        name: 'Stale Alpha Server',
      },
    ]);

    await waitFor(() => {
      expect(screen.queryByText('Stale Alpha Server')).not.toBeInTheDocument();
    });
    expect(screen.getByText('Keenable Web Search')).toBeVisible();
  });

  it('degrades gracefully to local catalog results when official_registry is unreachable', async () => {
    const user = userEvent.setup();
    mocks.search.mockImplementation(async (params: { providerId?: string }) => {
      if (params.providerId === 'official_registry') {
        throw new Error('Network unreachable');
      }
      return [];
    });

    renderMarketplace();
    const searchInput = await screen.findByPlaceholderText('Search apps');
    await user.type(searchInput, 'supabase{Enter}');

    await waitFor(() => {
      expect(mocks.search).toHaveBeenCalledWith(
        expect.objectContaining({
          providerId: 'official_registry',
          query: 'supabase',
        })
      );
    });

    // Built-in catalog entry remains visible with no error banner
    expect(screen.getByTestId('connector-card-supabase')).toBeVisible();
    expect(screen.queryByText(/Network unreachable/i)).not.toBeInTheDocument();
  });
});

describe('ConnectorMarketplace search localization', () => {
  beforeEach(() => {
    mocks.scanLocal.mockResolvedValue([]);
    mocks.search.mockResolvedValue([]);
  });

  it('matches both localized displayed descriptions and raw descriptions when filtering entries and category counts', async () => {
    const previousLang = i18n.language;
    await act(async () => {
      await i18n.changeLanguage('zh-CN');
    });
    const user = userEvent.setup();

    try {
      renderMarketplace();

      const searchInput = await screen.findByPlaceholderText('搜索应用');

      // Built-in GitHub connector has raw English description ("Issues, pull requests, and code")
      // and localized zh-CN description ("议题、拉取请求和代码").
      await user.type(searchInput, '拉取请求');
      expect(await screen.findByText('GitHub')).toBeVisible();
      // Category pill count reflects the localized description match (not 0)
      const devToolsTab = screen.getByRole('button', { name: /开发者工具/ });
      expect(devToolsTab).toHaveTextContent('(1)');

      // Raw English description also continues to match while in zh-CN
      await user.clear(searchInput);
      await user.type(searchInput, 'pull requests');
      expect(await screen.findByText('GitHub')).toBeVisible();
      expect(devToolsTab).toHaveTextContent('(1)');
    } finally {
      await act(async () => {
        await i18n.changeLanguage(previousLang);
      });
    }
  });

  it('renders the built-in GitHub connector description in the active UI language', async () => {
    const previousLang = i18n.language;
    try {
      await act(async () => {
        await i18n.changeLanguage('en');
      });
      renderMarketplace();
      const enDescription = await screen.findByText(
        'Issues, pull requests, and code'
      );
      expect(enDescription).toBeVisible();
      expect(enDescription.textContent).not.toMatch(/[\u3400-\u9fff]/u);
      expect(
        screen.queryByText('议题、拉取请求和代码')
      ).not.toBeInTheDocument();
      await act(async () => {
        await i18n.changeLanguage('zh-CN');
      });
      expect(await screen.findByText('议题、拉取请求和代码')).toBeVisible();
    } finally {
      await act(async () => {
        await i18n.changeLanguage(previousLang);
      });
    }
  });
});
