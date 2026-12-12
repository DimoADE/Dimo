import type { ConversationRowOp, MessageTurn, TimelineRow } from 'shared/types';
import { plausibleTurnStartMs } from '@/components/NormalizedConversation/thread/turnClock';
import { mergeReportedTurnUsage } from '../reportedTurnUsage';
import {
  insertTimelineRow,
  mergeAssistantBlocks,
  mergePatchedBlocks,
  overlayLiveText,
  preserveStructuredUserText,
  rebuildRowIndex,
  toBigInt,
} from './queue';
import {
  assistantStartTimestamp,
  isNonTerminalMessageRow,
  isOverlayAheadOfRevision,
  isTerminalMessageRow,
  maxLiveRowRevision,
  overlayRevisionHorizon,
  stubAssistantRow,
  willAppendNewPatchedBlock,
} from './turnLifecycleHelpers';
import type { LiveTextOverlay } from './turnLifecycle';

/** Insert or replace a row by `row_id` (idempotent by `revision`), clearing its live text. */
export function upsertRow(
  rows: TimelineRow[],
  liveText: Record<string, LiveTextOverlay>,
  incoming: TimelineRow,
  rowIndexById?: Map<string, number>,
  windowRows?: TimelineRow[]
): {
  rows: TimelineRow[];
  liveText: Record<string, LiveTextOverlay>;
  applied: boolean;
} {
  const incomingRevision = toBigInt(incoming.revision);
  const index =
    rowIndexById?.get(incoming.row_id) ??
    rows.findIndex((row) => row.row_id === incoming.row_id);
  let nextRows = rows;
  let applied = false;
  let terminalConverged = false;
  if (index === undefined || index === -1) {
    const windowExisting = windowRows?.find(
      (row) => row.row_id === incoming.row_id
    );
    const isWindowTerminalTransition = Boolean(
      windowExisting &&
        isTerminalMessageRow(incoming) &&
        isNonTerminalMessageRow(windowExisting)
    );
    if (
      windowExisting &&
      incomingRevision < toBigInt(windowExisting.revision) &&
      !isWindowTerminalTransition
    ) {
      return { rows, liveText, applied: false };
    }
    const isOverlayTerminalTransition = Boolean(
      !windowExisting &&
        liveText[incoming.row_id] &&
        isTerminalMessageRow(incoming)
    );
    const seededIncoming = windowExisting
      ? preserveAssistantBlocksOnColdUpsert(
          windowExisting,
          preserveStructuredUserText(windowExisting, incoming),
          liveText[incoming.row_id],
          isWindowTerminalTransition
        )
      : preserveAssistantBlocksOnColdUpsert(
          incoming,
          incoming,
          liveText[incoming.row_id],
          isOverlayTerminalTransition
        );
    nextRows = insertTimelineRow(rows, seededIncoming);
    rebuildRowIndex(nextRows, rowIndexById);
    applied = true;
    terminalConverged =
      isWindowTerminalTransition || isOverlayTerminalTransition;
  } else {
    const existing = rows[index]!;
    const isTerminalTransition =
      isTerminalMessageRow(incoming) && isNonTerminalMessageRow(existing);
    if (
      incomingRevision >= toBigInt(existing.revision) ||
      isTerminalTransition
    ) {
      const mergedIncoming = preserveAssistantBlocksOnColdUpsert(
        existing,
        preserveStructuredUserText(existing, incoming),
        liveText[incoming.row_id],
        isTerminalTransition
      );
      nextRows = rows.slice();
      nextRows[index] =
        isTerminalTransition && incomingRevision < toBigInt(existing.revision)
          ? { ...mergedIncoming, revision: existing.revision }
          : mergedIncoming;
      applied = true;
      terminalConverged = isTerminalTransition;
    }
  }
  let nextLive = liveText;
  const overlay = liveText[incoming.row_id];
  if (
    applied &&
    overlay &&
    (incomingRevision >= overlayRevisionHorizon(overlay) || terminalConverged)
  ) {
    nextLive = { ...liveText };
    delete nextLive[incoming.row_id];
  }
  return { rows: nextRows, liveText: nextLive, applied };
}

function preserveAssistantBlocksOnColdUpsert(
  existing: TimelineRow,
  incoming: TimelineRow,
  overlay: LiveTextOverlay | undefined,
  forceApplyOverlay = false
): TimelineRow {
  if (
    existing.row.kind !== 'message_turn' ||
    existing.row.turn.role !== 'assistant' ||
    incoming.row.kind !== 'message_turn' ||
    incoming.row.turn.role !== 'assistant'
  ) {
    return incoming;
  }
  const incomingRevision = toBigInt(incoming.revision);
  if (existing === incoming) {
    if (!overlay) return incoming;
    if (
      isOverlayAheadOfRevision(overlay, incomingRevision) ||
      incoming.row.turn.blocks.length === 0
    ) {
      const mergedBlocks =
        incoming.row.turn.blocks.length > 0
          ? mergeAssistantBlocks(
              incoming.row.turn.blocks,
              overlayLiveText([], overlay)
            )
          : overlayLiveText([], overlay);
      return {
        ...incoming,
        row: {
          ...incoming.row,
          turn: {
            ...incoming.row.turn,
            blocks: mergedBlocks,
          },
        },
      };
    }
    return incoming;
  }
  const existingRevision = toBigInt(existing.revision);
  const shouldApplyOverlay = Boolean(
    overlay &&
      (incomingRevision >= overlayRevisionHorizon(overlay) ||
        forceApplyOverlay) &&
      isOverlayAheadOfRevision(overlay, existingRevision)
  );
  const baseBlocks =
    shouldApplyOverlay && overlay
      ? overlayLiveText(existing.row.turn.blocks, overlay)
      : existing.row.turn.blocks;
  if (baseBlocks.length === 0) {
    return incoming;
  }
  const incomingAuthoritative =
    incomingRevision >= existingRevision &&
    (!overlay || incomingRevision >= overlayRevisionHorizon(overlay));
  const mergedBlocks =
    incoming.row.turn.blocks.length > 0
      ? mergeAssistantBlocks(baseBlocks, incoming.row.turn.blocks, {
          preferClientText: incomingAuthoritative,
        })
      : baseBlocks;
  return {
    ...incoming,
    row: {
      ...incoming.row,
      turn: {
        ...incoming.row.turn,
        blocks: mergedBlocks,
        usage: mergeReportedTurnUsage(
          existing.row.turn.usage,
          incoming.row.turn.usage
        ),
        duration_ms:
          incoming.row.turn.duration_ms ?? existing.row.turn.duration_ms,
        model: incoming.row.turn.model ?? existing.row.turn.model,
      },
    },
  };
}

function advanceOverlayOnPatch(
  liveText: Record<string, LiveTextOverlay>,
  rowId: string,
  overlay: LiveTextOverlay | undefined,
  revision: bigint,
  consumeOverlay: boolean
): Record<string, LiveTextOverlay> {
  if (consumeOverlay) {
    const nextLive = { ...liveText };
    delete nextLive[rowId];
    return nextLive;
  }
  if (overlay && overlay.revision <= revision) {
    const nextPatchedRevision =
      overlay.patchedRevision !== undefined &&
      overlay.patchedRevision > revision
        ? overlay.patchedRevision
        : revision;
    return {
      ...liveText,
      [rowId]: { ...overlay, patchedRevision: nextPatchedRevision },
    };
  }
  return liveText;
}

function patchExistingMessageRow(
  existing: TimelineRow & { row: { kind: 'message_turn'; turn: MessageTurn } },
  op: Extract<ConversationRowOp, { op: 'patch_blocks' }>,
  overlay: LiveTextOverlay | undefined,
  revision: bigint,
  liveRows: readonly TimelineRow[],
  windowRows?: readonly TimelineRow[],
  fallbackStartedAt?: string | null
): { patched: TimelineRow; consumeOverlay: boolean } {
  const consumeOverlay = Boolean(
    overlay &&
      overlay.revision <= revision &&
      willAppendNewPatchedBlock(existing.row.turn.blocks, op.blocks)
  );
  const baseBlocks =
    consumeOverlay && overlay
      ? overlayLiveText(existing.row.turn.blocks, overlay)
      : existing.row.turn.blocks;
  return {
    consumeOverlay,
    patched: {
      ...existing,
      revision: op.revision,
      row: {
        ...existing.row,
        phase: op.phase,
        turn: {
          ...existing.row.turn,
          timestamp:
            plausibleTurnStartMs(existing.row.turn.timestamp) !== null
              ? existing.row.turn.timestamp
              : assistantStartTimestamp(
                  liveRows,
                  op.row_id,
                  fallbackStartedAt,
                  windowRows
                ),
          blocks: mergePatchedBlocks(baseBlocks, op.blocks),
          usage: mergeReportedTurnUsage(existing.row.turn.usage, op.usage),
        },
      },
    },
  };
}

export function applyPatchBlocks(
  rows: TimelineRow[],
  liveText: Record<string, LiveTextOverlay>,
  op: Extract<ConversationRowOp, { op: 'patch_blocks' }>,
  rowIndexById: Map<string, number>,
  windowRows?: TimelineRow[],
  conversationId?: string,
  fallbackStartedAt?: string | null
): { rows: TimelineRow[]; liveText: Record<string, LiveTextOverlay> } {
  const revision = toBigInt(op.revision);
  const index = rowIndexById.get(op.row_id);
  const overlay = liveText[op.row_id];
  if (index === undefined) {
    const windowExisting = windowRows?.find((row) => row.row_id === op.row_id);
    if (windowExisting && windowExisting.row.kind === 'message_turn') {
      if (revision < toBigInt(windowExisting.revision)) {
        return { rows, liveText };
      }
      const { patched, consumeOverlay } = patchExistingMessageRow(
        windowExisting as TimelineRow & {
          row: { kind: 'message_turn'; turn: MessageTurn };
        },
        op,
        overlay,
        revision,
        rows,
        windowRows,
        fallbackStartedAt
      );
      const nextRows = insertTimelineRow(rows, patched);
      rebuildRowIndex(nextRows, rowIndexById);
      return {
        rows: nextRows,
        liveText: advanceOverlayOnPatch(
          liveText,
          op.row_id,
          overlay,
          revision,
          consumeOverlay
        ),
      };
    }
    if (revision < maxLiveRowRevision(rows, conversationId)) {
      return { rows, liveText };
    }
    const consumeOverlay = Boolean(
      overlay && overlay.revision <= revision && op.blocks.length > 0
    );
    const baseBlocks =
      consumeOverlay && overlay ? overlayLiveText([], overlay) : [];
    const stub = stubAssistantRow(
      { ...op, blocks: mergePatchedBlocks(baseBlocks, op.blocks) },
      rows,
      fallbackStartedAt,
      windowRows
    );
    const nextRows = insertTimelineRow(rows, stub);
    rebuildRowIndex(nextRows, rowIndexById);
    return {
      rows: nextRows,
      liveText: advanceOverlayOnPatch(
        liveText,
        op.row_id,
        overlay,
        revision,
        consumeOverlay
      ),
    };
  }
  const existing = rows[index];
  if (
    !existing ||
    revision < toBigInt(existing.revision) ||
    existing.row.kind !== 'message_turn'
  ) {
    return { rows, liveText };
  }
  const { patched, consumeOverlay } = patchExistingMessageRow(
    existing as TimelineRow & {
      row: { kind: 'message_turn'; turn: MessageTurn };
    },
    op,
    overlay,
    revision,
    rows,
    windowRows,
    fallbackStartedAt
  );
  const nextRows = rows.slice();
  nextRows[index] = patched;
  return {
    rows: nextRows,
    liveText: advanceOverlayOnPatch(
      liveText,
      op.row_id,
      overlay,
      revision,
      consumeOverlay
    ),
  };
}

