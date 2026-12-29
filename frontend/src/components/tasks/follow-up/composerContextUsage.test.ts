import { describe, expect, it } from 'vitest';
import type { SessionStats, TurnUsage } from 'shared/types';
import type { ConversationTimelineTurn } from '@/features/conversation/conversationStore';
import {
  deriveComposerContextUsageSummary,
  formatContextTokenCount,
} from './composerContextUsage';

function turnRow(
  id: string,
  role: 'user' | 'assistant',
  text: string,
  usage?: TurnUsage
): ConversationTimelineTurn {
  return {
    key: id,
    phase: 'settled',
    revision: 1n,
    turn: {
      id,
      role,
      blocks: [{ type: 'text', text }],
      timestamp: '2026-11-30T00:00:00.000Z',
      ...(usage ? { usage } : {}),
    },
  };
}

function makeUsage(partial: Partial<TurnUsage> = {}): TurnUsage {
  return {
    input_tokens: 0n,
    output_tokens: 0n,
    cache_creation_input_tokens: 0n,
    cache_read_input_tokens: 0n,
    context_window_max: null,
    ...partial,
  };
}

describe('formatContextTokenCount', () => {
  it('formats token counts cleanly matching Orca rules', () => {
    expect(formatContextTokenCount(0)).toBe('0');
    expect(formatContextTokenCount(-10)).toBe('0');
    expect(formatContextTokenCount(999)).toBe('999');
    expect(formatContextTokenCount(1_000)).toBe('1k');
    expect(formatContextTokenCount(18_600)).toBe('18.6k');
    expect(formatContextTokenCount(200_000)).toBe('200k');
    expect(formatContextTokenCount(447_400)).toBe('447.4k');
    expect(formatContextTokenCount(999_950)).toBe('1M');
    expect(formatContextTokenCount(1_000_000)).toBe('1M');
    expect(formatContextTokenCount(1_250_000)).toBe('1.3M');
  });
});

describe('deriveComposerContextUsageSummary', () => {
  it('sorts counted and deferred breakdown rows largest-first and keeps 0% small-token categories', () => {
    const timeline: ConversationTimelineTurn[] = [
      turnRow('t1:u', 'user', 'inspect'),
      turnRow(
        't1:a',
        'assistant',
        'done',
        makeUsage({
          context_used: 447_400n,
          context_window_max: 1_000_000n,
          context_estimated: false,
          context_categories: [
            { name: 'System prompt', tokens: 9_000n, deferred: false },
            { name: 'Free space', tokens: 520_000n, deferred: false },
            { name: 'Messages', tokens: 425_000n, deferred: false },
            { name: 'Memory files', tokens: 0n, deferred: false },
            {
              name: 'System tools (deferred)',
              tokens: 15_500n,
              deferred: true,
            },
            { name: 'MCP tools (deferred)', tokens: 32_200n, deferred: true },
            { name: 'Unused deferred', tokens: 0n, deferred: true },
          ],
        })
      ),
    ];

    const summary = deriveComposerContextUsageSummary(timeline);
    expect(summary).toEqual({
      usedTokens: 447_400,
      windowTokens: 1_000_000,
      percentage: 45,
      filledPercentage: 44.74,
      critical: false,
      estimated: false,
      countedRows: [
        {
          name: 'Free space',
          tokens: 520_000,
          percentage: 52,
          deferred: false,
        },
        {
          name: 'Messages',
          tokens: 425_000,
          percentage: 42.5,
          deferred: false,
        },
        {
          name: 'System prompt',
          tokens: 9_000,
          percentage: 0.9,
          deferred: false,
        },
        { name: 'Memory files', tokens: 0, percentage: 0, deferred: false },
      ],
      deferredRows: [
        {
          name: 'MCP tools (deferred)',
          tokens: 32_200,
          percentage: 3.2,
          deferred: true,
        },
        {
          name: 'System tools (deferred)',
          tokens: 15_500,
          percentage: 1.6,
          deferred: true,
        },
      ],
    });
  });

  it('derives estimated occupancy from input + cache tokens (excluding output) when context_used is absent', () => {
    const timeline: ConversationTimelineTurn[] = [
      turnRow(
        't1:a',
        'assistant',
        'reply',
        makeUsage({
          input_tokens: 10_000n,
          output_tokens: 5_000n,
          cache_creation_input_tokens: 20_000n,
          cache_read_input_tokens: 150_000n,
          context_window_max: 200_000n,
        })
      ),
    ];

    const summary = deriveComposerContextUsageSummary(timeline);
    expect(summary).toMatchObject({
      usedTokens: 180_000,
      windowTokens: 200_000,
      percentage: 90,
      filledPercentage: 90,
      critical: true,
      estimated: true,
      countedRows: [],
      deferredRows: [],
    });
  });

  it('hides stale pre-compaction context when a /compact turn has not emitted fresh usage yet', () => {
    const timeline: ConversationTimelineTurn[] = [
      turnRow(
        't1:a',
        'assistant',
        'earlier',
        makeUsage({
          context_used: 150_000n,
          context_window_max: 200_000n,
          context_estimated: false,
        })
      ),
      turnRow('t2:u', 'user', '/compact'),
      turnRow('t2:a', 'assistant', 'Compacted'),
    ];
    const stats: SessionStats = {
      total_usage: null,
      total_tokens: 151_000n,
      total_duration_ms: 1_000n,
      context_window_used_tokens: 150_000n,
      context_window_max_tokens: 200_000n,
      context_window_usage_percent: 75,
    };

    expect(deriveComposerContextUsageSummary(timeline, stats)).toBeNull();
  });

  it('hides stale pre-compaction context while /compact is in flight before an assistant turn exists', () => {
    const timeline: ConversationTimelineTurn[] = [
      turnRow(
        't1:a',
        'assistant',
        'earlier',
        makeUsage({
          context_used: 150_000n,
          context_window_max: 200_000n,
          context_estimated: false,
        })
      ),
      turnRow('t2:u', 'user', '/compact'),
    ];
    const stats: SessionStats = {
      total_usage: null,
      total_tokens: 151_000n,
      total_duration_ms: 1_000n,
      context_window_used_tokens: 150_000n,
      context_window_max_tokens: 200_000n,
      context_window_usage_percent: 75,
    };

    expect(deriveComposerContextUsageSummary(timeline, stats)).toBeNull();
  });

  it('shows fresh usage reported by or after a /compact turn', () => {
    const timeline: ConversationTimelineTurn[] = [
      turnRow(
        't1:a',
        'assistant',
        'earlier',
        makeUsage({
          context_used: 150_000n,
          context_window_max: 200_000n,
          context_estimated: false,
        })
      ),
      turnRow('t2:u', 'user', '/compact'),
      turnRow(
        't2:a',
        'assistant',
        'Compacted',
        makeUsage({
          context_used: 18_600n,
          context_window_max: 200_000n,
          context_estimated: false,
        })
      ),
    ];

    expect(deriveComposerContextUsageSummary(timeline)).toMatchObject({
      usedTokens: 18_600,
      windowTokens: 200_000,
      percentage: 9,
      estimated: false,
    });
  });

  it('falls back to sessionStats when recent timeline window has no usage samples', () => {
    const stats: SessionStats = {
      total_usage: null,
      total_tokens: 52_000n,
      total_duration_ms: 500n,
      context_window_used_tokens: 64_000n,
      context_window_max_tokens: 256_000n,
      context_window_usage_percent: 25,
    };

    expect(deriveComposerContextUsageSummary([], stats)).toMatchObject({
      usedTokens: 64_000,
      windowTokens: 256_000,
      percentage: 25,
      estimated: false,
    });
  });
});
