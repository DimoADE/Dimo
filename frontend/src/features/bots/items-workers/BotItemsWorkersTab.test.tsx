import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/react';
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

import type { WorkerInspectionSnapshot, WorkerTransferResult } from '../api';
import { BotItemsWorkersTab } from './index';

const NOW_MS = Date.parse('2026-11-30T10:00:00Z');

const TOPOLOGY: WorkspaceTopologySnapshot = {
  generatedAt: '2026-11-30T10:00:00Z',
  hosts: [
    {
      environmentId: 'env-local',
      label: 'Mac Studio',
      isLocal: true,
      online: true,
    },
    {
      environmentId: 'env-gpu',
      label: 'Linux GPU',
      isLocal: false,
      online: true,
    },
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
  needsYouReason:
    'Production schema approval required before worker applies migration.',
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
  updatedAt: '2026-11-30T09:50:00Z',
};

describe('BotItemsWorkersTab (Worker session list)', () => {
  it('strictly shows dispatched Worker sessions and excludes NeedsYou and bare standalone BotItems', async () => {
    await i18n.changeLanguage('en');

    const call = vi.fn(async (command: string) => {
      if (command === 'bot_v2.items_list') {
        return {
          items: [NEEDS_YOU_ITEM, WORKING_ITEM],
          workers: [RUNNING_WORKER, PAUSED_WORKER],
        };
      }
      if (command === 'bot_v2.workspace_topology') return TOPOLOGY;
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
      await screen.findByTestId('worker-session-row-worker-run-1')
    ).toBeInTheDocument();
    expect(screen.queryByTestId('worker-needs-you-item-needs')).toBeNull();
    expect(
      screen.queryByTestId('bot-standalone-item-item-needs')
    ).toBeNull();
  });

  it('renders full-style WorkerSessionRow cards with task title, Host, Project, Worktree, and actions', async () => {
    await i18n.changeLanguage('en');
    const inspectSnapshot: WorkerInspectionSnapshot = {
      worker: RUNNING_WORKER,
      recentTurnSummaries: ['Checked crates/bots schema', 'Running test suite'],
      pendingQuestion: null,
    };
    const transferResult: WorkerTransferResult = {
      worker: {
        ...RUNNING_WORKER,
        botId: 'bot-2',
        itemId: 'item-2',
        progressPhase: 'transferred_from:bot-1',
      },
      item: {
        ...WORKING_ITEM,
        id: 'item-2',
        botId: 'bot-2',
      },
      fromBotId: 'bot-1',
      toBotId: 'bot-2',
    };

    const call = vi.fn(async (command: string) => {
      if (command === 'bot_v2.list') {
        return [
          {
            id: 'bot-1',
            name: 'Owner Bot',
            slug: 'owner-bot',
            status: 'active',
            defaultAgentId: 'claude_code',
            homePath: '/tmp/bot-1',
            createdAt: '2026-11-30T09:00:00Z',
            updatedAt: '2026-11-30T09:00:00Z',
          },
          {
            id: 'bot-2',
            name: 'QA Specialist',
            slug: 'qa-specialist',
            status: 'active',
            defaultAgentId: 'codex',
            homePath: '/tmp/bot-2',
            createdAt: '2026-11-30T09:00:00Z',
            updatedAt: '2026-11-30T09:00:00Z',
          },
        ];
      }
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
      if (command === 'bot_v2.worker_transfer') return transferResult;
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
    const onWorkerTransferred = vi.fn();

    render(
      <HotkeysProvider>
        <QueryClientProvider client={queryClient}>
          <BackendTransportProvider transport={transport}>
            <BotItemsWorkersTab
              botId="bot-1"
              nowMs={NOW_MS}
              onOpenConversation={onOpenConversation}
              onWorkerTransferred={onWorkerTransferred}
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

    // Full-style session row rendered with Worker task title, Host, Project, Worktree
    const runningRow = await screen.findByTestId(
      'worker-session-row-worker-run-1'
    );
    expect(runningRow).toHaveClass('workspace-session-row--full');
    expect(
      within(runningRow).getByText('Build Bot v2 items UI')
    ).toBeInTheDocument();
    expect(screen.getByTestId('worker-host-worker-run-1')).toHaveTextContent(
      'Linux GPU'
    );
    expect(screen.getByTestId('worker-project-worker-run-1')).toHaveTextContent(
      'dimo-core'
    );
    expect(
      screen.getByTestId('worker-worktree-worker-run-1')
    ).toHaveTextContent('bot-v2/tests');
    expect(screen.getByText('Running cargo test -p bots')).toBeInTheDocument();

    expect(screen.getByTestId('worker-host-worker-paused-2')).toHaveTextContent(
      'Local'
    );
    expect(
      screen.getByTestId('worker-countdown-worker-paused-2')
    ).toHaveTextContent('Resumes in 5m 30s');

    // 1. Clicking the session row opens the worker conversation directly
    fireEvent.click(
      within(runningRow).getByRole('button', { name: /Build Bot v2 items UI/i })
    );
    expect(onOpenConversation).toHaveBeenCalledWith(
      'conv-run-1',
      'env-gpu',
      'proj-dimo'
    );

    // 2. Inspect action opens WorkerInspectorDrawer with embedded timeline, steer & hand over
    fireEvent.click(
      within(runningRow).getByRole('button', { name: /inspect timeline/i })
    );
    const drawer = screen.getByTestId('worker-inspector-drawer');
    expect(screen.getByTestId('embedded-timeline')).toHaveTextContent(
      'Timeline conv-run-1@env-gpu'
    );

    fireEvent.change(screen.getByLabelText(/steer worker instruction/i), {
      target: { value: 'Focus on flaky test' },
    });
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

    // Transfer to another assistant (Bot -> Bot) replaces the old hand-over-to-workspace button
    expect(
      screen.queryByRole('button', { name: /hand over to workspace/i })
    ).not.toBeInTheDocument();

    fireEvent.click(
      within(drawer).getByRole('button', { name: /transfer to assistant/i })
    );
    const botOption = await screen.findByTestId('bot-handoff-option-bot-2');
    expect(
      screen.queryByTestId('bot-handoff-option-bot-1')
    ).not.toBeInTheDocument();
    fireEvent.click(botOption);
    fireEvent.change(screen.getByTestId('bot-handoff-note-input'), {
      target: { value: 'Take over QA verification' },
    });
    fireEvent.click(screen.getByTestId('bot-handoff-confirm'));

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.worker_transfer', {
        workerRunId: 'worker-run-1',
        targetBotId: 'bot-2',
        note: 'Take over QA verification',
      });
    });
    expect(onWorkerTransferred).toHaveBeenCalledWith(transferResult);

    // 3. Cancel paused worker from row hover actions
    const pausedRow = screen.getByTestId('worker-session-row-worker-paused-2');
    fireEvent.click(
      within(pausedRow).getByRole('button', { name: /^cancel$/i })
    );

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.worker_cancel', {
        workerRunId: 'worker-paused-2',
        reason: null,
      });
    });
  });

  it('shows a clean empty state when no worker sessions exist', async () => {
    await i18n.changeLanguage('en');
    const call = vi.fn(async (command: string) => {
      if (command === 'bot_v2.items_list') return { items: [], workers: [] };
      if (command === 'bot_v2.workspace_topology') return TOPOLOGY;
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

    expect(await screen.findByText('No worker sessions')).toBeInTheDocument();
  });
});
