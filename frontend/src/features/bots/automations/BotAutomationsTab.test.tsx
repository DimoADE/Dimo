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
import { pulseApi, type PulseDeckSnapshot } from '@/lib/api/pulse';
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
    await user.click(
      within(eventEditor).getByRole('combobox', { name: /event source/i })
    );
    await user.click(await screen.findByRole('option', { name: /feishu/i }));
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

  it('deduplicates Pulse rules backing built-in automations while keeping genuine custom Pulse rules', async () => {
    await i18n.changeLanguage('en');
    const snapshot: PulseDeckSnapshot = {
      engineActive: true,
      activeTicketCount: 0,
      pendingUserInteractionCount: 0,
      sources: [],
      rules: [
        {
          id: `${BUILTIN_MEMORY_TIDY_UP_ID}:bot-ops`,
          revision: 1,
          enabled: true,
          draftOnly: false,
          mandateOrigin: 'explicit_human',
          observedCount: 5,
          matchedCount: 5,
          createdAt: '2026-11-01T00:00:00Z',
          updatedAt: '2026-12-01T03:00:00Z',
          spec: {
            name: 'Memory Tidy-Up (bot-ops)',
            evalMode: 'auto',
            orchestrator: 'direct_reflex',
            filter: {
              sourceKinds: ['time_cron'],
              sourceInstanceIds: [],
              eventTypes: ['time.cron.tick'],
              allowedActors: [],
              conditions: [],
            },
            temporal: {
              kind: 'cron',
              expression: '0 3 * * *',
              timezone: 'UTC',
              catchUpOnce: true,
            },
            debounceMs: 0,
            claimExclusive: false,
            targets: [
              {
                kind: 'bot',
                memberId: 'bot-ops',
                conversationScope: 'fixed_primary',
                mailboxPolicy: 'coalesce_batch',
                subscribeThread: false,
                promptTemplate: '{}',
              },
            ],
            taskMeta: {
              boundRuleTemplateId: BUILTIN_MEMORY_TIDY_UP_ID,
              lastRunAt: '2026-12-01T03:00:00Z',
            },
          },
        },
        {
          id: `${BUILTIN_LOOK_AROUND_ID}:bot-ops`,
          revision: 1,
          enabled: false,
          draftOnly: false,
          mandateOrigin: 'explicit_human',
          observedCount: 0,
          matchedCount: 0,
          createdAt: '2026-11-01T00:00:00Z',
          updatedAt: '2026-11-01T00:00:00Z',
          spec: {
            name: 'Look Around (bot-ops)',
            evalMode: 'off',
            orchestrator: 'direct_reflex',
            filter: {
              sourceKinds: ['time_cron'],
              sourceInstanceIds: [],
              eventTypes: ['time.cron.tick'],
              allowedActors: [],
              conditions: [],
            },
            temporal: {
              kind: 'cron',
              expression: '0 */6 * * *',
              timezone: 'UTC',
              catchUpOnce: false,
            },
            debounceMs: 0,
            claimExclusive: false,
            targets: [
              {
                kind: 'bot',
                memberId: 'bot-ops',
                conversationScope: 'fixed_primary',
                mailboxPolicy: 'coalesce_batch',
                subscribeThread: false,
                promptTemplate: '{}',
              },
            ],
            taskMeta: {
              boundRuleTemplateId: BUILTIN_LOOK_AROUND_ID,
            },
          },
        },
        {
          id: 'builtin:usage-limit-resume:bot-ops:worker-1',
          revision: 1,
          enabled: true,
          draftOnly: false,
          mandateOrigin: 'explicit_human',
          observedCount: 0,
          matchedCount: 0,
          createdAt: '2026-12-01T00:00:00Z',
          updatedAt: '2026-12-01T00:00:00Z',
          spec: {
            name: 'Usage Limit Resume (bot-ops)',
            evalMode: 'auto',
            orchestrator: 'direct_reflex',
            filter: {
              sourceKinds: [],
              sourceInstanceIds: [],
              eventTypes: ['bot.worker.usage_limit_reset'],
              allowedActors: [],
              conditions: [],
            },
            temporal: null,
            debounceMs: 0,
            claimExclusive: false,
            targets: [
              {
                kind: 'bot',
                memberId: 'bot-ops',
                conversationScope: 'fixed_primary',
                mailboxPolicy: 'coalesce_batch',
                subscribeThread: false,
                promptTemplate: '{}',
              },
            ],
            taskMeta: {
              boundRuleTemplateId: 'builtin:usage-limit-resume',
            },
          },
        },
        {
          id: 'custom-daily-digest',
          revision: 1,
          enabled: true,
          draftOnly: false,
          mandateOrigin: 'explicit_human',
          observedCount: 2,
          matchedCount: 2,
          createdAt: '2026-11-20T00:00:00Z',
          updatedAt: '2026-12-01T01:00:00Z',
          spec: {
            name: 'Daily Digest',
            evalMode: 'auto',
            orchestrator: 'direct_reflex',
            filter: {
              sourceKinds: ['time_cron'],
              sourceInstanceIds: [],
              eventTypes: ['time.cron.tick'],
              allowedActors: [],
              conditions: [],
            },
            temporal: {
              kind: 'cron',
              expression: '0 9 * * *',
              timezone: 'UTC',
              catchUpOnce: true,
            },
            debounceMs: 0,
            claimExclusive: false,
            targets: [
              {
                kind: 'bot',
                memberId: 'bot-ops',
                conversationScope: 'fixed_primary',
                mailboxPolicy: 'coalesce_batch',
                subscribeThread: false,
                promptTemplate: 'Summarize daily updates',
              },
            ],
          },
        },
      ],
      observedCandidates: [],
      subscriptions: [],
      pendingInteractions: [],
    };
    const spy = vi.spyOn(pulseApi, 'deckSnapshot').mockResolvedValue(snapshot);

    try {
      const { transport } = createAutomationsTransport([
        {
          ...seedAutomations[0],
          configJson: { toolFree: true },
          lastRunAt: null,
        },
        seedAutomations[1],
      ]);

      renderTab(transport);

      expect(await screen.findByText('Daily Digest')).toBeInTheDocument();
      expect(screen.getByText('Memory Tidy')).toBeInTheDocument();
      expect(screen.getByText('Look Around')).toBeInTheDocument();

      // Backing Pulse rules for built-ins and internal timers must NOT duplicate
      expect(screen.queryByText('Memory Tidy-Up (bot-ops)')).toBeNull();
      expect(screen.queryByText('Look Around (bot-ops)')).toBeNull();
      expect(screen.queryByText('Usage Limit Resume (bot-ops)')).toBeNull();

      // Backing Pulse telemetry enriches the built-in row
      expect(
        within(
          screen.getByTestId(`automation-task-row-${BUILTIN_MEMORY_TIDY_UP_ID}`)
        ).getByText('5 runs')
      ).toBeInTheDocument();
      // Built-in descriptions are displayed concisely
      expect(
        within(
          screen.getByTestId(`automation-task-row-${BUILTIN_MEMORY_TIDY_UP_ID}`)
        ).getByText(/nightly consolidation/i)
      ).toBeInTheDocument();
      expect(
        within(
          screen.getByTestId(`automation-task-row-${BUILTIN_LOOK_AROUND_ID}`)
        ).getByText(/read-only periodic/i)
      ).toBeInTheDocument();
    } finally {
      spy.mockRestore();
    }
  });

  it('captures instruction prompt and event topic when quick-creating an event automation', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const { transport } = createAutomationsTransport(seedAutomations);
    const snapshot: PulseDeckSnapshot = {
      engineActive: true,
      activeTicketCount: 0,
      pendingUserInteractionCount: 0,
      sources: [],
      rules: [],
      observedCandidates: [],
      subscriptions: [],
      pendingInteractions: [],
    };
    const deckSpy = vi
      .spyOn(pulseApi, 'deckSnapshot')
      .mockResolvedValue(snapshot);
    const saveSpy = vi
      .spyOn(pulseApi, 'saveRule')
      .mockImplementation(async (input) => ({
        id: 'rule-created-1',
        revision: 1,
        enabled: true,
        draftOnly: false,
        mandateOrigin: 'explicit_human',
        observedCount: 0,
        matchedCount: 0,
        createdAt: '2026-12-01T00:00:00Z',
        updatedAt: '2026-12-01T00:00:00Z',
        spec: input.spec,
      }));

    try {
      renderTab(transport);
      await screen.findByText('Memory Tidy');

      await user.click(screen.getByTestId('automation-create-event-btn'));
      const form = screen.getByTestId('automation-quick-create-form');
      await user.type(
        within(form).getByLabelText(/task title/i),
        'Review urgent PRs'
      );
      await user.type(
        within(form).getByLabelText(/instructions/i),
        'Summarize risk areas and tag reviewers.'
      );
      const topicInput = within(form).getByLabelText(/event topic/i);
      await user.clear(topicInput);
      await user.type(topicInput, 'github.pull_request.synchronize');

      await user.click(within(form).getByRole('button', { name: /^save$/i }));

      await waitFor(() => {
        expect(saveSpy).toHaveBeenCalledWith(
          expect.objectContaining({
            spec: expect.objectContaining({
              name: 'Review urgent PRs',
              description: 'Summarize risk areas and tag reviewers.',
              filter: expect.objectContaining({
                sourceKinds: ['github'],
                eventTypes: ['github.pull_request.synchronize'],
              }),
              targets: expect.arrayContaining([
                expect.objectContaining({
                  kind: 'bot',
                  promptTemplate: expect.stringContaining(
                    'Summarize risk areas and tag reviewers.'
                  ),
                }),
              ]),
            }),
          })
        );
      });
    } finally {
      deckSpy.mockRestore();
      saveSpy.mockRestore();
    }
  });

  it('preserves interval trigger type when editing an existing interval Pulse rule', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const { transport } = createAutomationsTransport(seedAutomations);
    const intervalRule = {
      id: 'custom-interval-check',
      revision: 1,
      enabled: true,
      draftOnly: false,
      mandateOrigin: 'explicit_human' as const,
      observedCount: 3,
      matchedCount: 3,
      createdAt: '2026-11-20T00:00:00Z',
      updatedAt: '2026-12-01T01:00:00Z',
      spec: {
        name: 'Queue Poll',
        description: 'Checks pending queue every 15 minutes',
        evalMode: 'auto' as const,
        orchestrator: 'direct_reflex' as const,
        filter: {
          sourceKinds: ['time_interval' as const],
          sourceInstanceIds: [],
          eventTypes: ['pulse.interval.tick'],
          allowedActors: [],
          conditions: [],
        },
        temporal: {
          kind: 'interval' as const,
          everySeconds: 900,
          skipIfBusy: true,
        },
        debounceMs: 0,
        claimExclusive: false,
        targets: [
          {
            kind: 'bot' as const,
            memberId: 'bot-ops',
            conversationScope: 'fixed_primary' as const,
            mailboxPolicy: 'coalesce_batch' as const,
            subscribeThread: false,
            promptTemplate: 'Poll pending items',
          },
        ],
      },
    };
    const deckSpy = vi.spyOn(pulseApi, 'deckSnapshot').mockResolvedValue({
      engineActive: true,
      activeTicketCount: 0,
      pendingUserInteractionCount: 0,
      sources: [],
      rules: [intervalRule],
      observedCandidates: [],
      subscriptions: [],
      pendingInteractions: [],
    });
    const saveSpy = vi
      .spyOn(pulseApi, 'saveRule')
      .mockImplementation(async (input) => ({
        ...intervalRule,
        spec: input.spec,
      }));

    try {
      renderTab(transport);
      expect(await screen.findByText('Queue Poll')).toBeInTheDocument();
      expect(screen.getByText('Every 15 min')).toBeInTheDocument();

      await user.click(
        screen.getByTestId('automation-edit-trigger-custom-interval-check')
      );
      const editor = screen.getByTestId(
        'automation-trigger-editor-custom-interval-check'
      );
      expect(
        within(editor).getByRole('combobox', { name: /frequency/i })
      ).toHaveAttribute('data-value', 'every_minutes');
      await user.click(
        within(editor).getByRole('combobox', { name: /interval/i })
      );
      await user.click(await screen.findByRole('option', { name: /30/ }));
      await user.click(within(editor).getByRole('button', { name: /^save$/i }));

      await waitFor(() => {
        expect(saveSpy).toHaveBeenCalledWith(
          expect.objectContaining({
            id: 'custom-interval-check',
            spec: expect.objectContaining({
              temporal: {
                kind: 'interval',
                everySeconds: 1800,
                skipIfBusy: true,
              },
              filter: expect.objectContaining({
                sourceKinds: ['time_interval'],
                eventTypes: ['pulse.interval.tick'],
              }),
            }),
          })
        );
      });
    } finally {
      deckSpy.mockRestore();
      saveSpy.mockRestore();
    }
  });
});
