import { describe, expect, it } from 'vitest';
import type { TurnUsage } from 'shared/types';
import {
  mergeReportedTurnUsage,
  reportedProtocolSpend,
} from './reportedTurnUsage';

function usage(partial: Partial<TurnUsage> = {}): TurnUsage {
  return {
    input_tokens: 0n,
    output_tokens: 0n,
    cache_creation_input_tokens: 0n,
    cache_read_input_tokens: 0n,
    context_window_max: null,
    ...partial,
  };
}

describe('mergeReportedTurnUsage', () => {
  it('keeps protocol buckets when a later sample is only occupancy', () => {
    const existing = usage({
      input_tokens: 20n,
      output_tokens: 10n,
      cache_read_input_tokens: 70n,
    });
    const incoming = usage({
      context_used: 12_000n,
      context_window_max: 200_000n,
    });

    expect(reportedProtocolSpend(incoming)).toBeNull();
    expect(mergeReportedTurnUsage(existing, incoming)).toMatchObject({
      input_tokens: 20n,
      output_tokens: 10n,
      cache_read_input_tokens: 70n,
      context_used: 12_000n,
      context_window_max: 200_000n,
    });
  });

  it('replaces buckets when the incoming sample has spend', () => {
    const merged = mergeReportedTurnUsage(
      usage({ input_tokens: 1n, context_window_max: 128_000n }),
      usage({ input_tokens: 8n, output_tokens: 2n })
    );
    expect(merged).toMatchObject({
      input_tokens: 8n,
      output_tokens: 2n,
      context_window_max: 128_000n,
    });
  });

  it('merges authoritative context breakdown and preserves it when a trailing spend update has none', () => {
    const estimated = usage({
      input_tokens: 1_000n,
      output_tokens: 500n,
      context_used: 52_000n,
      context_window_max: 1_000_000n,
      context_estimated: true,
    });
    const authoritative = usage({
      context_used: 447_400n,
      context_window_max: 1_000_000n,
      context_estimated: false,
      context_categories: [
        { name: 'Messages', tokens: 425_000n, deferred: false },
      ],
    });
    const merged = mergeReportedTurnUsage(estimated, authoritative);
    expect(merged).toMatchObject({
      input_tokens: 1_000n,
      output_tokens: 500n,
      context_used: 447_400n,
      context_window_max: 1_000_000n,
      context_estimated: false,
      context_categories: [
        { name: 'Messages', tokens: 425_000n, deferred: false },
      ],
    });

    const afterTrailingSpend = mergeReportedTurnUsage(
      merged,
      usage({ input_tokens: 1_200n, output_tokens: 600n })
    );
    expect(afterTrailingSpend).toMatchObject({
      input_tokens: 1_200n,
      output_tokens: 600n,
      context_used: 447_400n,
      context_estimated: false,
      context_categories: [
        { name: 'Messages', tokens: 425_000n, deferred: false },
      ],
    });

    const afterNewOccupancy = mergeReportedTurnUsage(
      afterTrailingSpend,
      usage({
        context_used: 510_000n,
        context_window_max: 1_000_000n,
        context_estimated: false,
      })
    );
    expect(afterNewOccupancy).toMatchObject({
      context_used: 510_000n,
      context_estimated: false,
      context_categories: [],
    });
  });
});
