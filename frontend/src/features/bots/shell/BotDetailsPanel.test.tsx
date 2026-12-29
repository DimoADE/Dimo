import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  BotChatSessionSummary,
  BotItemRecord,
  BotRecord,
  BotWorkerRunRecord,
} from 'shared/types';
import { ThemeMode } from 'shared/types';
import { BackendTransportProvider } from '@/lib/transport';
import type { BackendTransport } from '@/lib/transport';
import type { SessionDetailsModel } from '@/components/panels/session-details/sessionDetailsModel';
import {
  BotDetailsPanel,
  groupBotSessionsWithWorkers,
} from './BotDetailsPanel';

const mockState = vi.hoisted(() => ({
  detailsModel: {
    kind: 'ready',
    title: 'Release Coordinator',
    agentId: 'claude_code',
    status: 'done',
    model: 'claude-sonnet-4-5',
    branch: 'main',
    sessionId: 'conv-bot-active',
    extensionId: null,
    plan: [{ content: 'Run checks', status: 'in_progress' }],
    activeMessageId: 'turn-1',
    messages: [
      {
        turnId: 'turn-1',
        ordinal: 1,
        preview: 'Ship the release gate',
        changes: { files: [], additions: null, deletions: null },
      },
    ],
    usage: {
      totalTokens: 12450,
      cacheRate: 0.62,
      truncated: false,
      itemized: true,
      contextUsed: 4000,
      contextWindowMax: 200000,
      byModel: [
        {
          key: 'claude-sonnet-4-5',
          label: 'claude-sonnet-4-5',
          tokens: 12450,
          cacheRate: 0.62,
        },
      ],
      byMessage: [
        {
          turnId: 'turn-1',
          ordinal: 1,
          preview: 'Ship the release gate',
          tokens: 12450,
        },
      ],
    },
  } as SessionDetailsModel,
}));

vi.mock('@/components/ThemeProvider', () => ({
  useTheme: () => ({
    theme: ThemeMode.LIGHT,
    resolvedTheme: 'light',
    setTheme: () => undefined,
  }),
}));

vi.mock('@/features/conversation/useConversationTimeline', () => ({
  useConversationTimeline: () => ({
    timeline: [],
    sideRows: [],
    sessionConfigOptions: [],
    currentTurnId: null,
  }),
  useConversationSessionFacts: () => ({
    sessionId: 'conv-bot-active',
    hasDetail: true,
    error: null,
    title: 'Release Coordinator',
    status: 'done',
    agentId: 'claude_code',
    model: 'claude-sonnet-4-5',
    acpSessionId: null,
    externalSessionId: null,
    turnInFlight: false,
    sessionStats: null,
    truncated: false,
  }),
}));

vi.mock('@/components/panels/session-details/sessionDetailsModel', () => ({
  buildSessionDetails: () => mockState.detailsModel,
}));

const TEST_BOT: BotRecord = {
  id: 'bot-alpha',
  slug: 'release-captain',
  name: 'Release Captain',
  homePath: '/home/tester/.dimo/bots/release-captain',
  status: 'active',
  defaultAgentId: 'claude_code',
  defaultModel: 'claude-sonnet-4-5',
  createdAt: '2026-11-30T00:00:00Z',
  updatedAt: '2026-11-30T00:00:00Z',
};

const ACTIVE_SESSION: BotChatSessionSummary = {
  conversationId: 'conv-bot-active',
  name: 'Release Captain Coordinator',
  isActive: true,
  isPrimary: true,
  createdAt: '2026-11-30T08:00:00Z',
  updatedAt: '2026-11-30T09:00:00Z',
  messageCount: 6,
};

const PREVIOUS_SESSION: BotChatSessionSummary = {
  conversationId: 'conv-bot-prev',
  name: 'Previous Sprint Thread',
  isActive: false,
  isPrimary: false,
  createdAt: '2026-11-29T08:00:00Z',
  updatedAt: '2026-11-29T10:00:00Z',
  messageCount: 3,
};

const WORKER_ITEM_ACTIVE: BotItemRecord = {
  id: 'item-1',
  botId: TEST_BOT.id,
  groupId: null,
  parentItemId: null,
  title: 'Verify frontend gate',
  summary: 'Run unit tests',
  status: 'working',
  priority: 'high',
  sourceKind: 'user',
  sourceRef: null,
  needsYouReason: null,
  needsYouPayload: null,
  waitingUntil: null,
  waitingEventTopic: null,
  version: 1,
  createdAt: '2026-11-30T08:10:00Z',
  updatedAt: '2026-11-30T08:15:00Z',
};

const WORKER_ACTIVE: BotWorkerRunRecord = {
  id: 'wrk-1',
  itemId: WORKER_ITEM_ACTIVE.id,
  botId: TEST_BOT.id,
  delegationRunId: null,
  conversationId: 'conv-worker-1',
  roleLabel: 'Frontend Verification Worker',
  targetEnvironmentId: 'env-local',
  targetProjectId: 'proj-dimo',
  worktreeStrategy: 'new_worktree',
  worktreePath: '/tmp/wt-1',
  gitBranch: 'bot-v2/fe-gate',
  agentId: 'claude_code',
  modelId: 'claude-sonnet-4-5',
  status: 'running',
  progressPhase: 'Running vitest',
  resultSummary: null,
  errorMessage: null,
  handedOverAt: null,
  createdAt: '2026-11-30T08:15:00Z',
  updatedAt: '2026-11-30T08:20:00Z',
  finishedAt: null,
};

const WORKER_ITEM_PREV: BotItemRecord = {
  ...WORKER_ITEM_ACTIVE,
  id: 'item-2',
  title: 'Audit previous sprint docs',
  sourceRef: PREVIOUS_SESSION.conversationId,
  createdAt: '2026-11-29T08:30:00Z',
  updatedAt: '2026-11-29T09:00:00Z',
};

const WORKER_PREV: BotWorkerRunRecord = {
  ...WORKER_ACTIVE,
  id: 'wrk-2',
  itemId: WORKER_ITEM_PREV.id,
  conversationId: 'conv-worker-2',
  roleLabel: 'Docs Audit Worker',
  targetEnvironmentId: null,
  gitBranch: 'bot-v2/docs-audit',
  status: 'completed',
  createdAt: '2026-11-29T08:35:00Z',
  updatedAt: '2026-11-29T08:50:00Z',
  finishedAt: '2026-11-29T08:50:00Z',
};

function createTestTransport(options?: {
  sessions?: BotChatSessionSummary[];
  items?: BotItemRecord[];
  workers?: BotWorkerRunRecord[];
}) {
  const sessions = options?.sessions ?? [ACTIVE_SESSION, PREVIOUS_SESSION];
  const items = options?.items ?? [WORKER_ITEM_ACTIVE, WORKER_ITEM_PREV];
  const workers = options?.workers ?? [WORKER_ACTIVE, WORKER_PREV];

  const call = vi.fn(async (command: string, args: Record<string, unknown>) => {
    switch (command) {
      case 'bot_v2.chat_ensure':
        return {
          botId: TEST_BOT.id,
          sessionId: ACTIVE_SESSION.conversationId,
          conversationId: ACTIVE_SESSION.conversationId,
        };
      case 'bot_v2.chat_list_sessions':
        return sessions;
      case 'bot_v2.items_list':
        return { items, workers };
      case 'bot_v2.chat_switch_session':
        return {
          botId: TEST_BOT.id,
          sessionId: String(args.conversationId ?? ''),
          conversationId: String(args.conversationId ?? ''),
        };
      case 'bot_v2.chat_new_session':
        return {
          botId: TEST_BOT.id,
          sessionId: 'conv-bot-new',
          conversationId: 'conv-bot-new',
        };
      default:
        throw new Error(`Unexpected command: ${command}`);
    }
  });

  const transport: BackendTransport = {
    environment: 'desktop',
    call: call as BackendTransport['call'],
    listen: vi.fn(async () => () => undefined),
  };

  return { transport, call };
}

function renderPanel(
  transport: BackendTransport,
  props?: Partial<React.ComponentProps<typeof BotDetailsPanel>>
) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return render(
    <QueryClientProvider client={queryClient}>
      <BackendTransportProvider transport={transport}>
        <BotDetailsPanel bot={TEST_BOT} {...props} />
      </BackendTransportProvider>
    </QueryClientProvider>
  );
}

describe('groupBotSessionsWithWorkers', () => {
  it('excludes worker conversations from Level 1 and groups workers by sourceRef and time window', () => {
    const leakedWorkerSession: BotChatSessionSummary = {
      conversationId: WORKER_ACTIVE.conversationId!,
      name: 'Frontend Verification Worker',
      isActive: false,
      isPrimary: false,
      createdAt: WORKER_ACTIVE.createdAt,
      updatedAt: WORKER_ACTIVE.updatedAt,
      messageCount: 1,
    };

    const grouped = groupBotSessionsWithWorkers(
      [ACTIVE_SESSION, leakedWorkerSession, PREVIOUS_SESSION],
      [
        { item: WORKER_ITEM_ACTIVE, workers: [WORKER_ACTIVE] },
        { item: WORKER_ITEM_PREV, workers: [WORKER_PREV] },
      ],
      ACTIVE_SESSION.conversationId
    );

    expect(grouped.map((g) => g.session.conversationId)).toEqual([
      ACTIVE_SESSION.conversationId,
      PREVIOUS_SESSION.conversationId,
    ]);
    expect(grouped[0].workers.map((w) => w.worker.id)).toEqual([
      WORKER_ACTIVE.id,
    ]);
    expect(grouped[1].workers.map((w) => w.worker.id)).toEqual([
      WORKER_PREV.id,
    ]);
  });
});

describe('BotDetailsPanel', () => {
  beforeEach(() => {
    mockState.detailsModel = {
      kind: 'ready',
      title: 'Release Coordinator',
      agentId: 'claude_code',
      status: 'done',
      model: 'claude-sonnet-4-5',
      branch: 'main',
      sessionId: 'conv-bot-active',
      extensionId: null,
      plan: [{ content: 'Run checks', status: 'in_progress' }],
      activeMessageId: 'turn-1',
      messages: [
        {
          turnId: 'turn-1',
          ordinal: 1,
          preview: 'Ship the release gate',
          changes: { files: [], additions: null, deletions: null },
        },
      ],
      usage: {
        totalTokens: 12450,
        cacheRate: 0.62,
        truncated: false,
        itemized: true,
        contextUsed: 4000,
        contextWindowMax: 200000,
        byModel: [
          {
            key: 'claude-sonnet-4-5',
            label: 'claude-sonnet-4-5',
            tokens: 12450,
            cacheRate: 0.62,
          },
        ],
        byMessage: [
          {
            turnId: 'turn-1',
            ordinal: 1,
            preview: 'Ship the release gate',
            tokens: 12450,
          },
        ],
      },
    };
  });

  it('renders only Session History and Token Statistics without message navigation, plan, or quota cards', async () => {
    const { transport } = createTestTransport();
    renderPanel(transport);

    const panel = await screen.findByTestId('bot-details-panel');
    expect(
      within(panel).getByTestId('bot-sessions-history-section')
    ).toBeInTheDocument();
    expect(
      within(panel).getByTestId('bot-token-stats-section')
    ).toBeInTheDocument();

    // Only two top-level <section> elements exist in Details.
    expect(panel.querySelectorAll('section')).toHaveLength(2);

    // Message navigation, plan progress, and quota cards must not be rendered.
    expect(screen.queryByTestId('session-message-nav')).not.toBeInTheDocument();
    expect(screen.queryByTestId('session-quota-card')).not.toBeInTheDocument();
    expect(screen.queryByRole('progressbar')).not.toBeInTheDocument();

    // Token statistics render total tokens, cache rate, and model list without a by-model/by-message toggle.
    const tokenSection = within(panel).getByTestId('bot-token-stats-section');
    expect(within(tokenSection).queryAllByRole('radio')).toHaveLength(0);
    expect(
      within(tokenSection).queryByText(/by message|按消息/i)
    ).not.toBeInTheDocument();
    expect(await screen.findByTestId('session-total-tokens')).toHaveTextContent(
      '12,450'
    );
    expect(screen.getByTestId('session-cache-rate')).toHaveTextContent('62%');
    expect(screen.getByTestId('session-usage-list')).toHaveTextContent(
      'claude-sonnet-4-5'
    );
  });

  it('keeps Level 2 workers collapsed by default, expands on toggle, and opens worker timeline on click', async () => {
    const user = userEvent.setup();
    const onOpenWorkerTimeline = vi.fn();
    const onJumpToChat = vi.fn();
    const { transport, call } = createTestTransport();

    renderPanel(transport, { onOpenWorkerTimeline, onJumpToChat });

    // Level 1 Bot sessions are visible immediately.
    expect(
      await screen.findByTestId(
        `bot-session-row-${ACTIVE_SESSION.conversationId}`
      )
    ).toBeInTheDocument();
    expect(
      screen.getByTestId(`bot-session-row-${PREVIOUS_SESSION.conversationId}`)
    ).toBeInTheDocument();

    // Level 2 Workers are collapsed by default.
    expect(
      screen.queryByTestId(
        `bot-session-workers-${ACTIVE_SESSION.conversationId}`
      )
    ).not.toBeInTheDocument();
    expect(
      screen.queryByTestId(`bot-session-worker-row-${WORKER_ACTIVE.id}`)
    ).not.toBeInTheDocument();

    // Expand Level 2 Workers under the active Bot session.
    const toggleBtn = screen.getByTestId(
      `bot-session-toggle-${ACTIVE_SESSION.conversationId}`
    );
    expect(toggleBtn).toHaveAttribute('aria-expanded', 'false');
    await user.click(toggleBtn);
    expect(toggleBtn).toHaveAttribute('aria-expanded', 'true');

    const workerRow = screen.getByTestId(
      `bot-session-worker-row-${WORKER_ACTIVE.id}`
    );
    expect(workerRow).toHaveTextContent('Frontend Verification Worker');

    // Clicking the worker opens its timeline without switching the Bot session.
    await user.click(workerRow);
    expect(onOpenWorkerTimeline).toHaveBeenCalledWith(
      WORKER_ACTIVE.conversationId,
      WORKER_ACTIVE.targetEnvironmentId,
      WORKER_ACTIVE.targetProjectId
    );
    expect(call).not.toHaveBeenCalledWith(
      'bot_v2.chat_switch_session',
      expect.anything()
    );

    // Collapsing hides Level 2 Workers again.
    await user.click(toggleBtn);
    expect(toggleBtn).toHaveAttribute('aria-expanded', 'false');
    expect(
      screen.queryByTestId(`bot-session-worker-row-${WORKER_ACTIVE.id}`)
    ).not.toBeInTheDocument();

    // Clicking a Level 1 Bot session switches sessions and jumps to chat.
    await user.click(
      screen.getByTestId(`bot-session-row-${PREVIOUS_SESSION.conversationId}`)
    );
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.chat_switch_session', {
        botId: TEST_BOT.id,
        conversationId: PREVIOUS_SESSION.conversationId,
      });
    });
    expect(onJumpToChat).toHaveBeenCalled();
  });

  it('shows empty state in Token Statistics when no token usage has been reported', async () => {
    mockState.detailsModel = {
      kind: 'ready',
      title: 'Release Coordinator',
      agentId: 'claude_code',
      status: 'done',
      model: null,
      branch: null,
      sessionId: 'conv-bot-active',
      extensionId: null,
      plan: [],
      activeMessageId: null,
      messages: [],
      usage: {
        totalTokens: null,
        cacheRate: null,
        truncated: false,
        itemized: false,
        contextUsed: null,
        contextWindowMax: null,
        byModel: [],
        byMessage: [],
      },
    };

    const { transport } = createTestTransport();
    renderPanel(transport);

    const tokenSection = await screen.findByTestId('bot-token-stats-section');
    expect(
      within(tokenSection).queryByTestId('session-total-tokens')
    ).not.toBeInTheDocument();
    expect(tokenSection).toHaveTextContent(
      /No tokens reported yet|还没有上报 Token/
    );
  });

  it('omits top-right status and active agent from header and renders each session Agent icon on the left', async () => {
    const codexSession: BotChatSessionSummary = {
      ...PREVIOUS_SESSION,
      agentId: 'codex',
    };
    const { transport } = createTestTransport({
      sessions: [ACTIVE_SESSION, codexSession],
      items: [],
      workers: [],
    });

    renderPanel(transport);

    const header = await screen.findByTestId('bot-details-header');
    expect(within(header).queryByText(/Claude Code/i)).not.toBeInTheDocument();
    expect(
      within(header).queryByText(/claude-sonnet-4-5/i)
    ).not.toBeInTheDocument();
    expect(
      within(header).queryByText(/Active|Running|运行中/i)
    ).not.toBeInTheDocument();
    expect(within(header).queryByRole('img')).not.toBeInTheDocument();

    const activeRow = await screen.findByTestId(
      `bot-session-row-${ACTIVE_SESSION.conversationId}`
    );
    const activeIcon = within(activeRow).getByTestId(
      `bot-session-agent-icon-${ACTIVE_SESSION.conversationId}`
    );
    expect(activeIcon).toHaveAttribute('data-agent-id', 'claude_code');
    expect(within(activeIcon).getByAltText('Claude Code')).toBeInTheDocument();

    const prevRow = screen.getByTestId(
      `bot-session-row-${codexSession.conversationId}`
    );
    const prevIcon = within(prevRow).getByTestId(
      `bot-session-agent-icon-${codexSession.conversationId}`
    );
    expect(prevIcon).toHaveAttribute('data-agent-id', 'codex');
    expect(within(prevIcon).getByAltText('Codex')).toBeInTheDocument();
  });
});
