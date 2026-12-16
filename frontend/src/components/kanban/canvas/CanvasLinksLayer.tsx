import {
  memo,
  useEffect,
  useMemo,
  useState,
  useSyncExternalStore,
} from 'react';
import { ViewportPortal } from '@xyflow/react';
import { X } from 'lucide-react';
import { cn } from '@/lib/utils';
import { MAX_GROUP_DEPTH } from './canvasGrouping';
import {
  CARD_HEIGHT,
  handleAnchor,
  sizeForNode,
  type CanvasHandleSide,
  type SessionCanvasLink,
  type SessionCanvasNode,
} from './canvasModel';

export type CanvasDragOverlayMap = ReadonlyMap<
  string,
  { x: number; y: number }
>;

export interface CanvasDragOverlayStore {
  getSnapshot: () => CanvasDragOverlayMap;
  subscribe: (listener: () => void) => () => void;
}

export interface CanvasConnectingState {
  sourceId: string;
  sourceHandle: CanvasHandleSide;
  currentFlowPoint: { x: number; y: number };
  hoveredTarget: { nodeId: string; side: CanvasHandleSide } | null;
}

export interface CanvasConnectingStateStore {
  getSnapshot: () => CanvasConnectingState | null;
  subscribe: (listener: () => void) => () => void;
}

export type ConnectingStateStore = CanvasConnectingStateStore;

const NOOP_CONNECTING_STATE_STORE: CanvasConnectingStateStore = {
  getSnapshot: () => null,
  subscribe: () => () => {},
};

export interface CanvasLinksLayerProps {
  activeCanvasId: string;
  layoutNodes: readonly SessionCanvasNode[];
  dragOverlayStore: CanvasDragOverlayStore;
  sessionLinks: readonly SessionCanvasLink[];
  connectingState?: CanvasConnectingState | null;
  connectingStore?: CanvasConnectingStateStore;
  disconnectLinkLabel: string;
  onDisconnectLink: (link: SessionCanvasLink) => void;
}

function worldRectWithOverlay(
  nodeMap: ReadonlyMap<string, SessionCanvasNode>,
  dragOverlay: CanvasDragOverlayMap,
  node: SessionCanvasNode
): { x: number; y: number; width: number; height: number } {
  const size = sizeForNode(node);
  const firstPos = dragOverlay.get(node.id);
  let x = firstPos ? firstPos.x : node.x;
  let y = firstPos ? firstPos.y : node.y;
  let curr: SessionCanvasNode | undefined = node;
  for (let hop = 0; hop < MAX_GROUP_DEPTH; hop += 1) {
    if (!curr.parentId || curr.expanded) break;
    const parent = nodeMap.get(curr.parentId);
    if (!parent) break;
    const parentPos = dragOverlay.get(parent.id);
    x += parentPos ? parentPos.x : parent.x;
    y += parentPos ? parentPos.y : parent.y;
    curr = parent;
  }
  return { x, y, width: size.width, height: size.height };
}

function linkAnchor(
  nodeMap: ReadonlyMap<string, SessionCanvasNode>,
  dragOverlay: CanvasDragOverlayMap,
  node: SessionCanvasNode,
  side?: CanvasHandleSide
): { x: number; y: number } {
  const rect = worldRectWithOverlay(nodeMap, dragOverlay, node);
  if (side) {
    return handleAnchor(rect, side);
  }
  if (node.expanded) {
    return { x: rect.x + rect.width / 2, y: rect.y + CARD_HEIGHT / 2 };
  }
  return { x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 };
}

/**
 * Renders session links and in-progress handle connection previews in their
 * own subscription boundary so live node-drag position overlays and link hover
 * states never re-render the entire SessionCanvasFlow tree.
 */
export const CanvasLinksLayer = memo(function CanvasLinksLayer({
  activeCanvasId,
  layoutNodes,
  dragOverlayStore,
  sessionLinks,
  connectingState,
  connectingStore,
  disconnectLinkLabel,
  onDisconnectLink,
}: CanvasLinksLayerProps) {
  const dragOverlay = useSyncExternalStore(
    dragOverlayStore.subscribe,
    dragOverlayStore.getSnapshot,
    dragOverlayStore.getSnapshot
  );
  const activeConnectingStore = connectingStore ?? NOOP_CONNECTING_STATE_STORE;
  const storeConnectingState = useSyncExternalStore(
    activeConnectingStore.subscribe,
    activeConnectingStore.getSnapshot,
    activeConnectingStore.getSnapshot
  );
  const activeConnectingState = connectingStore
    ? storeConnectingState
    : (connectingState ?? null);
  const [hoveredLinkId, setHoveredLinkId] = useState<string | null>(null);

  useEffect(() => {
    setHoveredLinkId(null);
  }, [activeCanvasId]);

  const baseNodeMap = useMemo(() => {
    const map = new Map<string, SessionCanvasNode>();
    for (const node of layoutNodes) {
      map.set(node.id, node);
    }
    return map;
  }, [layoutNodes]);

  const resolvedLinks = useMemo(() => {
    const items: Array<{
      link: SessionCanvasLink;
      start: { x: number; y: number };
      end: { x: number; y: number };
      midX: number;
      midY: number;
    }> = [];
    for (const link of sessionLinks) {
      const from = baseNodeMap.get(link.sourceId);
      const to = baseNodeMap.get(link.targetId);
      if (!from || !to) continue;
      const start = linkAnchor(
        baseNodeMap,
        dragOverlay,
        from,
        link.sourceHandle
      );
      const end = linkAnchor(baseNodeMap, dragOverlay, to, link.targetHandle);
      items.push({
        link,
        start,
        end,
        midX: (start.x + end.x) / 2,
        midY: (start.y + end.y) / 2,
      });
    }
    return items;
  }, [baseNodeMap, dragOverlay, sessionLinks]);

  const connectingPreview = useMemo(() => {
    if (!activeConnectingState) return null;
    const sourceNode = baseNodeMap.get(activeConnectingState.sourceId);
    if (!sourceNode) return null;
    const start = linkAnchor(
      baseNodeMap,
      dragOverlay,
      sourceNode,
      activeConnectingState.sourceHandle
    );
    if (
      activeConnectingState.hoveredTarget &&
      activeConnectingState.hoveredTarget.nodeId !==
        activeConnectingState.sourceId
    ) {
      const targetNode = baseNodeMap.get(
        activeConnectingState.hoveredTarget.nodeId
      );
      if (targetNode) {
        const end = linkAnchor(
          baseNodeMap,
          dragOverlay,
          targetNode,
          activeConnectingState.hoveredTarget.side
        );
        return { start, end };
      }
    }
    return { start, end: activeConnectingState.currentFlowPoint };
  }, [activeConnectingState, baseNodeMap, dragOverlay]);

  if (resolvedLinks.length === 0 && !connectingPreview) {
    return null;
  }

  return (
    <ViewportPortal>
      <svg
        className="pointer-events-none absolute overflow-visible"
        width={1}
        height={1}
      >
        {resolvedLinks.map(({ link, start, end }) => (
          <g key={link.id}>
            <line
              className="canvas-session-link"
              x1={start.x}
              y1={start.y}
              x2={end.x}
              y2={end.y}
              strokeDasharray="6 4"
              strokeWidth={hoveredLinkId === link.id ? 2.4 : 1.75}
            />
            <line
              data-testid={`canvas-link-hit-${link.id}`}
              x1={start.x}
              y1={start.y}
              x2={end.x}
              y2={end.y}
              stroke="transparent"
              strokeWidth={16}
              style={{ pointerEvents: 'stroke', cursor: 'pointer' }}
              onMouseEnter={() => setHoveredLinkId(link.id)}
              onMouseLeave={() =>
                setHoveredLinkId((prev) => (prev === link.id ? null : prev))
              }
            />
          </g>
        ))}
        {connectingPreview ? (
          <line
            data-testid="canvas-link-preview"
            className="canvas-session-link"
            x1={connectingPreview.start.x}
            y1={connectingPreview.start.y}
            x2={connectingPreview.end.x}
            y2={connectingPreview.end.y}
            strokeDasharray="4 4"
            strokeWidth={2}
          />
        ) : null}
      </svg>
      {resolvedLinks.map(({ link, midX, midY }) => {
        const isHovered = hoveredLinkId === link.id;
        return (
          <button
            key={`disconnect-${link.id}`}
            type="button"
            data-testid={`canvas-link-disconnect-${link.id}`}
            aria-label={disconnectLinkLabel}
            title={disconnectLinkLabel}
            onMouseEnter={() => setHoveredLinkId(link.id)}
            onMouseLeave={() =>
              setHoveredLinkId((prev) => (prev === link.id ? null : prev))
            }
            onPointerDown={(event) => {
              event.stopPropagation();
            }}
            onClick={(event) => {
              event.stopPropagation();
              setHoveredLinkId((prev) => (prev === link.id ? null : prev));
              onDisconnectLink(link);
            }}
            className={cn(
              'nodrag nopan pointer-events-auto absolute z-30 flex size-5 items-center justify-center rounded-full border border-border bg-popover text-muted-foreground shadow-sm transition-opacity hover:border-destructive/60 hover:bg-destructive hover:text-destructive-foreground',
              isHovered
                ? 'opacity-100'
                : 'opacity-0 hover:opacity-100 focus:opacity-100'
            )}
            style={{
              left: 0,
              top: 0,
              transform: `translate3d(${midX}px, ${midY}px, 0) translate(-50%, -50%)`,
            }}
          >
            <X className="size-3" />
          </button>
        );
      })}
    </ViewportPortal>
  );
});
