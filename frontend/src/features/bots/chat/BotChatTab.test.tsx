import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/react';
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
import {
  DEFAULT_MASTER_BOT_PERSONA_PROMPT,
  getDefaultMasterBotPersonaPrompt,
} from '@/features/collaboration/spaceModel';
import * as conversationTimelineHook from '@/features/conversation/useConversationTimeline';
import { imagesApi } from '@/lib/api';

import { BotChatTab, BotV2SessionSettings } from './index';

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
      if (command === 'bot_v2.connector_offers_list') {
        return [
          {
            offerId: OFFER.offerId,
            botId: OFFER.botId,
            connectorKind: OFFER.connectorKind,
            name: OFFER.provider,
            summary: OFFER.reason,
            provider: OFFER.provider,
            suggestedBindingId: OFFER.suggestedBindingId,
            suggestedAccountId: OFFER.suggestedAccountId,
            suggestedAllowedTools: OFFER.suggestedAllowedTools,
            inheritableByWorkers: OFFER.inheritableByWorkers,
            suggestedConfig: { endpoint: 'https://mcp.github.example/sse' },
            createdAt: '2026-11-30T00:00:00Z',
          },
        ];
      }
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
      'env-remote-mac',
      'proj-dimo'
    );

    // 3. Toggle worker inheritance and accept inline ConnectorOfferCard
    fireEvent.click(
      await screen.findByRole('checkbox', {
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
    expect(
      screen.getByRole('button', { name: '选择文件' })
    ).toBeInTheDocument();

    // @ trigger button inserts '@' into the editor
    const atBtn = screen.getByRole('button', { name: '@助手' });
    expect(atBtn).toBeInTheDocument();
    await user.click(atBtn);
    const editor = screen
      .getByTestId('session-composer-editor')
      .querySelector('[contenteditable="true"]') as HTMLDivElement;
    expect(editor.textContent).toContain('@');

    // Session settings summary trigger renders for the bot's configured agent
    expect(screen.getByTestId('session-settings-summary')).toBeInTheDocument();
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
      expect(screen.getByTestId('bot-chat-ticks-turn-1:user')).toHaveAttribute(
        'data-status',
        'claimed'
      );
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

  it('does not show other Bots in the @ reference menu inside 1-on-1 Bot DM composer', async () => {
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

    const atBtn = screen.getByRole('button', { name: '@助手' });
    await user.click(atBtn);

    expect(call).not.toHaveBeenCalledWith('bot_v2.list', expect.anything());
    expect(screen.queryByText('QA 助手')).not.toBeInTheDocument();
  });

  it('hides Bot avatar/name/model in 1-on-1 DM, shows clean context menu without emoji/request-id, and forwards to multiple Bots with sender & receiver badges', async () => {
    await i18n.changeLanguage('zh-CN');
    const user = userEvent.setup();
    const sentForwards: Array<{ botId: string; content: string }> = [];

    const call = vi.fn(
      async (command: string, args: Record<string, unknown> = {}) => {
        if (command === 'bot_v2.chat_ensure') {
          return {
            botId: 'bot-1',
            conversationId: 'conv-bot-current',
            sessionId: 'conv-bot-current',
          };
        }
        if (command === 'bot_v2.list') {
          return [
            BOT,
            {
              ...BOT,
              id: 'bot-kuna',
              slug: 'kuna',
              name: 'kuna',
            },
            {
              ...BOT,
              id: 'bot-helper',
              slug: 'helper',
              name: '小助',
            },
          ];
        }
        if (command === 'bot_v2.chat_send') {
          sentForwards.push({
            botId: String(args.botId ?? ''),
            content: String(args.content ?? ''),
          });
          return {
            botId: String(args.botId ?? ''),
            conversationId: `conv-${String(args.botId ?? '')}`,
            turnId: 'turn-fwd-1',
          };
        }
        if (command === 'conversation_detail') {
          return {
            summary: {
              id: 'conv-bot-current',
              workspace_id: 'ws-bot-home',
              agent_id: 'claude-code',
            },
            timeline: {
              rows: [
                {
                  row: {
                    kind: 'message_turn',
                    phase: 'completed',
                    turn: {
                      id: 'turn-recv-1',
                      role: 'user',
                      timestamp: '2026-12-01T00:00:00Z',
                      blocks: [
                        {
                          type: 'text',
                          text: '[dimo:forwarded from="设计助手"]\n请核对最终接口文档\n[/dimo:forwarded]',
                        },
                      ],
                    },
                  },
                },
                {
                  row: {
                    kind: 'message_turn',
                    phase: 'completed',
                    turn: {
                      id: 'turn-bot-1',
                      role: 'assistant',
                      timestamp: '2026-12-01T00:00:01Z',
                      model: 'sonnet-4',
                      blocks: [{ type: 'text', text: '准备就绪。' }],
                    },
                  },
                },
              ],
            },
          };
        }
        if (command === 'bot_v2.items_list') return { items: [], workers: [] };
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

    render(
      <QueryClientProvider client={queryClient}>
        <BackendTransportProvider transport={transport}>
          <BotChatTab bot={BOT} />
        </BackendTransportProvider>
      </QueryClientProvider>
    );

    // 1. Receiving-side forwarded badge renders cleanly without raw envelope markup
    expect(await screen.findByTestId('forwarded-from-badge')).toHaveTextContent(
      '转发自 设计助手'
    );
    expect(screen.getByText('请核对最终接口文档')).toBeInTheDocument();

    // 2. Assistant message in Bot DM hides avatar, name, and model meta
    const botMsg = await screen.findByTestId('bot-chat-msg-turn-bot-1');
    expect(
      screen.queryByTestId('bot-chat-avatar-turn-bot-1')
    ).not.toBeInTheDocument();
    expect(
      botMsg.querySelector('.collaboration-message-avatar-slot')
    ).toBeNull();
    expect(botMsg.querySelector('.collaboration-message-header')).toBeNull();
    expect(
      botMsg.querySelector('.collaboration-message-model-label')
    ).toBeNull();

    // 3. Context menu has Reply, Copy, Forward to (and NO emoji reactions or Copy request ID)
    const msgMain = botMsg.querySelector(
      '[data-message-context-menu="true"]'
    ) as HTMLElement;
    expect(msgMain).not.toBeNull();
    fireEvent.contextMenu(msgMain, { clientX: 120, clientY: 160 });

    expect(await screen.findByText('回复')).toBeInTheDocument();
    expect(screen.getByText('复制')).toBeInTheDocument();
    expect(screen.queryByText('复制请求 ID')).not.toBeInTheDocument();
    expect(screen.queryByText('👍')).not.toBeInTheDocument();

    await user.click(screen.getByText('转发至'));

    // 4. Forward dialog lists other bots (excluding current bot) and supports multi-select
    expect(
      await screen.findByTestId('forward-message-dialog')
    ).toBeInTheDocument();
    expect(
      screen.queryByTestId(`forward-bot-option-${BOT.id}`)
    ).not.toBeInTheDocument();
    await user.click(await screen.findByTestId('forward-bot-option-bot-kuna'));
    await user.click(screen.getByTestId('forward-bot-option-bot-helper'));
    await user.click(screen.getByTestId('forward-confirm-btn'));

    await waitFor(() => {
      expect(sentForwards).toHaveLength(2);
    });
    expect(sentForwards[0]?.content).toContain(
      `[dimo:forwarded from="${BOT.name}"]`
    );
    expect(sentForwards[0]?.content).toContain('准备就绪。');

    // 5. Sender-side forwarded badge displays target summary
    expect(
      await screen.findByTestId('message-forwarded-to-badge-turn-bot-1')
    ).toHaveTextContent('已转发至 kuna、小助 等 2 个助手');
  });

  it('renders onboarding card with starter chips, hides agent pill and quick actions, and does not open a raw session tab when clicking the empty-state avatar', async () => {
    await i18n.changeLanguage('en');
    const onOpenWorkerTimeline = vi.fn();
    const onOpenConnectors = vi.fn();
    const call = vi.fn(
      async (command: string, args: Record<string, unknown> = {}) => {
        if (command === 'bot_v2.chat_ensure') {
          return {
            botId: 'bot-1',
            conversationId: 'conv-bot-empty',
            sessionId: 'conv-bot-empty',
          };
        }
        if (command === 'bot_v2.chat_send') {
          return {
            botId: String(args.botId),
            conversationId: 'conv-bot-empty',
            turnId: 'turn-starter-1',
          };
        }
        if (command === 'conversation_detail') return null;
        if (command === 'get_session') return null;
        if (command === 'bot_v2.items_list') return { items: [], workers: [] };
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

    render(
      <QueryClientProvider client={queryClient}>
        <BackendTransportProvider transport={transport}>
          <BotChatTab
            bot={BOT}
            onOpenWorkerTimeline={onOpenWorkerTimeline}
            onOpenConnectors={onOpenConnectors}
          />
        </BackendTransportProvider>
      </QueryClientProvider>
    );

    expect(screen.getByTestId('bot-chat-empty-onboarding')).toBeInTheDocument();
    expect(
      screen.queryByTestId('bot-chat-empty-agent-pill')
    ).not.toBeInTheDocument();
    expect(
      screen.queryByTestId('bot-chat-empty-quick-actions')
    ).not.toBeInTheDocument();
    expect(screen.getByTestId('bot-chat-empty-summary')).toBeInTheDocument();

    // Clicking empty-state avatar must NOT open an empty raw internal conversation tab
    const emptyAvatar = screen.getByTestId('bot-chat-empty-avatar');
    expect(emptyAvatar.tagName).not.toBe('BUTTON');
    fireEvent.click(emptyAvatar);
    expect(onOpenWorkerTimeline).not.toHaveBeenCalled();

    // 3 clickable starter chips immediately send the prompt
    const chip0 = screen.getByTestId('bot-chat-starter-chip-0');
    expect(screen.getByTestId('bot-chat-starter-chip-1')).toBeInTheDocument();
    expect(screen.getByTestId('bot-chat-starter-chip-2')).toBeInTheDocument();
    const expectedPrompt = chip0.textContent?.trim() ?? '';
    expect(expectedPrompt.length).toBeGreaterThan(0);

    fireEvent.click(chip0);

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.chat_send', {
        botId: 'bot-1',
        content: expectedPrompt,
      });
    });
  });

  it('anchors piano-key message nav inside conv-message-nav-anchor and floats jump-to-bottom button above composer', async () => {
    await i18n.changeLanguage('zh-CN');
    const transport: BackendTransport = {
      environment: 'desktop',
      call: vi.fn(async () => []),
      listen: vi.fn(async () => () => {}),
    };
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });

    const { container } = render(
      <QueryClientProvider client={queryClient}>
        <BackendTransportProvider transport={transport}>
          <BotChatTab
            bot={BOT}
            messages={[
              { id: 'u1', role: 'user', content: '第一条提问' },
              { id: 'a1', role: 'coordinator', content: '第一条回复' },
              { id: 'u2', role: 'user', content: '第二条提问' },
              { id: 'a2', role: 'coordinator', content: '第二条回复' },
            ]}
          />
        </BackendTransportProvider>
      </QueryClientProvider>
    );

    const threadBody = container.querySelector('.collaboration-thread-body');
    const navAnchor = container.querySelector('.conv-message-nav-anchor');
    const navRail = container.querySelector('.conv-message-nav-rail');
    expect(threadBody).toBeTruthy();
    expect(navAnchor).toBeTruthy();
    expect(navRail).toBeTruthy();
    expect(threadBody?.contains(navAnchor)).toBe(true);
    expect(navAnchor?.contains(navRail)).toBe(true);

    const logEl = container.querySelector(
      '.collaboration-thread-log'
    ) as HTMLDivElement;
    Object.defineProperty(logEl, 'scrollHeight', {
      value: 1200,
      configurable: true,
    });
    Object.defineProperty(logEl, 'clientHeight', {
      value: 400,
      configurable: true,
    });
    Object.defineProperty(logEl, 'scrollTop', {
      value: 100,
      writable: true,
      configurable: true,
    });

    fireEvent.wheel(logEl);
    fireEvent.scroll(logEl);

    const jumpBtn = await screen.findByTestId('collaboration-jump-bottom');
    const backToBottomWrapper = jumpBtn.closest(
      '.collaboration-back-to-bottom'
    );
    expect(backToBottomWrapper).toBeTruthy();
    expect(jumpBtn).toHaveClass('collaboration-back-to-bottom-btn');
    expect(threadBody?.contains(jumpBtn)).toBe(false);
  });

  it('splits an assistant turn with multiple prose text blocks separated by tool calls into separate message bubbles', async () => {
    await i18n.changeLanguage('zh-CN');
    const call = vi.fn(async (command: string) => {
      if (command === 'bot_v2.chat_ensure') {
        return {
          botId: 'bot-1',
          conversationId: 'conv-bot-split',
          sessionId: 'conv-bot-split',
        };
      }
      if (command === 'conversation_detail') {
        return {
          summary: {
            id: 'conv-bot-split',
            workspace_id: 'ws-bot-home',
            agent_id: 'claude-code',
          },
          timeline: {
            rows: [
              {
                row: {
                  kind: 'message_turn',
                  phase: 'completed',
                  turn: {
                    id: 'turn-multi-1',
                    role: 'assistant',
                    timestamp: '2026-12-01T00:00:00Z',
                    model: 'sonnet-4',
                    blocks: [
                      { type: 'text', text: '我先确认 Bot Home 里的配置。' },
                      {
                        type: 'tool_use',
                        tool_use_id: 'call-1',
                        tool_name: 'Read',
                        status: 'completed',
                      },
                      {
                        type: 'tool_result',
                        tool_use_id: 'call-1',
                        content: 'ok',
                        is_error: false,
                      },
                      { type: 'text', text: '再看一下 worker 能力。' },
                      {
                        type: 'tool_use',
                        tool_use_id: 'call-2',
                        tool_name: 'Read',
                        status: 'completed',
                      },
                      { type: 'text', text: '我这边可以直接派发 worker。' },
                    ],
                  },
                },
              },
            ],
          },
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

    expect(
      await screen.findByTestId('bot-chat-msg-turn-multi-1')
    ).toBeInTheDocument();
    expect(
      screen.getByTestId('bot-chat-msg-turn-multi-1#seg-1')
    ).toBeInTheDocument();
    expect(
      screen.getByTestId('bot-chat-msg-turn-multi-1#seg-2')
    ).toBeInTheDocument();

    // Bot DM omits avatar/name chrome on split bubbles
    expect(
      screen.queryByTestId('bot-chat-avatar-turn-multi-1')
    ).not.toBeInTheDocument();
    expect(
      screen.queryByTestId('bot-chat-avatar-turn-multi-1#seg-2')
    ).not.toBeInTheDocument();
  });

  it('pins the message log to the bottom on entry and when container resizes into view', async () => {
    await i18n.changeLanguage('zh-CN');
    const captured: { callback: ResizeObserverCallback | null } = {
      callback: null,
    };
    const OriginalResizeObserver = globalThis.ResizeObserver;
    class MockResizeObserver {
      constructor(cb: ResizeObserverCallback) {
        captured.callback = cb;
      }
      observe() {}
      unobserve() {}
      disconnect() {}
    }
    globalThis.ResizeObserver =
      MockResizeObserver as unknown as typeof ResizeObserver;

    try {
      const transport: BackendTransport = {
        environment: 'desktop',
        call: vi.fn(async () => []),
        listen: vi.fn(async () => () => {}),
      };
      const queryClient = new QueryClient({
        defaultOptions: { queries: { retry: false } },
      });

      const { container } = render(
        <QueryClientProvider client={queryClient}>
          <BackendTransportProvider transport={transport}>
            <BotChatTab
              bot={BOT}
              messages={[
                { id: 'u1', role: 'user', content: '第一条' },
                { id: 'a1', role: 'coordinator', content: '回复一' },
                { id: 'u2', role: 'user', content: '第二条' },
                { id: 'a2', role: 'coordinator', content: '回复二' },
              ]}
            />
          </BackendTransportProvider>
        </QueryClientProvider>
      );

      const logEl = container.querySelector(
        '.collaboration-thread-log'
      ) as HTMLDivElement;

      let currentScrollTop = 0;
      Object.defineProperty(logEl, 'scrollHeight', {
        value: 1400,
        configurable: true,
      });
      Object.defineProperty(logEl, 'clientHeight', {
        value: 500,
        configurable: true,
      });
      Object.defineProperty(logEl, 'scrollTop', {
        get: () => currentScrollTop,
        set: (value: number) => {
          currentScrollTop = value;
        },
        configurable: true,
      });

      captured.callback?.([], {} as ResizeObserver);
      expect(currentScrollTop).toBe(900);
    } finally {
      globalThis.ResizeObserver = OriginalResizeObserver;
    }
  });

  it('clears the thinking indicator immediately on turn completion and turn_error even when currentTurnId lingers', async () => {
    await i18n.changeLanguage('zh-CN');

    type MockTimelineState = {
      timeline: Array<{
        phase: 'streaming' | 'completed' | 'error';
        turn: {
          id: string;
          role: 'user' | 'assistant';
          timestamp: string;
          blocks: Array<{ type: 'text'; text: string }>;
        };
      }>;
      timelineRows: Array<{
        row:
          | {
              kind: 'turn_error';
              error: {
                turn_id?: string | null;
                message: string;
              };
            }
          | {
              kind: 'request_status';
              request_status: {
                request_id: string;
                status: 'running' | 'completed' | 'cancelled' | 'failed';
              };
            };
      }>;
      status: 'running' | 'completed' | 'idle' | 'failed';
      currentTurnId: string | null;
      isExecuting: boolean;
    };

    const mockState: MockTimelineState = {
      timeline: [
        {
          phase: 'streaming',
          turn: {
            id: 'turn-live-1:user',
            role: 'user',
            timestamp: '2026-12-01T00:00:01Z',
            blocks: [{ type: 'text', text: '帮我检查一下构建状态' }],
          },
        },
      ],
      timelineRows: [],
      status: 'running',
      currentTurnId: 'turn-live-1',
      isExecuting: true,
    };

    const timelineSpy = vi
      .spyOn(conversationTimelineHook, 'useConversationTimeline')
      .mockImplementation(
        () =>
          ({
            rows: mockState.timelineRows,
            sideRows: mockState.timelineRows,
            timeline: mockState.timeline,
            timelineRows: mockState.timelineRows,
            status: mockState.status,
            currentTurnId: mockState.currentTurnId,
            isExecuting: mockState.isExecuting,
            error: null,
            pendingPermission: null,
            pendingQuestion: null,
            sessionInfo: { agent_id: 'claude_code', model: 'sonnet-4' },
            activeProvider: null,
            activeModel: 'sonnet-4',
            capabilities: null,
            streamingPlan: null,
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
          }) as never
      );

    try {
      const call = vi.fn(async (command: string) => {
        if (command === 'bot_v2.chat_ensure') {
          return {
            botId: 'bot-1',
            conversationId: 'conv-bot-thinking',
            sessionId: 'sess-thinking',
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

      const { rerender } = render(
        <QueryClientProvider client={queryClient}>
          <BackendTransportProvider transport={transport}>
            <BotChatTab bot={BOT} />
          </BackendTransportProvider>
        </QueryClientProvider>
      );

      // 1. In-flight user turn awaiting assistant text shows the thinking indicator
      expect(
        await screen.findByTestId('bot-chat-working-indicator')
      ).toBeInTheDocument();

      // 2. Assistant turn completes while currentTurnId still lingers -> indicator clears immediately
      mockState.timeline = [
        {
          phase: 'completed',
          turn: {
            id: 'turn-live-1:user',
            role: 'user',
            timestamp: '2026-12-01T00:00:01Z',
            blocks: [{ type: 'text', text: '帮我检查一下构建状态' }],
          },
        },
        {
          phase: 'completed',
          turn: {
            id: 'turn-live-1:assistant',
            role: 'assistant',
            timestamp: '2026-12-01T00:00:05Z',
            blocks: [{ type: 'text', text: '处理已完成。' }],
          },
        },
      ];
      mockState.status = 'completed';
      mockState.isExecuting = false;
      mockState.currentTurnId = 'turn-live-1';

      rerender(
        <QueryClientProvider client={queryClient}>
          <BackendTransportProvider transport={transport}>
            <BotChatTab bot={BOT} />
          </BackendTransportProvider>
        </QueryClientProvider>
      );

      await waitFor(() => {
        expect(
          screen.queryByTestId('bot-chat-working-indicator')
        ).not.toBeInTheDocument();
      });

      // 3. Second turn enters thinking, then fails with turn_error while currentTurnId still lingers -> indicator clears
      mockState.timeline = [
        ...mockState.timeline,
        {
          phase: 'streaming',
          turn: {
            id: 'turn-live-2:user',
            role: 'user',
            timestamp: '2026-12-01T00:00:10Z',
            blocks: [{ type: 'text', text: '再跑一次测试' }],
          },
        },
      ];
      mockState.status = 'running';
      mockState.isExecuting = true;
      mockState.currentTurnId = 'turn-live-2';

      rerender(
        <QueryClientProvider client={queryClient}>
          <BackendTransportProvider transport={transport}>
            <BotChatTab bot={BOT} />
          </BackendTransportProvider>
        </QueryClientProvider>
      );

      expect(
        await screen.findByTestId('bot-chat-working-indicator')
      ).toBeInTheDocument();

      mockState.timelineRows = [
        {
          row: {
            kind: 'turn_error',
            error: {
              turn_id: 'turn-live-2',
              message: 'Provider timed out',
            },
          },
        },
      ];
      mockState.status = 'failed';
      mockState.isExecuting = false;
      mockState.currentTurnId = 'turn-live-2';

      rerender(
        <QueryClientProvider client={queryClient}>
          <BackendTransportProvider transport={transport}>
            <BotChatTab bot={BOT} />
          </BackendTransportProvider>
        </QueryClientProvider>
      );

      await waitFor(() => {
        expect(
          screen.queryByTestId('bot-chat-working-indicator')
        ).not.toBeInTheDocument();
      });
    } finally {
      timelineSpy.mockRestore();
    }
  });

  it('omits defaultAgentId when switching models in BotV2SessionSettings so default_agent_id is not wiped', async () => {
    await i18n.changeLanguage('en');
    const timelineSpy = vi
      .spyOn(conversationTimelineHook, 'useConversationTimeline')
      .mockReturnValue({
        timeline: [],
        items: [],
        sideRows: [],
        agentId: 'claude-code',
        controlsAgentId: 'claude-code',
        currentTurnId: null,
        steeringSupported: false,
        deliveryChannel: 'acp',
        forkSessionSupported: false,
        loading: false,
        error: null,
        lastSequence: 0n,
        sessionModes: { current: null, modes: [] },
        sessionConfigOptions: [
          {
            key: 'model',
            label: 'Model',
            category: 'model',
            value: 'sonnet-4',
            choices: [
              { value: 'sonnet-4', label: 'Claude Sonnet 4' },
              { value: 'opus-4', label: 'Claude Opus 4' },
            ],
          },
        ],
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
      const updateCalls: Array<Record<string, unknown>> = [];
      const call = vi.fn(
        async (command: string, args: Record<string, unknown> = {}) => {
          if (command === 'bot_v2.update') {
            updateCalls.push(args);
            return { ...BOT, defaultModel: 'opus-4' };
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
            <BotV2SessionSettings
              bot={BOT}
              conversationId="conv-model-switch"
            />
          </BackendTransportProvider>
        </QueryClientProvider>
      );

      await user.click(await screen.findByTestId('session-settings-summary'));
      await user.click(await screen.findByText('Model'));
      fireEvent.click(
        await screen.findByRole('menuitem', { name: 'Claude Opus 4' })
      );

      await waitFor(() => {
        expect(updateCalls.length).toBeGreaterThan(0);
      });
      const updatePayload = updateCalls[0]!;
      expect(updatePayload.botId).toBe('bot-1');
      const request = updatePayload.request as Record<string, unknown>;
      expect(request.defaultModel).toBe('opus-4');
      expect('defaultAgentId' in request).toBe(false);
    } finally {
      timelineSpy.mockRestore();
    }
  });

  it('filters out synthetic <dimo-private-bootstrap> user turns while rendering the Bot greeting reply', async () => {
    await i18n.changeLanguage('en');
    const call = vi.fn(async (command: string) => {
      if (command === 'bot_v2.chat_ensure') {
        return {
          botId: 'bot-1',
          conversationId: 'conv-bot-bootstrap',
          sessionId: 'conv-bot-bootstrap',
        };
      }
      if (command === 'conversation_detail') {
        return {
          summary: {
            id: 'conv-bot-bootstrap',
            workspace_id: 'ws-bot-home',
            agent_id: 'claude-code',
          },
          timeline: {
            rows: [
              {
                row: {
                  kind: 'message_turn',
                  phase: 'completed',
                  turn: {
                    id: 'turn-boot-1:user',
                    role: 'user',
                    timestamp: '2026-12-01T00:00:00Z',
                    blocks: [
                      {
                        type: 'text',
                        text: '<dimo-private-bootstrap>\nIntroduce yourself warmly to the user.\n</dimo-private-bootstrap>',
                      },
                    ],
                  },
                },
              },
              {
                row: {
                  kind: 'message_turn',
                  phase: 'completed',
                  turn: {
                    id: 'turn-boot-1:assistant',
                    role: 'assistant',
                    timestamp: '2026-12-01T00:00:01Z',
                    model: 'sonnet-4',
                    blocks: [
                      {
                        type: 'text',
                        text: 'Hi! I am Release Ops. What release should we check first?',
                      },
                    ],
                  },
                },
              },
            ],
          },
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

    expect(
      await screen.findByText(
        'Hi! I am Release Ops. What release should we check first?'
      )
    ).toBeInTheDocument();
    expect(screen.queryByText(/dimo-private-bootstrap/i)).toBeNull();
    expect(screen.queryByText(/Introduce yourself warmly/i)).toBeNull();
  });

  it('filters out <dimo-internal-event> and legacy [Google Setup] wake turns while keeping the Bot reply visible', async () => {
    await i18n.changeLanguage('en');
    const call = vi.fn(async (command: string) => {
      if (command === 'bot_v2.chat_ensure') {
        return {
          botId: 'bot-1',
          conversationId: 'conv-bot-google-wake',
          sessionId: 'conv-bot-google-wake',
        };
      }
      if (command === 'conversation_detail') {
        return {
          summary: {
            id: 'conv-bot-google-wake',
            workspace_id: 'ws-bot-home',
            agent_id: 'codex',
          },
          timeline: {
            rows: [
              {
                row: {
                  kind: 'message_turn',
                  phase: 'completed',
                  turn: {
                    id: 'turn-wake-1:user',
                    role: 'user',
                    timestamp: '2026-12-08T00:00:00Z',
                    blocks: [
                      {
                        type: 'text',
                        text: '<dimo-internal-event>\n[Google Setup] Owner chose mode="do-it-for-me" and services=[gmail].\n</dimo-internal-event>',
                      },
                    ],
                  },
                },
              },
              {
                row: {
                  kind: 'message_turn',
                  phase: 'completed',
                  turn: {
                    id: 'turn-wake-2:user',
                    role: 'user',
                    timestamp: '2026-12-08T00:00:01Z',
                    blocks: [
                      {
                        type: 'text',
                        text: '[Google Setup] Owner marked step `account` Done.',
                      },
                    ],
                  },
                },
              },
              {
                row: {
                  kind: 'message_turn',
                  phase: 'completed',
                  turn: {
                    id: 'turn-wake-2:assistant',
                    role: 'assistant',
                    timestamp: '2026-12-08T00:00:02Z',
                    model: 'gpt-6.2-sol',
                    blocks: [
                      {
                        type: 'text',
                        text: '请先在右侧浏览器登录你的 Google 账号，登录后我会自动继续。',
                      },
                    ],
                  },
                },
              },
            ],
          },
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

    expect(
      await screen.findByText(
        '请先在右侧浏览器登录你的 Google 账号，登录后我会自动继续。'
      )
    ).toBeInTheDocument();
    expect(screen.queryByText(/dimo-internal-event/i)).toBeNull();
    expect(screen.queryByText(/\[Google Setup\]/i)).toBeNull();
  });

  it('surfaces turn_error inline with a Retry button that resends the last user message and clears the error', async () => {
    await i18n.changeLanguage('en');
    const timelineSpy = vi
      .spyOn(conversationTimelineHook, 'useConversationTimeline')
      .mockReturnValue({
        timeline: [
          {
            key: 'turn-err-1:user',
            phase: 'completed' as const,
            revision: 1n,
            turn: {
              id: 'turn-err-1:user',
              role: 'user' as const,
              blocks: [{ type: 'text' as const, text: 'Run release checks' }],
              timestamp: '2026-12-01T00:00:00Z',
            },
          },
        ],
        items: [],
        sideRows: [
          {
            row_id: 'err-1',
            sequence: 2n,
            row: {
              kind: 'turn_error' as const,
              error: {
                turn_id: 'turn-err-1',
                error: {
                  message: 'Rate limit exceeded',
                  kind: 'provider',
                },
              },
            },
          },
        ],
        agentId: 'claude_code',
        controlsAgentId: 'claude_code',
        currentTurnId: null,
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
      const call = vi.fn(
        async (command: string, args: Record<string, unknown> = {}) => {
          if (command === 'bot_v2.chat_ensure') {
            return {
              botId: 'bot-1',
              conversationId: 'conv-bot-err',
              sessionId: 'conv-bot-err',
            };
          }
          if (command === 'bot_v2.chat_send') {
            return {
              botId: String(args.botId),
              conversationId: 'conv-bot-err',
              turnId: 'turn-err-retry-1',
            };
          }
          if (command === 'bot_v2.items_list')
            return { items: [], workers: [] };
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

      render(
        <QueryClientProvider client={queryClient}>
          <BackendTransportProvider transport={transport}>
            <BotChatTab bot={BOT} />
          </BackendTransportProvider>
        </QueryClientProvider>
      );

      const errorCallout = await screen.findByTestId('bot-chat-turn-error');
      expect(errorCallout).toHaveTextContent('Rate limit exceeded');

      const retryButton = screen.getByTestId('bot-chat-turn-error-retry');
      fireEvent.click(retryButton);

      await waitFor(() => {
        expect(call).toHaveBeenCalledWith('bot_v2.chat_send', {
          botId: 'bot-1',
          content: 'Run release checks',
        });
      });

      await waitFor(() => {
        expect(screen.queryByTestId('bot-chat-turn-error')).toBeNull();
      });
    } finally {
      timelineSpy.mockRestore();
    }
  });

  it('passes structured images array to bot_v2.chat_send when sending a multimodal image attachment', async () => {
    await i18n.changeLanguage('en');
    const uploadSpy = vi.spyOn(imagesApi, 'upload').mockResolvedValue({
      id: 'img-1',
      file_path: 'screenshot-1.png',
      original_name: 'screenshot.png',
      mime_type: 'image/png',
      size_bytes: 128n,
      hash: 'abc123',
      created_at: '2026-12-01T00:00:00Z',
      updated_at: '2026-12-01T00:00:00Z',
    });
    const originalCreateObjectURL = URL.createObjectURL;
    const originalRevokeObjectURL = URL.revokeObjectURL;
    URL.createObjectURL = vi.fn(() => 'blob:screenshot-preview');
    URL.revokeObjectURL = vi.fn();

    try {
      const call = vi.fn(
        async (command: string, args: Record<string, unknown> = {}) => {
          if (command === 'bot_v2.chat_ensure') {
            return {
              botId: 'bot-1',
              conversationId: 'conv-bot-img',
              sessionId: 'conv-bot-img',
            };
          }
          if (command === 'bot_v2.chat_send') {
            return {
              botId: String(args.botId),
              conversationId: 'conv-bot-img',
              turnId: 'turn-img-1',
            };
          }
          if (command === 'conversation_detail') return null;
          if (command === 'bot_v2.items_list')
            return { items: [], workers: [] };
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
      const { container, unmount } = render(
        <QueryClientProvider client={queryClient}>
          <BackendTransportProvider transport={transport}>
            <BotChatTab bot={BOT} />
          </BackendTransportProvider>
        </QueryClientProvider>
      );

      const fileInput = container.querySelector(
        'input[type="file"]'
      ) as HTMLInputElement;
      expect(fileInput).toBeTruthy();

      const imageFile = new File(['png-bytes'], 'screenshot.png', {
        type: 'image/png',
      });
      fireEvent.change(fileInput, { target: { files: [imageFile] } });

      await waitFor(() => {
        expect(uploadSpy).toHaveBeenCalledTimes(1);
      });

      const editor = screen
        .getByTestId('session-composer-editor')
        .querySelector('[contenteditable="true"]') as HTMLDivElement;
      await user.click(editor);
      await user.type(editor, 'Inspect this screenshot');
      await user.click(screen.getByRole('button', { name: /^send$/i }));

      await waitFor(() => {
        expect(call).toHaveBeenCalledWith('bot_v2.chat_send', {
          botId: 'bot-1',
          content: 'Inspect this screenshot',
          images: ['.vibe-images/screenshot-1.png'],
        });
      });
      unmount();
    } finally {
      uploadSpy.mockRestore();
      URL.createObjectURL = originalCreateObjectURL;
      URL.revokeObjectURL = originalRevokeObjectURL;
    }
  });

  it('uploads via workspace when workspaceId is ready and renders image thumbnail in user message bubble', async () => {
    await i18n.changeLanguage('en');
    const uploadForAttemptSpy = vi
      .spyOn(imagesApi, 'uploadForAttempt')
      .mockResolvedValue({
        id: 'img-ws-1',
        file_path: 'ws-shot.png',
        original_name: 'ws-shot.png',
        mime_type: 'image/png',
        size_bytes: 64n,
        hash: 'ws-hash-1',
        created_at: '2026-12-01T00:00:00Z',
        updated_at: '2026-12-01T00:00:00Z',
      });
    const originalCreateObjectURL = URL.createObjectURL;
    const originalRevokeObjectURL = URL.revokeObjectURL;
    URL.createObjectURL = vi.fn(() => 'blob:ws-shot-preview');
    URL.revokeObjectURL = vi.fn();

    try {
      const stagedAssetPath =
        '/home/.dimo/bots/release-ops/.vibe-images/ws-shot.png';
      const call = vi.fn(
        async (command: string, args: Record<string, unknown> = {}) => {
          if (command === 'bot_v2.chat_ensure') {
            return {
              botId: 'bot-1',
              conversationId: 'conv-bot-ws-img',
              sessionId: 'conv-bot-ws-img',
            };
          }
          if (command === 'conversation_detail') {
            return {
              summary: {
                conversation_id: 'conv-bot-ws-img',
                workspace_id: 'ws-bot-1',
                agent_id: 'claude_code',
              },
              timeline: { rows: [] },
            };
          }
          if (command === 'get_workspace_image_metadata') {
            return {
              exists: true,
              file_name: 'ws-shot.png',
              path: stagedAssetPath,
              size_bytes: 64,
              format: 'png',
              proxy_url: stagedAssetPath,
              updated_at: null,
            };
          }
          if (command === 'read_binary_asset') {
            return {
              data_base64:
                'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==',
              mime_type: 'image/png',
              size_bytes: 68,
            };
          }
          if (command === 'bot_v2.chat_send') {
            return {
              botId: String(args.botId),
              conversationId: 'conv-bot-ws-img',
              turnId: 'turn-ws-img-1',
            };
          }
          if (command === 'bot_v2.items_list')
            return { items: [], workers: [] };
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
      const { container, unmount } = render(
        <QueryClientProvider client={queryClient}>
          <BackendTransportProvider transport={transport}>
            <BotChatTab bot={BOT} />
          </BackendTransportProvider>
        </QueryClientProvider>
      );

      // Wait for conversation_detail to supply workspace_id
      await waitFor(() => {
        expect(call).toHaveBeenCalledWith('conversation_detail', {
          conversationId: 'conv-bot-ws-img',
        });
      });

      const fileInput = container.querySelector(
        'input[type="file"]'
      ) as HTMLInputElement;
      const imageFile = new File(['png-bytes'], 'ws-shot.png', {
        type: 'image/png',
      });
      fireEvent.change(fileInput, { target: { files: [imageFile] } });

      await waitFor(() => {
        expect(uploadForAttemptSpy).toHaveBeenCalledWith(
          'ws-bot-1',
          expect.any(File)
        );
      });

      const editor = screen
        .getByTestId('session-composer-editor')
        .querySelector('[contenteditable="true"]') as HTMLDivElement;
      await user.click(editor);
      await user.type(editor, 'Please check this UI');
      await user.click(screen.getByRole('button', { name: /^send$/i }));

      await waitFor(() => {
        expect(call).toHaveBeenCalledWith('get_workspace_image_metadata', {
          workspaceId: 'ws-bot-1',
          path: '.vibe-images/ws-shot.png',
        });
      });

      const userBubble = screen.getByTestId('bot-chat-msg-turn-ws-img-1');
      await waitFor(() => {
        const thumb = userBubble.querySelector('img');
        expect(thumb).toBeTruthy();
        expect(thumb?.getAttribute('src')).toBeTruthy();
      });
      unmount();
    } finally {
      uploadForAttemptSpy.mockRestore();
      URL.createObjectURL = originalCreateObjectURL;
      URL.revokeObjectURL = originalRevokeObjectURL;
    }
  });

  it('returns localized Master Bot persona prompts via getDefaultMasterBotPersonaPrompt', () => {
    expect(getDefaultMasterBotPersonaPrompt('zh-CN')).toBe(
      DEFAULT_MASTER_BOT_PERSONA_PROMPT
    );
    expect(getDefaultMasterBotPersonaPrompt('zh')).toBe(
      DEFAULT_MASTER_BOT_PERSONA_PROMPT
    );
    const englishPrompt = getDefaultMasterBotPersonaPrompt('en');
    expect(englishPrompt).toContain('Supervisor Bot');
    expect(englishPrompt).not.toContain('首席协调官');
  });

  it('renders inline NeedsYou banner with Approve, Reject, and Open in Tasks actions', async () => {
    await i18n.changeLanguage('en');
    const needsYouItem: BotItemRecord = {
      ...ITEM,
      id: 'item-needs-you',
      title: 'Deploy staging migration',
      status: 'needs_you',
      needsYouReason:
        'Approve database schema migration before running workers.',
      version: 3,
    };

    const call = vi.fn(async (command: string) => {
      if (command === 'bot_v2.item_resolve_needs_you') {
        return { ...needsYouItem, status: 'working', version: 4 };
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
    const onSelectItem = vi.fn();

    const groupNeedsYouItem: BotItemRecord = {
      ...ITEM,
      id: 'item-group-needs-you',
      groupId: 'grp-ops',
      title: 'Group-only approval',
      status: 'needs_you',
      needsYouReason: 'Must stay in group chat',
      version: 1,
    };

    render(
      <QueryClientProvider client={queryClient}>
        <BackendTransportProvider transport={transport}>
          <BotChatTab
            bot={BOT}
            items={[
              { item: needsYouItem, workers: [] },
              { item: groupNeedsYouItem, workers: [] },
            ]}
            messages={[]}
            onSelectItem={onSelectItem}
          />
        </BackendTransportProvider>
      </QueryClientProvider>
    );

    expect(screen.queryByTestId('bot-chat-needs-you-banner')).toBeNull();
    const inlineCard = screen.getByTestId(
      'bot-chat-inline-needs-you-card-item-needs-you'
    );
    expect(inlineCard).toBeInTheDocument();
    expect(inlineCard).toHaveTextContent('Deploy staging migration');
    expect(inlineCard).not.toHaveTextContent('Group-only approval');
    expect(
      screen.queryByTestId(
        'bot-chat-inline-needs-you-card-item-group-needs-you'
      )
    ).toBeNull();
    expect(inlineCard).toHaveTextContent(
      'Approve database schema migration before running workers.'
    );

    fireEvent.click(
      within(inlineCard).getByRole('button', { name: /approve|同意|批准/i })
    );
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.item_resolve_needs_you', {
        request: {
          itemId: 'item-needs-you',
          expectedVersion: 3,
          decision: 'approve',
          note: null,
          responsePayload: null,
        },
      });
    });

    fireEvent.click(
      within(inlineCard).getByRole('button', { name: /reject|拒绝/i })
    );
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.item_resolve_needs_you', {
        request: {
          itemId: 'item-needs-you',
          expectedVersion: 3,
          decision: 'reject',
          note: null,
          responsePayload: null,
        },
      });
    });
  });

  it('shows Paused/Archived top banner with Resume action and disables sending when archived', async () => {
    await i18n.changeLanguage('en');
    const archivedBot: BotRecord = {
      ...BOT,
      status: 'archived',
    };
    const call = vi.fn(async (command: string) => {
      if (command === 'bot_v2.update') {
        return { ...archivedBot, status: 'active' };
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
    const onSendMessage = vi.fn();

    render(
      <QueryClientProvider client={queryClient}>
        <BackendTransportProvider transport={transport}>
          <BotChatTab
            bot={archivedBot}
            items={[]}
            messages={[]}
            onSendMessage={onSendMessage}
          />
        </BackendTransportProvider>
      </QueryClientProvider>
    );

    const statusBanner = screen.getByTestId('bot-chat-status-banner');
    expect(statusBanner).toHaveTextContent(/archived/i);
    expect(screen.getByTestId('bot-chat-starter-chip-0')).toBeDisabled();

    fireEvent.click(screen.getByTestId('bot-chat-resume-btn'));
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.update', {
        botId: 'bot-1',
        request: {
          name: null,
          status: 'active',
        },
      });
    });
  });

  it('supports quick + New chat and session switcher popover in BotChatTab', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const call = vi.fn(async (command: string) => {
      if (command === 'bot_v2.chat_new_session') {
        return {
          botId: 'bot-1',
          conversationId: 'conv-new-3',
          sessionId: 'sess-new-3',
        };
      }
      if (command === 'bot_v2.chat_list_sessions') {
        return [
          {
            conversationId: 'conv-active-1',
            name: 'Current Release Thread',
            createdAt: '2026-12-01T00:00:00Z',
            updatedAt: '2026-12-01T01:00:00Z',
            isActive: true,
            messageCount: 4,
          },
          {
            conversationId: 'conv-prev-2',
            name: 'Earlier Incident Triage',
            createdAt: '2026-11-30T00:00:00Z',
            updatedAt: '2026-11-30T02:00:00Z',
            isActive: false,
            messageCount: 2,
          },
        ];
      }
      if (command === 'bot_v2.chat_switch_session') {
        return {
          botId: 'bot-1',
          conversationId: 'conv-prev-2',
          sessionId: 'sess-prev-2',
        };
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
      <QueryClientProvider client={queryClient}>
        <BackendTransportProvider transport={transport}>
          <BotChatTab bot={BOT} items={[]} messages={[]} />
        </BackendTransportProvider>
      </QueryClientProvider>
    );

    await user.click(screen.getByTestId('bot-chat-new-session-btn'));
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.chat_new_session', {
        botId: 'bot-1',
      });
    });

    await user.click(screen.getByTestId('bot-chat-session-switcher-btn'));
    const popover = await screen.findByTestId(
      'bot-chat-session-switcher-popover'
    );
    expect(popover).toHaveTextContent('Current Release Thread');
    expect(popover).toHaveTextContent('Earlier Incident Triage');

    await user.click(screen.getByTestId('bot-chat-session-option-conv-prev-2'));
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.chat_switch_session', {
        botId: 'bot-1',
        conversationId: 'conv-prev-2',
      });
    });
  });

  it('loads persisted ConnectorOffers and accepts HTTP MCP endpoints atomically in one RPC', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const persistedBinding: BotConnectorBindingRecord = {
      id: 'binding-mcp-1',
      ownerKind: 'bot',
      ownerId: 'bot-1',
      bindingId: 'linear-mcp',
      connectorKind: 'mcp_server',
      accountId: null,
      configJson: { endpoint: 'https://mcp.linear.app/sse' },
      allowedTools: [],
      inheritableByWorkers: false,
      whoCanAsk: null,
      enabled: true,
      createdAt: '2026-12-01T00:00:00Z',
      updatedAt: '2026-12-01T00:00:00Z',
    };
    let offerAccepted = false;
    const call = vi.fn(async (command: string) => {
      if (command === 'bot_v2.connector_offers_list') {
        return offerAccepted
          ? []
          : [
              {
                offerId: 'offer-persisted-mcp',
                botId: 'bot-1',
                connectorKind: 'mcp_server',
                name: 'Linear MCP',
                summary: 'Connect Linear MCP to triage team issues.',
                suggestedConfig: null,
                createdAt: '2026-12-01T00:00:00Z',
              },
            ];
      }
      if (command === 'bot_v2.connector_offer_accept') {
        offerAccepted = true;
        return persistedBinding;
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
    const onOpenConnectors = vi.fn();
    const onOfferAccepted = vi.fn();

    render(
      <QueryClientProvider client={queryClient}>
        <BackendTransportProvider transport={transport}>
          <BotChatTab
            bot={BOT}
            items={[]}
            messages={[]}
            onOpenConnectors={onOpenConnectors}
            onOfferAccepted={onOfferAccepted}
          />
        </BackendTransportProvider>
      </QueryClientProvider>
    );

    const card = await screen.findByTestId(
      'connector-offer-card-offer-persisted-mcp'
    );
    expect(card).toHaveTextContent('Linear MCP');

    const acceptBtn = screen.getByTestId(
      'connector-offer-accept-offer-persisted-mcp'
    );
    expect(acceptBtn).toBeDisabled();

    await user.click(
      screen.getByTestId('connector-offer-configure-offer-persisted-mcp')
    );
    expect(onOpenConnectors).toHaveBeenCalledTimes(1);

    const endpointInput = screen.getByTestId(
      'connector-offer-mcp-endpoint-offer-persisted-mcp'
    );
    await user.type(endpointInput, 'https://mcp.linear.app/sse');
    expect(acceptBtn).toBeEnabled();

    await user.click(acceptBtn);

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.connector_offer_accept', {
        input: {
          offerId: 'offer-persisted-mcp',
          botId: 'bot-1',
          bindingId: 'linear-mcp',
          connectorKind: 'mcp_server',
          accountId: null,
          endpointUrl: 'https://mcp.linear.app/sse',
          configJson: { endpoint: 'https://mcp.linear.app/sse' },
          allowedTools: [],
          inheritableByWorkers: false,
        },
      });
    });
    expect(call).not.toHaveBeenCalledWith(
      'bot_v2.connector_binding_upsert',
      expect.anything()
    );
    expect(onOfferAccepted).toHaveBeenCalled();
    await waitFor(() => {
      const listCalls = call.mock.calls.filter(
        ([cmd]) => cmd === 'bot_v2.connector_offers_list'
      );
      expect(listCalls.length).toBeGreaterThanOrEqual(2);
    });
  });

  it('prefers top-level BotConnectorOfferRecord fields, preserves inheritableByWorkers=false, and requires transport config even when suggestedAccountId is present', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const acceptedBinding: BotConnectorBindingRecord = {
      id: 'binding-gh-ent',
      ownerKind: 'bot',
      ownerId: 'bot-1',
      bindingId: 'gh-ent',
      connectorKind: 'mcp_server',
      accountId: 'acct-gh-ent',
      configJson: {
        region: 'eu',
        endpoint: 'https://mcp.github.enterprise/sse',
      },
      allowedTools: ['list_prs', 'create_comment'],
      inheritableByWorkers: false,
      whoCanAsk: null,
      enabled: true,
      createdAt: '2026-12-01T00:00:00Z',
      updatedAt: '2026-12-01T00:00:00Z',
    };
    const call = vi.fn(async (command: string) => {
      if (command === 'bot_v2.connector_offers_list') {
        return [
          {
            offerId: 'offer-top-level',
            botId: 'bot-1',
            connectorKind: 'mcp_server',
            name: 'Fallback Name',
            summary: 'Connect GitHub Enterprise MCP.',
            provider: 'GitHub Enterprise',
            suggestedBindingId: 'gh-ent',
            suggestedAccountId: 'acct-gh-ent',
            suggestedAllowedTools: ['list_prs', 'create_comment'],
            inheritableByWorkers: false,
            suggestedConfig: {
              provider: 'Legacy Config Provider',
              suggestedBindingId: 'legacy-binding',
              suggestedAccountId: 'acct-legacy',
              suggestedAllowedTools: ['legacy_tool'],
              inheritableByWorkers: true,
              region: 'eu',
            },
            createdAt: '2026-12-01T00:00:00Z',
          },
        ];
      }
      if (command === 'bot_v2.connector_offer_accept') {
        return acceptedBinding;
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
      <QueryClientProvider client={queryClient}>
        <BackendTransportProvider transport={transport}>
          <BotChatTab bot={BOT} items={[]} messages={[]} />
        </BackendTransportProvider>
      </QueryClientProvider>
    );

    const card = await screen.findByTestId(
      'connector-offer-card-offer-top-level'
    );
    expect(card).toHaveTextContent('GitHub Enterprise');
    expect(card).toHaveTextContent('gh-ent');

    // Even with suggestedAccountId set, SafeMcpOfferCard must require endpoint/command.
    const endpointInput = screen.getByTestId(
      'connector-offer-mcp-endpoint-offer-top-level'
    );
    const acceptBtn = screen.getByTestId(
      'connector-offer-accept-offer-top-level'
    );
    expect(acceptBtn).toBeDisabled();

    await user.type(endpointInput, 'https://mcp.github.enterprise/sse');
    await user.click(acceptBtn);

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.connector_offer_accept', {
        input: {
          offerId: 'offer-top-level',
          botId: 'bot-1',
          bindingId: 'gh-ent',
          connectorKind: 'mcp_server',
          accountId: 'acct-gh-ent',
          endpointUrl: 'https://mcp.github.enterprise/sse',
          configJson: expect.objectContaining({
            region: 'eu',
            endpoint: 'https://mcp.github.enterprise/sse',
          }),
          allowedTools: ['list_prs', 'create_comment'],
          inheritableByWorkers: false,
        },
      });
    });
  });

  it('tokenizes stdio MCP commands atomically in SafeMcpOfferCard and recognizes endpoint_url in suggestedConfig', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const stdioBinding: BotConnectorBindingRecord = {
      id: 'binding-stdio-1',
      ownerKind: 'bot',
      ownerId: 'bot-1',
      bindingId: 'local-fs',
      connectorKind: 'mcp_server',
      accountId: null,
      configJson: {
        transport: 'stdio',
        type: 'stdio',
        command: 'npx',
        args: ['-y', '@org/mcp-server', '--dir', '/tmp/my docs'],
      },
      allowedTools: [],
      inheritableByWorkers: false,
      whoCanAsk: null,
      enabled: true,
      createdAt: '2026-12-01T00:00:00Z',
      updatedAt: '2026-12-01T00:00:00Z',
    };
    const call = vi.fn(async (command: string) => {
      if (command === 'bot_v2.connector_offers_list') {
        return [
          {
            offerId: 'offer-stdio',
            botId: 'bot-1',
            connectorKind: 'mcp_server',
            name: 'Local FS',
            summary: 'Run local stdio MCP server.',
            suggestedBindingId: 'local-fs',
            suggestedConfig: { envPrefix: 'FS' },
            inheritableByWorkers: false,
            createdAt: '2026-12-01T00:00:00Z',
          },
          {
            offerId: 'offer-ready-snake',
            botId: 'bot-1',
            connectorKind: 'mcp_server',
            name: 'Docs MCP',
            summary: 'Pre-configured endpoint_url offer.',
            suggestedBindingId: 'docs-mcp',
            suggestedConfig: { endpoint_url: 'https://docs.example/mcp' },
            inheritableByWorkers: false,
            createdAt: '2026-12-01T00:00:00Z',
          },
        ];
      }
      if (command === 'bot_v2.connector_offer_accept') {
        return stdioBinding;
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
      <QueryClientProvider client={queryClient}>
        <BackendTransportProvider transport={transport}>
          <BotChatTab bot={BOT} items={[]} messages={[]} />
        </BackendTransportProvider>
      </QueryClientProvider>
    );

    // Pre-configured endpoint_url offer uses ConnectorOfferCard (no endpoint input).
    expect(
      await screen.findByTestId('connector-offer-card-offer-ready-snake')
    ).toBeInTheDocument();
    expect(
      screen.queryByTestId('connector-offer-mcp-endpoint-offer-ready-snake')
    ).not.toBeInTheDocument();

    // Missing-transport offer accepts stdio command atomically.
    const endpointInput = screen.getByTestId(
      'connector-offer-mcp-endpoint-offer-stdio'
    );
    await user.type(
      endpointInput,
      'npx -y @org/mcp-server --dir "/tmp/my docs"'
    );
    await user.click(screen.getByTestId('connector-offer-accept-offer-stdio'));

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.connector_offer_accept', {
        input: {
          offerId: 'offer-stdio',
          botId: 'bot-1',
          bindingId: 'local-fs',
          connectorKind: 'mcp_server',
          accountId: null,
          configJson: {
            envPrefix: 'FS',
            transport: 'stdio',
            type: 'stdio',
            command: 'npx',
            args: ['-y', '@org/mcp-server', '--dir', '/tmp/my docs'],
          },
          allowedTools: [],
          inheritableByWorkers: false,
        },
      });
    });
    expect(call).not.toHaveBeenCalledWith(
      'bot_v2.connector_binding_upsert',
      expect.anything()
    );
  });

  it('persists connector offer dismissal via bot_v2.connector_offer_decide and invalidates persisted offers query', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    let dismissed = false;
    const call = vi.fn(async (command: string) => {
      if (command === 'bot_v2.connector_offers_list') {
        return dismissed
          ? []
          : [
              {
                offerId: 'offer-dismiss-1',
                botId: 'bot-1',
                connectorKind: 'mcp_server',
                name: 'Notion MCP',
                summary: 'Connect Notion docs.',
                suggestedConfig: null,
                createdAt: '2026-12-01T00:00:00Z',
              },
            ];
      }
      if (command === 'bot_v2.connector_offer_decide') {
        dismissed = true;
        return {
          offerId: 'offer-dismiss-1',
          botId: 'bot-1',
          decision: 'dismiss',
          binding: null,
          needsConfiguration: false,
        };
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
    const onOfferDismissed = vi.fn();

    render(
      <QueryClientProvider client={queryClient}>
        <BackendTransportProvider transport={transport}>
          <BotChatTab
            bot={BOT}
            items={[]}
            messages={[]}
            onOfferDismissed={onOfferDismissed}
          />
        </BackendTransportProvider>
      </QueryClientProvider>
    );

    expect(
      await screen.findByTestId('connector-offer-card-offer-dismiss-1')
    ).toBeInTheDocument();

    await user.click(
      screen.getByTestId('connector-offer-dismiss-offer-dismiss-1')
    );

    expect(onOfferDismissed).toHaveBeenCalledWith('offer-dismiss-1');
    expect(
      screen.queryByTestId('connector-offer-card-offer-dismiss-1')
    ).not.toBeInTheDocument();

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.connector_offer_decide', {
        botId: 'bot-1',
        offerId: 'offer-dismiss-1',
        decision: 'dismiss',
      });
      const listCalls = call.mock.calls.filter(
        ([cmd]) => cmd === 'bot_v2.connector_offers_list'
      );
      expect(listCalls.length).toBeGreaterThanOrEqual(2);
    });
  });

  it('uses destructive red status dot for failed workers in BotTaskPlanCard', async () => {
    await i18n.changeLanguage('en');
    const failedWorker: BotWorkerRunRecord = {
      ...WORKER,
      id: 'worker-failed-9',
      status: 'failed',
      errorMessage: 'Build exited with status 1',
    };
    const transport: BackendTransport = {
      environment: 'desktop',
      call: vi.fn(async () => []),
      listen: vi.fn(async () => () => {}),
    };
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });

    render(
      <QueryClientProvider client={queryClient}>
        <BackendTransportProvider transport={transport}>
          <BotChatTab
            bot={BOT}
            items={[{ item: ITEM, workers: [failedWorker] }]}
            messages={[]}
          />
        </BackendTransportProvider>
      </QueryClientProvider>
    );

    const dot = screen.getByTestId('bot-task-plan-worker-dot-worker-failed-9');
    expect(dot).toHaveClass('bg-destructive');
  });

  it('re-seeds bot.defaultModel when switching conversationId on the same bot in BotV2SessionSettings', async () => {
    await i18n.changeLanguage('en');
    const timelineSpy = vi
      .spyOn(conversationTimelineHook, 'useConversationTimeline')
      .mockReturnValue({
        timeline: [],
        items: [],
        sideRows: [],
        agentId: 'claude-code',
        controlsAgentId: 'claude-code',
        currentTurnId: null,
        steeringSupported: false,
        deliveryChannel: 'acp',
        forkSessionSupported: false,
        loading: false,
        error: null,
        lastSequence: 0n,
        sessionModes: { current: null, modes: [] },
        sessionConfigOptions: [
          {
            key: 'model',
            label: 'Model',
            category: 'model',
            value: 'sonnet-4',
            choices: [
              { value: 'sonnet-4', label: 'Claude Sonnet 4' },
              { value: 'opus-4', label: 'Claude Opus 4' },
            ],
          },
        ],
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
      const botWithOpus: BotRecord = {
        ...BOT,
        defaultModel: 'opus-4',
      };
      const transport: BackendTransport = {
        environment: 'desktop',
        call: vi.fn(async () => []),
        listen: vi.fn(async () => () => {}),
      };
      const queryClient = new QueryClient({
        defaultOptions: { queries: { retry: false } },
      });

      const { rerender } = render(
        <QueryClientProvider client={queryClient}>
          <BackendTransportProvider transport={transport}>
            <BotV2SessionSettings bot={botWithOpus} conversationId="conv-1" />
          </BackendTransportProvider>
        </QueryClientProvider>
      );

      await waitFor(() => {
        expect(
          screen.getByTestId('session-settings-summary')
        ).toHaveTextContent('Claude Opus 4');
      });

      rerender(
        <QueryClientProvider client={queryClient}>
          <BackendTransportProvider transport={transport}>
            <BotV2SessionSettings bot={botWithOpus} conversationId="conv-2" />
          </BackendTransportProvider>
        </QueryClientProvider>
      );

      await waitFor(() => {
        expect(
          screen.getByTestId('session-settings-summary')
        ).toHaveTextContent('Claude Opus 4');
      });
    } finally {
      timelineSpy.mockRestore();
    }
  });

  it('disables the turn_error Retry button when the bot is archived', async () => {
    await i18n.changeLanguage('en');
    const timelineSpy = vi
      .spyOn(conversationTimelineHook, 'useConversationTimeline')
      .mockReturnValue({
        timeline: [
          {
            key: 'turn-arch-err-1:user',
            phase: 'completed' as const,
            revision: 1n,
            turn: {
              id: 'turn-arch-err-1:user',
              role: 'user' as const,
              blocks: [{ type: 'text' as const, text: 'Run release checks' }],
              timestamp: '2026-12-01T00:00:00Z',
            },
          },
        ],
        items: [],
        sideRows: [
          {
            row_id: 'err-arch-1',
            sequence: 2n,
            row: {
              kind: 'turn_error' as const,
              error: {
                turn_id: 'turn-arch-err-1',
                error: {
                  message: 'Rate limit exceeded',
                  kind: 'provider',
                },
              },
            },
          },
        ],
        agentId: 'claude_code',
        controlsAgentId: 'claude_code',
        currentTurnId: null,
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
            conversationId: 'conv-bot-arch-err',
            sessionId: 'conv-bot-arch-err',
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
            <BotChatTab bot={{ ...BOT, status: 'archived' }} />
          </BackendTransportProvider>
        </QueryClientProvider>
      );

      expect(
        await screen.findByTestId('bot-chat-turn-error')
      ).toBeInTheDocument();
      const retryButton = screen.getByTestId('bot-chat-turn-error-retry');
      expect(retryButton).toBeDisabled();

      fireEvent.click(retryButton);
      expect(call).not.toHaveBeenCalledWith(
        'bot_v2.chat_send',
        expect.anything()
      );
    } finally {
      timelineSpy.mockRestore();
    }
  });

  it('renders icon-only New Chat button, Agent icons + compact relative times in session history, and composer context footer with host, copyable directory, and permission display', async () => {
    await i18n.changeLanguage('zh-CN');
    const user = userEvent.setup();
    const writeTextMock = vi.fn(async () => undefined);
    Object.defineProperty(navigator, 'clipboard', {
      value: { writeText: writeTextMock },
      configurable: true,
    });

    const nowMs = Date.now();
    const sixteenHoursAgo = new Date(nowMs - 16 * 3600 * 1000).toISOString();
    const oneDayAgo = new Date(nowMs - 26 * 3600 * 1000).toISOString();

    const timelineSpy = vi
      .spyOn(conversationTimelineHook, 'useConversationTimeline')
      .mockReturnValue({
        timeline: [],
        items: [],
        sideRows: [],
        agentId: 'claude_code',
        controlsAgentId: 'claude_code',
        currentTurnId: null,
        steeringSupported: false,
        deliveryChannel: 'acp',
        forkSessionSupported: false,
        loading: false,
        error: null,
        lastSequence: 0n,
        sessionModes: {
          current: 'default',
          modes: [
            { id: 'default', label: 'Default' },
            { id: 'bypassPermissions', label: 'Bypass Permissions' },
          ],
        },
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
            conversationId: 'conv-primary',
            sessionId: 'conv-primary',
          };
        }
        if (command === 'bot_v2.chat_list_sessions') {
          return [
            {
              conversationId: 'conv-primary',
              name: 'Mina Main',
              createdAt: oneDayAgo,
              updatedAt: sixteenHoursAgo,
              isActive: true,
              isPrimary: true,
              agentId: 'claude_code',
            },
            {
              conversationId: 'conv-codex',
              name: 'Codex Deep Dive',
              createdAt: oneDayAgo,
              updatedAt: oneDayAgo,
              isActive: false,
              isPrimary: false,
              agentId: 'codex',
            },
          ];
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
            <BotChatTab
              bot={{
                ...BOT,
                name: 'Mina',
                homePath: '/Users/dev/.dimo/bots/bot-1',
              }}
            />
          </BackendTransportProvider>
        </QueryClientProvider>
      );

      // 1. Top-right New Chat button is icon-only
      const newSessionBtn = await screen.findByTestId(
        'bot-chat-new-session-btn'
      );
      expect(newSessionBtn.textContent?.trim()).toBe('');
      expect(newSessionBtn).toHaveAttribute('aria-label');
      expect(newSessionBtn).toHaveAttribute('title');

      // 2. Session history popover matches sidebar styling (.bot-chat-session-history-list + .workspace-session-row),
      //    uses compact relative times (16h, 1d), and renders Agent icons
      await user.click(screen.getByTestId('bot-chat-session-switcher-btn'));
      const historyList = await screen.findByTestId(
        'bot-chat-session-history-list'
      );
      expect(historyList).toHaveClass('bot-chat-session-history-list');

      const primaryRow = screen.getByTestId(
        'bot-chat-session-option-conv-primary'
      );
      const codexRow = screen.getByTestId('bot-chat-session-option-conv-codex');
      expect(primaryRow.parentElement).toHaveClass('workspace-session-row');
      expect(primaryRow).toHaveClass('workspace-session-row-main');
      expect(primaryRow).toHaveTextContent('16h');
      expect(primaryRow).not.toHaveTextContent('小时前');
      expect(codexRow).toHaveTextContent('1d');
      expect(codexRow).not.toHaveTextContent('天前');
      expect(codexRow.querySelector('img')?.getAttribute('src')).toContain(
        'codex'
      );

      // 3. Composer context footer: readonly host + click-to-copy directory + permission display
      const footer = screen.getByTestId('bot-chat-context-footer');
      const hostEl = footer.querySelector(
        '[data-testid="composer-footer-host"]'
      );
      expect(hostEl?.tagName).toBe('SPAN');

      const dirBtn = footer.querySelector(
        '[data-testid="composer-footer-directory"]'
      ) as HTMLButtonElement;
      expect(dirBtn).toHaveTextContent('Mina');
      await user.click(dirBtn);
      expect(writeTextMock).toHaveBeenCalledWith('/Users/dev/.dimo/bots/bot-1');

      const permEl = footer.querySelector(
        '[data-testid="composer-footer-permission"]'
      );
      expect(permEl).not.toBeNull();
      expect(permEl).toHaveTextContent(/default/i);
    } finally {
      timelineSpy.mockRestore();
    }
  });

  it('resolves skills from the current bot directory in composer slash commands and submits clean skill invocation', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const onSendMessage = vi.fn();

    const call = vi.fn(async (command: string, args?: unknown) => {
      if (command === 'list_agent_skills') {
        const req = args as { agentType: string; workspacePath: string | null };
        expect(req.agentType).toBe('claude_code');
        expect(req.workspacePath).toBe('/Users/dev/.dimo/bots/bot-1');
        return {
          supported: true,
          global_supported: true,
          project_supported: true,
          locations: [],
          skills: [
            {
              id: 'release-check',
              scope: 'project',
              path: '/Users/dev/.dimo/bots/bot-1/skills/release-check',
              description: 'Verify release checklist',
              read_only: false,
            },
            {
              id: 'dimo-bot',
              scope: 'project',
              path: '/Users/dev/.dimo/bots/bot-1/.agents/skills/dimo-bot',
              description: 'Bot operating protocol',
              read_only: true,
            },
          ],
        };
      }
      if (command === 'plugin_action_catalog') return { actions: [] };
      if (command === 'plugin_control_catalog') {
        return { plugins: [], runtimes: [] };
      }
      if (command === 'plugin_contribution_catalog') return { items: [] };
      if (command === 'bot_v2.connector_offers_list') return [];
      if (command === 'bot_v2.chat_ensure') {
        return { conversationId: 'conv-bot-1', created: false };
      }
      if (command === 'bot_v2.chat_sessions') return [];
      return [];
    });
    const transport: BackendTransport = { environment: 'desktop', call };
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });

    render(
      <QueryClientProvider client={queryClient}>
        <BackendTransportProvider transport={transport}>
          <BotChatTab
            bot={{
              ...BOT,
              homePath: '/Users/dev/.dimo/bots/bot-1',
              defaultAgentId: 'claude-code',
            }}
            messages={[]}
            items={[]}
            onSendMessage={onSendMessage}
          />
        </BackendTransportProvider>
      </QueryClientProvider>
    );

    const composer = screen.getByTestId('bot-chat-composer');
    const editor = composer.querySelector<HTMLElement>(
      '[role="combobox"][contenteditable="true"]'
    )!;
    expect(editor).toBeTruthy();

    await user.click(editor);
    await user.type(editor, '/release');

    const option = await screen.findByRole('option', {
      name: /release-check/i,
    });
    expect(option).toBeVisible();
    await user.click(option);

    const token = editor.querySelector<HTMLElement>('[data-astryx-token]');
    expect(token).toHaveTextContent('/release-check');

    await user.click(screen.getByRole('button', { name: 'Send' }));
    await waitFor(() => {
      expect(onSendMessage).toHaveBeenCalledWith('/release-check');
    });
  });

  it('resolves Bot directory skills in slash search for Codex bots and submits native $skill syntax', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const onSendMessage = vi.fn();

    const call = vi.fn(async (command: string, args?: unknown) => {
      if (command === 'list_agent_skills') {
        const req = args as { agentType: string; workspacePath: string | null };
        expect(req.agentType).toBe('codex');
        expect(req.workspacePath).toBe('/Users/dev/.dimo/bots/bot-codex');
        return {
          supported: true,
          global_supported: true,
          project_supported: true,
          locations: [],
          skills: [
            {
              id: 'global-only',
              scope: 'global',
              path: '/Users/dev/.codex/skills/global-only',
              description: 'Global Codex skill',
              read_only: false,
            },
            {
              id: 'bot-audit',
              scope: 'project',
              path: '/Users/dev/.dimo/bots/bot-codex/skills/bot-audit',
              description: 'Audit this bot repo',
              read_only: false,
            },
          ],
        };
      }
      if (command === 'plugin_action_catalog') return { actions: [] };
      if (command === 'plugin_control_catalog') {
        return { plugins: [], runtimes: [] };
      }
      if (command === 'plugin_contribution_catalog') return { items: [] };
      if (command === 'bot_v2.connector_offers_list') return [];
      if (command === 'bot_v2.chat_ensure') {
        return { conversationId: 'conv-bot-codex', created: false };
      }
      if (command === 'bot_v2.chat_sessions') return [];
      return [];
    });
    const transport: BackendTransport = { environment: 'desktop', call };
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });

    render(
      <QueryClientProvider client={queryClient}>
        <BackendTransportProvider transport={transport}>
          <BotChatTab
            bot={{
              ...BOT,
              id: 'bot-codex',
              homePath: '/Users/dev/.dimo/bots/bot-codex',
              defaultAgentId: 'codex',
            }}
            messages={[]}
            items={[]}
            onSendMessage={onSendMessage}
          />
        </BackendTransportProvider>
      </QueryClientProvider>
    );

    const composer = screen.getByTestId('bot-chat-composer');
    const editor = composer.querySelector<HTMLElement>(
      '[role="combobox"][contenteditable="true"]'
    )!;

    await user.click(editor);
    await user.type(editor, '/bot-au');

    const option = await screen.findByRole('option', {
      name: /\$bot-audit/i,
    });
    expect(option).toBeVisible();
    await user.click(option);

    const token = editor.querySelector<HTMLElement>('[data-astryx-token]');
    expect(token).toHaveTextContent('$bot-audit');

    await user.click(screen.getByRole('button', { name: 'Send' }));
    await waitFor(() => {
      expect(onSendMessage).toHaveBeenCalledWith('$bot-audit');
    });
  });

  it('places guided connector setup card chronologically above subsequent Bot output without sending any synthetic user message', async () => {
    const call = vi.fn(async (command: string) => {
      if (command === 'bot_v2.connector_offers_list') {
        return [
          {
            offerId: 'offer-slack-1',
            botId: BOT.id,
            connectorKind: 'mcp_server',
            name: 'Slack',
            summary: 'Connect Slack to this assistant',
            provider: 'slack',
            suggestedBindingId: 'slack',
            suggestedConfig: {
              guidedWizard: true,
              provider: 'slack',
              redirectUri: 'http://127.0.0.1:43123/oauth/callback',
            },
            createdAt: '2026-12-07T12:00:05.000Z',
          },
        ];
      }
      if (command === 'bot_v2.connector_provider_probe') {
        return {
          provider: 'slack',
          ghCliInstalled: false,
          detectedAccountLabel: null,
          reusableAccountId: null,
          reusableAccountLabel: null,
          hasSavedSlackConfigToken: false,
          supportsAutoOauth: false,
          botConnectedLabel: null,
        };
      }
      if (command === 'bot_v2.sessions_list') return [];
      return null;
    });
    const transport: BackendTransport = { environment: 'desktop', call };
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });

    const initialMessages = [
      {
        id: 'msg-ask',
        role: 'user' as const,
        content: 'Please help me configure Slack',
        createdAt: '2026-12-07T12:00:01.000Z',
      },
      {
        id: 'msg-offer-intro',
        role: 'coordinator' as const,
        content: 'I opened the Slack setup card below.',
        createdAt: '2026-12-07T12:00:02.000Z',
      },
    ];

    const onSendMessage = vi.fn();
    const { rerender } = render(
      <QueryClientProvider client={queryClient}>
        <BackendTransportProvider transport={transport}>
          <BotChatTab
            bot={BOT}
            messages={initialMessages}
            items={[]}
            onSendMessage={onSendMessage}
          />
        </BackendTransportProvider>
      </QueryClientProvider>
    );

    const card = await screen.findByTestId('guided-connector-card-slack');
    expect(
      await screen.findByTestId('slack-config-token-form')
    ).toBeInTheDocument();
    // Never sends synthetic user chat messages during connector setup.
    expect(onSendMessage).not.toHaveBeenCalled();

    // Subsequent Bot reply arrives after the user opens the setup card
    const followUpMessages = [
      ...initialMessages,
      {
        id: 'msg-bot-browser-start',
        role: 'coordinator' as const,
        content: 'Ready whenever you finish connecting Slack.',
        createdAt: '2026-12-07T12:00:20.000Z',
      },
    ];
    rerender(
      <QueryClientProvider client={queryClient}>
        <BackendTransportProvider transport={transport}>
          <BotChatTab
            bot={BOT}
            messages={followUpMessages}
            items={[]}
            onSendMessage={onSendMessage}
          />
        </BackendTransportProvider>
      </QueryClientProvider>
    );

    const introMsg = screen.getByText('I opened the Slack setup card below.');
    const followUpMsg = screen.getByText(
      'Ready whenever you finish connecting Slack.'
    );
    const cardAfterRerender = screen.getByTestId('guided-connector-card-slack');

    // Order in DOM: introMsg -> guided card -> followUpMsg
    expect(
      introMsg.compareDocumentPosition(cardAfterRerender) &
        Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();
    expect(
      cardAfterRerender.compareDocumentPosition(followUpMsg) &
        Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();
    // Card instance stayed mounted so form state is intact
    expect(cardAfterRerender).toBe(card);
    expect(screen.getByTestId('slack-config-token-form')).toBeInTheDocument();
    expect(onSendMessage).not.toHaveBeenCalled();
  });

  it('renders Google Stage 0 offer card before reply, starts GoogleSetupRun, and interleaves stacked Google setup cards chronologically', async () => {
    await i18n.changeLanguage('zh-CN');
    const user = userEvent.setup();
    const startedSnapshot = {
      botId: BOT.id,
      blocker: null,
      hasHostClient: false,
      hostClientProjectId: null,
      hostConnectedEmail: null,
      botConnectedEmail: null,
      botConnectedServices: [],
      redirectUri: 'http://127.0.0.1:43123/oauth/callback',
      run: {
        id: 'gsetup-1',
        botId: BOT.id,
        offerId: 'offer-google-stage0',
        state: 'running',
        mode: 'unchosen',
        personStep: null,
        steps: [
          {
            step: 'account',
            status: 'pending',
            by: null,
            at: null,
            note: null,
          },
          {
            step: 'project',
            status: 'pending',
            by: null,
            at: null,
            note: null,
          },
          { step: 'apis', status: 'pending', by: null, at: null, note: null },
          {
            step: 'branding',
            status: 'pending',
            by: null,
            at: null,
            note: null,
          },
          { step: 'links', status: 'pending', by: null, at: null, note: null },
          {
            step: 'publish',
            status: 'pending',
            by: null,
            at: null,
            note: null,
          },
          { step: 'client', status: 'pending', by: null, at: null, note: null },
          {
            step: 'connect',
            status: 'pending',
            by: null,
            at: null,
            note: null,
          },
        ],
        account: null,
        accounts: [],
        kind: null,
        services: ['gmail'],
        projectId: null,
        browserPageId: null,
        hasClientKey: false,
        clientId: null,
        clientProjectId: null,
        keyMissed: false,
        connectedEmail: null,
        readiness: [],
        answers: {},
        cards: [
          {
            cardId: 'card-path-1',
            runId: 'gsetup-1',
            kind: 'path',
            step: null,
            copy: 1,
            createdAt: '2026-12-07T12:00:10.000Z',
          },
        ],
        lastError: null,
        revision: 1,
        createdAt: '2026-12-07T12:00:10.000Z',
        updatedAt: '2026-12-07T12:00:10.000Z',
      },
    };

    const call = vi.fn(async (command: string) => {
      if (command === 'bot_v2.connector_offers_list') {
        return [
          {
            offerId: 'offer-google-stage0',
            botId: BOT.id,
            connectorKind: 'mcp_server',
            name: 'Google',
            summary: 'Connect Google',
            provider: 'google',
            suggestedBindingId: 'google',
            suggestedConfig: { provider: 'google' },
            createdAt: '2026-12-07T12:00:02.000Z',
          },
        ];
      }
      if (command === 'bot_v2.google_setup_get') {
        return {
          botId: BOT.id,
          run: null,
          blocker: null,
          hasHostClient: false,
          hostClientProjectId: null,
          hostConnectedEmail: null,
          botConnectedEmail: null,
          botConnectedServices: [],
          redirectUri: 'http://127.0.0.1:43123/oauth/callback',
        };
      }
      if (command === 'bot_v2.google_setup_start') {
        return startedSnapshot;
      }
      if (command === 'bot_v2.sessions_list') return [];
      return null;
    });

    const transport: BackendTransport = { environment: 'desktop', call };
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });

    const msgs = [
      {
        id: 'm-user',
        role: 'user' as const,
        content: '能否每天早上汇报下我的Gmail新增邮件',
        createdAt: '2026-12-07T12:00:01.000Z',
      },
      {
        id: 'm-bot',
        role: 'coordinator' as const,
        content: '可以，先需要连上 Google——连接卡片已经发到对话里了。',
        createdAt: '2026-12-07T12:00:05.000Z',
      },
    ];

    render(
      <QueryClientProvider client={queryClient}>
        <BackendTransportProvider transport={transport}>
          <BotChatTab bot={BOT} messages={msgs} items={[]} />
        </BackendTransportProvider>
      </QueryClientProvider>
    );

    // Stage 0 Offer Card renders BEFORE the bot's reply (createdAt 12:00:02 < 12:00:05)
    const offerCard = await screen.findByTestId(
      'connector-service-offer-google'
    );
    const botReply = screen.getByText(
      '可以，先需要连上 Google——连接卡片已经发到对话里了。'
    );
    expect(
      offerCard.compareDocumentPosition(botReply) &
        Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();

    // Clicking "连接 Google" calls bot_v2.google_setup_start and appends PathCard below the reply
    await user.click(
      screen.getByTestId('connector-service-offer-connect-google')
    );

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.google_setup_start', {
        botId: BOT.id,
        offerId: 'offer-google-stage0',
      });
    });

    const pathCard = await screen.findByTestId('google-setup-card-path');
    expect(
      botReply.compareDocumentPosition(pathCard) &
        Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();
  });

  it('aggregates dispatched workers in the composer top dock expanded by default and allows collapsing', async () => {
    await i18n.changeLanguage('zh-CN');
    const onOpenWorkerTimeline = vi.fn();
    const transport: BackendTransport = {
      environment: 'desktop',
      call: vi.fn(async () => []),
      listen: vi.fn(async () => () => {}),
    };
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });

    const { container } = render(
      <QueryClientProvider client={queryClient}>
        <BackendTransportProvider transport={transport}>
          <BotChatTab
            bot={BOT}
            items={[{ item: ITEM, workers: [WORKER] }]}
            messages={[
              {
                id: 'msg-1',
                role: 'coordinator',
                content: '已派发工作者开始处理。',
              },
            ]}
            onOpenWorkerTimeline={onOpenWorkerTimeline}
          />
        </BackendTransportProvider>
      </QueryClientProvider>
    );

    const dock = screen.getByTestId('bot-workers-composer-dock');
    const composerStack = screen.getByTestId('session-composer-stack');
    const messageLog = container.querySelector('.collaboration-thread-log');
    expect(messageLog).not.toBeNull();

    // Dock lives inside the composer stack above the input, not inside the message scroll log.
    expect(composerStack).toContainElement(dock);
    expect(messageLog as HTMLElement).not.toContainElement(dock);

    // Expanded by default, showing the worker row immediately.
    expect(screen.getByTestId('bot-workers-dock-panel')).toBeInTheDocument();
    const workerButton = screen.getByRole('button', {
      name: /rust auth worker/i,
    });
    expect(dock).toContainElement(workerButton);
    fireEvent.click(workerButton);
    expect(onOpenWorkerTimeline).toHaveBeenCalledWith(
      'conv-worker-42',
      'env-remote-mac',
      'proj-dimo'
    );

    // Collapse via the collapse button.
    const toggle = screen.getByTestId('bot-workers-dock-toggle');
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(
      screen.queryByTestId('bot-workers-dock-panel')
    ).not.toBeInTheDocument();

    // Re-expand by clicking the Workers tab pill.
    fireEvent.click(screen.getByTestId('bot-workers-dock-tab'));
    expect(screen.getByTestId('bot-workers-dock-panel')).toBeInTheDocument();
  });

  it('orders active batches first, auto-collapses completed batches when an active batch exists, and toggles each batch independently', async () => {
    await i18n.changeLanguage('zh-CN');
    const completedItem: BotItemRecord = {
      ...ITEM,
      id: 'item-audit-done',
      title: 'First-Principles Audit (Read-Only)',
      status: 'done',
    };
    const completedWorker: BotWorkerRunRecord = {
      ...WORKER,
      id: 'worker-audit-1',
      itemId: completedItem.id,
      roleLabel: 'Storage & SQLite Auditor',
      status: 'completed',
    };
    const activeItem: BotItemRecord = {
      ...ITEM,
      id: 'item-upgrade-live',
      title: '100x Stability Upgrade',
      status: 'working',
    };
    const activeWorker: BotWorkerRunRecord = {
      ...WORKER,
      id: 'worker-upgrade-1',
      itemId: activeItem.id,
      roleLabel: 'T0.1 SQLite RAII & Bloat Stop',
      status: 'running',
    };
    const transport: BackendTransport = {
      environment: 'desktop',
      call: vi.fn(async () => []),
      listen: vi.fn(async () => () => {}),
    };
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });

    render(
      <QueryClientProvider client={queryClient}>
        <BackendTransportProvider transport={transport}>
          <BotChatTab
            bot={BOT}
            items={[
              { item: completedItem, workers: [completedWorker] },
              { item: activeItem, workers: [activeWorker] },
            ]}
            messages={[]}
          />
        </BackendTransportProvider>
      </QueryClientProvider>
    );

    // Active batch is expanded by default; completed batch is collapsed by default.
    const activeBatch = screen.getByTestId(
      'bot-task-plan-card-item-upgrade-live'
    );
    const completedBatch = screen.getByTestId(
      'bot-task-plan-card-item-audit-done'
    );
    expect(
      activeBatch.compareDocumentPosition(completedBatch) &
        Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy();
    expect(activeBatch).toHaveAttribute('data-batch-expanded', 'true');
    expect(completedBatch).toHaveAttribute('data-batch-expanded', 'false');
    expect(
      screen.getByTestId('bot-workers-batch-list-item-upgrade-live')
    ).toBeInTheDocument();
    expect(
      screen.queryByTestId('bot-workers-batch-list-item-audit-done')
    ).not.toBeInTheDocument();

    // User can expand the completed batch independently.
    fireEvent.click(
      screen.getByTestId('bot-workers-batch-toggle-item-audit-done')
    );
    expect(
      screen.getByTestId('bot-workers-batch-list-item-audit-done')
    ).toBeInTheDocument();

    // User can collapse the active batch independently without collapsing the completed batch.
    fireEvent.click(
      screen.getByTestId('bot-workers-batch-toggle-item-upgrade-live')
    );
    expect(
      screen.queryByTestId('bot-workers-batch-list-item-upgrade-live')
    ).not.toBeInTheDocument();
    expect(
      screen.getByTestId('bot-workers-batch-list-item-audit-done')
    ).toBeInTheDocument();
  });
});
