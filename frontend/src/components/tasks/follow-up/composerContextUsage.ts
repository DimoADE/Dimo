import { useMemo } from 'react';
import type {
  ContextUsageCategory,
  MessageTurn,
  SessionStats,
} from 'shared/types';
import type { ConversationTimelineTurn } from '@/features/conversation/conversationStore';
import {
  getConversationSessionFacts,
  getConversationTimelineView,
} from '@/features/conversation/conversationTimelineRegistry';
import { useConversationTimelineSelector } from '@/features/conversation/useConversationTimeline';
import { isContextCompactPrompt } from '@/lib/contextCompact';

export const CRITICAL_CONTEXT_PERCENTAGE = 90;

export interface ComposerContextUsageRow {
  name: string;
  tokens: number;
  percentage: number;
  deferred: boolean;
}

export interface ComposerContextUsageSummary {
  usedTokens: number;
  windowTokens: number;
  percentage: number;
  filledPercentage: number;
  critical: boolean;
  estimated: boolean;
  countedRows: ComposerContextUsageRow[];
  deferredRows: ComposerContextUsageRow[];
}

function asFiniteNumber(
  value: bigint | number | string | null | undefined
): number | null {
  if (typeof value === 'bigint') {
    const next = Number(value);
    return Number.isSafeInteger(next) ? next : null;
  }
  if (typeof value === 'number') {
    return Number.isFinite(value) ? value : null;
  }
  if (typeof value === 'string' && value.trim() !== '') {
    const next = Number(value);
    return Number.isFinite(next) ? next : null;
  }
  return null;
}

function positiveTokenCount(
  value: bigint | number | string | null | undefined
): number | null {
  const num = asFiniteNumber(value);
  return num !== null && num > 0 ? num : null;
}

function nonNegativeTokenCount(
  value: bigint | number | string | null | undefined
): number | null {
  const num = asFiniteNumber(value);
  return num !== null && num >= 0 ? num : null;
}

function extractUserPromptText(turn: MessageTurn | undefined): string {
  if (!turn) return '';
  return turn.blocks
    .map((block) => (block.type === 'text' ? block.text : ''))
    .join('\n')
    .trim();
}

/**
 * Format context token counts cleanly like Orca:
 * - >= 999,950 → `1M`, `1.2M`
 * - >= 1,000 → `18.6k`, `447.4k`, `200k`
 * - < 1,000 → integer string
 */
export function formatContextTokenCount(tokens: number): string {
  if (!Number.isFinite(tokens) || tokens <= 0) return '0';
  if (tokens >= 999_950) {
    return `${(tokens / 1_000_000).toFixed(1).replace(/\.0$/, '')}M`;
  }
  if (tokens >= 1_000) {
    return `${(tokens / 1_000).toFixed(1).replace(/\.0$/, '')}k`;
  }
  return `${Math.round(tokens)}`;
}

function buildCategoryRows(
  categories: readonly ContextUsageCategory[] | null | undefined,
  windowTokens: number
): {
  countedRows: ComposerContextUsageRow[];
  deferredRows: ComposerContextUsageRow[];
} {
  if (!categories || categories.length === 0 || windowTokens <= 0) {
    return { countedRows: [], deferredRows: [] };
  }
  const rows: ComposerContextUsageRow[] = [];
  for (const entry of categories) {
    const name = entry.name.trim();
    const deferred = entry.deferred === true;
    const tokens = deferred
      ? positiveTokenCount(entry.tokens)
      : nonNegativeTokenCount(entry.tokens);
    if (!name || tokens === null) continue;
    rows.push({
      name,
      tokens: Math.round(tokens),
      percentage: Math.round((tokens / windowTokens) * 1000) / 10,
      deferred,
    });
  }
  rows.sort((left, right) => right.tokens - left.tokens);
  return {
    countedRows: rows.filter((row) => !row.deferred),
    deferredRows: rows.filter((row) => row.deferred),
  };
}

function buildSummary(input: {
  usedTokens: number;
  windowTokens: number;
  estimated: boolean;
  categories?: readonly ContextUsageCategory[] | null;
}): ComposerContextUsageSummary | null {
  const { usedTokens, windowTokens, estimated, categories } = input;
  if (
    !Number.isFinite(usedTokens) ||
    !Number.isFinite(windowTokens) ||
    usedTokens <= 0 ||
    windowTokens <= 0
  ) {
    return null;
  }
  const roundedUsed = Math.round(usedTokens);
  const roundedWindow = Math.round(windowTokens);
  const rawPercent = (roundedUsed / roundedWindow) * 100;
  const percentage = Math.round(rawPercent);
  const filledPercentage = Math.max(0, Math.min(100, rawPercent));
  const { countedRows, deferredRows } = buildCategoryRows(
    categories,
    roundedWindow
  );
  return {
    usedTokens: roundedUsed,
    windowTokens: roundedWindow,
    percentage,
    filledPercentage,
    critical: percentage >= CRITICAL_CONTEXT_PERCENTAGE,
    estimated,
    countedRows,
    deferredRows,
  };
}

/**
 * Derive the composer's context-window usage summary from the active timeline
 * (falling back to sessionStats when earlier rows are outside the open window).
 *
 * Stops walking past a `/compact` user turn that has no newer post-compaction
 * usage after it so stale pre-compaction occupancy is never shown as current.
 */
export function deriveComposerContextUsageSummary(
  timeline: ConversationTimelineTurn[],
  sessionStats?: SessionStats | null
): ComposerContextUsageSummary | null {
  let hitUnreportedCompactBoundary = false;

  for (let index = timeline.length - 1; index >= 0; index--) {
    const turn = timeline[index]?.turn;
    if (!turn) continue;

    if (turn.role === 'user') {
      if (isContextCompactPrompt(extractUserPromptText(turn))) {
        hitUnreportedCompactBoundary = true;
        break;
      }
      continue;
    }

    if (turn.role !== 'assistant') continue;

    const usage = turn.usage;
    if (usage) {
      const windowTokens = positiveTokenCount(usage.context_window_max);
      if (windowTokens !== null) {
        const directUsed = positiveTokenCount(usage.context_used);
        const promptFallback =
          (asFiniteNumber(usage.input_tokens) ?? 0) +
          (asFiniteNumber(usage.cache_creation_input_tokens) ?? 0) +
          (asFiniteNumber(usage.cache_read_input_tokens) ?? 0);
        const usedTokens =
          directUsed ?? (promptFallback > 0 ? promptFallback : null);
        if (usedTokens !== null) {
          const estimated =
            usage.context_estimated ?? directUsed === null;
          return buildSummary({
            usedTokens,
            windowTokens,
            estimated,
            categories: usage.context_categories,
          });
        }
      }
    }
  }

  if (hitUnreportedCompactBoundary || !sessionStats) {
    return null;
  }

  const statsUsed = positiveTokenCount(sessionStats.context_window_used_tokens);
  const statsWindow = positiveTokenCount(
    sessionStats.context_window_max_tokens
  );
  if (statsUsed === null || statsWindow === null) {
    return null;
  }

  return buildSummary({
    usedTokens: statsUsed,
    windowTokens: statsWindow,
    estimated: false,
  });
}

const selectTimeline = (id: string | null) =>
  getConversationTimelineView(id).timeline;
const selectSessionStats = (id: string | null) =>
  getConversationSessionFacts(id).sessionStats;

export function useComposerContextUsage(
  conversationId: string | null,
  options?: { hidden?: boolean }
): ComposerContextUsageSummary | null {
  const effectiveId = options?.hidden ? null : conversationId;
  const timeline = useConversationTimelineSelector(effectiveId, selectTimeline);
  const sessionStats = useConversationTimelineSelector(
    effectiveId,
    selectSessionStats
  );

  return useMemo(() => {
    if (!effectiveId) return null;
    return deriveComposerContextUsageSummary(timeline, sessionStats);
  }, [effectiveId, sessionStats, timeline]);
}
