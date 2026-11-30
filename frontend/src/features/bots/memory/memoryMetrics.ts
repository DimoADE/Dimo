import type { TFunction } from 'i18next';
import { formatLocaleDateTime } from '../api';

export const MEMORY_SOFT_LINE_CAP = 80;
export const MEMORY_HARD_LINE_CAP = 120;
export const MEMORY_TIDY_MAX_LOSS_RATIO = 0.25;
export const READD_GUARD_TTL_DAYS = 14;

const BULLET_LINE_RE = /^\s*[-*+]\s+(.+)$/;
const DATED_FACT_RE = /\[\d{4}-\d{2}-\d{2}\]/;

export interface MemoryL1Analysis {
  pinnedUndatedCount: number;
  datedFactsCount: number;
  totalBulletCount: number;
  lineCount: number;
}

export type LineCapSeverity = 'healthy' | 'soft_exceeded' | 'hard_exceeded';

export function analyzeMemoryMarkdown(markdown: string): MemoryL1Analysis {
  if (!markdown) {
    return {
      pinnedUndatedCount: 0,
      datedFactsCount: 0,
      totalBulletCount: 0,
      lineCount: 0,
    };
  }

  const lines = markdown.split(/\r?\n/);
  let pinnedUndatedCount = 0;
  let datedFactsCount = 0;

  for (const line of lines) {
    const match = BULLET_LINE_RE.exec(line);
    if (!match) continue;
    const body = match[1]?.trim() ?? '';
    if (!body) continue;

    if (DATED_FACT_RE.test(body)) {
      datedFactsCount += 1;
    } else {
      pinnedUndatedCount += 1;
    }
  }

  return {
    pinnedUndatedCount,
    datedFactsCount,
    totalBulletCount: pinnedUndatedCount + datedFactsCount,
    lineCount: lines.length,
  };
}

export function getLineCapSeverity(lineCount: number): LineCapSeverity {
  if (lineCount > MEMORY_HARD_LINE_CAP) {
    return 'hard_exceeded';
  }
  if (lineCount > MEMORY_SOFT_LINE_CAP) {
    return 'soft_exceeded';
  }
  return 'healthy';
}

export function getLineCapPercent(lineCount: number): number {
  if (lineCount <= 0) return 0;
  return Math.min(100, Math.round((lineCount / MEMORY_HARD_LINE_CAP) * 100));
}

export function formatLossRatio(lossRatio: number | null): string {
  if (lossRatio == null || Number.isNaN(lossRatio)) {
    return '—';
  }
  return `${(lossRatio * 100).toFixed(1)}%`;
}

export function isLossRatioExceeded(lossRatio: number | null): boolean {
  return lossRatio != null && lossRatio > MEMORY_TIDY_MAX_LOSS_RATIO;
}

export function formatIsoTimestamp(
  iso: string | null,
  locale?: string
): string {
  return formatLocaleDateTime(iso, locale ?? '');
}

export function formatExpiryRemaining(
  expiresAt: string,
  t?: TFunction<'bots'>,
  nowMs: number = Date.now()
): string {
  const target = new Date(expiresAt).getTime();
  if (Number.isNaN(target)) {
    return t ? t('memory.readdGuard.unknown') : '—';
  }
  const diffMs = target - nowMs;
  if (diffMs <= 0) {
    return t ? t('memory.readdGuard.expired') : 'Expired';
  }
  const totalHours = Math.ceil(diffMs / (1000 * 60 * 60));
  if (totalHours < 24) {
    return t
      ? t('memory.readdGuard.expiresInHours', { hours: totalHours })
      : `${totalHours}h left`;
  }
  const days = Math.ceil(totalHours / 24);
  return t
    ? t('memory.readdGuard.expiresInDaysOnly', { days })
    : `${days}d left`;
}
