import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  BotConnectorBindingRecord,
  BotConnectorOffer,
  BotItemRecord,
  BotRecord,
  BotWorkerRunRecord,
} from 'shared/types';
import i18n from '@/i18n';
import {
  BackendTransportProvider,
  type BackendTransport,
} from '@/lib/transport';
import { resetSharedSpaceComposerDrafts } from '@/features/collaboration/spaceComposerDrafts';
import * as conversationTimelineHook from '@/features/conversation/useConversationTimeline';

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
  beforeEach(() => {
    resetSharedSpaceComposerDrafts();
  });

  it('opens worker timelines from dimo://conversation chips and accepts inline ConnectorOffer', async () => {
    await i18n.changeLanguage('en');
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

  it('wires live bot_v2.chat_ensure and bot_v2.chat_send with Enter-to-send and error display', async () => {
    await i18n.changeLanguage('en');
    let failSend = false;
    const call = vi.fn(
      async (command: string, args: Record<string, unknown> = {}) => {
        if (command === 'bot_v2.chat_ensure') {
          return {
            botId: 'bot-1',
            conversationId: 'conv-bot-1',
            sessionId: 'sess-1',
          };
        }
        if (command === 'conversation_detail') {
          return null;
        }
        if (command === 'bot_v2.items_list') {
          return { items: [], workers: [] };
        }
        if (command === 'bot_v2.chat_send') {
          if (failSend) throw new Error('Coordinator offline');
          return {
            botId: String(args.botId),
            conversationId: 'conv-bot-1',
            turnId: 'turn-1',
          };
        }
        return [];
      }
    );

    const transport: BackendTransport = {
      environment: 'desktop',
      call,
      listen: vi.fn(async () => () => {}),
    };

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });

    const user = userEvent.setup();

    render(
      <QueryClientProvider client={queryClient}>
        <BackendTransportProvider transport={transport}>
          <BotChatTab bot={BOT} />
        </BackendTransportProvider>
      </QueryClientProvider>
    );

    const surface = screen.getByTestId('session-composer-editor');
    const editor = surface.querySelector(
      '[contenteditable="true"]'
    ) as HTMLDivElement;
    expect(editor).toBeTruthy();

    await user.click(editor);
    await user.type(editor, 'Check release status');
    await user.keyboard('{Enter}');

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.chat_send', {
        botId: 'bot-1',
        content: 'Check release status',
      });
    });
    expect(await screen.findByText('Check release status')).toBeInTheDocument();

    failSend = true;
    await user.click(editor);
    await user.type(editor, 'Retry deploy');
    await user.click(screen.getByRole('button', { name: /^send$/i }));
    expect(await screen.findByRole('alert')).toHaveTextContent(
      'Coordinator offline'
    );
  });

  it('renders V1 composer controls (file upload, @ reference trigger, and session config summary)', async () => {
    await i18n.changeLanguage('zh-CN');
    const call = vi.fn(async (command: string) => {
      if (command === 'bot_v2.chat_ensure') {
        return {
          botId: 'bot-1',
          conversationId: 'conv-bot-1',
          sessionId: 'sess-1',
        };
      }
      if (command === 'conversation_detail') return null;
      if (command === 'bot_v2.items_list') return { items: [], workers: [] };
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

    const user = userEvent.setup();
    render(
      <QueryClientProvider client={queryClient}>
        <BackendTransportProvider transport={transport}>
          <BotChatTab bot={BOT} />
        </BackendTransportProvider>
      </QueryClientProvider>
    );

    // Choose file button & hidden file input
    expect(screen.getByRole('button', { name: '选择文件' })).toBeInTheDocument();

    // @ trigger button inserts '@' into the editor
    const atBtn = screen.getByRole('button', { name: '@助手' });
    expect(atBtn).toBeInTheDocument();
    await user.click(atBtn);
    const editor = screen
      .getByTestId('session-composer-editor')
      .querySelector('[contenteditable="true"]') as HTMLDivElement;
    expect(editor.textContent).toContain('@');

    // Session settings summary trigger renders for the bot's configured agent
    expect(
      screen.getByTestId('session-settings-summary')
    ).toBeInTheDocument();
  });

  it('renders live streaming assistant responses, working indicator, and Stop action from useConversationTimeline', async () => {
    await i18n.changeLanguage('en');
    const cancelMock = vi.fn(async () => {});
    const baseSnapshot = {
      timeline: [
        {
          key: 'turn-1:user',
          phase: 'persisted' as const,
          revision: 1n,
          turn: {
            id: 'turn-1:user',
            role: 'user' as const,
            blocks: [{ type: 'text' as const, text: 'Hello Mina' }],
            timestamp: '2026-12-01T00:00:00Z',
          },
        },
        {
          key: 'turn-1:assistant',
          phase: 'streaming' as const,
          revision: 2n,
          turn: {
            id: 'turn-1:assistant',
            role: 'assistant' as const,
            blocks: [{ type: 'thinking' as const, text: 'Reasoning...' }],
            timestamp: '2026-12-01T00:00:01Z',
            model: 'claude-sonnet-4',
          },
        },
      ],
      items: [],
      sideRows: [],
      agentId: 'claude_code',
      controlsAgentId: 'claude_code',
      currentTurnId: 'turn-1',
      steeringSupported: false,
      deliveryChannel: 'acp' as const,
      forkSessionSupported: false,
      loading: false,
      error: null,
      lastSequence: 2n,
      sessionModes: { current: null, modes: [] },
      sessionConfigOptions: [],
      sessionGoal: null,
      asyncTasks: [],
      promptSuggestion: null,
      goalControl: vi.fn(),
      stopAsyncTask: vi.fn(),
      clearPromptSuggestion: vi.fn(),
      sendOptimisticTurn: vi.fn(),
      removeOptimisticTurn: vi.fn(),
      refresh: vi.fn(),
      resetAndReload: vi.fn(),
      reconnectAndReload: vi.fn(),
      rebindAndReload: vi.fn(),
      cancel: cancelMock,
      respondPermission: vi.fn(),
      respondQuestion: vi.fn(),
      hasEarlier: false,
      loadOlder: vi.fn(),
      olderTurnsPrependEpoch: 0,
      userTurnsBeforeOffset: 0,
      sessionBindReady: true,
      connecting: false,
      connectingSince: null,
      handoffPending: false,
    };

    const timelineSpy = vi
      .spyOn(conversationTimelineHook, 'useConversationTimeline')
      .mockReturnValue(baseSnapshot as never);

    try {
      const call = vi.fn(async (command: string) => {
        if (command === 'bot_v2.chat_ensure') {
          return {
            botId: 'bot-1',
            conversationId: 'conv-bot-live',
            sessionId: 'sess-live',
          };
        }
        if (command === 'bot_v2.items_list') return { items: [], workers: [] };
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

      const { rerender } = render(
        <QueryClientProvider client={queryClient}>
          <BackendTransportProvider transport={transport}>
            <BotChatTab bot={BOT} />
          </BackendTransportProvider>
        </QueryClientProvider>
      );

      // Thinking indicator + Stop button + double-check delivery ticks appear
      expect(await screen.findByText('Hello Mina')).toBeInTheDocument();
      expect(
        screen.getByTestId('bot-chat-ticks-turn-1:user')
      ).toHaveAttribute('data-status', 'claimed');
      expect(
        screen.getByTestId('bot-chat-working-indicator')
      ).toHaveTextContent('Thinking…');
      const stopBtn = screen.getByRole('button', { name: /^stop$/i });
      fireEvent.click(stopBtn);
      expect(cancelMock).toHaveBeenCalledTimes(1);

      // Once assistant streams text and settles, assistant reply renders and working indicator disappears
      timelineSpy.mockReturnValue({
        ...baseSnapshot,
        currentTurnId: null,
        timeline: [
          baseSnapshot.timeline[0],
          {
            key: 'turn-1:assistant',
            phase: 'settled' as const,
            revision: 3n,
            turn: {
              id: 'turn-1:assistant',
              role: 'assistant' as const,
              blocks: [
                {
                  type: 'text' as const,
                  text: 'Hi! I am Mina. How can I help?',
                },
              ],
              timestamp: '2026-12-01T00:00:02Z',
              model: 'claude-sonnet-4',
            },
          },
        ],
      } as never);

      rerender(
        <QueryClientProvider client={queryClient}>
          <BackendTransportProvider transport={transport}>
            <BotChatTab bot={BOT} />
          </BackendTransportProvider>
        </QueryClientProvider>
      );

      expect(
        await screen.findByText('Hi! I am Mina. How can I help?')
      ).toBeInTheDocument();
      expect(screen.queryByTestId('bot-chat-working-indicator')).toBeNull();
    } finally {
      timelineSpy.mockRestore();
    }
  });

  it('renders the canonical Agent icon (not fallback robot icon) even when timeline.controlsAgentId strips underscores', async () => {
    await i18n.changeLanguage('en');
    const timelineSpy = vi
      .spyOn(conversationTimelineHook, 'useConversationTimeline')
      .mockReturnValue({
        timeline: [],
        items: [],
        sideRows: [],
        agentId: 'claudecode',
        controlsAgentId: 'claudecode',
        currentTurnId: null,
        steeringSupported: false,
        deliveryChannel: 'acp',
        forkSessionSupported: false,
        loading: false,
        error: null,
        lastSequence: 0n,
        sessionModes: { current: null, modes: [] },
        sessionConfigOptions: [],
        sessionGoal: null,
        asyncTasks: [],
        promptSuggestion: null,
        goalControl: vi.fn(),
        stopAsyncTask: vi.fn(),
        clearPromptSuggestion: vi.fn(),
        sendOptimisticTurn: vi.fn(),
        removeOptimisticTurn: vi.fn(),
        refresh: vi.fn(),
        resetAndReload: vi.fn(),
        reconnectAndReload: vi.fn(),
        rebindAndReload: vi.fn(),
        cancel: vi.fn(),
        respondPermission: vi.fn(),
        respondQuestion: vi.fn(),
        hasEarlier: false,
        loadOlder: vi.fn(),
        olderTurnsPrependEpoch: 0,
        userTurnsBeforeOffset: 0,
        sessionBindReady: true,
        connecting: false,
        connectingSince: null,
        handoffPending: false,
      } as never);

    try {
      const call = vi.fn(async (command: string) => {
        if (command === 'bot_v2.chat_ensure') {
          return {
            botId: 'bot-1',
            conversationId: 'conv-bot-icon',
            sessionId: 'sess-icon',
          };
        }
        if (command === 'bot_v2.items_list') return { items: [], workers: [] };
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
        <QueryClientProvider client={queryClient}>
          <BackendTransportProvider transport={transport}>
            <BotChatTab bot={BOT} />
          </BackendTransportProvider>
        </QueryClientProvider>
      );

      const trigger = await screen.findByTestId('session-settings-summary');
      const iconImg = trigger.querySelector('img');
      expect(iconImg).toBeTruthy();
      expect(iconImg?.getAttribute('src')).toContain('/agents/claude');
    } finally {
      timelineSpy.mockRestore();
    }
  });

  it('lists mentionable Bots in the @ reference menu inside Bot chat composer', async () => {
    await i18n.changeLanguage('zh-CN');
    const secondBot: BotRecord = {
      ...BOT,
      id: 'bot-2',
      slug: 'qa-helper',
      name: 'QA 助手',
      isSupervisor: false,
    };
    const call = vi.fn(async (command: string) => {
      if (command === 'bot_v2.list') return [BOT, secondBot];
      if (command === 'bot_v2.chat_ensure') {
        return {
          botId: 'bot-1',
          conversationId: 'conv-bot-mention',
          sessionId: 'sess-mention',
        };
      }
      if (command === 'conversation_detail') return null;
      if (command === 'bot_v2.items_list') return { items: [], workers: [] };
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

    const user = userEvent.setup();
    render(
      <QueryClientProvider client={queryClient}>
        <BackendTransportProvider transport={transport}>
          <BotChatTab bot={BOT} />
        </BackendTransportProvider>
      </QueryClientProvider>
    );

    // Wait for bots list query to resolve, then click @ button
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.list', {});
    });

    const atBtn = screen.getByRole('button', { name: '@助手' });
    await user.click(atBtn);

    expect(await screen.findByText('QA 助手')).toBeInTheDocument();
  });
});
