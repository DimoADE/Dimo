import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { describe, expect, it, vi } from 'vitest';
import type {
  BotItemRecord,
  BotWorkerRunRecord,
  WorkspaceTopologySnapshot,
} from 'shared/types';
import { HotkeysProvider } from 'react-hotkeys-hook';
import i18n from '@/i18n';
import {
  BackendTransportProvider,
  type BackendTransport,
} from '@/lib/transport';

import type {
  WorkerHandOverResult,
  WorkerInspectionSnapshot,
} from '../api';
import { BotItemsWorkersTab } from './index';

const NOW_MS = Date.parse('2026-11-30T10:00:00Z');

const TOPOLOGY: WorkspaceTopologySnapshot = {
  generatedAt: '2026-11-30T10:00:00Z',
  hosts: [
    { environmentId: 'env-local', label: 'Mac Studio', isLocal: true, online: true },
    { environmentId: 'env-gpu', label: 'Linux GPU', isLocal: false, online: true },
  ],
  projects: [
    {
      projectId: 'proj-dimo',
      name: 'dimo-core',
      environmentId: 'env-gpu',
      rootPath: '/srv/dimo',
      defaultBranch: 'main',
    },
  ],
  agents: [],
};

const NEEDS_YOU_ITEM: BotItemRecord = {
  id: 'item-needs',
  botId: 'bot-1',
  groupId: null,
  parentItemId: null,
  title: 'Approve database migration',
  summary: 'Confirm destructive column drop on staging',
  status: 'needs_you',
  priority: 'urgent',
  sourceKind: 'pulse',
  sourceRef: null,
  needsYouReason: 'Production schema approval required before worker applies migration.',
  needsYouPayload: { kind: 'approval' },
  waitingUntil: null,
  waitingEventTopic: null,
  version: 4,
  createdAt: '2026-11-30T09:00:00Z',
  updatedAt: '2026-11-30T09:30:00Z',
};

const WORKING_ITEM: BotItemRecord = {
  id: 'item-work',
  botId: 'bot-1',
  groupId: null,
  parentItemId: null,
  title: 'Build Bot v2 items UI',
  summary: 'Parallel frontend and remote test runners',
  status: 'working',
  priority: 'normal',
  sourceKind: 'user',
  sourceRef: null,
  needsYouReason: null,
  needsYouPayload: null,
  waitingUntil: '2026-11-30T10:05:30Z',
  waitingEventTopic: null,
  version: 2,
  createdAt: '2026-11-30T09:10:00Z',
  updatedAt: '2026-11-30T09:50:00Z',
};

const RUNNING_WORKER: BotWorkerRunRecord = {
  id: 'worker-run-1',
  itemId: 'item-work',
  botId: 'bot-1',
  delegationRunId: null,
  conversationId: 'conv-run-1',
  roleLabel: 'Remote Test Runner',
  targetEnvironmentId: 'env-gpu',
  targetProjectId: 'proj-dimo',
  worktreeStrategy: 'new_worktree',
  worktreePath: '/srv/dimo/.worktrees/test-runner',
  gitBranch: 'bot-v2/tests',
  agentId: 'codex',
  modelId: 'gpt-5',
  status: 'running',
  progressPhase: 'Running cargo test -p bots',
  resultSummary: null,
  errorMessage: null,
  handedOverAt: null,
  createdAt: '2026-11-30T09:15:00Z',
  updatedAt: '2026-11-30T09:55:00Z',
  finishedAt: null,
};

const PAUSED_WORKER: BotWorkerRunRecord = {
  ...RUNNING_WORKER,
  id: 'worker-paused-2',
  conversationId: 'conv-paused-2',
  roleLabel: 'Rate-Limited Worker',
  targetEnvironmentId: null,
  status: 'usage_limit_paused',
  progressPhase: 'Waiting for rate limit window reset',
};

describe('BotItemsWorkersTab', () => {
  it('filters items by status and optimistically resolves Needs You approvals', async () => {
    await i18n.changeLanguage('en');
    let resolveDeferred!: (value: BotItemRecord) => void;
    const resolvePromise = new Promise<BotItemRecord>((resolve) => {
      resolveDeferred = resolve;
    });

    const call = vi.fn(async (command: string) => {
      if (command === 'bot_v2.items_list') {
        return {
          items: [NEEDS_YOU_ITEM, WORKING_ITEM],
          workers: [RUNNING_WORKER, PAUSED_WORKER],
        };
      }
      if (command === 'bot_v2.workspace_topology') return TOPOLOGY;
      if (command === 'bot_v2.item_resolve_needs_you') return resolvePromise;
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

    render(
      <HotkeysProvider>
        <QueryClientProvider client={queryClient}>
          <BackendTransportProvider transport={transport}>
            <BotItemsWorkersTab botId="bot-1" nowMs={NOW_MS} />
          </BackendTransportProvider>
        </QueryClientProvider>
      </HotkeysProvider>
    );

    expect(
      await screen.findByText('Approve database migration')
    ).toBeInTheDocument();
    expect(screen.getByText('Build Bot v2 items UI')).toBeInTheDocument();

    // Filter to Needs You only
    fireEvent.click(screen.getByRole('tab', { name: /needs you/i }));
    expect(screen.getByText('Approve database migration')).toBeInTheDocument();
    expect(screen.queryByText('Build Bot v2 items UI')).toBeNull();

    // Fill optional note and click Approve
    fireEvent.change(screen.getByLabelText(/resolution note/i), {
      target: { value: 'Looks safe on staging' },
    });
    fireEvent.click(screen.getByRole('button', { name: /^approve$/i }));

    // Optimistic transition removes item from Needs You filter immediately before server resolves
    await waitFor(() => {
      expect(screen.queryByText('Approve database migration')).toBeNull();
    });

    expect(call).toHaveBeenCalledWith('bot_v2.item_resolve_needs_you', {
      request: {
        itemId: 'item-needs',
        expectedVersion: 4,
        decision: 'approve',
        note: 'Looks safe on staging',
        responsePayload: { answer: 'Looks safe on staging' },
      },
    });

    // Complete server response
    resolveDeferred({
      ...NEEDS_YOU_ITEM,
      status: 'working',
      needsYouReason: null,
      version: 5,
    });

    fireEvent.click(screen.getByRole('tab', { name: /working/i }));
    expect(
      await screen.findByText('Approve database migration')
    ).toBeInTheDocument();
  });

  it('supports worker swimlane badges, usage-limit countdown, inspect/steer/cancel/hand-over actions', async () => {
    await i18n.changeLanguage('en');
    const inspectSnapshot: WorkerInspectionSnapshot = {
      worker: RUNNING_WORKER,
      recentTurnSummaries: ['Checked crates/bots schema', 'Running test suite'],
      pendingQuestion: null,
    };
    const handOverResult: WorkerHandOverResult = {
      worker: {
        ...RUNNING_WORKER,
        status: 'handed_over',
        handedOverAt: '2026-11-30T10:01:00Z',
      },
      promotedConversationId: 'conv-run-1',
      worktreePath: RUNNING_WORKER.worktreePath,
    };

    const call = vi.fn(async (command: string) => {
      if (command === 'bot_v2.items_list') {
        return {
          items: [WORKING_ITEM],
          workers: [RUNNING_WORKER, PAUSED_WORKER],
        };
      }
      if (command === 'bot_v2.workspace_topology') return TOPOLOGY;
      if (command === 'bot_v2.worker_inspect') return inspectSnapshot;
      if (command === 'bot_v2.worker_steer') {
        return {
          ...RUNNING_WORKER,
          progressPhase: 'Steering received: focus on flaky test',
        };
      }
      if (command === 'bot_v2.worker_cancel') {
        return { ...PAUSED_WORKER, status: 'cancelled' };
      }
      if (command === 'bot_v2.worker_hand_over') return handOverResult;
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

    const onOpenConversation = vi.fn();
    const onWorkerHandedOver = vi.fn();

    render(
      <HotkeysProvider>
        <QueryClientProvider client={queryClient}>
          <BackendTransportProvider transport={transport}>
            <BotItemsWorkersTab
              botId="bot-1"
              nowMs={NOW_MS}
              onOpenConversation={onOpenConversation}
              onWorkerHandedOver={onWorkerHandedOver}
              renderConversationTimeline={(convId, envId) => (
                <div data-testid="embedded-timeline">
                  Timeline {convId}@{envId ?? 'local'}
                </div>
              )}
            />
          </BackendTransportProvider>
        </QueryClientProvider>
      </HotkeysProvider>
    );

    // Verify Host badge (remote & local), Project, Git branch, Agent/Model, Phase, and Usage-Limit countdown
    expect(await screen.findByText('Remote: Linux GPU')).toBeInTheDocument();
    expect(screen.getByText('Local')).toBeInTheDocument();
    expect(screen.getAllByText('dimo-core').length).toBeGreaterThan(0);
    expect(screen.getAllByText('bot-v2/tests').length).toBeGreaterThan(0);
    expect(screen.getByText('Running cargo test -p bots')).toBeInTheDocument();
    expect(
      screen.getByTestId('worker-countdown-worker-paused-2')
    ).toHaveTextContent('Resumes in 5m 30s');

    // 1. Inspect Timeline opens split-pane WorkerInspectorDrawer with embedded timeline & Open Full Timeline callback
    const runningRow = screen.getByTestId('worker-swimlane-worker-run-1');
    fireEvent.click(
      runningRow.querySelector('button:nth-of-type(1)') as HTMLButtonElement
    );

    expect(screen.getByTestId('worker-inspector-drawer')).toBeInTheDocument();
    expect(screen.getByTestId('embedded-timeline')).toHaveTextContent(
      'Timeline conv-run-1@env-gpu'
    );

    fireEvent.click(
      screen.getByRole('button', { name: /open full timeline/i })
    );
    expect(onOpenConversation).toHaveBeenCalledWith('conv-run-1', 'env-gpu');

    // 2. Steer worker from drawer input
    fireEvent.change(screen.getByLabelText(/steer worker instruction/i), {
      target: { value: 'Focus on flaky test' },
    });
    const drawer = screen.getByTestId('worker-inspector-drawer');
    const drawerSubmit = drawer.querySelector(
      'form button[type="submit"]'
    ) as HTMLButtonElement;
    fireEvent.click(drawerSubmit);

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.worker_steer', {
        workerRunId: 'worker-run-1',
        instruction: 'Focus on flaky test',
      });
    });

    // 3. Hand Over to Workspace from drawer
    fireEvent.click(
      screen.getByRole('button', { name: /hand over to workspace/i })
    );
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.worker_hand_over', {
        workerRunId: 'worker-run-1',
      });
    });
    expect(onWorkerHandedOver).toHaveBeenCalledWith(handOverResult);

    // 4. Cancel paused worker from swimlane row
    const pausedRow = screen.getByTestId('worker-swimlane-worker-paused-2');
    const cancelBtn = pausedRow.querySelector(
      'button:nth-of-type(3)'
    ) as HTMLButtonElement;
    fireEvent.click(cancelBtn);

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.worker_cancel', {
        workerRunId: 'worker-paused-2',
        reason: null,
      });
    });
  });

  it('creates a new item from the New item dialog via bot_v2.item_create', async () => {
    await i18n.changeLanguage('en');
    const createdItem: BotItemRecord = {
      ...WORKING_ITEM,
      id: 'item-created-9',
      title: 'Draft v2.5 release checklist',
      summary: 'Verify checksums and installers',
      status: 'open',
      priority: 'high',
    };
    const itemsState = [WORKING_ITEM];

    const call = vi.fn(async (command: string) => {
      if (command === 'bot_v2.items_list') {
        return { items: itemsState, workers: [] };
      }
      if (command === 'bot_v2.workspace_topology') return TOPOLOGY;
      if (command === 'bot_v2.item_create') {
        itemsState.push(createdItem);
        return createdItem;
      }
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

    render(
      <HotkeysProvider>
        <QueryClientProvider client={queryClient}>
          <BackendTransportProvider transport={transport}>
            <BotItemsWorkersTab botId="bot-1" botName="Release Ops" nowMs={NOW_MS} />
          </BackendTransportProvider>
        </QueryClientProvider>
      </HotkeysProvider>
    );

    expect(
      await screen.findByText('Build Bot v2 items UI')
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: /new item/i }));
    const titleInput = await screen.findByLabelText(/^title$/i);
    fireEvent.change(titleInput, {
      target: { value: 'Draft v2.5 release checklist' },
    });
    fireEvent.change(screen.getByLabelText(/details/i), {
      target: { value: 'Verify checksums and installers' },
    });
    fireEvent.change(screen.getByLabelText(/^priority$/i), {
      target: { value: 'high' },
    });
    fireEvent.click(screen.getByRole('button', { name: /create item/i }));

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.item_create', {
        request: expect.objectContaining({
          botId: 'bot-1',
          title: 'Draft v2.5 release checklist',
          summary: 'Verify checksums and installers',
          priority: 'high',
        }),
      });
    });
  });
});
