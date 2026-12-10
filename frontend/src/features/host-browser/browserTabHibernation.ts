export const CANVAS_HIBERNATE_DELAY_MS = 60_000;
export const DOCKVIEW_HIBERNATE_IDLE_MS = 10 * 60_000;
export const HIBERNATE_INTERACTION_GRACE_MS = 30_000;
export const HIBERNATE_AGENT_ACTIVITY_GRACE_MS = 60_000;
export const AUDIBLE_RECHECK_INTERVAL_MS = 15_000;

export interface HibernateScheduleInput {
  now: number;
  hiddenSince: number;
  lastInteractionAt: number;
  lastAgentActivityAt?: number;
  idleDelayMs: number;
  interactionGraceMs: number;
  agentActivityGraceMs?: number;
  canHibernate: boolean;
  keepAwake: boolean;
  audible: boolean;
}

/**
 * Computes milliseconds remaining before a hidden browser tab is eligible to
 * hibernate, or `null` when hibernation is currently blocked by policy or
 * active safety guards (keep-awake pin or audible media playback).
 */
export function computeNextHibernateDelayMs({
  now,
  hiddenSince,
  lastInteractionAt,
  lastAgentActivityAt = 0,
  idleDelayMs,
  interactionGraceMs,
  agentActivityGraceMs = HIBERNATE_AGENT_ACTIVITY_GRACE_MS,
  canHibernate,
  keepAwake,
  audible,
}: HibernateScheduleInput): number | null {
  if (!canHibernate || keepAwake || audible) {
    return null;
  }
  const safeIdleMs = Math.max(0, idleDelayMs);
  const safeGraceMs = Math.max(0, interactionGraceMs);
  const safeAgentGraceMs = Math.max(0, agentActivityGraceMs);
  const idleDeadline = hiddenSince + safeIdleMs;
  const graceDeadline =
    lastInteractionAt > 0 ? lastInteractionAt + safeGraceMs : 0;
  const agentGraceDeadline =
    lastAgentActivityAt > 0 ? lastAgentActivityAt + safeAgentGraceMs : 0;
  const targetAt = Math.max(idleDeadline, graceDeadline, agentGraceDeadline);
  return Math.max(0, targetAt - now);
}

const audibleProbes = new Map<string, () => boolean>();

export function registerWebviewAudibleProbe(
  tabId: string,
  probe: () => boolean
): () => void {
  if (!tabId) {
    return () => {};
  }
  audibleProbes.set(tabId, probe);
  return () => {
    if (audibleProbes.get(tabId) === probe) {
      audibleProbes.delete(tabId);
    }
  };
}

export function unregisterWebviewAudibleProbe(tabId: string): void {
  audibleProbes.delete(tabId);
}

export function isWebviewRuntimeAudible(tabId: string): boolean {
  const probe = audibleProbes.get(tabId);
  if (!probe) {
    return false;
  }
  try {
    return Boolean(probe());
  } catch {
    return false;
  }
}

export function resetWebviewAudibleProbesForTests(): void {
  audibleProbes.clear();
}
