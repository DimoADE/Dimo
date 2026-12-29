import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { HotkeysProvider } from 'react-hotkeys-hook';
import type { BotRecord } from 'shared/types';
import {
  BackendTransportProvider,
  type BackendTransport,
} from '@/lib/transport';
import i18n from '@/i18n';
import { BotHandoffDialog } from './BotHandoffDialog';

const BOTS: BotRecord[] = [
  {
    id: 'bot-alpha',
    name: 'Alpha',
    slug: 'alpha',
    status: 'active',
    defaultAgentId: 'claude_code',
    homePath: '/tmp/alpha',
    createdAt: '2026-12-01T00:00:00Z',
    updatedAt: '2026-12-01T00:00:00Z',
  } as BotRecord,
  {
    id: 'bot-beta',
    name: 'Beta',
    slug: 'beta',
    status: 'active',
    defaultAgentId: 'codex',
    homePath: '/tmp/beta',
    createdAt: '2026-12-01T00:00:00Z',
    updatedAt: '2026-12-01T00:00:00Z',
  } as BotRecord,
  {
    id: 'bot-archived',
    name: 'Old Bot',
    slug: 'old-bot',
    status: 'archived',
    defaultAgentId: 'claude_code',
    homePath: '/tmp/old',
    createdAt: '2026-12-01T00:00:00Z',
    updatedAt: '2026-12-01T00:00:00Z',
  } as BotRecord,
];

function renderDialog(ui: React.ReactElement, call: BackendTransport['call']) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  const transport: BackendTransport = {
    environment: 'desktop',
    call,
    listen: vi.fn(async () => () => {}),
  };
  return render(
    <HotkeysProvider>
      <QueryClientProvider client={queryClient}>
        <BackendTransportProvider transport={transport}>
          {ui}
        </BackendTransportProvider>
      </QueryClientProvider>
    </HotkeysProvider>
  );
}

describe('BotHandoffDialog', () => {
  it('hands a workspace session off to a selected active bot (session-to-bot)', async () => {
    await i18n.changeLanguage('en');
    const onOpenChange = vi.fn();
    const onSuccess = vi.fn();
    const call = vi.fn(async (command: string) => {
      if (command === 'bot_v2.list') return BOTS;
      if (command === 'bot_v2.session_hand_to_bot') {
        return {
          worker: {
            id: 'wrk-1',
            botId: 'bot-beta',
            status: 'waiting_for_input',
          },
          item: { id: 'itm-1', botId: 'bot-beta' },
          conversationId: 'conv-123',
          targetBotId: 'bot-beta',
          transferredFromBotId: null,
        };
      }
      return [];
    });

    renderDialog(
      <BotHandoffDialog
        open
        onOpenChange={onOpenChange}
        mode="session-to-bot"
        title="Investigate OAuth timeout"
        subtitle="feat/oauth-fix"
        conversationId="conv-123"
        onSuccess={onSuccess}
      />,
      call
    );

    // Archived bots are filtered out; active bots are selectable
    expect(
      await screen.findByTestId('bot-handoff-option-bot-alpha')
    ).toBeInTheDocument();
    expect(
      screen.getByTestId('bot-handoff-option-bot-beta')
    ).toBeInTheDocument();
    expect(
      screen.queryByTestId('bot-handoff-option-bot-archived')
    ).not.toBeInTheDocument();

    fireEvent.click(screen.getByTestId('bot-handoff-option-bot-beta'));
    fireEvent.change(screen.getByTestId('bot-handoff-note-input'), {
      target: { value: 'Please add regression tests' },
    });
    fireEvent.click(screen.getByTestId('bot-handoff-confirm'));

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.session_hand_to_bot', {
        conversationId: 'conv-123',
        targetBotId: 'bot-beta',
        title: 'Investigate OAuth timeout',
        note: 'Please add regression tests',
      });
    });
    expect(onSuccess).toHaveBeenCalled();
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });

  it('excludes current owner bot when transferring a worker (bot-to-bot)', async () => {
    await i18n.changeLanguage('en');
    const call = vi.fn(async (command: string) => {
      if (command === 'bot_v2.list') return BOTS;
      if (command === 'bot_v2.worker_transfer') {
        return {
          worker: { id: 'wrk-9', botId: 'bot-beta', status: 'running' },
          item: { id: 'itm-9', botId: 'bot-beta' },
          fromBotId: 'bot-alpha',
          toBotId: 'bot-beta',
        };
      }
      return [];
    });

    renderDialog(
      <BotHandoffDialog
        open
        onOpenChange={vi.fn()}
        mode="bot-to-bot"
        title="Backend Audit Worker"
        workerRunId="wrk-9"
        excludeBotId="bot-alpha"
      />,
      call
    );

    expect(
      await screen.findByTestId('bot-handoff-option-bot-beta')
    ).toBeInTheDocument();
    expect(
      screen.queryByTestId('bot-handoff-option-bot-alpha')
    ).not.toBeInTheDocument();

    fireEvent.click(screen.getByTestId('bot-handoff-option-bot-beta'));
    fireEvent.click(screen.getByTestId('bot-handoff-confirm'));

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.worker_transfer', {
        workerRunId: 'wrk-9',
        targetBotId: 'bot-beta',
        note: null,
      });
    });
  });
});
