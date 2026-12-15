import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  type Dispatch,
  type MutableRefObject,
  type RefObject,
  type SetStateAction,
} from 'react';
import type { Viewport } from '@xyflow/react';
import {
  notifyCanvasBrowserViewportChange,
  setCanvasBrowserInteracting,
} from '@/features/host-browser/electronBrowserSurfaceStore';
import type { CanvasDotBackgroundHandle } from '../CanvasDotBackground';
import { worldRect } from '../canvasGrouping';
import type { SessionCanvasNode } from '../canvasModel';
import type { SessionCanvasDocument } from '../canvasStorage';
import type { CanvasBooleanExternalStore } from '../SessionCanvasViewportPanel';
import { useCanvasMarqueeTextGuard } from '../useCanvasMarqueeTextGuard';
import { useCanvasRightDragPan } from '../useCanvasRightDragPan';
import type { CanvasSelectionMenuState } from './types';

interface LiveRightPanSession {
  gestureId: number;
  originX: number;
  originY: number;
  zoom: number;
  x: number;
  y: number;
  directDom: boolean;
  viewportEl: HTMLElement | null;
  selectionEl: HTMLElement | null;
}

interface UseCanvasViewportPanOptions {
  surfaceRef: RefObject<HTMLDivElement | null>;
  dotBackgroundRef: RefObject<CanvasDotBackgroundHandle | null>;
  onlyRenderVisibleRef: MutableRefObject<boolean>;
  documentRef: MutableRefObject<SessionCanvasDocument>;
  zoomRef: MutableRefObject<number>;
  pendingViewport: MutableRefObject<Viewport | null>;
  pendingViewportDirtyRef: MutableRefObject<boolean>;
  selectedIdsRef: MutableRefObject<ReadonlySet<string>>;
  setSelectionMenu: Dispatch<SetStateAction<CanvasSelectionMenuState | null>>;
  getViewport: () => Viewport;
  setViewport: (
    viewport: Viewport,
    options?: { duration?: number }
  ) => Promise<boolean> | boolean;
  setCenter: (
    x: number,
    y: number,
    options?: { duration?: number; zoom?: number }
  ) => Promise<boolean> | boolean;
  screenToFlowPosition: (position: { x: number; y: number }) => {
    x: number;
    y: number;
  };
  scheduleViewportSave: () => void;
  onViewportSettled?: (viewport: Viewport) => void;
}

export function useCanvasViewportPan({
  surfaceRef,
  dotBackgroundRef,
  onlyRenderVisibleRef,
  documentRef,
  zoomRef,
  pendingViewport,
  pendingViewportDirtyRef,
  selectedIdsRef,
  setSelectionMenu,
  getViewport,
  setViewport,
  setCenter,
  screenToFlowPosition,
  scheduleViewportSave,
  onViewportSettled,
}: UseCanvasViewportPanOptions) {
  const onMiddleClickRef = useRef<(event: MouseEvent) => void>(() => {});
  const onMiddleClick = useCallback((event: MouseEvent) => {
    onMiddleClickRef.current(event);
  }, []);

  useLayoutEffect(() => {
    onMiddleClickRef.current = (event) => {
      event.preventDefault();
      event.stopPropagation();
      if (selectedIdsRef.current.size === 0) {
        setSelectionMenu(null);
        return;
      }
      setSelectionMenu({ x: event.clientX, y: event.clientY });
    };
  }, [selectedIdsRef, setSelectionMenu]);

  const liveRightPanRef = useRef<LiveRightPanSession | null>(null);
  const isPanningRef = useRef(false);
  const isRightPanningRef = useRef(false);

  const minimapSuspendedRef = useRef(false);
  const minimapSuspendedListenersRef = useRef(new Set<() => void>());
  const setMinimapSuspended = useCallback((suspended: boolean) => {
    if (minimapSuspendedRef.current === suspended) return;
    minimapSuspendedRef.current = suspended;
    for (const listener of minimapSuspendedListenersRef.current) {
      listener();
    }
  }, []);

  const suspendMinimapStore = useMemo<CanvasBooleanExternalStore>(
    () => ({
      getSnapshot: () => minimapSuspendedRef.current,
      subscribe: (listener) => {
        minimapSuspendedListenersRef.current.add(listener);
        return () => {
          minimapSuspendedListenersRef.current.delete(listener);
        };
      },
    }),
    []
  );

  const onRightPan = useCallback(
    (delta: { x: number; y: number; gestureId: number }) => {
      let session = liveRightPanRef.current;
      if (session == null || session.gestureId !== delta.gestureId) {
        const viewport = getViewport();
        const surface = surfaceRef.current;
        const viewportEl =
          surface?.querySelector<HTMLElement>('.react-flow__viewport') ?? null;
        const selectionEl =
          surface?.querySelector<HTMLElement>('.react-flow__nodesselection') ??
          null;
        session = {
          gestureId: delta.gestureId,
          originX: viewport.x,
          originY: viewport.y,
          zoom: viewport.zoom,
          x: viewport.x,
          y: viewport.y,
          directDom: Boolean(viewportEl) && !onlyRenderVisibleRef.current,
          viewportEl,
          selectionEl,
        };
        liveRightPanRef.current = session;
      }
      const nextX = session.originX + delta.x;
      const nextY = session.originY + delta.y;
      session.x = nextX;
      session.y = nextY;

      if (session.directDom && session.viewportEl) {
        const transformCss = `translate3d(${nextX}px, ${nextY}px, 0) scale(${session.zoom})`;
        session.viewportEl.style.transform = transformCss;
        if (session.selectionEl) {
          session.selectionEl.style.transform = transformCss;
        }
        dotBackgroundRef.current?.applyTransform(nextX, nextY, session.zoom);
        return;
      }

      void setViewport({
        x: nextX,
        y: nextY,
        zoom: session.zoom,
      });
    },
    [dotBackgroundRef, getViewport, onlyRenderVisibleRef, setViewport, surfaceRef]
  );

  const onRightPanStateChangeRef = useRef<(panning: boolean) => void>(() => {});
  const onRightPanStateChange = useCallback((panning: boolean) => {
    onRightPanStateChangeRef.current(panning);
  }, []);

  onRightPanStateChangeRef.current = (panning) => {
    if (panning) {
      isRightPanningRef.current = true;
      isPanningRef.current = true;
      setCanvasBrowserInteracting(true);
      if (onlyRenderVisibleRef.current) {
        setMinimapSuspended(true);
      }
      return;
    }
    const liveSession = liveRightPanRef.current;
    liveRightPanRef.current = null;
    let finalViewport: Viewport | null = null;
    if (liveSession?.directDom) {
      finalViewport = {
        x: liveSession.x,
        y: liveSession.y,
        zoom: liveSession.zoom,
      };
      // Commit once while isRightPanningRef is still true so the synchronous
      // onMove/onMoveEnd fired by setViewport does not re-toggle pan attributes
      // or suspend/remount the minimap.
      void setViewport(finalViewport);
    }
    isRightPanningRef.current = false;
    isPanningRef.current = false;
    setCanvasBrowserInteracting(false);
    setMinimapSuspended(false);
    const viewport = finalViewport ?? pendingViewport.current ?? getViewport();
    pendingViewport.current = viewport;
    pendingViewportDirtyRef.current = true;
    zoomRef.current = viewport.zoom;
    notifyCanvasBrowserViewportChange(viewport.zoom);
    onViewportSettled?.(viewport);
    scheduleViewportSave();
  };

  useCanvasRightDragPan(
    surfaceRef,
    onMiddleClick,
    onRightPan,
    onRightPanStateChange
  );
  useCanvasMarqueeTextGuard(surfaceRef);

  const resetPanState = useCallback(
    (includeMinimap = false) => {
      liveRightPanRef.current = null;
      isRightPanningRef.current = false;
      isPanningRef.current = false;
      surfaceRef.current?.removeAttribute('data-canvas-panning');
      surfaceRef.current?.removeAttribute('data-canvas-drag-panning');
      setCanvasBrowserInteracting(false);
      if (includeMinimap) {
        setMinimapSuspended(false);
      }
    },
    [setMinimapSuspended, surfaceRef]
  );

  useEffect(
    () => () => {
      resetPanState(true);
    },
    [resetPanState]
  );

  const handleMove = useCallback(
    (event: unknown, viewport: Viewport) => {
      const zoomChanged = Math.abs(zoomRef.current - viewport.zoom) > 0.001;
      zoomRef.current = viewport.zoom;
      if (!isPanningRef.current) {
        isPanningRef.current = true;
        surfaceRef.current?.setAttribute('data-canvas-panning', '');
        setCanvasBrowserInteracting(true);
        const eventTarget =
          event && typeof event === 'object' && 'target' in event
            ? (event as { target?: EventTarget | null }).target
            : null;
        const fromMinimap =
          eventTarget instanceof Element &&
          Boolean(eventTarget.closest('.react-flow__minimap'));
        if (!fromMinimap) {
          setMinimapSuspended(true);
        }
      }
      if (zoomChanged) {
        notifyCanvasBrowserViewportChange(viewport.zoom);
      }
    },
    [setMinimapSuspended, surfaceRef, zoomRef]
  );

  const handleMoveEnd = useCallback(
    (_event: unknown, viewport: Viewport) => {
      pendingViewport.current = viewport;
      pendingViewportDirtyRef.current = true;
      zoomRef.current = viewport.zoom;
      if (isRightPanningRef.current) {
        return;
      }
      isPanningRef.current = false;
      surfaceRef.current?.removeAttribute('data-canvas-panning');
      setCanvasBrowserInteracting(false);
      setMinimapSuspended(false);
      notifyCanvasBrowserViewportChange(viewport.zoom);
      scheduleViewportSave();
    },
    [
      pendingViewport,
      pendingViewportDirtyRef,
      scheduleViewportSave,
      setMinimapSuspended,
      surfaceRef,
      zoomRef,
    ]
  );

  const handleFlowInit = useCallback(
    (instance: { getZoom: () => number }) => {
      const zoom = instance.getZoom();
      zoomRef.current = zoom;
      notifyCanvasBrowserViewportChange(zoom);
    },
    [zoomRef]
  );

  const canvasFlowCenter = useCallback(() => {
    const rect = surfaceRef.current?.getBoundingClientRect();
    return screenToFlowPosition(
      rect
        ? { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 }
        : { x: window.innerWidth / 2, y: window.innerHeight / 2 }
    );
  }, [screenToFlowPosition, surfaceRef]);

  const currentCanvasZoom = useCallback(() => {
    const zoom = getViewport().zoom;
    zoomRef.current = zoom;
    return zoom;
  }, [getViewport, zoomRef]);

  const focusCanvasNode = useCallback(
    (node: SessionCanvasNode) => {
      const rect = worldRect(documentRef.current.nodes, node);
      const zoom = currentCanvasZoom();
      void setCenter(rect.x + rect.width / 2, rect.y + rect.height / 2, {
        duration: 280,
        zoom,
      });
    },
    [currentCanvasZoom, documentRef, setCenter]
  );

  return {
    suspendMinimapStore,
    resetPanState,
    handleMove,
    handleMoveEnd,
    handleFlowInit,
    canvasFlowCenter,
    currentCanvasZoom,
    focusCanvasNode,
  };
}
