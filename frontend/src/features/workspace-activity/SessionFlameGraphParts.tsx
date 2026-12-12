import { useState } from 'react';
import {
  AlertCircle,
  Bot,
  Check,
  Copy,
  GitFork,
  Settings,
  User,
  Wrench,
  type LucideIcon,
} from 'lucide-react';
import type {
  TrajectoryRecord,
  TrajectoryRecordKind,
  TrajectoryTimeRange,
  TrajectoryUsage,
} from './workspaceActivityModel';

export type DetailTabId =
  | 'summary'
  | 'preview'
  | 'payload'
  | 'result'
  | 'usage'
  | 'timing';

export type DisplayRow = {
  key: string;
  record: TrajectoryRecord;
  turnStart: boolean;
  turnEnd: boolean;
  collapsedSummary?: string;
  collapsedKind?: 'turn' | 'calls';
};

export const KIND_ICON: Record<TrajectoryRecordKind, LucideIcon> = {
  system: Settings,
  user: User,
  assistant: Bot,
  tool: Wrench,
  subtool: GitFork,
  notice: AlertCircle,
};

export const KIND_BADGE_CLASS: Record<TrajectoryRecordKind, string> = {
  system:
    'border border-[var(--border-subtle)] bg-[var(--surface-control)] text-muted-foreground',
  user: 'border border-primary/30 bg-primary/10 text-foreground',
  assistant:
    'border border-[hsl(var(--success)/0.45)] bg-[hsl(var(--success)/0.14)] text-[hsl(var(--success))]',
  tool: 'border border-[hsl(var(--warning)/0.5)] bg-[hsl(var(--warning)/0.14)] text-[hsl(var(--warning))]',
  subtool: 'border border-primary/40 bg-primary/12 text-foreground',
  notice:
    'border border-[hsl(var(--destructive)/0.45)] bg-[hsl(var(--destructive)/0.14)] text-[hsl(var(--destructive))]',
};

export const KIND_SPAN_CLASS: Record<TrajectoryRecordKind, string> = {
  system: 'bg-muted-foreground/70',
  user: 'bg-primary/80',
  assistant: 'bg-[hsl(var(--success)/0.85)]',
  tool: 'bg-[hsl(var(--warning)/0.85)]',
  subtool: 'bg-primary/75',
  notice: 'bg-[hsl(var(--destructive)/0.85)]',
};

export function formatLocalTimestamp(timestampMs: number): string {
  const date = new Date(timestampMs);
  const pad2 = (n: number) => String(n).padStart(2, '0');
  const pad3 = (n: number) => String(n).padStart(3, '0');
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())} ${pad2(date.getHours())}:${pad2(date.getMinutes())}:${pad2(date.getSeconds())}.${pad3(date.getMilliseconds())}`;
}

export function formatPrettyPayload(raw: string | null): string | null {
  if (!raw) return null;
  const trimmed = raw.trim();
  if (
    (trimmed.startsWith('{') && trimmed.endsWith('}')) ||
    (trimmed.startsWith('[') && trimmed.endsWith(']'))
  ) {
    try {
      return JSON.stringify(JSON.parse(trimmed), null, 2);
    } catch {
      return raw;
    }
  }
  return raw;
}

export function clampFraction(value: number): number {
  return Math.min(1, Math.max(0, value));
}

export function orderedRange(left: number, right: number): TrajectoryTimeRange {
  return left <= right
    ? { start: left, end: right }
    : { start: right, end: left };
}

export function CopySnippetButton({
  value,
  copyLabel,
  copiedLabel,
}: {
  value: string;
  copyLabel: string;
  copiedLabel: string;
}) {
  const [copied, setCopied] = useState(false);

  return (
    <button
      type="button"
      className="raised-control inline-flex h-6 items-center gap-1 rounded-sm px-2 text-xs text-muted-foreground transition-colors hover:text-foreground"
      onClick={() => {
        void navigator.clipboard?.writeText(value);
        setCopied(true);
        window.setTimeout(() => setCopied(false), 1500);
      }}
    >
      {copied ? (
        <>
          <Check className="h-3 w-3 text-[hsl(var(--success))]" />
          <span>{copiedLabel}</span>
        </>
      ) : (
        <>
          <Copy className="h-3 w-3" />
          <span>{copyLabel}</span>
        </>
      )}
    </button>
  );
}

export function StartedAtToggle({
  startedAtMs,
  notRecordedLabel,
  localTimeTitle,
  unixTimeTitle,
}: {
  startedAtMs: number | null;
  notRecordedLabel: string;
  localTimeTitle: string;
  unixTimeTitle: string;
}) {
  const [showUnix, setShowUnix] = useState(false);
  if (startedAtMs == null || !Number.isFinite(startedAtMs)) {
    return (
      <dd className="font-mono text-xs text-muted-foreground">
        {notRecordedLabel}
      </dd>
    );
  }
  return (
    <dd>
      <button
        type="button"
        title={showUnix ? localTimeTitle : unixTimeTitle}
        className="rounded px-1 py-0.5 font-mono text-xs tabular-nums text-foreground transition-colors hover:bg-[var(--surface-control-hover)]"
        onClick={() => setShowUnix((prev) => !prev)}
      >
        {showUnix
          ? (startedAtMs / 1_000).toFixed(3)
          : formatLocalTimestamp(startedAtMs)}
      </button>
    </dd>
  );
}

export function UsageDefinitionList({
  usage,
  t,
}: {
  usage: TrajectoryUsage | null;
  t: (key: string, options?: Record<string, unknown>) => string;
}) {
  if (!usage) {
    return (
      <p className="text-xs text-muted-foreground">
        {t('workspaceActivity.trajectoryUsageNotReported')}
      </p>
    );
  }
  const totalInput =
    usage.inputTokens + usage.cacheReadTokens + usage.cacheWriteTokens;

  return (
    <dl className="space-y-1.5 text-xs">
      <div className="flex items-center justify-between gap-2">
        <dt className="text-muted-foreground">
          {t('workspaceActivity.trajectoryInputTokens')}
        </dt>
        <dd className="font-mono tabular-nums text-foreground">
          {totalInput} tok
        </dd>
      </div>
      {usage.cacheReadTokens > 0 ? (
        <div className="flex items-center justify-between gap-2 pl-3">
          <dt className="text-muted-foreground">
            {t('workspaceActivity.trajectoryCacheRead')}
          </dt>
          <dd className="font-mono tabular-nums text-muted-foreground">
            {usage.cacheReadTokens} tok
          </dd>
        </div>
      ) : null}
      {usage.cacheWriteTokens > 0 ? (
        <div className="flex items-center justify-between gap-2 pl-3">
          <dt className="text-muted-foreground">
            {t('workspaceActivity.trajectoryCacheWrite')}
          </dt>
          <dd className="font-mono tabular-nums text-muted-foreground">
            {usage.cacheWriteTokens} tok
          </dd>
        </div>
      ) : null}
      <div className="flex items-center justify-between gap-2">
        <dt className="text-muted-foreground">
          {t('workspaceActivity.trajectoryOutputTokens')}
        </dt>
        <dd className="font-mono tabular-nums text-foreground">
          {usage.outputTokens} tok
        </dd>
      </div>
      {usage.contextUsedTokens != null ? (
        <div className="flex items-center justify-between gap-2">
          <dt className="text-muted-foreground">
            {t('workspaceActivity.trajectoryContextWindow')}
          </dt>
          <dd className="font-mono tabular-nums text-foreground">
            {usage.contextWindowMaxTokens != null
              ? `${usage.contextUsedTokens} / ${usage.contextWindowMaxTokens} tok`
              : `${usage.contextUsedTokens} tok`}
          </dd>
        </div>
      ) : null}
    </dl>
  );
}

