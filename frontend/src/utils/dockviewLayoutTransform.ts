/**
 * Pure transformation of a serialized dockview layout into a target zone
 * arrangement (see `lib/layoutArrangement.ts`).
 *
 * The canonical grid shape produced here is always:
 *
 *   root (HORIZONTAL)
 *   ├── <left-slot zone>                       (full-height column)
 *   ├── branch (VERTICAL)                      (center column)
 *   │   ├── <center-slot zone>
 *   │   └── <bottom-slot zone>                 (strip under the center zone)
 *   └── <right-slot zone>                      (full-height column)
 *
 * Sizes travel with zones: a zone keeps its width when moved between column
 * slots, while the center slot always absorbs the remaining width. Dockview
 * does not store a branch orientation; it alternates from the root. A
 * multi-group zone keeps the axis it already had: siblings that were
 * side by side stay side by side, and siblings that were stacked stay stacked.
 */
import { Orientation, type SerializedDockview } from 'dockview-core';
import {
  EDITOR_GROUP_PREFIX,
  GROUP_IDS,
  PANEL_IDS,
} from '@/stores/useLayoutStore';
import {
  BOTTOM_PANEL_IDS,
  isSessionPanelId,
  LEFT_GROUP_PREFIX,
  LEFT_PANEL_IDS,
  RIGHT_GROUP_PREFIX,
} from '@/utils/dockviewGroupPolicy';
import {
  LAYOUT_SLOTS,
  type LayoutArrangement,
  type LayoutZone,
} from '@/lib/layoutArrangement';
import { DEFAULT_SESSION_PANEL_WIDTH } from '@/utils/dockviewStartupSizing';

interface SerializedLeaf {
  type: 'leaf';
  data: {
    views: string[];
    activeView?: string;
    id: string;
  } & Record<string, unknown>;
  size?: number;
  visible?: boolean;
}

interface SerializedBranch {
  type: 'branch';
  data: SerializedNode[];
  size?: number;
}

type SerializedNode = SerializedLeaf | SerializedBranch;

export interface ArrangeLayoutOptions {
  /** Per-zone size hints used when the current layout has no measurement. */
  fallbackSizes?: Partial<
    Record<LayoutZone, Partial<{ width: number; height: number }>>
  >;
  /** Synthesize the session group when the layout predates it (default true). */
  ensureSessionPanel?: boolean;
  /** Visibility for a synthesized session group (default true). */
  sessionVisible?: boolean;
}

const ZONE_DEFAULT_SIZES: Record<
  LayoutZone,
  { width: number; height: number }
> = {
  dock: { width: 200, height: 220 },
  workspace: { width: 560, height: 320 },
  // Used only when neither serialized geometry nor a live-grid fallback is
  // available. Reuse the shared default instead of reviving the retired
  // 620px value during legacy-layout synthesis.
  session: { width: DEFAULT_SESSION_PANEL_WIDTH, height: 320 },
  terminal: { width: 360, height: 200 },
};

const FALLBACK_GRID_WIDTH = 1280;
const FALLBACK_GRID_HEIGHT = 800;
const CENTER_MIN_HEIGHT = 160;

function isLeafNode(node: SerializedNode): node is SerializedLeaf {
  return node.type === 'leaf';
}

export function classifyLeafZone(leaf: SerializedLeaf): LayoutZone {
  const id = leaf.data.id;
  if (id === GROUP_IDS.LEFT || id.startsWith(LEFT_GROUP_PREFIX)) {
    return 'dock';
  }
  if (id === GROUP_IDS.BOTTOM) {
    return 'terminal';
  }
  if (id === GROUP_IDS.RIGHT || id.startsWith(RIGHT_GROUP_PREFIX)) {
    return 'session';
  }
  if (id.startsWith(EDITOR_GROUP_PREFIX)) {
    return 'workspace';
  }

  const views = leaf.data.views ?? [];
  if (views.some((view) => LEFT_PANEL_IDS.has(view))) {
    return 'dock';
  }
  if (views.some((view) => BOTTOM_PANEL_IDS.has(view))) {
    return 'terminal';
  }
  if (views.some((view) => isSessionPanelId(view))) {
    return 'session';
  }
  return 'workspace';
}

function cloneLeaf(leaf: SerializedLeaf): SerializedLeaf {
  const cloned = JSON.parse(JSON.stringify(leaf)) as SerializedLeaf;
  const zone = classifyLeafZone(cloned);
  if (zone === 'workspace' || zone === 'session') {
    delete cloned.data.locked;
    delete cloned.data.hideHeader;
  }
  return cloned;
}

function collectLeaves(node: SerializedNode, out: SerializedLeaf[]): void {
  if (isLeafNode(node)) {
    out.push(node);
    return;
  }
  for (const child of node.data) {
    collectLeaves(child, out);
  }
}

function zonesInNode(node: SerializedNode): Set<LayoutZone> {
  const leaves: SerializedLeaf[] = [];
  collectLeaves(node, leaves);
  return new Set(leaves.map(classifyLeafZone));
}

interface MeasuredZoneSizes {
  widths: Partial<Record<LayoutZone, number>>;
  heights: Partial<Record<LayoutZone, number>>;
}

/**
 * Best-effort size measurement from the canonical grid shape. Columns record
 * a width for their zone; strips below the first child of a compound column
 * record a height. Anything non-canonical simply yields no measurement and
 * falls back to hints/defaults.
 */
function measureZoneSizes(
  root: SerializedNode,
  orientation: Orientation
): MeasuredZoneSizes {
  const measured: MeasuredZoneSizes = { widths: {}, heights: {} };
  if (isLeafNode(root) || orientation !== Orientation.HORIZONTAL) {
    return measured;
  }

  for (const column of root.data) {
    const zones = [...zonesInNode(column)];
    if (zones.length === 1) {
      if (typeof column.size === 'number' && column.size > 0) {
        measured.widths[zones[0]] =
          (measured.widths[zones[0]] ?? 0) + column.size;
      }
      continue;
    }

    if (isLeafNode(column) || zones.length === 0) continue;

    // Compound (center) column: width belongs to the first row's zone, and
    // each later single-zone row is a bottom strip with a height.
    column.data.forEach((row, index) => {
      const rowZones = [...zonesInNode(row)];
      if (rowZones.length !== 1) return;

      if (index === 0) {
        if (typeof column.size === 'number' && column.size > 0) {
          measured.widths[rowZones[0]] = column.size;
        }
      } else if (typeof row.size === 'number' && row.size > 0) {
        measured.heights[rowZones[0]] = row.size;
      }
    });
  }

  return measured;
}

function orthogonal(orientation: Orientation): Orientation {
  return orientation === Orientation.HORIZONTAL
    ? Orientation.VERTICAL
    : Orientation.HORIZONTAL;
}

/** Orientation of the branch that sits at `depth` under `rootOrientation`. */
function orientationAt(
  rootOrientation: Orientation,
  depth: number
): Orientation {
  return depth % 2 === 0 ? rootOrientation : orthogonal(rootOrientation);
}

interface ZonePieces {
  /** Siblings laid out along `axis`, in tree order. */
  nodes: SerializedNode[];
  axis: Orientation;
}

function cloneZoneNode(node: SerializedNode): SerializedNode {
  if (isLeafNode(node)) return cloneLeaf(node);
  return {
    type: 'branch',
    data: node.data.map(cloneZoneNode),
    ...(typeof node.size === 'number' ? { size: node.size } : {}),
  };
}

/**
 * The highest subtrees that contain only `zone`. Their nodes are the siblings
 * that share one split, and `axis` is that split's direction.
 */
function collectZonePieces(
  node: SerializedNode,
  zone: LayoutZone,
  depth: number,
  rootOrientation: Orientation
): ZonePieces | null {
  const zones = zonesInNode(node);
  if (!zones.has(zone)) return null;

  if (zones.size === 1) {
    if (isLeafNode(node)) {
      return {
        nodes: [cloneLeaf(node)],
        axis: orientationAt(rootOrientation, Math.max(depth - 1, 0)),
      };
    }
    return {
      nodes: node.data.map(cloneZoneNode),
      axis: orientationAt(rootOrientation, depth),
    };
  }

  if (isLeafNode(node)) return null;

  const childPieces = node.data
    .map((child) => collectZonePieces(child, zone, depth + 1, rootOrientation))
    .filter((pieces): pieces is ZonePieces => pieces !== null);
  if (childPieces.length === 0) return null;
  if (childPieces.length === 1) return childPieces[0];

  const axis = orientationAt(rootOrientation, depth);
  const nodes: SerializedNode[] = [];
  for (const pieces of childPieces) {
    if (pieces.nodes.length === 1 || pieces.axis === axis) {
      nodes.push(...pieces.nodes);
      continue;
    }
    nodes.push({ type: 'branch', data: pieces.nodes });
  }
  return { nodes, axis };
}

function distributeSize(nodes: SerializedNode[], size: number): void {
  const known = nodes.map((node) =>
    typeof node.size === 'number' && node.size > 0 ? node.size : 0
  );
  const knownTotal = known.reduce((sum, value) => sum + value, 0);
  nodes.forEach((node, index) => {
    node.size =
      knownTotal > 0 ? (known[index] / knownTotal) * size : size / nodes.length;
  });
}

/**
 * Place `pieces` where a branch would have orientation `slotBranchAxis`.
 * One node is used as-is. Several siblings stay on their own axis: a branch
 * when that axis matches the slot, otherwise as separate children of the
 * parent (the parent axis is the other direction).
 */
function placePieces(
  pieces: ZonePieces | null,
  slotBranchAxis: Orientation,
  size: number
): SerializedNode[] {
  if (!pieces || pieces.nodes.length === 0) return [];
  if (pieces.nodes.length === 1) {
    pieces.nodes[0].size = size;
    return pieces.nodes;
  }

  distributeSize(pieces.nodes, size);
  if (pieces.axis === slotBranchAxis) {
    return [{ type: 'branch', data: pieces.nodes, size }];
  }
  return pieces.nodes;
}

function synthesizeSessionLeaf(visible: boolean): SerializedLeaf {
  return {
    type: 'leaf',
    data: {
      views: [PANEL_IDS.AI_CHAT],
      activeView: PANEL_IDS.AI_CHAT,
      id: GROUP_IDS.RIGHT,
    },
    visible,
  };
}

/**
 * True when a serialized layout is already in the canonical shape for
 * `arrangement`, so a restore can `fromJSON` it verbatim instead of running
 * the rebuild transform. The transform re-synthesizes the grid and can only
 * approximate column widths from measurements — a lossy step (e.g. it resets
 * user-dragged widths when the editor area is collapsed) that must be
 * reserved for actual arrangement changes and legacy-layout migration, never
 * for a plain restore: a faithful restore preserves user-dragged widths,
 * group ids, visibility, and page-block split direction exactly. The dock
 * zone may be absent: it now lives in the sidebar, outside this grid.
 */
export function serializedLayoutMatchesArrangement(
  layout: SerializedDockview,
  arrangement: LayoutArrangement
): boolean {
  const root = layout.grid?.root as SerializedNode | undefined;
  if (!root || isLeafNode(root)) return false;
  const columns = root.data;
  if (!Array.isArray(columns) || columns.length === 0) return false;
  const columnZones = columns.map((column) => [...zonesInNode(column)]);
  const zones = new Set(columnZones.flat());
  if (zones.size === 1 && (zones.has('workspace') || zones.has('session'))) {
    return true;
  }
  if (layout.grid.orientation !== Orientation.HORIZONTAL) return false;
  if (
    !zones.has('dock') &&
    !zones.has('terminal') &&
    arrangement.bottom === 'terminal'
  ) {
    const order = LAYOUT_SLOTS.map((slot) => arrangement[slot]);
    return columnZones.every(
      (column, index) =>
        column.length === 1 &&
        (index === 0 ||
          order.indexOf(columnZones[index - 1][0]) <= order.indexOf(column[0]))
    );
  }

  const isExactly = (zones: LayoutZone[], expected: LayoutZone) =>
    zones.length === 1 && zones[0] === expected;
  const isCenterColumn = (zones: LayoutZone[]) =>
    zones.length > 0 &&
    zones.every(
      (zone) => zone === arrangement.center || zone === arrangement.bottom
    );

  let idx = 0;
  let leadingOppositeDockCount = 0;
  if (arrangement.right === 'dock') {
    while (idx < columnZones.length && isExactly(columnZones[idx], 'dock')) {
      leadingOppositeDockCount += 1;
      idx += 1;
    }
  }

  let leftCount = 0;
  while (
    idx < columnZones.length &&
    isExactly(columnZones[idx], arrangement.left)
  ) {
    leftCount += 1;
    idx += 1;
  }
  if (
    leadingOppositeDockCount > 0 &&
    arrangement.left !== 'dock' &&
    leftCount === 0
  ) {
    return false;
  }

  let centerCount = 0;
  let hasCenterZone = false;
  while (idx < columnZones.length && isCenterColumn(columnZones[idx])) {
    if (columnZones[idx].includes(arrangement.center)) {
      hasCenterZone = true;
    }
    centerCount += 1;
    idx += 1;
  }
  if (centerCount === 0 || !hasCenterZone) return false;

  let rightCount = 0;
  while (
    idx < columnZones.length &&
    isExactly(columnZones[idx], arrangement.right)
  ) {
    rightCount += 1;
    idx += 1;
  }

  let trailingOppositeDockCount = 0;
  if (arrangement.left === 'dock' && rightCount > 0) {
    while (idx < columnZones.length && isExactly(columnZones[idx], 'dock')) {
      trailingOppositeDockCount += 1;
      idx += 1;
    }
  }

  const hasValidRight =
    rightCount > 0 ||
    (arrangement.right === 'dock' && leadingOppositeDockCount > 0);
  return (
    (hasValidRight || trailingOppositeDockCount > 0) &&
    idx === columnZones.length
  );
}

export function arrangeSerializedLayout(
  layout: SerializedDockview,
  arrangement: LayoutArrangement,
  options?: ArrangeLayoutOptions
): SerializedDockview {
  const root = layout.grid?.root as SerializedNode | undefined;
  if (!root) return layout;

  const gridWidth =
    layout.grid.width > 0 ? layout.grid.width : FALLBACK_GRID_WIDTH;
  const gridHeight =
    layout.grid.height > 0 ? layout.grid.height : FALLBACK_GRID_HEIGHT;

  const allLeaves: SerializedLeaf[] = [];
  collectLeaves(root, allLeaves);

  const zoneLeaves: Record<LayoutZone, SerializedLeaf[]> = {
    dock: [],
    workspace: [],
    session: [],
    terminal: [],
  };
  for (const leaf of allLeaves) {
    zoneLeaves[classifyLeafZone(leaf)].push(leaf);
  }

  const panels = { ...layout.panels };
  if (
    zoneLeaves.session.length === 0 &&
    (options?.ensureSessionPanel ?? true)
  ) {
    zoneLeaves.session.push(
      synthesizeSessionLeaf(options?.sessionVisible ?? true)
    );
    if (!panels[PANEL_IDS.AI_CHAT]) {
      panels[PANEL_IDS.AI_CHAT] = {
        id: PANEL_IDS.AI_CHAT,
        contentComponent: PANEL_IDS.AI_CHAT,
        title: 'Sessions',
      };
    }
  }

  const rootOrientation = layout.grid.orientation ?? Orientation.HORIZONTAL;
  const measured = measureZoneSizes(root, rootOrientation);
  const resolveWidth = (zone: LayoutZone): number =>
    measured.widths[zone] ??
    options?.fallbackSizes?.[zone]?.width ??
    ZONE_DEFAULT_SIZES[zone].width;
  const resolveHeight = (zone: LayoutZone): number =>
    measured.heights[zone] ??
    options?.fallbackSizes?.[zone]?.height ??
    ZONE_DEFAULT_SIZES[zone].height;

  const zoneAt = (slot: (typeof LAYOUT_SLOTS)[number]): LayoutZone =>
    arrangement[slot];
  const hasZone = (zone: LayoutZone): boolean => zoneLeaves[zone].length > 0;

  // Column widths: zones simply keep their own width when slots swap — a
  // swap conserves the total, so nothing is recomputed. Only zones without
  // a width history (e.g. coming from the bottom strip) fall back to their
  // stored/default width; any resulting drift from the full grid width is
  // absorbed proportionally by dockview's layout pass.
  const leftWidth = hasZone(zoneAt('left')) ? resolveWidth(zoneAt('left')) : 0;
  const rightWidth = hasZone(zoneAt('right'))
    ? resolveWidth(zoneAt('right'))
    : 0;
  const hasCenterColumn =
    hasZone(zoneAt('center')) || hasZone(zoneAt('bottom'));
  const centerWidth = !hasCenterColumn
    ? 0
    : hasZone(zoneAt('center'))
      ? resolveWidth(zoneAt('center'))
      : Math.max(gridWidth - leftWidth - rightWidth, 0);

  let bottomHeight = hasZone(zoneAt('bottom'))
    ? resolveHeight(zoneAt('bottom'))
    : 0;
  if (bottomHeight > 0 && gridHeight - bottomHeight < CENTER_MIN_HEIGHT) {
    bottomHeight = Math.max(gridHeight - CENTER_MIN_HEIGHT, 0);
  }
  const centerHeight = gridHeight - bottomHeight;

  const piecesFor = (zone: LayoutZone): ZonePieces | null => {
    const fromTree = collectZonePieces(root, zone, 0, rootOrientation);
    if (fromTree) return fromTree;
    if (zoneLeaves[zone].length === 0) return null;
    return {
      nodes: zoneLeaves[zone].map(cloneLeaf),
      axis: Orientation.HORIZONTAL,
    };
  };

  // A branch inserted as a root column is vertical. A branch inserted as a
  // row of the center column is horizontal, because that column is itself
  // a vertical branch.
  const leftColumns = placePieces(
    piecesFor(zoneAt('left')),
    Orientation.VERTICAL,
    leftWidth
  );
  const rightColumns = placePieces(
    piecesFor(zoneAt('right')),
    Orientation.VERTICAL,
    rightWidth
  );
  const centerPieces = piecesFor(zoneAt('center'));
  const bottomPieces = piecesFor(zoneAt('bottom'));
  const hasCenter = centerPieces !== null && centerPieces.nodes.length > 0;
  const hasBottom = bottomPieces !== null && bottomPieces.nodes.length > 0;

  let centerColumns: SerializedNode[] = [];
  if (hasCenter && hasBottom) {
    centerColumns = [
      {
        type: 'branch',
        data: [
          ...placePieces(centerPieces, Orientation.HORIZONTAL, centerHeight),
          ...placePieces(bottomPieces, Orientation.HORIZONTAL, bottomHeight),
        ],
        size: centerWidth,
      },
    ];
  } else if (hasCenter) {
    centerColumns = placePieces(
      centerPieces,
      Orientation.VERTICAL,
      centerWidth
    );
  } else if (hasBottom) {
    centerColumns = placePieces(
      bottomPieces,
      Orientation.VERTICAL,
      centerWidth
    );
  }

  const columns = [...leftColumns, ...centerColumns, ...rightColumns];
  if (columns.length === 0) return layout;

  const promoteBranch = columns.length === 1 && columns[0].type === 'branch';
  const newRoot: SerializedNode = promoteBranch
    ? columns[0]
    : { type: 'branch', data: columns, size: gridHeight };
  const nextOrientation = promoteBranch
    ? Orientation.VERTICAL
    : Orientation.HORIZONTAL;

  const remainingGroupIds = new Set(
    columns.flatMap((column) => {
      const leaves: SerializedLeaf[] = [];
      collectLeaves(column, leaves);
      return leaves.map((leaf) => leaf.data.id);
    })
  );

  // Maximized locations are paths in the old tree.
  return {
    ...layout,
    grid: {
      root: newRoot as SerializedDockview['grid']['root'],
      width: gridWidth,
      height: gridHeight,
      orientation: nextOrientation,
    },
    panels,
    activeGroup:
      layout.activeGroup && remainingGroupIds.has(layout.activeGroup)
        ? layout.activeGroup
        : undefined,
  };
}
