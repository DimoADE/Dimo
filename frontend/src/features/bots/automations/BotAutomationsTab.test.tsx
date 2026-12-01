import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/react';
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
            configJson:
              args.configJson !== undefined
                ? (args.configJson as BotAutomationRecord['configJson'])
                : (existing?.configJson ?? {}),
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
      configJson: { toolFree: true, runCount: 12 },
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
      configJson: { readOnly: true, runCount: 4 },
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
      configJson: { eventSource: 'github', runCount: 7 },
      lastRunAt: '2026-11-30T05:15:00Z',
      nextRunAt: null,
    },
  ];

  it('renders a clean unified list with human-readable schedules, run summaries, and no model selector', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const { transport, call } = createAutomationsTransport(seedAutomations);

    renderTab(transport);

    expect(await screen.findByText('Memory Tidy')).toBeInTheDocument();
    expect(screen.getByText('Look Around')).toBeInTheDocument();
    expect(screen.getByText('PR Failure Triage')).toBeInTheDocument();

    // Human-readable schedule & event labels (no raw cron jargon)
    expect(screen.getByText('Daily 3:00 AM')).toBeInTheDocument();
    expect(screen.getByText('Every 6 hours')).toBeInTheDocument();
    expect(screen.getByText('GitHub')).toBeInTheDocument();

    // Run summaries
    expect(screen.getByText('12 runs')).toBeInTheDocument();
    expect(screen.getByText('4 runs')).toBeInTheDocument();
    expect(screen.getByText('7 runs')).toBeInTheDocument();
    expect(
      screen.getByTestId(`${BUILTIN_LOOK_AROUND_ID}-failures`)
    ).toHaveTextContent('2 failures');

    // No model selection, no Custom Rules & Workflows section, no heavy Pulse editor
    expect(screen.queryByLabelText(/lightweight model/i)).toBeNull();
    expect(screen.queryByText(/custom rules & workflows/i)).toBeNull();
    expect(screen.queryByTestId('bot-pulse-automations-section')).toBeNull();

    // Toggle switches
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

    // Inline schedule editing (human-friendly time picker -> saves cron)
    await user.click(
      screen.getByTestId(`automation-edit-trigger-${BUILTIN_MEMORY_TIDY_UP_ID}`)
    );
    const scheduleEditor = screen.getByTestId(
      `automation-trigger-editor-${BUILTIN_MEMORY_TIDY_UP_ID}`
    );
    const timeInput = within(scheduleEditor).getByLabelText(/^time$/i);
    fireEvent.change(timeInput, { target: { value: '09:00' } });
    await user.click(
      within(scheduleEditor).getByRole('button', { name: /^save$/i })
    );

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.automation_update',
        expect.objectContaining({
          botId: 'bot-ops',
          automationId: BUILTIN_MEMORY_TIDY_UP_ID,
          schedule: '0 9 * * *',
        })
      );
    });

    // Inline event source editing
    await user.click(
      screen.getByTestId('automation-edit-trigger-pulse-pr-triage')
    );
    const eventEditor = screen.getByTestId(
      'automation-trigger-editor-pulse-pr-triage'
    );
    await user.selectOptions(
      within(eventEditor).getByLabelText(/event source/i),
      'feishu'
    );
    await user.click(
      within(eventEditor).getByRole('button', { name: /^save$/i })
    );

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.automation_update',
        expect.objectContaining({
          botId: 'bot-ops',
          automationId: 'pulse-pr-triage',
          configJson: expect.objectContaining({ eventSource: 'feishu' }),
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

  it('opens the lightweight quick-create form when initialCreateKind is passed', async () => {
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

    const form = await screen.findByTestId('automation-quick-create-form');
    expect(within(form).getByText('New scheduled task')).toBeInTheDocument();
    expect(within(form).getByLabelText(/task title/i)).toBeInTheDocument();
    expect(within(form).getByLabelText(/frequency/i)).toBeInTheDocument();
  });
});
