import type { BotRecord } from 'shared/types';

export type BotStatusTone = 'inprogress' | 'done' | 'todo';

export function botStatusTone(
  status: BotRecord['status'],
  runningWorkers: number
): BotStatusTone {
  if (runningWorkers > 0) return 'inprogress';
  if (status === 'active') return 'done';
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
