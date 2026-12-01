import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { BotAutomationRecord } from 'shared/types';
import { describe, expect, it, vi } from 'vitest';

import i18n from '@/i18n';
import {
  BackendTransportProvider,
  type BackendTransport,
} from '@/lib/transport';

import { BotAutomationsTab } from './BotAutomationsTab';
import {
  BUILTIN_LOOK_AROUND_ID,
  BUILTIN_MEMORY_TIDY_UP_ID,
} from './useBotAutomations';

function createAutomationsTransport(initial: BotAutomationRecord[]) {
  let records = [...initial];

  const call = vi.fn(
    async (command: string, args: Record<string, unknown> = {}) => {
      switch (command) {
        case 'bot_v2.automations_list':
          return records;
        case 'bot_v2.automation_update': {
          const id = String(args.automationId);
          const existing = records.find((r) => r.id === id);
          const updated: BotAutomationRecord = {
            id,
            botId: String(args.botId),
            kind: existing?.kind ?? id,
            name: existing?.name ?? id,
            enabled:
              typeof args.enabled === 'boolean'
                ? args.enabled
                : (existing?.enabled ?? false),
            schedule:
              args.schedule !== undefined
                ? (args.schedule as string | null)
                : (existing?.schedule ?? null),
            modelId:
              args.modelId !== undefined
                ? (args.modelId as string | null)
                : (existing?.modelId ?? null),
            consecutiveFailures: existing?.consecutiveFailures ?? 0,
            configJson: existing?.configJson ?? {},
            lastRunAt: existing?.lastRunAt ?? null,
            nextRunAt: existing?.nextRunAt ?? null,
          };
          records = [...records.filter((r) => r.id !== id), updated];
          return updated;
        }
        default:
          throw new Error(`Unexpected command: ${command}`);
      }
    }
  );

  const transport: BackendTransport = {
    environment: 'desktop',
    call,
  };

  return { transport, call };
}

function renderTab(transport: BackendTransport, botId = 'bot-ops') {
  const queryClient = new QueryClient({
    defaultOptions: {
      queries: { retry: false },
      mutations: { retry: false },
    },
  });
  return render(
    <BackendTransportProvider transport={transport}>
      <QueryClientProvider client={queryClient}>
        <BotAutomationsTab botId={botId} botName="Ops Bot" />
      </QueryClientProvider>
    </BackendTransportProvider>
  );
}

describe('BotAutomationsTab', () => {
  const seedAutomations: BotAutomationRecord[] = [
    {
      id: BUILTIN_MEMORY_TIDY_UP_ID,
      botId: 'bot-ops',
      kind: BUILTIN_MEMORY_TIDY_UP_ID,
      name: 'Memory Tidy-up',
      enabled: true,
      schedule: '0 3 * * *',
      modelId: 'claude-3-5-haiku',
      consecutiveFailures: 0,
      configJson: { toolFree: true },
      lastRunAt: '2026-11-30T03:00:00Z',
      nextRunAt: '2026-12-01T03:00:00Z',
    },
    {
      id: BUILTIN_LOOK_AROUND_ID,
      botId: 'bot-ops',
      kind: BUILTIN_LOOK_AROUND_ID,
      name: 'Look Around',
      enabled: false,
      schedule: '0 */6 * * *',
      modelId: 'gpt-4o-mini',
      consecutiveFailures: 2,
      configJson: { readOnly: true },
      lastRunAt: '2026-11-29T18:00:00Z',
      nextRunAt: null,
    },
    {
      id: 'pulse-pr-triage',
      botId: 'bot-ops',
      kind: 'pulse_rule',
      name: 'PR Failure Triage',
      enabled: true,
      schedule: null,
      modelId: null,
      consecutiveFailures: 0,
      configJson: {},
      lastRunAt: '2026-11-30T05:15:00Z',
      nextRunAt: null,
    },
  ];

  it('toggles builtin memory-tidy-up & look-around automations and saves cron/model settings', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const { transport, call } = createAutomationsTransport(seedAutomations);

    renderTab(transport);

    expect(await screen.findByText('Memory Tidy')).toBeInTheDocument();
    expect(screen.getByText('Look Around')).toBeInTheDocument();
    expect(screen.getByText('Read-only')).toBeInTheDocument();
    expect(
      screen.getByTestId(`${BUILTIN_LOOK_AROUND_ID}-failures`)
    ).toHaveTextContent('2 / 3 consecutive failures before auto-pause');
    expect(screen.getByText('PR Failure Triage')).toBeInTheDocument();

    const tidySwitch = screen.getByRole('switch', {
      name: /toggle memory tidy/i,
    });
    const lookAroundSwitch = screen.getByRole('switch', {
      name: /toggle look around/i,
    });

    expect(tidySwitch).toHaveAttribute('data-state', 'checked');
    expect(lookAroundSwitch).toHaveAttribute('data-state', 'unchecked');

    await user.click(tidySwitch);
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.automation_update',
        expect.objectContaining({
          botId: 'bot-ops',
          automationId: BUILTIN_MEMORY_TIDY_UP_ID,
          enabled: false,
        })
      );
    });

    await user.click(lookAroundSwitch);
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.automation_update',
        expect.objectContaining({
          botId: 'bot-ops',
          automationId: BUILTIN_LOOK_AROUND_ID,
          enabled: true,
        })
      );
    });

    const cronInputs = screen.getAllByLabelText(/cron schedule/i);
    const modelSelects = screen.getAllByLabelText(/lightweight model/i);

    await user.clear(cronInputs[0]);
    await user.type(cronInputs[0], '0 2 * * *');
    await user.selectOptions(modelSelects[0], 'gemini-2.5-flash');

    const saveButtons = screen.getAllByRole('button', {
      name: /save schedule & model/i,
    });
    await user.click(saveButtons[0]);

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.automation_update',
        expect.objectContaining({
          botId: 'bot-ops',
          automationId: BUILTIN_MEMORY_TIDY_UP_ID,
          schedule: '0 2 * * *',
          modelId: 'gemini-2.5-flash',
        })
      );
    });
  });

  it('displays auto-paused warning when look-around hits 3 consecutive failures', async () => {
    await i18n.changeLanguage('en');
    const { transport } = createAutomationsTransport([
      {
        ...seedAutomations[1],
        consecutiveFailures: 3,
      },
    ]);

    renderTab(transport);

    expect(
      await screen.findByTestId(`${BUILTIN_LOOK_AROUND_ID}-failures`)
    ).toHaveTextContent('Auto-paused after 3 consecutive failures');
  });

  it('mounts V1 Pulse BotAutomationsPanel and opens rule composer when initialCreateKind is passed', async () => {
    await i18n.changeLanguage('en');
    const { transport } = createAutomationsTransport(seedAutomations);
    const queryClient = new QueryClient({
      defaultOptions: {
        queries: { retry: false },
        mutations: { retry: false },
      },
    });

    render(
      <BackendTransportProvider transport={transport}>
        <QueryClientProvider client={queryClient}>
          <BotAutomationsTab
            botId="bot-ops"
            botName="Ops Bot"
            initialCreateKind="schedule"
            createNonce={1}
          />
        </QueryClientProvider>
      </BackendTransportProvider>
    );

    expect(
      await screen.findByTestId('bot-pulse-automations-section')
    ).toBeInTheDocument();
  });
});
