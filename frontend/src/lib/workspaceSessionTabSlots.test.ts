import { beforeEach, describe, expect, it } from 'vitest';
import { PANEL_IDS } from '@/stores/useLayoutStore';
import {
  getWorkspaceOpenSessionIds,
  resolveSessionTabMarker,
  setWorkspaceOpenSessionIds,
  syncWorkspaceOpenSessionIdsFromDockview,
} from './workspaceSessionTabSlots';

function apiWithSessions(sessionIds: readonly string[]) {
  return {
    panels: sessionIds.map((sessionId) => ({
      id: `${PANEL_IDS.AI_CHAT}:${sessionId}`,
    })),
  };
}

describe('workspace session color slots', () => {
  beforeEach(() => {
    setWorkspaceOpenSessionIds([]);
  });

  it('keeps each session color when dockview panel order changes', () => {
    syncWorkspaceOpenSessionIdsFromDockview(apiWithSessions(['a', 'b', 'c']));
    const before = {
      a: resolveSessionTabMarker('a')?.hue,
      b: resolveSessionTabMarker('b')?.hue,
      c: resolveSessionTabMarker('c')?.hue,
    };

    syncWorkspaceOpenSessionIdsFromDockview(apiWithSessions(['c', 'a', 'b']));

    expect(getWorkspaceOpenSessionIds()).toEqual(['a', 'b', 'c']);
    expect(resolveSessionTabMarker('a')?.hue).toBe(before.a);
    expect(resolveSessionTabMarker('b')?.hue).toBe(before.b);
    expect(resolveSessionTabMarker('c')?.hue).toBe(before.c);
  });

  it('appends a newly opened session without shifting existing colors', () => {
    syncWorkspaceOpenSessionIdsFromDockview(apiWithSessions(['a', 'b']));
    const aHue = resolveSessionTabMarker('a')?.hue;

    syncWorkspaceOpenSessionIdsFromDockview(apiWithSessions(['b', 'c', 'a']));

    expect(getWorkspaceOpenSessionIds()).toEqual(['a', 'b', 'c']);
    expect(resolveSessionTabMarker('a')?.hue).toBe(aHue);
    expect(resolveSessionTabMarker('c')?.hue).not.toBe(aHue);
  });

  it('drops a closed session and leaves the remaining order intact', () => {
    syncWorkspaceOpenSessionIdsFromDockview(apiWithSessions(['a', 'b', 'c']));

    syncWorkspaceOpenSessionIdsFromDockview(apiWithSessions(['c', 'a']));

    expect(getWorkspaceOpenSessionIds()).toEqual(['a', 'c']);
  });
});
