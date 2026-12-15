import type { Node } from '@xyflow/react';
import type { KanbanProjectSessionRecord } from '@/hooks/useKanbanProjectSessions';
import { cn } from '@/lib/utils';
import {
  findEmptyCanvasPlacement,
  isGroupNode,
  isSessionNode,
  nextOpenCardSlot,
  nodeById,
  planSessionGrid,
  worldRect,
  type CanvasDropHint,
  type CanvasFlowLookups,
} from '../canvasGrouping';
import {
  applyDragOverlayToFlowNode,
  CANVAS_HANDLE_SIDES,
  canvasNodeId,
  canvasWindowSlotIndex,
  DRAG_HANDLE_SELECTOR,
  flowNodeBox,
  handleAnchor,
  isPanelCanvasNode,
  sizeForNode,
  type CanvasHandleSide,
  type SessionCanvasNode,
} from '../canvasModel';

export function dropHintStructureKey(hint: CanvasDropHint | null): string {
  if (!hint) return '';
  if (hint.type === 'group' || hint.type === 'same') {
    return `${hint.type}:${hint.groupId}`;
  }
  if (hint.type === 'merge') return `merge:${hint.targetId}`;
  return hint.type;
}

export function publishCanvasDragPositions(
  store: {
    getState: () => {
      nodes?: Node[];
      setNodes?: (nodes: Node[]) => void;
    };
  },
  overlay: ReadonlyMap<string, { x: number; y: number }>
) {
  if (overlay.size === 0) return;
  const state = store.getState();
  if (!state.setNodes || !state.nodes || state.nodes.length === 0) return;
  let changed = false;
  const next = state.nodes.map((node) => {
    const updated = applyDragOverlayToFlowNode(node, overlay);
    if (updated !== node) changed = true;
    return updated;
  });
  if (changed) state.setNodes(next);
}

export function toFlowNode(
  node: SessionCanvasNode,
  nodes: readonly SessionCanvasNode[],
  lookups: CanvasFlowLookups,
  selectedIds: ReadonlySet<string>,
  dropHint: CanvasDropHint | null,
  windowSessionIds: readonly string[] | ReadonlyMap<string, number>,
  runningSessionIds: ReadonlySet<string>
): Node {
  const size = sizeForNode(node);
  const parent =
    node.parentId && !node.expanded
      ? nodeById(nodes, node.parentId)
      : undefined;
  const position = { x: node.x, y: node.y };
  const isDropTarget =
    dropHint?.type === 'group' && dropHint.groupId === node.id;
  const zIndex = lookups.zIndex(node);
  if (isGroupNode(node)) {
    const count = lookups.sessionCount(node.id);
    const plan = planSessionGrid(count, node);
    const placeholder = isDropTarget ? nextOpenCardSlot(nodes, node.id) : null;
    const min = lookups.minSize(node.id);
    return {
      id: canvasNodeId(node.id),
      type: 'sessionGroup',
      position,
      ...flowNodeBox(size),
      selected: selectedIds.has(node.id),
      parentId: parent ? canvasNodeId(parent.id) : undefined,
      className: cn(
        'canvas-group-flow-node',
        isDropTarget && 'canvas-drop-target'
      ),
      zIndex,
      data: {
        instanceId: node.id,
        name: node.name,
        index: lookups.groupNumber(node.id),
        count,
        overflow: plan.overflow,
        placeholderX: placeholder?.x,
        placeholderY: placeholder?.y,
        showAll: node.showAll,
        collapsed: node.collapsed === true,
        isRunning: lookups.groupRunning(node.id),
        isReviewing: lookups.groupReviewing(node.id),
        minWidth: min.width,
        minHeight: min.height,
      },
    };
  }
  const slotIndex = node.sessionId
    ? canvasWindowSlotIndex(node.sessionId, windowSessionIds)
    : null;
  return {
    id: canvasNodeId(node.id),
    type: node.expanded ? 'sessionDetail' : 'sessionCard',
    position,
    ...flowNodeBox(size),
    selected: selectedIds.has(node.id),
    parentId: parent ? canvasNodeId(parent.id) : undefined,
    hidden: lookups.isOverflowHidden(node.id),
    dragHandle: node.expanded ? DRAG_HANDLE_SELECTOR : undefined,
    className: isDropTarget ? 'canvas-drop-target' : undefined,
    zIndex,
    data: {
      sessionId: node.sessionId,
      instanceId: node.id,
      slotIndex,
      isRunning: Boolean(
        node.sessionId && runningSessionIds.has(node.sessionId)
      ),
      panelId: node.panelId,
      panelComponent: node.panelComponent,
      panelTitle: node.panelTitle ?? node.name,
      panelParams: node.panelParams,
    },
  };
}

export function nearestHandleSide(
  rect: { x: number; y: number; width: number; height: number },
  point: { x: number; y: number }
): CanvasHandleSide {
  let bestSide: CanvasHandleSide = 'left';
  let bestDist = Number.POSITIVE_INFINITY;
  for (const side of CANVAS_HANDLE_SIDES) {
    const anchor = handleAnchor(rect, side);
    const dist = Math.hypot(point.x - anchor.x, point.y - anchor.y);
    if (dist < bestDist) {
      bestDist = dist;
      bestSide = side;
    }
  }
  return bestSide;
}

export function childPlacementNearParent(
  nodes: readonly SessionCanvasNode[],
  parentNode: SessionCanvasNode,
  size: { width: number; height: number }
): { x: number; y: number } {
  const parentRect = worldRect(nodes, parentNode);
  const preferred = {
    x: parentRect.x + parentRect.width + 24,
    y: parentRect.y,
  };
  return findEmptyCanvasPlacement(nodes, size, preferred);
}

export function sortCanvasNodesList(
  items: readonly SessionCanvasNode[],
  by: 'type' | 'name' | 'ActiveTime',
  sessionsById: ReadonlyMap<string, KanbanProjectSessionRecord>
): SessionCanvasNode[] {
  return [...items].sort((a, b) => {
    if (by === 'type') {
      const typeA = isPanelCanvasNode(a)
        ? (a.panelComponent ?? '')
        : isGroupNode(a)
          ? 'group'
          : 'session';
      const typeB = isPanelCanvasNode(b)
        ? (b.panelComponent ?? '')
        : isGroupNode(b)
          ? 'group'
          : 'session';
      return typeA.localeCompare(typeB);
    }
    if (by === 'name') {
      const nameA = isPanelCanvasNode(a)
        ? (a.panelTitle ?? a.panelComponent ?? '')
        : isGroupNode(a)
          ? (a.name ?? '')
          : (sessionsById.get(a.sessionId)?.fullName ?? a.sessionId);
      const nameB = isPanelCanvasNode(b)
        ? (b.panelTitle ?? b.panelComponent ?? '')
        : isGroupNode(b)
          ? (b.name ?? '')
          : (sessionsById.get(b.sessionId)?.fullName ?? b.sessionId);
      return nameA.localeCompare(nameB);
    }
    const timeA = isSessionNode(a)
      ? new Date(sessionsById.get(a.sessionId)?.updatedAt ?? 0).getTime()
      : 0;
    const timeB = isSessionNode(b)
      ? new Date(sessionsById.get(b.sessionId)?.updatedAt ?? 0).getTime()
      : 0;
    return timeB - timeA;
  });
}

export const INTERACTIVE_ANCESTOR_SELECTOR = [
  'input',
  'textarea',
  'select',
  'button',
  'a[href]',
  '[contenteditable=""]',
  '[contenteditable="true"]',
  '[contenteditable="plaintext-only"]',
  '[role="textbox"]',
  '[role="combobox"]',
  '[role="searchbox"]',
  '[role="spinbutton"]',
  '[role="button"]',
  '[role="menuitem"]',
  '[role="option"]',
  '[role="tab"]',
  '[role="switch"]',
  '[role="checkbox"]',
  '[role="radio"]',
  '[role="slider"]',
  '[role="listbox"]',
  '[role="dialog"]',
  '[role="alertdialog"]',
  '[role="menu"]',
  '[data-radix-popper-content-wrapper]',
  '.canvas-session-window',
  '.session-canvas-floating-panel',
  '[data-testid="canvas-creation-panel"]',
].join(', ');

const CANVAS_NODE_SURFACE_SELECTOR = [
  '.canvas-session-card .session-hub-card',
  '.canvas-session-group .canvas-card-drag-handle > button',
].join(', ');

export function isCanvasShortcutBlockedByTarget(target: HTMLElement): boolean {
  if (target.isContentEditable) return true;
  const interactive = target.closest(INTERACTIVE_ANCESTOR_SELECTOR);
  if (!interactive) return false;
  return !interactive.matches(CANVAS_NODE_SURFACE_SELECTOR);
}

export function isCanvasSurfaceVisible(surface: HTMLElement): boolean {
  if (!surface.isConnected) return false;
  if (
    typeof surface.checkVisibility === 'function' &&
    !surface.checkVisibility({ checkVisibilityCSS: true })
  ) {
    return false;
  }
  for (let el: HTMLElement | null = surface; el; el = el.parentElement) {
    if (
      el.hidden ||
      el.hasAttribute('inert') ||
      (el as HTMLElement & { inert?: boolean }).inert === true ||
      el.getAttribute('aria-hidden') === 'true'
    ) {
      return false;
    }
    const style = window.getComputedStyle(el);
    if (
      style.display === 'none' ||
      style.visibility === 'hidden' ||
      style.visibility === 'collapse'
    ) {
      return false;
    }
  }
  return true;
}
