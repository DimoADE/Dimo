import type { TimelineRow } from 'shared/types';

/** Turns fetched per older-history page. Matches the open tail of 120. */
export const TIMELINE_OLDER_PAGE_SIZE = 120;

export function nextOlderTimelinePage(
  olderCursor: string | null | undefined
): { cursor: string; limit: number } | null {
  if (olderCursor == null) return null;
  const cursor = olderCursor.trim();
  if (cursor.length === 0) return null;
  return { cursor, limit: TIMELINE_OLDER_PAGE_SIZE };
}

/**
 * Keep the more-complete paging cursor across a tail reload.
 * A null loaded cursor with rows already in memory means history is complete.
 */
export function preferLoadedOlderCursor(
  loaded: string | null | undefined,
  incoming: string | null | undefined,
  hasLoadedRows: boolean
): string | null {
  const loadedCursor =
    loaded != null && loaded.trim().length > 0 ? loaded : null;
  const incomingCursor =
    incoming != null && incoming.trim().length > 0 ? incoming : null;
  if (!hasLoadedRows) return incomingCursor;
  if (loadedCursor == null) return null;
  return loadedCursor;
}

function revisionOf(row: TimelineRow): bigint {
  return typeof row.revision === 'bigint' ? row.revision : BigInt(row.revision);
}

/**
 * Keep already-paged rows when the open path only sends the tail window.
 *
 * A row that arrives before the first shared id is older history. A row with
 * a newer revision than that anchor is a tail row that sorted too early; it
 * stays after the window instead of being prepended above earlier turns.
 */
export function mergeOpenTimelineRows(
  existing: TimelineRow[],
  incoming: TimelineRow[]
): TimelineRow[] {
  if (existing.length === 0) return incoming;
  if (incoming.length === 0) return existing;
  const byId = new Map(existing.map((row) => [row.row_id, row]));
  const firstSharedIncomingIndex = incoming.findIndex((row) =>
    byId.has(row.row_id)
  );
  let lastSharedIncomingIndex = -1;
  for (let index = incoming.length - 1; index >= 0; index -= 1) {
    if (byId.has(incoming[index]!.row_id)) {
      lastSharedIncomingIndex = index;
      break;
    }
  }
  const firstRow = existing[0]!;
  const firstRevision = revisionOf(firstRow);
  const older: TimelineRow[] = [];
  const newer: TimelineRow[] = [];
  const insertAfterShared = new Map<string, TimelineRow[]>();
  let lastSharedRowId: string | null = null;
  for (let index = 0; index < incoming.length; index += 1) {
    const row = incoming[index]!;
    const previous = byId.get(row.row_id);
    if (previous) {
      if (revisionOf(row) >= revisionOf(previous)) {
        byId.set(row.row_id, row);
      }
      lastSharedRowId = row.row_id;
      continue;
    }
    if (firstSharedIncomingIndex >= 0) {
      const anchor = incoming[firstSharedIncomingIndex]!;
      if (
        index < firstSharedIncomingIndex &&
        revisionOf(row) <= revisionOf(anchor)
      ) {
        older.push(row);
      } else if (lastSharedRowId !== null && index < lastSharedIncomingIndex) {
        const bucket = insertAfterShared.get(lastSharedRowId);
        if (bucket) {
          bucket.push(row);
        } else {
          insertAfterShared.set(lastSharedRowId, [row]);
        }
      } else {
        newer.push(row);
      }
    } else if (revisionOf(row) <= firstRevision) {
      older.push(row);
    } else {
      newer.push(row);
    }
  }
  const middle: TimelineRow[] = [];
  for (const row of existing) {
    middle.push(byId.get(row.row_id) ?? row);
    const trailing = insertAfterShared.get(row.row_id);
    if (trailing) {
      middle.push(...trailing);
      insertAfterShared.delete(row.row_id);
    }
  }
  return [...older, ...middle, ...newer];
}

export function computeAnchoredTimelineStartIndex(input: {
  totalItems: number;
  visibleTailCount: number;
  followTail: boolean;
  anchoredStartIndex: number | null;
  /**
   * Timeline index that must stay in the window while following the tail.
   * A streaming turn can sit above the short tail when later side rows fill
   * the last slots. Ignored once the reader has left the tail.
   */
  requiredIndex?: number | null;
}): number {
  const unanchored = Math.max(0, input.totalItems - input.visibleTailCount);
  if (input.followTail || input.anchoredStartIndex === null) {
    if (
      input.followTail &&
      input.requiredIndex != null &&
      input.requiredIndex >= 0 &&
      input.requiredIndex < input.totalItems
    ) {
      return Math.min(unanchored, input.requiredIndex);
    }
    return unanchored;
  }
  return Math.min(unanchored, Math.max(0, input.anchoredStartIndex));
}
