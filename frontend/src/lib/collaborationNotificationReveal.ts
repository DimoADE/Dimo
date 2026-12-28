/**
 * Module-level channel for opening or focusing a Bot DM or GroupSpace panel
 * from an out-of-window entry point (such as clicking a Bot desktop toast).
 *
 * Mirrors `canvasSessionReveal.ts`: the pending target stays queued until a
 * mounted WorkspaceLayout consumer opens the panel and clears it.
 */
export interface CollaborationRevealTarget {
  targetKind: 'bot' | 'group';
  botId?: string | null;
  groupId?: string | null;
  name?: string | null;
}

type CollaborationRevealListener = (target: CollaborationRevealTarget) => void;

let pending: CollaborationRevealTarget | null = null;
const listeners = new Set<CollaborationRevealListener>();

export function requestCollaborationReveal(
  target: CollaborationRevealTarget
): void {
  pending = target;
  for (const listener of [...listeners]) {
    listener(target);
  }
}

export function clearCollaborationReveal(): void {
  pending = null;
}

export function subscribeCollaborationReveal(
  listener: CollaborationRevealListener
): () => void {
  listeners.add(listener);
  if (pending) {
    listener(pending);
  }
  return () => {
    listeners.delete(listener);
  };
}

export function resetCollaborationRevealForTest(): void {
  pending = null;
}
