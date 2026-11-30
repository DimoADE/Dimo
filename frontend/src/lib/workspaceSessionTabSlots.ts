import { useSyncExternalStore } from 'react';
import {
  CANVAS_WINDOW_SLOT_COUNT,
  sessionSlotClasses,
  sessionSlotHue,
  type SessionMarker,
} from '@/components/kanban/session-hub/utils';
import { SESSION_PANEL_PREFIX } from '@/utils/dockviewGroupPolicy';

type DockviewPanelsLike = {
  readonly panels: ReadonlyArray<{ readonly id: string }>;
};

const listeners = new Set<() => void>();
let openSessionIdsSnapshot: string[] = [];
/** Slot chosen once when a session opens. It stays until that session closes. */
const slotBySessionId = new Map<string, number>();

function slotForSession(sessionId: string): number {
  const existing = slotBySessionId.get(sessionId);
  if (existing !== undefined) return existing;
  const slot = Math.floor(Math.random() * CANVAS_WINDOW_SLOT_COUNT);
  slotBySessionId.set(sessionId, slot);
  return slot;
}

export function extractSessionIdFromPanelId(panelId: string): string | null {
  if (!panelId.startsWith(SESSION_PANEL_PREFIX)) {
    return null;
  }
  const sessionId = panelId.slice(SESSION_PANEL_PREFIX.length).trim();
  return sessionId.length > 0 ? sessionId : null;
}

export function collectOpenSessionIdsFromDockview(
  api: DockviewPanelsLike | null | undefined
): string[] {
  if (!api) return [];
  const seen = new Set<string>();
  const ids: string[] = [];
  for (const panel of api.panels) {
    const sessionId = extractSessionIdFromPanelId(panel.id);
    if (sessionId && !seen.has(sessionId)) {
      seen.add(sessionId);
      ids.push(sessionId);
    }
  }
  return ids;
}

export function setWorkspaceOpenSessionIds(nextIds: readonly string[]): void {
  const deduped: string[] = [];
  const seen = new Set<string>();
  for (const raw of nextIds) {
    const id = raw.trim();
    if (id && !seen.has(id)) {
      seen.add(id);
      deduped.push(id);
    }
  }

  if (
    deduped.length === openSessionIdsSnapshot.length &&
    deduped.every((id, index) => id === openSessionIdsSnapshot[index])
  ) {
    return;
  }

  const open = new Set(deduped);
  for (const id of slotBySessionId.keys()) {
    if (!open.has(id)) slotBySessionId.delete(id);
  }
  for (const id of deduped) slotForSession(id);

  openSessionIdsSnapshot = deduped;
  for (const listener of [...listeners]) {
    listener();
  }
}

export function syncWorkspaceOpenSessionIdsFromDockview(
  api: DockviewPanelsLike | null | undefined
): void {
  const incoming = collectOpenSessionIdsFromDockview(api);
  const incomingSet = new Set(incoming);
  // Keep the previous open order when tabs are rearranged. New sessions append.
  const kept = openSessionIdsSnapshot.filter((id) => incomingSet.has(id));
  const keptSet = new Set(kept);
  const added = incoming.filter((id) => !keptSet.has(id));
  setWorkspaceOpenSessionIds([...kept, ...added]);
}

export function getWorkspaceOpenSessionIds(): string[] {
  return openSessionIdsSnapshot;
}

export function subscribeWorkspaceOpenSessionIds(
  listener: () => void
): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useWorkspaceOpenSessionIds(): string[] {
  return useSyncExternalStore(
    subscribeWorkspaceOpenSessionIds,
    getWorkspaceOpenSessionIds,
    () => []
  );
}

function markerForSlot(slot: number): SessionMarker {
  return {
    bar: sessionSlotClasses(slot).bar,
    hue: sessionSlotHue(slot),
  };
}

export function resolveSessionTabMarker(
  sessionId: string | null | undefined
): SessionMarker | null {
  if (!sessionId) return null;
  const slot = slotBySessionId.get(sessionId);
  if (slot === undefined) return null;
  return markerForSlot(slot);
}

/** Assign a color the first time this open session's tab is shown. */
export function ensureSessionTabSlot(sessionId: string): SessionMarker {
  return markerForSlot(slotForSession(sessionId));
}
