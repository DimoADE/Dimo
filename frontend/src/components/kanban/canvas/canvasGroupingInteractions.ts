import {
  CARD_GAP,
  CARD_HEIGHT,
  CARD_WIDTH,
  DETAIL_CARD_HEIGHT,
  DETAIL_CARD_WIDTH,
  collapseNode,
  expandNode,
  createCanvasNode,
  parseCanvasNodeId,
  sizeForNode,
  type SessionCanvasNode,
} from './canvasModel';
import {
  GROUP_HEADER_HEIGHT,
  GROUP_PAD,
  GROUP_GAP,
  DEFAULT_GROUP_COLUMNS,
  groupWidthForColumns,
  groupHeightForRows,
  columnsForGroupWidth,
  rowsForGroupHeight,
  worldPosition,
  worldRect,
  isGroupNode,
  CANVAS_STACK_BAND,
  CANVAS_STACK_DRAG_BOOST,
  CANVAS_STACK_SELECT_BOOST,
  EMPTY_CHILDREN,
  CanvasNodeIndex,
  canvasNodeIndex,
  isSessionNode,
  uniqueGroupName,
  directChildren,
  nodeById,
  groupDepth,
  planSessionGrid,
  replaceNodes,
  isContainerGroup,
  movableGroupChildren,
  containerMinSize,
  childFitsInGroup,
  clampChildInGroup,
  findFreeContainerSlot,
  relayoutGroup,
  relayoutAncestors,
  groupSelection,
  detachNode,
  canAcceptGroupMember,
  attachToGroup,
  isDetachedSessionWindow,
} from './canvasGroupingCore';

const MAX_ANCESTOR_HOPS = 4;

function hasAncestorWithinDepth(
  nodes: readonly SessionCanvasNode[],
  node: SessionCanvasNode,
  ancestorId: string
): boolean {
  let parentId = node.parentId;
  if (!parentId) return false;
  const byId = canvasNodeIndex(nodes).byId;
  for (let hop = 0; hop < MAX_ANCESTOR_HOPS && parentId; hop += 1) {
    if (parentId === ancestorId) return true;
    parentId = byId.get(parentId)?.parentId ?? null;
  }
  return false;
}

export function computeOverflowHiddenIds(
  nodes: readonly SessionCanvasNode[]
): Set<string> {
  const index = canvasNodeIndex(nodes);
  const hidden = new Set<string>();
  for (const node of nodes) {
    if (!isGroupNode(node)) continue;
    const kids = index.children.get(node.id) ?? EMPTY_CHILDREN;
    if (kids.length === 0) continue;
    if (node.collapsed) {
      for (const child of kids) {
        if (isSessionNode(child) && !child.expanded) {
          hidden.add(child.id);
        }
      }
    } else if (!node.showAll) {
      const sessions = kids.filter(
        (child) => isSessionNode(child) && !child.expanded
      );
      if (sessions.length > 0) {
        const plan = planSessionGrid(sessions.length, node);
        for (let i = plan.visible; i < sessions.length; i += 1) {
          hidden.add(sessions[i]!.id);
        }
      }
    }
  }
  return hidden;
}

export function dragHitRect(
  node: SessionCanvasNode,
  world: { x: number; y: number }
): { x: number; y: number; width: number; height: number } {
  if (isSessionNode(node) && node.expanded) {
    return {
      x: world.x,
      y: world.y,
      width: CARD_WIDTH,
      height: CARD_HEIGHT,
    };
  }
  const size = sizeForNode(node);
  return {
    x: world.x,
    y: world.y,
    width: size.width,
    height: size.height,
  };
}

export type CanvasDropHint =
  | { type: 'canvas'; x: number; y: number }
  | { type: 'group'; groupId: string }
  | { type: 'same'; groupId: string }
  | {
      type: 'merge';
      targetId: string;
      rect: { x: number; y: number; width: number; height: number };
    };

export const CANVAS_DROP_HINT: CanvasDropHint = { type: 'canvas', x: 0, y: 0 };

export function dropHintsEqual(
  left: CanvasDropHint | null,
  right: CanvasDropHint | null
): boolean {
  if (left === right) return true;
  if (!left || !right) return false;
  switch (left.type) {
    case 'canvas':
      return right.type === 'canvas';
    case 'group':
      return right.type === 'group' && left.groupId === right.groupId;
    case 'same':
      return right.type === 'same' && left.groupId === right.groupId;
    case 'merge':
      return (
        right.type === 'merge' &&
        left.targetId === right.targetId &&
        left.rect.x === right.rect.x &&
        left.rect.y === right.rect.y &&
        left.rect.width === right.rect.width &&
        left.rect.height === right.rect.height
      );
  }
}

export function visualDropHint(
  hint: CanvasDropHint | null
): CanvasDropHint | null {
  if (!hint) return null;
  return hint.type === 'canvas' ? CANVAS_DROP_HINT : hint;
}

export function flowPositionToWorld(
  nodes: readonly SessionCanvasNode[],
  node: SessionCanvasNode,
  position: { x: number; y: number }
): { x: number; y: number } {
  const parent =
    node.parentId && !node.expanded
      ? nodeById(nodes, node.parentId)
      : undefined;
  if (!parent) return position;
  const origin = worldPosition(nodes, parent);
  return { x: origin.x + position.x, y: origin.y + position.y };
}

export type CanvasFlowLookups = {
  zIndex: (node: SessionCanvasNode) => number;
  groupNumber: (groupId: string) => number;
  sessionCount: (groupId: string) => number;
  isContainer: (groupId: string) => boolean;
  minSize: (groupId: string) => { width: number; height: number };
  groupRunning: (groupId: string) => boolean;
  groupReviewing: (groupId: string) => boolean;
  isOverflowHidden: (nodeId: string) => boolean;
};

export type CanvasFlowData = {
  index: CanvasNodeIndex;
  sessionCount: Map<string, number>;
  runningGroups: Set<string>;
  reviewGroups: Set<string>;
  containers: Set<string>;
  minSizes: Map<string, { width: number; height: number }>;
  overflowHiddenIds: Set<string>;
};

export function buildCanvasFlowData(
  nodes: readonly SessionCanvasNode[],
  runningSessionIds: ReadonlySet<string>,
  reviewSessionIds: ReadonlySet<string>
): CanvasFlowData {
  const index = canvasNodeIndex(nodes);
  const sessionCount = new Map<string, number>();
  const runningGroups = new Set<string>();
  const reviewGroups = new Set<string>();
  const containers = new Set<string>();
  const overflowHiddenIds = new Set<string>();

  for (const node of nodes) {
    if (isGroupNode(node)) {
      const kids = index.children.get(node.id) ?? EMPTY_CHILDREN;
      if (kids.some(isGroupNode)) containers.add(node.id);
      if (node.collapsed) {
        for (const child of kids) {
          if (isSessionNode(child) && !child.expanded) {
            overflowHiddenIds.add(child.id);
          }
        }
      } else if (!node.showAll && kids.length > 0) {
        const sessions = kids.filter(
          (child) => isSessionNode(child) && !child.expanded
        );
        if (sessions.length > 0) {
          const plan = planSessionGrid(sessions.length, node);
          for (let i = plan.visible; i < sessions.length; i += 1) {
            overflowHiddenIds.add(sessions[i]!.id);
          }
        }
      }
    }
    if (!isSessionNode(node) || (!node.sessionId && !node.panelComponent)) {
      continue;
    }
    let current = node.parentId ? index.byId.get(node.parentId) : undefined;
    let firstId: string | null = null;
    let prevId: string | null = null;
    for (
      let hop = 0;
      hop < MAX_ANCESTOR_HOPS && current && isGroupNode(current);
      hop += 1
    ) {
      if (current.id === firstId || current.id === prevId) break;
      if (firstId === null) firstId = current.id;
      prevId = current.id;
      if (!node.expanded) {
        sessionCount.set(current.id, (sessionCount.get(current.id) ?? 0) + 1);
      }
      if (node.sessionId && runningSessionIds.has(node.sessionId)) {
        runningGroups.add(current.id);
      }
      if (node.sessionId && reviewSessionIds.has(node.sessionId)) {
        reviewGroups.add(current.id);
      }
      current = current.parentId ? index.byId.get(current.parentId) : undefined;
    }
  }

  const minSizes = new Map<string, { width: number; height: number }>();
  for (const groupId of containers) {
    minSizes.set(groupId, containerMinSize(nodes, groupId));
  }

  return {
    index,
    sessionCount,
    runningGroups,
    reviewGroups,
    containers,
    minSizes,
    overflowHiddenIds,
  };
}

export function buildCanvasFlowLookups(
  nodes: readonly SessionCanvasNode[],
  options: {
    draggedId?: string | null;
    selectedIds?: ReadonlySet<string>;
    runningSessionIds?: ReadonlySet<string>;
    reviewSessionIds?: ReadonlySet<string>;
  } = {}
): CanvasFlowLookups {
  const data = buildCanvasFlowData(
    nodes,
    options.runningSessionIds ?? new Set(),
    options.reviewSessionIds ?? new Set()
  );
  return flowLookupsFromData(
    data,
    options.draggedId ?? null,
    options.selectedIds
  );
}

export function flowLookupsFromData(
  data: CanvasFlowData,
  draggedId: string | null,
  selectedIds: ReadonlySet<string> | undefined
): CanvasFlowLookups {
  const {
    index,
    sessionCount,
    runningGroups,
    reviewGroups,
    containers,
    minSizes,
    overflowHiddenIds,
  } = data;
  const draggedRoot = draggedId
    ? (index.rootOf.get(draggedId) ?? draggedId)
    : null;
  const selectedRoots = new Set<string>();
  if (selectedIds) {
    for (const id of selectedIds) {
      selectedRoots.add(index.rootOf.get(id) ?? id);
    }
  }

  return {
    zIndex(node) {
      const rootId = index.rootOf.get(node.id) ?? node.id;
      const rootIndex = index.rootIndexOf.get(rootId) ?? 0;
      const depth = index.depthOf.get(node.id) ?? 0;
      const local = isGroupNode(node)
        ? depth * 2
        : depth * 2 + (node.expanded ? 3 : 1);
      let boost = 0;
      if (draggedRoot === rootId) boost += CANVAS_STACK_DRAG_BOOST;
      if (selectedRoots.has(rootId)) boost += CANVAS_STACK_SELECT_BOOST;
      return rootIndex * CANVAS_STACK_BAND + local + boost;
    },
    groupNumber(groupId) {
      return index.groupNumberOf.get(groupId) ?? 0;
    },
    sessionCount(groupId) {
      return sessionCount.get(groupId) ?? 0;
    },
    isContainer(groupId) {
      return containers.has(groupId);
    },
    minSize(groupId) {
      return (
        minSizes.get(groupId) ?? {
          width: groupWidthForColumns(1),
          height: groupHeightForRows(1),
        }
      );
    },
    groupRunning(groupId) {
      return runningGroups.has(groupId);
    },
    groupReviewing(groupId) {
      return reviewGroups.has(groupId);
    },
    isOverflowHidden(nodeId) {
      return overflowHiddenIds.has(nodeId);
    },
  };
}

export function computeDropHint(
  nodes: readonly SessionCanvasNode[],
  draggedId: string,
  world: { x: number; y: number }
): CanvasDropHint {
  const dragged = nodeById(nodes, draggedId);
  if (!dragged) return { type: 'canvas', x: world.x, y: world.y };
  const hit = dragHitRect(dragged, world);
  const cx = hit.x + hit.width / 2;
  const cy = hit.y + hit.height / 2;
  const contains = (rect: {
    x: number;
    y: number;
    width: number;
    height: number;
  }) =>
    cx >= rect.x &&
    cx <= rect.x + rect.width &&
    cy >= rect.y &&
    cy <= rect.y + rect.height;

  let groupHit: SessionCanvasNode | undefined;
  let bestDepth = -1;
  for (const node of nodes) {
    if (!isGroupNode(node) || node.id === draggedId || node.collapsed) continue;
    if (hasAncestorWithinDepth(nodes, node, draggedId)) continue;
    const rect = worldRect(nodes, node);
    if (!contains(rect) && overlapRatio(hit, rect) < 0.18) continue;
    const isCurrentParent = dragged.parentId === node.id;
    if (!isCurrentParent && !canAcceptGroupMember(nodes, draggedId, node.id)) {
      continue;
    }
    const depth = groupDepth(nodes, node.id);
    if (!groupHit || depth > bestDepth) {
      groupHit = node;
      bestDepth = depth;
    }
  }
  if (groupHit) {
    if (dragged.parentId === groupHit.id) {
      return { type: 'same', groupId: groupHit.id };
    }
    return { type: 'group', groupId: groupHit.id };
  }

  if (isSessionNode(dragged) && !dragged.expanded) {
    let pin: SessionCanvasNode | undefined;
    for (const node of nodes) {
      if (node.id === draggedId || !isSessionNode(node) || node.expanded) {
        continue;
      }
      if (
        node.parentId ||
        (Boolean(node.sessionId) && node.sessionId === dragged.sessionId)
      ) {
        continue;
      }
      const rect = worldRect(nodes, node);
      if (!contains(rect)) continue;
      pin = node;
    }
    if (pin) {
      const rect = worldRect(nodes, pin);
      return {
        type: 'merge',
        targetId: pin.id,
        rect: {
          x: rect.x - GROUP_PAD,
          y: rect.y - GROUP_HEADER_HEIGHT - GROUP_PAD,
          width: groupWidthForColumns(DEFAULT_GROUP_COLUMNS),
          height: groupHeightForRows(1),
        },
      };
    }
  }

  return { type: 'canvas', x: world.x, y: world.y };
}

export function previewCanvasDrop(
  nodes: readonly SessionCanvasNode[],
  draggedId: string | null,
  hint: CanvasDropHint | null
): SessionCanvasNode[] {
  if (!draggedId || !hint) return nodes as SessionCanvasNode[];
  const dragged = nodeById(nodes, draggedId);
  if (!dragged || !isSessionNode(dragged) || dragged.expanded) {
    return nodes as SessionCanvasNode[];
  }

  let next = nodes as SessionCanvasNode[];
  const sourceId = dragged.parentId;
  if (hint.type === 'group' && hint.groupId !== sourceId) {
    next = relayoutGroup(next, hint.groupId, { extraSlots: 1 });
  }
  if (
    sourceId &&
    hint.type !== 'same' &&
    !(hint.type === 'group' && hint.groupId === sourceId)
  ) {
    next = relayoutGroup(next, sourceId, {
      hideChildIds: new Set([draggedId]),
    });
  }
  return next;
}

export function nextOpenCardSlot(
  nodes: readonly SessionCanvasNode[],
  groupId: string
): { x: number; y: number } | null {
  const group = nodeById(nodes, groupId);
  if (!group || !isGroupNode(group) || group.collapsed) return null;
  if (isContainerGroup(nodes, groupId)) {
    const others = movableGroupChildren(nodes, groupId, new Set());
    return findFreeContainerSlot(group, others, {
      width: CARD_WIDTH,
      height: CARD_HEIGHT,
    });
  }
  const sessions = directChildren(nodes, groupId).filter(
    (node) => isSessionNode(node) && !node.expanded
  );
  const plan = planSessionGrid(sessions.length + 1, group);
  if (sessions.length >= plan.columns * plan.rows) return null;

  const index = sessions.length;
  return {
    x: GROUP_PAD + (index % plan.columns) * (CARD_WIDTH + GROUP_GAP),
    y:
      GROUP_HEADER_HEIGHT +
      GROUP_PAD +
      Math.floor(index / plan.columns) * (CARD_HEIGHT + GROUP_GAP),
  };
}

export function applyDropHint(
  nodes: readonly SessionCanvasNode[],
  draggedId: string,
  hint: CanvasDropHint
): SessionCanvasNode[] {
  switch (hint.type) {
    case 'same':
      if (isContainerGroup(nodes, hint.groupId)) {
        const host = nodeById(nodes, hint.groupId);
        if (!host) return [...nodes];
        const updates = new Map<string, SessionCanvasNode>();
        for (const child of movableGroupChildren(
          nodes,
          hint.groupId,
          new Set()
        )) {
          const clamped = clampChildInGroup(host, child);
          if (clamped.x !== child.x || clamped.y !== child.y) {
            updates.set(child.id, { ...child, ...clamped });
          }
        }
        return replaceNodes(nodes, updates);
      }
      return relayoutGroup(nodes, hint.groupId);
    case 'group':
      return attachToGroup(nodes, draggedId, hint.groupId);
    case 'merge':
      return groupSelection(nodes, new Set([draggedId, hint.targetId]));
    case 'canvas':
      return detachNode(nodes, draggedId, { x: hint.x, y: hint.y });
  }
}

export type GroupResizeAxis = 'x' | 'y' | 'xy';

export type GroupResizeOrigin = {
  width: number;
  height: number;
  axis?: GroupResizeAxis;
};

const RESIZE_AXIS_DEADZONE_PX = 3;

export function inferGroupResizeAxis(
  origin: GroupResizeOrigin,
  geometry: { width: number; height: number }
): GroupResizeAxis | undefined {
  if (origin.axis) return origin.axis;
  const dw = Math.abs(geometry.width - origin.width);
  const dh = Math.abs(geometry.height - origin.height);
  if (dw < RESIZE_AXIS_DEADZONE_PX && dh < RESIZE_AXIS_DEADZONE_PX) {
    return undefined;
  }
  if (dw >= RESIZE_AXIS_DEADZONE_PX && dh >= RESIZE_AXIS_DEADZONE_PX) {
    return 'xy';
  }
  return dw > dh ? 'x' : 'y';
}

function containerPackAxis(
  origin: GroupResizeOrigin,
  geometry: { width: number; height: number },
  nextSize: { width: number; height: number }
): 'x' | 'y' {
  const axis = inferGroupResizeAxis(origin, geometry);
  if (axis === 'y') return 'y';
  if (axis === 'x') return 'x';
  const shrinkX = origin.width - nextSize.width;
  const shrinkY = origin.height - nextSize.height;
  return shrinkY > shrinkX ? 'y' : 'x';
}

function resizeContainerFrame(
  nodes: readonly SessionCanvasNode[],
  groupId: string,
  geometry: { x: number; y: number; width: number; height: number },
  origin: GroupResizeOrigin | undefined
): SessionCanvasNode[] {
  const group = nodeById(nodes, groupId);
  if (!group || !isGroupNode(group)) return [...nodes];
  const min = containerMinSize(nodes, groupId);
  const width = Math.max(geometry.width, min.width);
  const height = Math.max(geometry.height, min.height);
  const positioned = nodes.map((node) =>
    node.id === groupId ? { ...node, x: geometry.x, y: geometry.y } : node
  );
  const children = movableGroupChildren(positioned, groupId, new Set());
  const allFit = children.every((child) =>
    childFitsInGroup({ width, height }, child)
  );
  if (allFit) {
    const next = positioned.map((node) =>
      node.id === groupId ? { ...node, width, height } : node
    );
    return group.parentId ? relayoutAncestors(next, group.parentId) : next;
  }

  const packAxis = containerPackAxis(origin ?? group, geometry, {
    width,
    height,
  });
  const liveFrame = packAxis === 'x' ? { width } : { height };
  const laidOut = relayoutGroup(positioned, groupId, { packAxis, liveFrame });
  const parentId = nodeById(laidOut, groupId)?.parentId ?? null;
  return parentId ? relayoutAncestors(laidOut, parentId) : laidOut;
}

function applyGroupResize(
  nodes: readonly SessionCanvasNode[],
  groupId: string,
  geometry: { x: number; y: number; width: number; height: number },
  origin: GroupResizeOrigin | undefined,
  mode: 'live' | 'commit'
): SessionCanvasNode[] {
  const group = nodeById(nodes, groupId);
  if (!group || !isGroupNode(group) || group.collapsed) return [...nodes];
  if (isContainerGroup(nodes, groupId)) {
    return resizeContainerFrame(nodes, groupId, geometry, origin);
  }
  const start = origin ?? group;
  const axis = inferGroupResizeAxis(start, geometry);
  const columns = columnsForGroupWidth(
    Math.max(geometry.width, groupWidthForColumns(1))
  );
  const rows = rowsForGroupHeight(
    Math.max(geometry.height, groupHeightForRows(1))
  );
  let manualColumns = group.manualColumns;
  let manualRows = group.manualRows;
  if (axis === 'x') {
    manualColumns = columns;
    manualRows = undefined;
  } else if (axis === 'y') {
    manualRows = rows;
    manualColumns = undefined;
  } else if (axis === 'xy') {
    manualColumns = columns;
    manualRows = rows;
  }
  const next = nodes.map((node) =>
    node.id === groupId
      ? {
          ...node,
          x: geometry.x,
          y: geometry.y,
          manualColumns,
          manualRows,
        }
      : node
  );
  if (mode === 'live') {
    const liveFrame =
      axis === 'x'
        ? { width: Math.max(geometry.width, groupWidthForColumns(1)) }
        : axis === 'y'
          ? { height: Math.max(geometry.height, groupHeightForRows(1)) }
          : {
              width: Math.max(geometry.width, groupWidthForColumns(1)),
              height: Math.max(geometry.height, groupHeightForRows(1)),
            };
    const laidOut = relayoutGroup(next, groupId, { liveFrame });
    const parentId = nodeById(laidOut, groupId)?.parentId ?? null;
    return parentId ? relayoutAncestors(laidOut, parentId) : laidOut;
  }
  return relayoutAncestors(next, groupId);
}

export function resizeGroupFrame(
  nodes: readonly SessionCanvasNode[],
  groupId: string,
  geometry: { x: number; y: number; width: number; height: number },
  origin?: GroupResizeOrigin
): SessionCanvasNode[] {
  return applyGroupResize(nodes, groupId, geometry, origin, 'commit');
}

export function previewGroupFrame(
  nodes: readonly SessionCanvasNode[],
  groupId: string,
  geometry: { x: number; y: number; width: number; height: number },
  origin?: GroupResizeOrigin
): SessionCanvasNode[] {
  return applyGroupResize(nodes, groupId, geometry, origin, 'live');
}

export function toggleGroupCollapsed(
  nodes: readonly SessionCanvasNode[],
  groupId: string
): SessionCanvasNode[] {
  const group = nodeById(nodes, groupId);
  if (!group || !isGroupNode(group)) return [...nodes];
  const next = nodes.map((node) =>
    node.id === groupId ? { ...node, collapsed: !node.collapsed } : node
  );
  return relayoutAncestors(next, groupId);
}

export function overlapRatio(
  a: { x: number; y: number; width: number; height: number },
  b: { x: number; y: number; width: number; height: number }
): number {
  const overlapX = Math.max(
    0,
    Math.min(a.x + a.width, b.x + b.width) - Math.max(a.x, b.x)
  );
  const overlapY = Math.max(
    0,
    Math.min(a.y + a.height, b.y + b.height) - Math.max(a.y, b.y)
  );
  const overlap = overlapX * overlapY;
  if (overlap <= 0) return 0;
  return overlap / Math.min(a.width * a.height, b.width * b.height);
}

export function hitTestNode(
  nodes: readonly SessionCanvasNode[],
  dragged: { x: number; y: number; width: number; height: number },
  excludeId?: string
): SessionCanvasNode | undefined {
  let best: SessionCanvasNode | undefined;
  let bestScore = 0.18;
  for (const node of nodes) {
    if (excludeId && node.id === excludeId) continue;
    if (excludeId && hasAncestorWithinDepth(nodes, node, excludeId)) continue;
    if (isSessionNode(node) && node.expanded) continue;
    if (isOverflowHidden(nodes, node)) continue;
    const size = sizeForNode(node);
    const rect = worldRect(nodes, node);
    const score = overlapRatio(dragged, {
      x: rect.x,
      y: rect.y,
      width: size.width,
      height: size.height,
    });
    const preferCard =
      best && isGroupNode(best) && isSessionNode(node) ? 0.02 : 0;
    if (score + preferCard > bestScore) {
      best = node;
      bestScore = score;
    }
  }
  return best;
}

export interface FlowGeometryChange {
  id: string;
  type: string;
  position?: { x: number; y: number };
  dimensions?: { width: number; height: number };
  dragging?: boolean;
}

export function applyFlowGeometryChanges(
  nodes: readonly SessionCanvasNode[],
  changes: readonly FlowGeometryChange[]
): SessionCanvasNode[] {
  let next = nodes as SessionCanvasNode[];
  let mutated = false;

  const write = (updated: SessionCanvasNode[]) => {
    next = updated;
    mutated = true;
  };

  const moving = new Set<string>();
  for (const change of changes) {
    if (change.type !== 'position' || !change.position) continue;
    if (change.dragging === false) continue;
    const id = parseCanvasNodeId(change.id);
    if (id) moving.add(id);
  }

  for (const change of changes) {
    if (change.type !== 'position' && change.type !== 'dimensions') continue;
    const instanceId = parseCanvasNodeId(change.id);
    if (!instanceId) continue;
    const current = nodeById(next, instanceId);
    if (!current) continue;

    if (change.type === 'dimensions') continue;
    if (change.type === 'position' && change.dragging === false) continue;
    if (isGroupNode(current) && change.dragging !== true) {
      continue;
    }

    if (change.type === 'position' && change.position) {
      if (isAncestorMoving(next, current, instanceId, moving)) continue;
      const x = change.position.x;
      const y = change.position.y;
      if (x === current.x && y === current.y) continue;
      write(
        next.map((node) => (node.id === instanceId ? { ...node, x, y } : node))
      );
    }
  }

  return mutated ? next : (nodes as SessionCanvasNode[]);
}

function isAncestorMoving(
  nodes: readonly SessionCanvasNode[],
  current: SessionCanvasNode,
  instanceId: string,
  moving: ReadonlySet<string>
): boolean {
  if (moving.size === 0) return false;
  let parentId = current.parentId;
  if (!parentId) return false;
  const byId = canvasNodeIndex(nodes).byId;
  for (let hop = 0; hop < MAX_ANCESTOR_HOPS && parentId; hop += 1) {
    if (parentId !== instanceId && moving.has(parentId)) return true;
    parentId = byId.get(parentId)?.parentId ?? null;
  }
  return false;
}

export function dragOverlayFromPositionChanges(
  nodes: readonly SessionCanvasNode[],
  changes: readonly FlowGeometryChange[],
  previous: ReadonlyMap<string, { x: number; y: number }>,
  snap: { dx: number; dy: number } = { dx: 0, dy: 0 }
): ReadonlyMap<string, { x: number; y: number }> {
  const moving = new Set<string>();
  for (const change of changes) {
    if (change.type !== 'position' || !change.position) continue;
    if (change.dragging !== true) continue;
    const id = parseCanvasNodeId(change.id);
    if (id) moving.add(id);
  }

  let next: Map<string, { x: number; y: number }> | null = null;
  for (const change of changes) {
    if (change.type !== 'position' || !change.position) continue;
    if (change.dragging !== true) continue;
    const instanceId = parseCanvasNodeId(change.id);
    if (!instanceId) continue;
    const current = nodeById(nodes, instanceId);
    if (!current) continue;
    if (isAncestorMoving(nodes, current, instanceId, moving)) continue;
    const x = change.position.x + snap.dx;
    const y = change.position.y + snap.dy;
    const prev = (next ?? previous).get(instanceId);
    if (prev && prev.x === x && prev.y === y) continue;
    next ??= new Map(previous);
    next.set(instanceId, { x, y });
  }
  return next ?? previous;
}

export function applyAlignmentDeltaToOverlay(
  overlay: ReadonlyMap<string, { x: number; y: number }>,
  snap: { dx: number; dy: number }
): ReadonlyMap<string, { x: number; y: number }> {
  if (overlay.size === 0 || (snap.dx === 0 && snap.dy === 0)) {
    return overlay;
  }
  const next = new Map<string, { x: number; y: number }>();
  for (const [id, pos] of overlay) {
    next.set(id, { x: pos.x + snap.dx, y: pos.y + snap.dy });
  }
  return next;
}

export function applyDragOverlayToCanvasNodes(
  nodes: readonly SessionCanvasNode[],
  overlay: ReadonlyMap<string, { x: number; y: number }>
): SessionCanvasNode[] {
  if (overlay.size === 0) return nodes as SessionCanvasNode[];
  let mutated = false;
  const next = nodes.map((node) => {
    const pos = overlay.get(node.id);
    if (!pos || (pos.x === node.x && pos.y === node.y)) return node;
    mutated = true;
    return { ...node, x: pos.x, y: pos.y };
  });
  return mutated ? next : (nodes as SessionCanvasNode[]);
}

export function placeDetachedWindow(
  nodes: readonly SessionCanvasNode[],
  sourceId: string
): SessionCanvasNode[] {
  const source = nodeById(nodes, sourceId);
  if (
    !source ||
    !isSessionNode(source) ||
    (!source.sessionId && !source.panelComponent)
  ) {
    return [...nodes];
  }
  const parent = source.parentId ? nodeById(nodes, source.parentId) : undefined;
  const parentWorld = parent ? worldPosition(nodes, parent) : null;
  const originX =
    parent && parentWorld
      ? parentWorld.x + parent.width + CARD_GAP
      : source.x + CARD_WIDTH + CARD_GAP;
  const originY = parentWorld ? parentWorld.y : source.y;
  const windowNode: SessionCanvasNode = {
    ...createCanvasNode(source.sessionId, {
      x: originX,
      y: originY,
    }),
    name: source.name,
    ...(source.panelId ? { panelId: source.panelId } : {}),
    ...(source.panelComponent ? { panelComponent: source.panelComponent } : {}),
    ...(source.panelTitle !== undefined
      ? { panelTitle: source.panelTitle }
      : {}),
    ...(source.panelParams ? { panelParams: { ...source.panelParams } } : {}),
    expanded: true,
    openedFromId: source.id,
    width: DETAIL_CARD_WIDTH,
    height: DETAIL_CARD_HEIGHT,
  };
  return [...nodes, windowNode];
}

function withoutSessionWindows(
  nodes: readonly SessionCanvasNode[],
  sessionId: string,
  keepId?: string
): SessionCanvasNode[] {
  if (!sessionId) return [...nodes];
  return nodes
    .filter((node) => {
      if (node.id === keepId) return true;
      if (
        !isSessionNode(node) ||
        node.sessionId !== sessionId ||
        !node.expanded
      ) {
        return true;
      }
      return !node.openedFromId;
    })
    .map((node) =>
      node.id !== keepId &&
      isSessionNode(node) &&
      node.sessionId === sessionId &&
      node.expanded
        ? collapseNode(node)
        : node
    );
}

export function openSessionWindow(
  nodes: readonly SessionCanvasNode[],
  cardId: string
): SessionCanvasNode[] {
  const card = nodeById(nodes, cardId);
  if (
    !card ||
    !isSessionNode(card) ||
    (!card.sessionId && !card.panelComponent)
  ) {
    return [...nodes];
  }
  if (card.expanded) return [...nodes];

  const existingDetached = nodes.find(
    (node) =>
      isSessionNode(node) &&
      node.expanded &&
      Boolean(node.openedFromId) &&
      (card.sessionId
        ? node.sessionId === card.sessionId
        : node.openedFromId === card.id)
  );
  if (card.parentId) {
    if (existingDetached) return [...nodes];
    return placeDetachedWindow(
      card.sessionId ? withoutSessionWindows(nodes, card.sessionId) : nodes,
      cardId
    );
  }

  const baseNodes = card.sessionId
    ? withoutSessionWindows(nodes, card.sessionId, cardId)
    : [...nodes];
  return baseNodes.map((node) =>
    node.id === cardId ? expandNode(node) : node
  );
}


export function closeSessionWindow(
  nodes: readonly SessionCanvasNode[],
  instanceId: string
): SessionCanvasNode[] {
  const current = nodeById(nodes, instanceId);
  if (!current || !isSessionNode(current) || !current.expanded) {
    return [...nodes];
  }
  if (isDetachedSessionWindow(current)) {
    return nodes.filter((node) => node.id !== instanceId);
  }
  return nodes.map((node) =>
    node.id === instanceId ? collapseNode(node) : node
  );
}

export function toggleGroupShowAll(
  nodes: readonly SessionCanvasNode[],
  groupId: string
): SessionCanvasNode[] {
  const group = nodeById(nodes, groupId);
  if (!group || !isGroupNode(group)) return [...nodes];
  const next = nodes.map((node) =>
    node.id === groupId ? { ...node, showAll: !node.showAll } : node
  );
  return relayoutGroup(next, groupId);
}

export function renameGroup(
  nodes: readonly SessionCanvasNode[],
  groupId: string,
  name: string
): SessionCanvasNode[] {
  return nodes.map((node) =>
    node.id === groupId
      ? { ...node, name: uniqueGroupName(name, nodes, groupId) }
      : node
  );
}

export function isOverflowHidden(
  nodes: readonly SessionCanvasNode[],
  node: SessionCanvasNode
): boolean {
  if (!node.parentId || isGroupNode(node) || node.expanded) return false;
  const parent = nodeById(nodes, node.parentId);
  if (!parent) return false;
  if (parent.collapsed) return true;
  if (parent.showAll) return false;
  const sessions = directChildren(nodes, parent.id).filter(
    (child) => isSessionNode(child) && !child.expanded
  );
  const plan = planSessionGrid(sessions.length, parent);
  return sessions.findIndex((child) => child.id === node.id) >= plan.visible;
}

