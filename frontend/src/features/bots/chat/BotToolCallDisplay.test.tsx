import { cleanup, render, screen } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { BotRecord, MessageTurn } from 'shared/types';
import * as conversationTimelineHook from '@/features/conversation/useConversationTimeline';
import {
  resetBotToolCallDisplayMode,
  setBotToolCallDisplayMode,
} from '@/lib/botToolCallDisplay';
import {
  BackendTransportProvider,
  type BackendTransport,
} from '@/lib/transport';

import { BotChatTab } from './BotChatTab';
import { extractMessagesFromTimeline } from './useBotChat';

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

const ASSISTANT_TURN_WITH_TOOLS: MessageTurn = {
  id: 'turn-assistant-1',
  role: 'assistant',
  timestamp: '2026-12-27T01:00:00Z',
  blocks: [
    {
      type: 'tool_use',
      tool_use_id: 'call-1',
      tool_name: 'Read',
      kind: 'read',
      input_preview: 'src/app.ts',
      status: 'completed',
    },
    {
      type: 'tool_result',
      tool_use_id: 'call-1',
      output_preview: 'export const ok = true;',
      is_error: false,
    },
    {
      type: 'tool_use',
      tool_use_id: 'call-2',
      tool_name: 'Bash',
      kind: 'execute',
      input_preview: 'pnpm test',
      status: 'completed',
    },
    {
      type: 'tool_result',
      tool_use_id: 'call-2',
      output_preview: 'All tests passed',
      is_error: false,
    },
    {
      type: 'text',
      text: 'Checked app.ts and ran tests successfully.',
    },
  ],
};

function makeTransport(): BackendTransport {
  return {
    environment: 'desktop',
    call: vi.fn(async (command: string) => {
      if (command === 'bot_v2.chat_ensure') {
        return { conversationId: 'conv-bot-1' };
      }
      if (command === 'bot_v2.list_connector_offers') {
        return { offers: [] };
      }
      if (command === 'bot_v2.items_list') {
        return { items: [] };
      }
      if (command === 'bot_v2.google_setup_get') {
        return null;
      }
      if (command === 'conversation_detail') {
        return null;
      }
      return null;
    }),
    listen: vi.fn(async () => () => undefined),
  };
}

describe('Bot tool call display mode', () => {
  const OriginalResizeObserver = globalThis.ResizeObserver;

  beforeEach(() => {
    resetBotToolCallDisplayMode();
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    } as unknown as typeof ResizeObserver;
  });

  afterEach(() => {
    cleanup();
    resetBotToolCallDisplayMode();
    globalThis.ResizeObserver = OriginalResizeObserver;
    vi.restoreAllMocks();
  });

  it('extractMessagesFromTimeline omits tool-only turns in compact mode and keeps full turns in full mode', () => {
    const toolOnlyTurn: MessageTurn = {
      id: 'turn-tools-only',
      role: 'assistant',
      timestamp: '2026-12-27T01:00:00Z',
      blocks: [
        {
          type: 'tool_use',
          tool_use_id: 'call-live',
          tool_name: 'Bash',
          kind: 'execute',
          input_preview: 'git status',
          status: 'running',
        },
      ],
    };

    const timeline = [
      {
        key: 'turn-tools-only',
        turn: toolOnlyTurn,
        phase: 'streaming' as const,
        revision: 1n,
      },
    ];

    expect(extractMessagesFromTimeline(timeline, false)).toHaveLength(0);
    const fullMessages = extractMessagesFromTimeline(timeline, true);
    expect(fullMessages).toHaveLength(1);
    expect(fullMessages[0].turn).toBe(toolOnlyTurn);
    expect(fullMessages[0].turnPhase).toBe('streaming');
  });

  it('renders aggregated tool call components in BotChatTab when full mode is enabled', async () => {
    vi.spyOn(
      conversationTimelineHook,
      'useConversationTimeline'
    ).mockReturnValue({
      timeline: [
        {
          key: ASSISTANT_TURN_WITH_TOOLS.id,
          turn: ASSISTANT_TURN_WITH_TOOLS,
          phase: 'persisted',
        },
      ],
      sideRows: [],
      items: [],
      loading: false,
      connecting: false,
      error: null,
      hasMoreHistory: false,
      loadingMoreHistory: false,
      loadMoreHistory: vi.fn(),
      cancel: vi.fn(),
      respondPermission: vi.fn(),
      respondQuestion: vi.fn(),
      currentTurnId: null,
      liveStatus: null,
    } as unknown as ReturnType<
      typeof conversationTimelineHook.useConversationTimeline
    >);

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });

    setBotToolCallDisplayMode('full');

    render(
      <QueryClientProvider client={queryClient}>
        <BackendTransportProvider transport={makeTransport()}>
          <BotChatTab bot={BOT} />
        </BackendTransportProvider>
      </QueryClientProvider>
    );

    const row = await screen.findByTestId('bot-chat-msg-turn-assistant-1');
    expect(row).toHaveClass('collaboration-message--full-turn');
    expect(
      screen.getByText('Checked app.ts and ran tests successfully.')
    ).toBeInTheDocument();
    // Aggregated tool batch renders the full conversation TurnToolChipsBatch summary button.
    expect(row.querySelector('.conv-tool-chips-batch')).not.toBeNull();
  });
});
