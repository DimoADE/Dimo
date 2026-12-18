import {
  useCallback,
  useEffect,
  useRef,
  type Dispatch,
  type DragEvent,
  type MutableRefObject,
  type SetStateAction,
} from 'react';
import type { KanbanProjectSessionRecord } from '@/hooks/useKanbanProjectSessions';
import {
  clearCanvasReveal,
  peekCanvasReveal,
  subscribeCanvasReveal,
} from '@/lib/canvasSessionReveal';
import {
  applyDropHint,
  computeDropHint,
  findEmptyCanvasPlacement,
  isSessionNode,
  nodeById,
  openSessionWindow,
} from '../canvasGrouping';
import {
  canvasDropOrigin,
  CARD_HEIGHT,
  CARD_WIDTH,
  collapsedSessionCardSize,
  createCanvasNode,
  createCanvasPanelNode,
  DETAIL_CARD_HEIGHT,
  DETAIL_CARD_WIDTH,
  isPanelCanvasNode,
  nextDropPoint,
  type CanvasHandleSide,
  type SessionCanvasNode,
} from '../canvasModel';
import type { SessionCanvasDocument } from '../canvasStorage';
import {
  consumeCanvasParentNodeId,
  type OpenCanvasPanelRequest,
  type OpenCanvasSessionRequest,
} from '../canvasWorkspaceBridge';
import { childPlacementNearParent } from './flowHelpers';
import type { UpdateCanvasNodesFn } from './useCanvasWorkspaceState';

export interface UseCanvasPlacementActionsOptions {
  projectId: string;
  sessionsReady: boolean;
  sessionsById: ReadonlyMap<string, KanbanProjectSessionRecord>;
  documentRef: MutableRefObject<SessionCanvasDocument>;
  selectedIdsRef: MutableRefObject<ReadonlySet<string>>;
  setSelectedIds: Dispatch<SetStateAction<ReadonlySet<string>>>;
  updateNodes: UpdateCanvasNodesFn;
  holdSessionId: (sessionId: string) => void;
  addLinkToDocument: (
    sourceId: string,
    targetId: string,
    sourceHandle?: CanvasHandleSide,
    targetHandle?: CanvasHandleSide
  ) => void;
  canvasFlowCenter: () => { x: number; y: number };
  focusCanvasNode: (node: SessionCanvasNode) => void;
  screenToFlowPosition: (position: { x: number; y: number }) => {
    x: number;
    y: number;
  };
}

export function useCanvasPlacementActions({
  projectId,
  sessionsReady,
  sessionsById,
  documentRef,
  selectedIdsRef,
  setSelectedIds,
  updateNodes,
  holdSessionId,
  addLinkToDocument,
  canvasFlowCenter,
  focusCanvasNode,
  screenToFlowPosition,
}: UseCanvasPlacementActionsOptions) {
  const addSession = useCallback(
    (
      sessionId: string,
      options?:
        | string
        | null
        | { parentNodeId?: string | null; expanded?: boolean }
    ) => {
      holdSessionId(sessionId);
      const normalizedOptions =
        typeof options === 'string' || options === null
          ? { parentNodeId: options }
          : options;
      const resolvedParentId =
        normalizedOptions?.parentNodeId !== undefined
          ? normalizedOptions.parentNodeId
          : consumeCanvasParentNodeId();
      const current = documentRef.current.nodes;
      const existing = current.find(
        (node) => isSessionNode(node) && node.sessionId === sessionId
      );
      if (existing) {
        if (normalizedOptions?.expanded && !existing.expanded) {
          updateNodes((items) => openSessionWindow(items, existing.id));
        }
        if (resolvedParentId && resolvedParentId !== existing.id) {
          addLinkToDocument(resolvedParentId, existing.id, 'right', 'left');
        }
        const alreadySoleSelected =
          selectedIdsRef.current.size === 1 &&
          selectedIdsRef.current.has(existing.id);
        if (!alreadySoleSelected) {
          setSelectedIds(new Set([existing.id]));
        }
        const activeEl =
          typeof document !== 'undefined' ? document.activeElement : null;
        const hasFocusInsideExisting =
          activeEl instanceof Element &&
          activeEl
            .closest('[data-canvas-node-id]')
            ?.getAttribute('data-canvas-node-id') === existing.id;
        if (!hasFocusInsideExisting) {
          focusCanvasNode(existing);
        }
        return existing;
      }
      const wantExpanded = normalizedOptions?.expanded ?? false;
      const size = wantExpanded
        ? { width: DETAIL_CARD_WIDTH, height: DETAIL_CARD_HEIGHT }
        : { width: CARD_WIDTH, height: CARD_HEIGHT };
      const parentNode = resolvedParentId
        ? nodeById(current, resolvedParentId)
        : undefined;
      const drop = nextDropPoint(current);
      const center = canvasFlowCenter();
      const point = parentNode
        ? childPlacementNearParent(current, parentNode, size)
        : current.length === 0
          ? {
              x: center.x - size.width / 2,
              y: center.y - size.height / 2,
            }
          : drop;
      const next: SessionCanvasNode = {
        ...createCanvasNode(sessionId, point, undefined, size),
        expanded: wantExpanded,
      };
      updateNodes((items) => [...items, next]);
      if (resolvedParentId && resolvedParentId !== next.id) {
        addLinkToDocument(resolvedParentId, next.id, 'right', 'left');
      }
      setSelectedIds(new Set([next.id]));
      window.setTimeout(() => {
        const placed = documentRef.current.nodes.find(
          (node) => node.id === next.id
        );
        if (placed) focusCanvasNode(placed);
      }, 40);
      return next;
    },
    [
      addLinkToDocument,
      canvasFlowCenter,
      documentRef,
      focusCanvasNode,
      holdSessionId,
      selectedIdsRef,
      setSelectedIds,
      updateNodes,
    ]
  );

  const openOrFocusSessionNode = useCallback(
    (request: OpenCanvasSessionRequest): string => {
      const node = addSession(request.sessionId, {
        parentNodeId: request.parentNodeId,
        expanded: request.expanded,
      });
      return node.id;
    },
    [addSession]
  );

  const openOrFocusPanelNode = useCallback(
    (options: OpenCanvasPanelRequest): string => {
      const resolvedParentId =
        options.parentNodeId !== undefined
          ? options.parentNodeId
          : consumeCanvasParentNodeId();
      const current = documentRef.current.nodes;
      const existing = current.find(
        (node) => isPanelCanvasNode(node) && node.panelId === options.id
      );
      if (existing) {
        updateNodes((items) =>
          items.map((node) =>
            node.id === existing.id
              ? {
                  ...node,
                  panelTitle: options.title ?? node.panelTitle,
                  panelParams: options.params ?? node.panelParams,
                  expanded:
                    options.expanded !== undefined
                      ? options.expanded
                      : node.expanded,
                  width:
                    options.expanded === true && !node.expanded
                      ? DETAIL_CARD_WIDTH
                      : node.width,
                  height:
                    options.expanded === true && !node.expanded
                      ? DETAIL_CARD_HEIGHT
                      : node.height,
                }
              : node
          )
        );
        if (resolvedParentId && resolvedParentId !== existing.id) {
          addLinkToDocument(resolvedParentId, existing.id, 'right', 'left');
        }
        setSelectedIds(new Set([existing.id]));
        focusCanvasNode(existing);
        return existing.id;
      }

      const wantExpanded = options.expanded ?? true;
      const size = wantExpanded
        ? { width: DETAIL_CARD_WIDTH, height: DETAIL_CARD_HEIGHT }
        : { width: CARD_WIDTH, height: CARD_HEIGHT };
      const parentNode = resolvedParentId
        ? nodeById(current, resolvedParentId)
        : undefined;
      const center = canvasFlowCenter();
      const point =
        options.position ??
        (parentNode
          ? childPlacementNearParent(current, parentNode, size)
          : current.length === 0
            ? {
                x: center.x - size.width / 2,
                y: center.y - size.height / 2,
              }
            : findEmptyCanvasPlacement(current, size, nextDropPoint(current)));
      const next = createCanvasPanelNode({
        panelId: options.id,
        panelComponent: options.component,
        panelTitle: options.title,
        panelParams: options.params,
        position: point,
        expanded: wantExpanded,
        size,
      });
      updateNodes((items) => [...items, next]);
      if (resolvedParentId && resolvedParentId !== next.id) {
        addLinkToDocument(resolvedParentId, next.id, 'right', 'left');
      }
      setSelectedIds(new Set([next.id]));
      window.setTimeout(() => {
        const placed = documentRef.current.nodes.find(
          (node) => node.id === next.id
        );
        if (placed) focusCanvasNode(placed);
      }, 40);
      return next.id;
    },
    [
      addLinkToDocument,
      canvasFlowCenter,
      documentRef,
      focusCanvasNode,
      setSelectedIds,
      updateNodes,
    ]
  );

  const updatePanelNodeMeta = useCallback(
    (
      instanceId: string,
      patch: {
        title?: string;
        params?: Record<string, unknown>;
      }
    ) => {
      updateNodes(
        (items) => {
          let changed = false;
          const next = items.map((node) => {
            if (node.id !== instanceId) return node;
            const nextTitle = patch.title ?? node.panelTitle;
            let paramsChanged = false;
            if (patch.params) {
              const existingParams = node.panelParams ?? {};
              for (const [key, value] of Object.entries(patch.params)) {
                if (!Object.is(existingParams[key], value)) {
                  paramsChanged = true;
                  break;
                }
              }
            }
            const nextParams = paramsChanged
              ? { ...(node.panelParams ?? {}), ...patch.params }
              : node.panelParams;
            if (
              nextTitle === node.panelTitle &&
              nextParams === node.panelParams
            ) {
              return node;
            }
            changed = true;
            return {
              ...node,
              panelTitle: nextTitle,
              panelParams: nextParams,
            };
          });
          return changed ? next : items;
        },
        { persistToDisk: true, recordHistory: false }
      );
    },
    [updateNodes]
  );

  const dropSessionAt = useCallback(
    (
      sessionId: string,
      client: { x: number; y: number },
      cardWidth?: number | null
    ) => {
      holdSessionId(sessionId);
      const flow = screenToFlowPosition(client);
      const size = collapsedSessionCardSize(cardWidth);
      const origin = canvasDropOrigin(flow, size);
      const next = createCanvasNode(sessionId, origin, undefined, size);
      updateNodes((items) => {
        const added = [...items, next];
        return applyDropHint(
          added,
          next.id,
          computeDropHint(added, next.id, origin)
        );
      });
      setSelectedIds(new Set([next.id]));
    },
    [holdSessionId, screenToFlowPosition, setSelectedIds, updateNodes]
  );

  const dropPanelAt = useCallback(
    (
      request: OpenCanvasPanelRequest,
      client: { x: number; y: number }
    ): string => {
      const flow = screenToFlowPosition(client);
      const wantExpanded = request.expanded ?? true;
      const size = wantExpanded
        ? { width: DETAIL_CARD_WIDTH, height: DETAIL_CARD_HEIGHT }
        : { width: CARD_WIDTH, height: CARD_HEIGHT };
      const point = canvasDropOrigin(flow, size);
      const existing = documentRef.current.nodes.find(
        (node) => isPanelCanvasNode(node) && node.panelId === request.id
      );
      if (existing) {
        updateNodes((items) =>
          items.map((node) =>
            node.id === existing.id
              ? {
                  ...node,
                  parentId: null,
                  x: point.x,
                  y: point.y,
                  panelTitle: request.title ?? node.panelTitle,
                  panelParams: request.params ?? node.panelParams,
                  expanded: wantExpanded,
                  width:
                    wantExpanded && !node.expanded
                      ? DETAIL_CARD_WIDTH
                      : node.width,
                  height:
                    wantExpanded && !node.expanded
                      ? DETAIL_CARD_HEIGHT
                      : node.height,
                }
              : node
          )
        );
        setSelectedIds(new Set([existing.id]));
        return existing.id;
      }

      const next = createCanvasPanelNode({
        panelId: request.id,
        panelComponent: request.component,
        panelTitle: request.title,
        panelParams: request.params,
        position: point,
        expanded: wantExpanded,
        size,
      });
      updateNodes((items) => {
        const added = [...items, next];
        if (wantExpanded) return added;
        return applyDropHint(
          added,
          next.id,
          computeDropHint(added, next.id, point)
        );
      });
      setSelectedIds(new Set([next.id]));
      return next.id;
    },
    [documentRef, screenToFlowPosition, setSelectedIds, updateNodes]
  );

  const addOrFocus = useCallback(
    (session: KanbanProjectSessionRecord) => {
      const existing = documentRef.current.nodes.find(
        (node) => isSessionNode(node) && node.sessionId === session.id
      );
      if (existing) {
        setSelectedIds(new Set([existing.id]));
        focusCanvasNode(existing);
        return;
      }
      addSession(session.id);
    },
    [addSession, documentRef, focusCanvasNode, setSelectedIds]
  );

  // Focus-request reveal: place the session card onto the canvas and focus it.
  // When the card is already on the canvas the node is left untouched — the
  // window focus performed by the caller is the entire reveal.
  const revealSessionOnCanvas = useCallback(
    (sessionId: string) => {
      const existing = documentRef.current.nodes.find(
        (node) => isSessionNode(node) && node.sessionId === sessionId
      );
      if (existing) {
        return;
      }
      addSession(sessionId);
    },
    [addSession, documentRef]
  );

  const applyCanvasReveal = useCallback(() => {
    if (!sessionsReady) return;
    const request = peekCanvasReveal();
    if (!request || request.projectId !== projectId) return;
    const record = sessionsById.get(request.sessionId);
    if (!record) return;
    // Only the matching canvas clears the request, so a reveal that arrives
    // before this canvas (or its session list) is ready is still honored.
    clearCanvasReveal({ projectId });
    revealSessionOnCanvas(request.sessionId);
  }, [projectId, revealSessionOnCanvas, sessionsById, sessionsReady]);

  const applyCanvasRevealRef = useRef(applyCanvasReveal);
  applyCanvasRevealRef.current = applyCanvasReveal;

  useEffect(
    () =>
      subscribeCanvasReveal(() => {
        applyCanvasRevealRef.current();
      }),
    []
  );

  useEffect(() => {
    // Re-attempt whenever readiness or the session list changes while a reveal
    // request is still pending (e.g. it arrived before data loaded).
    if (sessionsReady) {
      applyCanvasRevealRef.current();
    }
  }, [projectId, sessionsById, sessionsReady]);

  const handleNativeDrop = useCallback(
    (event: DragEvent<HTMLDivElement>) => {
      const rawData = event.dataTransfer.getData('application/x-dimo-panel');
      if (!rawData) return;
      event.preventDefault();
      try {
        const request: OpenCanvasPanelRequest = JSON.parse(rawData);
        dropPanelAt(request, { x: event.clientX, y: event.clientY });
      } catch {
        // Ignore malformed drag payloads.
      }
    },
    [dropPanelAt]
  );

  const handleNativeDragOver = useCallback(
    (event: DragEvent<HTMLDivElement>) => {
      if (!event.dataTransfer.types.includes('application/x-dimo-panel')) {
        return;
      }
      event.preventDefault();
      event.dataTransfer.dropEffect = 'copy';
    },
    []
  );

  return {
    addSession,
    openOrFocusSessionNode,
    openOrFocusPanelNode,
    updatePanelNodeMeta,
    dropSessionAt,
    dropPanelAt,
    addOrFocus,
    handleNativeDrop,
    handleNativeDragOver,
  };
}
