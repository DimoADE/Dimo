import type {
  ConversationTimelineItem,
  ConversationTimelineTurn,
} from '@/features/conversation/conversationStore';
import {
  planTurnBlocks,
  type TurnRenderItem,
} from '@/components/NormalizedConversation/messageTurnBlocks';
import { groupTurnRenderItems } from '@/components/NormalizedConversation/messageTurnAggregate';
import {
  collapseTurnSegments,
  isCollapsibleProcessItem,
} from '@/components/NormalizedConversation/messageTurnCollapse';

const STREAMING_TEXT_PREFIX = 64;

function fnv1a(text: string): string {
  let hash = 0x811c9dc5;
  for (let index = 0; index < text.length; index += 1) {
    hash ^= text.charCodeAt(index);
    hash = Math.imul(hash, 0x01000193);
  }
  return (hash >>> 0).toString(36);
}

/** Identity that stays put while a streaming block grows or shifts index. */
export function blockVirtualKey(item: TurnRenderItem): string {
  switch (item.kind) {
    case 'tool': {
      const id = item.use?.tool_use_id ?? item.result?.tool_use_id;
      if (id) return `tool:${id}`;
      const name = item.use?.tool_name ?? 'tool';
      return `tool-name:${name}`;
    }
    case 'markdown':
      return 'md:0';
    case 'thinking':
      return 'think:0';
    case 'image':
      return `img:${item.uri ?? fnv1a(item.data.slice(0, STREAMING_TEXT_PREFIX))}`;
    case 'image_generation':
      return `igen:${fnv1a(item.revisedPrompt ?? '')}`;
    case 'plan':
      return 'plan';
    case 'resource':
      return `res:${item.uri}`;
    case 'protocol':
      return `proto:${item.label}`;
    default: {
      const _exhaustive: never = item;
      return `block:${String(_exhaustive)}`;
    }
  }
}

export function uniqueBlockVirtualKeys(items: TurnRenderItem[]): string[] {
  const seen = new Map<string, number>();
  let markdownOrdinal = 0;
  let thinkingOrdinal = 0;
  return items.map((item) => {
    const base =
      item.kind === 'markdown'
        ? `md:${markdownOrdinal++}`
        : item.kind === 'thinking'
          ? `think:${thinkingOrdinal++}`
          : blockVirtualKey(item);
    const count = seen.get(base) ?? 0;
    seen.set(base, count + 1);
    return count === 0 ? base : `${base}#${count}`;
  });
}

export type AssistantBlockSlice =
  | { kind: 'process-fold'; count: number; startIndex: number }
  | { kind: 'block'; itemIndex: number; inExpandedFold?: boolean }
  | { kind: 'activity-group'; itemIndices: number[]; inExpandedFold?: boolean }
  | { kind: 'status' };

export type TimelineVirtualEntry = {
  key: string;
  timelineIndex: number;
  slice: AssistantBlockSlice | null;
  isLast: boolean;
};

function pushGroupedSlices(
  slices: AssistantBlockSlice[],
  segmentItems: TurnRenderItem[],
  itemIndexByRef: Map<TurnRenderItem, number>,
  inExpandedFold: boolean
): void {
  for (const unit of groupTurnRenderItems(segmentItems)) {
    if (unit.kind === 'single') {
      const itemIndex = itemIndexByRef.get(unit.item) ?? -1;
      if (itemIndex < 0) continue;
      slices.push(
        inExpandedFold
          ? { kind: 'block', itemIndex, inExpandedFold: true }
          : { kind: 'block', itemIndex }
      );
      continue;
    }
    const itemIndices = unit.items
      .map(({ item }) => itemIndexByRef.get(item) ?? -1)
      .filter((idx) => idx >= 0);
    if (itemIndices.length === 0) continue;
    if (itemIndices.length === 1) {
      const itemIndex = itemIndices[0]!;
      slices.push(
        inExpandedFold
          ? { kind: 'block', itemIndex, inExpandedFold: true }
          : { kind: 'block', itemIndex }
      );
      continue;
    }
    slices.push(
      inExpandedFold
        ? { kind: 'activity-group', itemIndices, inExpandedFold: true }
        : { kind: 'activity-group', itemIndices }
    );
  }
}

export function assistantBlockSlices(input: {
  items: TurnRenderItem[];
  isStreaming: boolean;
  collapseProcess: boolean;
  processExpanded: (foldStartIndex: number) => boolean;
}): AssistantBlockSlice[] {
  const itemIndexByRef = new Map<TurnRenderItem, number>(
    input.items.map((item, idx) => [item, idx])
  );
  if (!input.collapseProcess) {
    if (input.items.length === 0) {
      return input.isStreaming ? [{ kind: 'status' }] : [];
    }
    const slices: AssistantBlockSlice[] = [];
    pushGroupedSlices(slices, input.items, itemIndexByRef, false);
    return slices;
  }

  const slices: AssistantBlockSlice[] = [];
  for (const segment of collapseTurnSegments(input.items, {
    isStreaming: input.isStreaming,
  })) {
    if (segment.kind === 'fold') {
      const processCount = segment.items.filter(
        isCollapsibleProcessItem
      ).length;
      if (processCount === 0) continue;
      slices.push({
        kind: 'process-fold',
        count: processCount,
        startIndex: segment.startIndex,
      });
      if (!input.processExpanded(segment.startIndex)) continue;
    }
    const inExpandedFold = segment.kind === 'fold';
    pushGroupedSlices(slices, segment.items, itemIndexByRef, inExpandedFold);
  }
  if (slices.length === 0 && input.isStreaming) {
    slices.push({ kind: 'status' });
  }
  return slices;
}

const MAX_STATUS_SEEDED_ROW_KEYS = 256;

/**
 * Tracks assistant `row.key` values that rendered an empty pending `:status`
 * placeholder before their first content block arrived. Keeping slice index 0
 * pinned to `:status` prevents an unmount/remount and height jump on the first
 * streamed thinking/text/tool chunk while leaving loaded historical turns on
 * their semantic block keys.
 */
const statusSeededAssistantRowKeys = new Set<string>();

function rememberStatusSeededRowKey(rowKey: string): void {
  if (statusSeededAssistantRowKeys.has(rowKey)) {
    statusSeededAssistantRowKeys.delete(rowKey);
  }
  statusSeededAssistantRowKeys.add(rowKey);
  while (statusSeededAssistantRowKeys.size > MAX_STATUS_SEEDED_ROW_KEYS) {
    const oldest = statusSeededAssistantRowKeys.values().next().value;
    if (oldest === undefined) break;
    statusSeededAssistantRowKeys.delete(oldest);
  }
}

export function clearStatusSeededAssistantRowKeysForTests(): void {
  statusSeededAssistantRowKeys.clear();
}

type CachedSliceTemplate = {
  key: string;
  slice: AssistantBlockSlice | null;
  isLast: boolean;
};

type CachedAssistantTurnSlices = {
  key: string;
  blocks: ConversationTimelineTurn['turn']['blocks'];
  isStreaming: boolean;
  collapseProcess: boolean;
  hideThinking: boolean;
  isCompact: boolean;
  wasStatusSeeded: boolean;
  queriedFolds: Array<{ startIndex: number; expanded: boolean }>;
  templates: CachedSliceTemplate[];
};

const assistantTurnSlicesCache = new WeakMap<
  ConversationTimelineTurn,
  CachedAssistantTurnSlices
>();

function cachedAssistantTurnTemplates(
  row: ConversationTimelineTurn,
  input: {
    collapseProcess: boolean;
    hideThinking: boolean;
    processExpanded: (turnId: string, foldStartIndex: number) => boolean;
    isContextCompact: (rowKey: string) => boolean;
  }
): CachedSliceTemplate[] {
  const isStreaming = row.phase === 'streaming';
  const isCompact = input.isContextCompact(row.key);
  const wasStatusSeeded = statusSeededAssistantRowKeys.has(row.key);
  const cached = assistantTurnSlicesCache.get(row);
  if (
    cached &&
    cached.key === row.key &&
    cached.blocks === row.turn.blocks &&
    cached.isStreaming === isStreaming &&
    cached.collapseProcess === input.collapseProcess &&
    cached.hideThinking === input.hideThinking &&
    cached.isCompact === isCompact &&
    cached.wasStatusSeeded === wasStatusSeeded &&
    cached.queriedFolds.every(
      (fold) =>
        input.processExpanded(row.turn.id, fold.startIndex) === fold.expanded
    )
  ) {
    return cached.templates;
  }

  let templates: CachedSliceTemplate[];
  const queriedFolds: Array<{ startIndex: number; expanded: boolean }> = [];
  let seededNow = wasStatusSeeded;
  if (isCompact) {
    templates = [{ key: `turn:${row.key}`, slice: null, isLast: true }];
  } else {
    const planned = planTurnBlocks(row.turn.blocks);
    const blocks = input.hideThinking
      ? planned.filter((block) => block.kind !== 'thinking')
      : planned;
    const slices = assistantBlockSlices({
      items: blocks,
      isStreaming,
      collapseProcess: input.collapseProcess,
      processExpanded: (foldStartIndex) => {
        const expanded = input.processExpanded(row.turn.id, foldStartIndex);
        queriedFolds.push({ startIndex: foldStartIndex, expanded });
        return expanded;
      },
    });
    if (slices.length === 1 && slices[0]?.kind === 'status') {
      rememberStatusSeededRowKey(row.key);
      seededNow = true;
    }
    const useStatusPrimarySlot = seededNow;
    if (slices.length === 0) {
      templates = [
        {
          key: useStatusPrimarySlot
            ? `turn:${row.key}:status`
            : `turn:${row.key}`,
          slice: null,
          isLast: true,
        },
      ];
    } else {
      const blockKeys = uniqueBlockVirtualKeys(blocks);
      templates = slices.map((slice, sliceIndex) => {
        const suffix =
          slice.kind === 'status' || (sliceIndex === 0 && useStatusPrimarySlot)
            ? 'status'
            : slice.kind === 'process-fold'
              ? `fold:${blockKeys[slice.startIndex] ?? slice.startIndex}`
              : slice.kind === 'activity-group'
                ? (blockKeys[slice.itemIndices[0] ?? 0] ??
                  `b:${slice.itemIndices[0] ?? 0}`)
                : (blockKeys[slice.itemIndex] ?? `b:${slice.itemIndex}`);
        return {
          key: `turn:${row.key}:${suffix}`,
          slice,
          isLast: sliceIndex === slices.length - 1,
        };
      });
    }
  }

  assistantTurnSlicesCache.set(row, {
    key: row.key,
    blocks: row.turn.blocks,
    isStreaming,
    collapseProcess: input.collapseProcess,
    hideThinking: input.hideThinking,
    isCompact,
    wasStatusSeeded: seededNow,
    queriedFolds,
    templates,
  });
  return templates;
}

export function buildTimelineVirtualEntries(input: {
  items: ConversationTimelineItem[];
  collapseProcess: boolean;
  hideThinking: boolean;
  processExpanded: (turnId: string, foldStartIndex: number) => boolean;
  isContextCompact: (rowKey: string) => boolean;
}): TimelineVirtualEntry[] {
  const entries: TimelineVirtualEntry[] = [];
  input.items.forEach((item, timelineIndex) => {
    if (item.kind !== 'message' || item.item.turn.role !== 'assistant') {
      entries.push({
        key:
          item.kind === 'message'
            ? `turn:${item.item.key}`
            : `side:${item.row.row_id}`,
        timelineIndex,
        slice: null,
        isLast: true,
      });
      return;
    }

    const templates = cachedAssistantTurnTemplates(item.item, input);
    for (const template of templates) {
      entries.push({
        key: template.key,
        timelineIndex,
        slice: template.slice,
        isLast: template.isLast,
      });
    }
  });
  return entries;
}

/** Row edge where an expanded fold meets the prose that follows it. */
export function virtualRowFoldEdge(
  entries: TimelineVirtualEntry[],
  index: number
): 'tail' | 'after' | null {
  const entry = entries[index];
  if (!entry?.slice) return null;
  const sameTurn = (other: TimelineVirtualEntry | undefined) =>
    other?.timelineIndex === entry.timelineIndex;
  const inFold = (slice: AssistantBlockSlice | null | undefined) =>
    (slice?.kind === 'block' || slice?.kind === 'activity-group') &&
    slice.inExpandedFold === true;
  const previous = entries[index - 1];
  const next = entries[index + 1];
  if (
    inFold(entry.slice) &&
    sameTurn(next) &&
    next?.slice != null &&
    !inFold(next.slice)
  ) {
    return 'tail';
  }
  if (!inFold(entry.slice) && sameTurn(previous) && inFold(previous?.slice)) {
    return 'after';
  }
  return null;
}
