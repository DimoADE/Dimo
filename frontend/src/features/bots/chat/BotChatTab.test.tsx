import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { describe, expect, it, vi } from 'vitest';
import type {
  BotConnectorBindingRecord,
  BotConnectorOffer,
  BotItemRecord,
  BotRecord,
  BotWorkerRunRecord,
} from 'shared/types';
import {
  BackendTransportProvider,
  type BackendTransport,
} from '@/lib/transport';

import { BotChatTab } from './index';

const BOT: BotRecord = {
  id: 'bot-1',
  slug: 'release-ops',
  name: 'Release Ops',
  homePath: '/home/.dimo/bots/release-ops',
  defaultAgentId: 'claude-code',
  defaultModel: 'sonnet-4',
  status: 'active',
  createdAt: '2026-11-30T00:00:00Z',
  updatedAt: '2026-11-30T00:00:00Z',
};

const ITEM: BotItemRecord = {
  id: 'item-1',
  botId: 'bot-1',
  groupId: null,
  parentItemId: null,
  title: 'Refactor auth middleware',
  summary: 'Split backend and frontend workers',
  status: 'working',
  priority: 'high',
  sourceKind: 'user',
  sourceRef: null,
  needsYouReason: null,
  needsYouPayload: null,
  waitingUntil: null,
  waitingEventTopic: null,
  version: 1,
  createdAt: '2026-11-30T00:00:00Z',
  updatedAt: '2026-11-30T00:00:00Z',
};

const WORKER: BotWorkerRunRecord = {
  id: 'worker-1',
  itemId: 'item-1',
  botId: 'bot-1',
  delegationRunId: null,
  conversationId: 'conv-worker-42',
  roleLabel: 'Rust Auth Worker',
  targetEnvironmentId: 'env-remote-mac',
  targetProjectId: 'proj-dimo',
  worktreeStrategy: 'new_worktree',
  worktreePath: '/tmp/wt-auth',
  gitBranch: 'feat/auth-v2',
  agentId: 'claude-code',
  modelId: 'sonnet-4',
  status: 'running',
  progressPhase: 'Editing middleware.rs',
  resultSummary: null,
  errorMessage: null,
  handedOverAt: null,
  createdAt: '2026-11-30T00:00:00Z',
  updatedAt: '2026-11-30T00:00:00Z',
  finishedAt: null,
};

const OFFER: BotConnectorOffer = {
  offerId: 'offer-1',
  botId: 'bot-1',
  provider: 'GitHub',
  connectorKind: 'mcp_server',
  suggestedBindingId: 'github-default',
  reason: 'Bind GitHub MCP to open and comment on pull requests.',
  suggestedAccountId: 'acct-gh-1',
  suggestedAllowedTools: ['create_pull_request', 'list_issues'],
  inheritableByWorkers: false,
};

describe('BotChatTab', () => {
  it('opens worker timelines from dimo://conversation chips and accepts inline ConnectorOffer', async () => {
    const boundRecord: BotConnectorBindingRecord = {
      id: 'binding-1',
      ownerKind: 'bot',
      ownerId: 'bot-1',
      bindingId: 'github-default',
      connectorKind: 'mcp_server',
      accountId: 'acct-gh-1',
      configJson: {},
      allowedTools: ['create_pull_request', 'list_issues'],
      inheritableByWorkers: true,
      whoCanAsk: null,
      enabled: true,
      createdAt: '2026-11-30T00:05:00Z',
      updatedAt: '2026-11-30T00:05:00Z',
    };

    const call = vi.fn(async (command: string) => {
      if (command === 'bot_v2.connector_offer_accept') return boundRecord;
      return [];
    });

    const transport: BackendTransport = {
      environment: 'desktop',
      call,
      listen: vi.fn(async () => () => {}),
    };

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });

    const onOpenWorkerTimeline = vi.fn();
    const onOfferAccepted = vi.fn();

    render(
      <QueryClientProvider client={queryClient}>
        <BackendTransportProvider transport={transport}>
          <BotChatTab
            bot={BOT}
            items={[{ item: ITEM, workers: [WORKER] }]}
            messages={[
              {
                id: 'm1',
                role: 'coordinator',
                content:
                  'Dispatched worker dimo://conversation/conv-inline-9?env=env-gpu-1 to verify tests.',
              },
            ]}
            pendingOffers={[OFFER]}
            onOpenWorkerTimeline={onOpenWorkerTimeline}
            onOfferAccepted={onOfferAccepted}
          />
        </BackendTransportProvider>
      </QueryClientProvider>
    );

    // 1. Click inline dimo://conversation/... chip in coordinator message
    fireEvent.click(
      screen.getByRole('button', {
        name: /dimo:\/\/conversation\/conv-inline-9/i,
      })
    );
    expect(onOpenWorkerTimeline).toHaveBeenCalledWith(
      'conv-inline-9',
      'env-gpu-1'
    );

    // 2. Click worker chip inside BotTaskPlanCard
    fireEvent.click(screen.getByRole('button', { name: /rust auth worker/i }));
    expect(onOpenWorkerTimeline).toHaveBeenCalledWith(
      'conv-worker-42',
      'env-remote-mac'
    );

    // 3. Toggle worker inheritance and accept inline ConnectorOfferCard
    fireEvent.click(
      screen.getByRole('checkbox', {
        name: /allow dispatched workers to inherit/i,
      })
    );
    fireEvent.click(screen.getByRole('button', { name: /^accept$/i }));

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.connector_offer_accept', {
        input: {
          botId: 'bot-1',
          offerId: 'offer-1',
          bindingId: 'github-default',
          connectorKind: 'mcp_server',
          accountId: 'acct-gh-1',
          allowedTools: ['create_pull_request', 'list_issues'],
          inheritableByWorkers: true,
        },
      });
    });

    expect(await screen.findByText('Bound')).toBeInTheDocument();
    expect(onOfferAccepted).toHaveBeenCalledWith(OFFER, boundRecord);
  });
});
