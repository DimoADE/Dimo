import type { BotChatSessionSummary, BotRecord } from 'shared/types';
import {
  workspaceGroupStatusTone,
  workspaceSessionStatusTone,
  type WorkspaceSessionStatusTone,
} from '@/components/workspace-session-list/workspaceSessionListModel';

export type BotStatusTone = WorkspaceSessionStatusTone;
export type SessionStatusTone = WorkspaceSessionStatusTone;

function normalizeSessionStatus(status: string | null | undefined): string {
  const normalized = (status ?? '').trim().toLowerCase();
  if (
    normalized === 'inprogress' ||
    normalized === 'in_progress' ||
    normalized === 'running' ||
    normalized === 'streaming' ||
    normalized === 'working' ||
    normalized === 'queued' ||
    normalized === 'starting'
  ) {
    return 'inprogress';
  }
  if (
    normalized === 'inreview' ||
    normalized === 'in_review' ||
    normalized === 'waiting' ||
    normalized === 'waiting_for_input' ||
    normalized === 'needs_you' ||
    normalized === 'blocked'
  ) {
    return 'inreview';
  }
  if (
    normalized === 'done' ||
    normalized === 'completed' ||
    normalized === 'archived'
  ) {
    return 'done';
  }
  return 'todo';
}

export function sessionStatusTone(
  status: string | null | undefined
): SessionStatusTone {
  return workspaceSessionStatusTone({
    status: normalizeSessionStatus(status),
  });
}

export function botStatusTone(
  status: BotRecord['status'],
  runningWorkers: number,
  sessions?: readonly BotChatSessionSummary[]
): BotStatusTone {
  if (runningWorkers > 0) return 'inprogress';
  if (sessions && sessions.length > 0) {
    return workspaceGroupStatusTone(
      sessions.map((s) => ({ status: normalizeSessionStatus(s.status) }))
    );
  }
  if (status === 'archived') return 'done';
  return 'todo';
}

export function groupStatusTone(
  status: BotRecord['status'],
  sessions?: readonly BotChatSessionSummary[]
): BotStatusTone {
  if (sessions && sessions.length > 0) {
    return workspaceGroupStatusTone(
      sessions.map((s) => ({ status: normalizeSessionStatus(s.status) }))
    );
  }
  if (status === 'archived') return 'done';
  return 'todo';
}

export async function copyText(value: string): Promise<void> {
  if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(value);
      return;
    } catch {
      // Fall through to execCommand fallback
    }
  }
  if (typeof document !== 'undefined') {
    const textarea = document.createElement('textarea');
    textarea.value = value;
    textarea.setAttribute('readonly', '');
    textarea.style.position = 'fixed';
    textarea.style.opacity = '0';
    document.body.appendChild(textarea);
    textarea.select();
    try {
      document.execCommand('copy');
    } catch {
      // Ignore copy failure
    }
    document.body.removeChild(textarea);
  }
}
