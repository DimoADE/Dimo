import { act, renderHook } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { PropsWithChildren } from 'react';
import { describe, expect, it, vi } from 'vitest';
import type {
  BotConnectorOffer,
  BotHostEvent,
  BotItemRecord,
  BotRecord,
  BotWorkerRunRecord,
} from 'shared/types';
import {
  BackendTransportProvider,
  type BackendTransport,
} from '@/lib/transport';

import {
  BOT_V2_HOST_EVENT_CHANNEL,
  botV2Keys,
  useBotHostEvents,
  type BotItemWithWorkers,
  type WorkerInspectionSnapshot,
} from './index';

function makeBot(id: string): BotRecord {
  return {
    id,
    slug: `bot-${id}`,
    name: `Bot ${id}`,
    homePath: `/home/.dimo/bots/bot-${id}`,
    defaultAgentId: 'claude-code',
    defaultModel: 'sonnet-4',
    status: 'active',
    createdAt: '2026-11-30T00:00:00Z',
    updatedAt: '2026-11-30T00:00:00Z',
  };
}

function makeItem(id: string, botId: string): BotItemRecord {
  return {
    id,
    botId,
    groupId: null,
    parentItemId: null,
    title: 'Ship Bot v2 UI',
    summary: 'Implement workbench shell and items tab',
    status: 'working',
    priority: 'high',
    sourceKind: 'user',
    sourceRef: null,
    needsYouReason: null,
    needsYouPayload: null,
    waitingUntil: null,
    waitingEventTopic: null,
    version: 2,
    createdAt: '2026-11-30T00:00:00Z',
    updatedAt: '2026-11-30T00:00:00Z',
  };
}

function makeWorker(
  id: string,
  itemId: string,
  botId: string
): BotWorkerRunRecord {
  return {
    id,
    itemId,
    botId,
    delegationRunId: null,
    conversationId: 'conv-1',
    roleLabel: 'Frontend Worker',
    targetEnvironmentId: null,
    targetProjectId: 'proj-1',
    worktreeStrategy: 'new_worktree',
    worktreePath: '/tmp/wt-1',
    gitBranch: 'bot-v2/fe',
    agentId: 'claude-code',
    modelId: 'sonnet-4',
    status: 'running',
    progressPhase: 'Running vitest',
    resultSummary: null,
    errorMessage: null,
    handedOverAt: null,
    createdAt: '2026-11-30T00:00:00Z',
    updatedAt: '2026-11-30T00:00:00Z',
    finishedAt: null,
  };
}

describe('useBotHostEvents', () => {
  it('patches items, workers, bots, and connector offers incrementally without polling', async () => {
    const setIntervalSpy = vi.spyOn(globalThis, 'setInterval');
    let listener: ((payload: BotHostEvent) => void) | undefined;
    const unlisten = vi.fn();

    const transport: BackendTransport = {
      environment: 'desktop',
      call: vi.fn().mockResolvedValue([]),
      listen: vi.fn(async (event, handler) => {
        if (event === BOT_V2_HOST_EVENT_CHANNEL) {
          listener = handler as (payload: BotHostEvent) => void;
        }
        return unlisten;
      }),
    };

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });

    const bot1 = makeBot('bot-1');
    const bot2 = makeBot('bot-2');
    const item = makeItem('item-1', 'bot-1');
    const worker = makeWorker('worker-1', 'item-1', 'bot-1');

    queryClient.setQueryData<BotRecord[]>(botV2Keys.bots(), [bot1, bot2]);
    queryClient.setQueryData<BotItemWithWorkers[]>(botV2Keys.items('bot-1'), [
      { item, workers: [worker] },
    ]);
    queryClient.setQueryData<WorkerInspectionSnapshot>(
      botV2Keys.workerInspect('worker-1'),
      { worker, recentTurnSummaries: ['Turn 1'], pendingQuestion: null }
    );

    const onConnectorOffer = vi.fn();
    const wrapper = ({ children }: PropsWithChildren) => (
      <QueryClientProvider client={queryClient}>
        <BackendTransportProvider transport={transport}>
          {children}
        </BackendTransportProvider>
      </QueryClientProvider>
    );

    const { unmount } = renderHook(
      () => useBotHostEvents({ botId: 'bot-1', onConnectorOffer }),
      { wrapper }
    );

    await act(async () => {
      await Promise.resolve();
    });

    expect(transport.listen).toHaveBeenCalledWith(
      BOT_V2_HOST_EVENT_CHANNEL,
      expect.any(Function)
    );

    // 1. Worker live phase & status update patches both items list and worker inspect cache
    act(() => {
      listener?.({
        kind: 'bot_worker_updated',
        botId: 'bot-1',
        itemId: 'item-1',
        workerRunId: 'worker-1',
        status: 'completed',
        progressPhase: 'All tests passed',
      });
    });

    const cachedItems = queryClient.getQueryData<BotItemWithWorkers[]>(
      botV2Keys.items('bot-1')
    );
    expect(cachedItems?.[0].workers[0].status).toBe('completed');
    expect(cachedItems?.[0].workers[0].progressPhase).toBe('All tests passed');

    const cachedInspect = queryClient.getQueryData<WorkerInspectionSnapshot>(
      botV2Keys.workerInspect('worker-1')
    );
    expect(cachedInspect?.worker.status).toBe('completed');
    expect(cachedInspect?.worker.progressPhase).toBe('All tests passed');

    // 2. Stale item version is ignored; newer item version patches status
    act(() => {
      listener?.({
        kind: 'bot_item_changed',
        botId: 'bot-1',
        groupId: null,
        itemId: 'item-1',
        status: 'open',
        version: 1,
      });
    });
    expect(
      queryClient.getQueryData<BotItemWithWorkers[]>(
        botV2Keys.items('bot-1')
      )?.[0].item.status
    ).toBe('working');

    act(() => {
      listener?.({
        kind: 'bot_item_changed',
        botId: 'bot-1',
        groupId: null,
        itemId: 'item-1',
        status: 'done',
        version: 3,
      });
    });
    const updatedItem = queryClient.getQueryData<BotItemWithWorkers[]>(
      botV2Keys.items('bot-1')
    )?.[0].item;
    expect(updatedItem?.status).toBe('done');
    expect(updatedItem?.version).toBe(3);

    // 3. Connector offer emits directly to callback
    const offer: BotConnectorOffer = {
      offerId: 'offer-github',
      botId: 'bot-1',
      provider: 'GitHub',
      connectorKind: 'mcp_server',
      suggestedBindingId: 'github-mcp',
      reason: 'Need GitHub PR access',
      suggestedAccountId: 'acc-1',
      suggestedAllowedTools: ['create_pull_request'],
      inheritableByWorkers: true,
    };
    act(() => {
      listener?.({ kind: 'bot_connector_offer_emitted', offer });
    });
    expect(onConnectorOffer).toHaveBeenCalledWith(offer);

    // 3b. Group-scoped connector offer must NOT fire DM onConnectorOffer callback
    act(() => {
      listener?.({
        kind: 'bot_connector_offer_emitted',
        groupId: 'group-1',
        offer: {
          ...offer,
          offerId: 'offer-group-only',
          origin: {
            kind: 'group_chat',
            botId: 'bot-1',
            groupId: 'group-1',
          },
        },
      });
    });
    expect(onConnectorOffer).toHaveBeenCalledTimes(1);

    // 4. Deleting a bot removes it immediately from cached list AND cached group memberships
    queryClient.setQueryData(['group_v2', 'detail', 'group-1'], {
      group: {
        id: 'group-1',
        slug: 'core-squad',
        name: 'Core Squad',
        homePath: '/home/.dimo/groups/core-squad',
        governanceMode: 'lead_coordinated',
        tagHue: null,
        status: 'active',
        createdAt: '2026-11-30T00:00:00Z',
        updatedAt: '2026-11-30T00:00:00Z',
      },
      memberships: [
        {
          id: 'gm-1',
          groupId: 'group-1',
          botId: 'bot-1',
          role: 'lead',
          createdAt: '2026-11-30T00:00:00Z',
          updatedAt: '2026-11-30T00:00:00Z',
        },
        {
          id: 'gm-2',
          groupId: 'group-1',
          botId: 'bot-2',
          role: 'member',
          createdAt: '2026-11-30T00:00:00Z',
          updatedAt: '2026-11-30T00:00:00Z',
        },
      ],
    });
    act(() => {
      listener?.({ kind: 'bot_deleted', botId: 'bot-2' });
    });
    const remainingBots = queryClient.getQueryData<BotRecord[]>(
      botV2Keys.bots()
    );
    expect(remainingBots?.map((b) => b.id)).toEqual(['bot-1']);
    const updatedGroupDetail = queryClient.getQueryData<{
      memberships: Array<{ botId: string }>;
    }>(['group_v2', 'detail', 'group-1']);
    expect(updatedGroupDetail?.memberships.map((m) => m.botId)).toEqual([
      'bot-1',
    ]);

    // Zero polling intervals scheduled, and both channel listeners clean up on unmount
    expect(setIntervalSpy).not.toHaveBeenCalled();
    unmount();
    expect(unlisten).toHaveBeenCalledTimes(2);
    setIntervalSpy.mockRestore();
  });
});
