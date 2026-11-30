import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type {
  BotMemorySnapshot,
  MemoryReaddGuardEntry,
  MemoryTidyRunRecord,
} from 'shared/types';
import { describe, expect, it, vi } from 'vitest';

import i18n from '@/i18n';
import {
  type BackendTransport,
  BackendTransportProvider,
} from '@/lib/transport';

import { BotMemoryTab } from './BotMemoryTab';
import { formatIsoTimestamp } from './memoryMetrics';

const SAMPLE_SNAPSHOT: BotMemorySnapshot = {
  botId: 'bot-1',
  soulMarkdown: '# Release Bot\n\n## Never\n- Never merge red builds.',
  memoryMarkdown: [
    '# Memory',
    '- Always run clippy with -D warnings before PRs.',
    '- Never rewrite git history on shared branches.',
    '- [2026-11-18] CI uses Rust 1.84 on Windows runners.',
    '- [2026-11-24] Release cut happens every Thursday at 14:00 UTC.',
    '- [2026-11-29] Connector relay binds to loopback 127.0.0.1 only.',
  ].join('\n'),
  memorySha256: 'abc1234567890def',
  memoryLineCount: 86,
  topicFiles: [
    {
      relativePath: 'memory/topics/release-checklist.md',
      isDir: false,
      sizeBytes: 420,
      modifiedAt: '2026-11-28T10:00:00Z',
      sha256: 'top1111',
    },
    {
      relativePath: 'memory/topics/ci-runners.md',
      isDir: false,
      sizeBytes: 280,
      modifiedAt: '2026-11-29T12:00:00Z',
      sha256: 'top2222',
    },
  ],
  journalFiles: [
    {
      relativePath: 'memory/journal/2026-11.md',
      isDir: false,
      sizeBytes: 980,
      modifiedAt: '2026-11-30T01:00:00Z',
      sha256: 'jrn1111',
    },
  ],
};

const INITIAL_TIDY_HISTORY: MemoryTidyRunRecord[] = [
  {
    id: 'run-committed-1',
    botId: 'bot-1',
    status: 'committed',
    preHash: 'pre1111aaaa',
    postHash: 'post2222bbbb',
    lossRatio: 0.125,
    diffSummary: {
      addedCount: 2,
      updatedCount: 3,
      archivedCount: 4,
      blockedByReaddGuardCount: 1,
      salvagedDecisionsCount: 1,
      lineCountBefore: 98,
      lineCountAfter: 86,
      notes: ['Archived outdated November sprint notes to memory/archive.md.'],
    },
    undoSnapshotPath: 'memory/undo/run-committed-1.json',
    errorMessage: null,
    createdAt: '2026-11-29T03:00:00Z',
    finishedAt: '2026-11-29T03:00:08Z',
  },
  {
    id: 'run-rejected-2',
    botId: 'bot-1',
    status: 'rejected',
    preHash: 'pre0000aaaa',
    postHash: null,
    lossRatio: 0.34,
    diffSummary: null,
    undoSnapshotPath: null,
    errorMessage: 'Loss ratio 34.0% exceeded 25.0% guard cap.',
    createdAt: '2026-11-28T03:00:00Z',
    finishedAt: '2026-11-28T03:00:05Z',
  },
];

const SAMPLE_READD_GUARD: MemoryReaddGuardEntry[] = [
  {
    fingerprint: 'fp9a8b7c6d5e4f3a2b1c',
    excerpt: 'Use legacy workspace chatroom memory endpoint',
    reason: 'Superseded by Bot Home file-first memory',
    archivedAt: '2026-11-25T03:00:00Z',
    expiresAt: '2026-12-09T03:00:00Z',
  },
  {
    fingerprint: 'fp112233445566778899',
    excerpt: 'Disable clippy warnings on experimental crates',
    reason: 'Deleted by owner during review',
    archivedAt: '2026-11-27T14:30:00Z',
    expiresAt: '2026-12-11T14:30:00Z',
  },
];

function createMemoryMockTransport() {
  let history: MemoryTidyRunRecord[] = [...INITIAL_TIDY_HISTORY];

  const callSpy = vi.fn(
    async (command: string, args?: Record<string, unknown>) => {
      switch (command) {
        case 'bot_v2.memory_get':
          return SAMPLE_SNAPSHOT;
        case 'bot_v2.memory_tidy_history':
          return history;
        case 'bot_v2.memory_readd_guard_list':
          return SAMPLE_READD_GUARD;
        case 'bot_v2.memory_tidy_run': {
          const dryRun = Boolean(args?.dryRun);
          const record: MemoryTidyRunRecord = {
            id: dryRun ? 'run-dry-preview' : 'run-live-3',
            botId: String(args?.botId ?? 'bot-1'),
            status: 'committed',
            preHash: 'abc1234567890def',
            postHash: dryRun ? null : 'newpost9999',
            lossRatio: 0.08,
            diffSummary: {
              addedCount: 1,
              updatedCount: 2,
              archivedCount: 3,
              blockedByReaddGuardCount: 0,
              salvagedDecisionsCount: 2,
              lineCountBefore: 86,
              lineCountAfter: 74,
              notes: [
                dryRun
                  ? 'Dry-run: would compact 3 stale facts.'
                  : 'Compacted 3 stale facts into memory/archive.md.',
              ],
            },
            undoSnapshotPath: dryRun ? null : 'memory/undo/run-live-3.json',
            errorMessage: null,
            createdAt: '2026-11-30T08:15:00Z',
            finishedAt: '2026-11-30T08:15:04Z',
          };
          if (!dryRun) {
            history = [record, ...history];
          }
          return record;
        }
        case 'bot_v2.memory_tidy_undo': {
          const runId = String(args?.runId ?? '');
          history = history.map((run) =>
            run.id === runId ? { ...run, status: 'undone' } : run
          );
          const updated = history.find((run) => run.id === runId);
          return updated ?? history[0];
        }
        default:
          throw new Error(`Unexpected command: ${command}`);
      }
    }
  );

  const transport: BackendTransport = {
    environment: 'desktop',
    call: callSpy,
  };

  return { transport, callSpy };
}

function renderWithProviders(
  ui: React.ReactElement,
  transport: BackendTransport
) {
  const queryClient = new QueryClient({
    defaultOptions: {
      queries: { retry: false },
      mutations: { retry: false },
    },
  });

  return render(
    <QueryClientProvider client={queryClient}>
      <BackendTransportProvider transport={transport}>
        {ui}
      </BackendTransportProvider>
    </QueryClientProvider>
  );
}

describe('BotMemoryTab', () => {
  it('renders L1 pinned rules vs dated facts, 80/120 line cap gauge, edit jump, and L2 topic files', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const onOpenHomeFile = vi.fn();
    const { transport } = createMemoryMockTransport();

    renderWithProviders(
      <BotMemoryTab botId="bot-1" onOpenHomeFile={onOpenHomeFile} />,
      transport
    );

    expect(await screen.findByTestId('pinned-rules-count')).toHaveTextContent(
      '2'
    );
    expect(screen.getByTestId('dated-facts-count')).toHaveTextContent('3');

    const gauge = screen.getByTestId('memory-line-cap-gauge');
    expect(gauge).toHaveTextContent('86 / 80 recommended · 120 max lines');
    expect(gauge).toHaveTextContent('Near limit');

    await user.click(screen.getByRole('button', { name: /edit memory\.md/i }));
    expect(onOpenHomeFile).toHaveBeenCalledWith('MEMORY.md');

    await user.click(
      screen.getByRole('button', { name: /release-checklist\.md/i })
    );
    expect(onOpenHomeFile).toHaveBeenCalledWith(
      'memory/topics/release-checklist.md'
    );
  });

  it('triggers dry-run preview and live memory tidy runs', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const { transport, callSpy } = createMemoryMockTransport();

    renderWithProviders(<BotMemoryTab botId="bot-1" />, transport);

    await screen.findByTestId('pinned-rules-count');

    await user.click(screen.getByRole('button', { name: /preview tidy/i }));

    await waitFor(() => {
      expect(callSpy).toHaveBeenCalledWith('bot_v2.memory_tidy_run', {
        botId: 'bot-1',
        dryRun: true,
      });
    });

    const previewCard = await screen.findByTestId('dry-run-preview-card');
    expect(previewCard).toHaveTextContent('Estimated loss 8.0%');
    expect(previewCard).toHaveTextContent(
      'Dry-run: would compact 3 stale facts.'
    );

    await user.click(screen.getByRole('button', { name: /tidy memory/i }));

    await waitFor(() => {
      expect(callSpy).toHaveBeenCalledWith('bot_v2.memory_tidy_run', {
        botId: 'bot-1',
        dryRun: false,
      });
    });

    expect(
      await screen.findByTestId('tidy-run-run-live-3')
    ).toBeInTheDocument();
  });

  it('renders tidy diff summary, lossRatio labels, and executes one-click Undo', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const { transport, callSpy } = createMemoryMockTransport();

    renderWithProviders(<BotMemoryTab botId="bot-1" />, transport);

    const committedRun = await screen.findByTestId('tidy-run-run-committed-1');
    expect(within(committedRun).getByText('Applied')).toBeInTheDocument();
    expect(
      within(committedRun).getByTestId('loss-ratio-run-committed-1')
    ).toHaveTextContent('Loss 12.5%');

    const diffCard = within(committedRun).getByTestId('memory-tidy-diff-card');
    expect(diffCard).toHaveTextContent('Added 2');
    expect(diffCard).toHaveTextContent('Merged 3');
    expect(diffCard).toHaveTextContent('Archived 4');
    expect(diffCard).toHaveTextContent('Preserved 1');
    expect(diffCard).toHaveTextContent('Blocked 1');
    expect(diffCard).toHaveTextContent('(-12 lines)');

    const rejectedRun = screen.getByTestId('tidy-run-run-rejected-2');
    expect(within(rejectedRun).getByText('Rejected')).toBeInTheDocument();
    expect(
      within(rejectedRun).getByTestId('loss-ratio-run-rejected-2')
    ).toHaveTextContent('Loss 34.0%');
    expect(
      within(rejectedRun).queryByRole('button', { name: /^undo$/i })
    ).not.toBeInTheDocument();

    await user.click(
      within(committedRun).getByRole('button', { name: /^undo$/i })
    );

    await waitFor(() => {
      expect(callSpy).toHaveBeenCalledWith('bot_v2.memory_tidy_undo', {
        botId: 'bot-1',
        runId: 'run-committed-1',
      });
    });

    await waitFor(() => {
      expect(within(committedRun).getByText('Undone')).toBeInTheDocument();
    });
  });

  it('renders the Blocked Re-adds table with fingerprints and locale-formatted expiration timestamps', async () => {
    await i18n.changeLanguage('en');
    const { transport } = createMemoryMockTransport();

    renderWithProviders(<BotMemoryTab botId="bot-1" />, transport);

    const guardSection = await screen.findByRole('region', {
      name: 'Blocked Re-adds',
    });

    expect(
      await within(guardSection).findByText(
        'Use legacy workspace chatroom memory endpoint'
      )
    ).toBeInTheDocument();
    expect(
      within(guardSection).getByText('Superseded by Bot Home file-first memory')
    ).toBeInTheDocument();
    expect(within(guardSection).getByText('fp9a8b7c6d5e')).toBeInTheDocument();
    expect(
      within(guardSection).getByText(
        formatIsoTimestamp('2026-12-09T03:00:00Z', 'en')
      )
    ).toBeInTheDocument();
    expect(
      within(guardSection).getByText(
        'Disable clippy warnings on experimental crates'
      )
    ).toBeInTheDocument();
    expect(
      within(guardSection).getByText(
        formatIsoTimestamp('2026-12-11T14:30:00Z', 'en')
      )
    ).toBeInTheDocument();
  });
});
