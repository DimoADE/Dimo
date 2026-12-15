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
import { CANVAS_DROP_IGNORE_SELECTOR } from '@/components/kanban/session-hub/sessionListDrag';
import { isMac } from '@/utils/platform';
import type { CanvasDotBackgroundHandle } from '../CanvasDotBackground';
import { worldRect } from '../canvasGrouping';
import type { SessionCanvasNode } from '../canvasModel';
import { isCanvasModifierZoomWheel } from '../canvasModifierZoom';
import {
  flushPendingCanvasModifierZoom,
  registerCanvasDirectPanFlush,
} from '../CanvasModifierWheelZoom';
import type { SessionCanvasDocument } from '../canvasStorage';
import type { CanvasBooleanExternalStore } from '../SessionCanvasViewportPanel';
import { useCanvasMarqueeTextGuard } from '../useCanvasMarqueeTextGuard';
import { useCanvasRightDragPan } from '../useCanvasRightDragPan';
import type { CanvasSelectionMenuState } from './types';

const WHEEL_PAN_SPEED = 0.5;
const WHEEL_PAN_SETTLE_MS = 120;
const LOW_ZOOM_LOD_THRESHOLD = 0.35;
const WHEEL_PAN_IGNORE_SELECTOR = `.nowheel, .nopan, .react-flow__panel, .react-flow__minimap, ${CANVAS_DROP_IGNORE_SELECTOR}`;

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

interface LiveWheelPanSession {
  x: number;
  y: number;
  zoom: number;
  viewportEl: HTMLElement;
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
  const liveWheelPanRef = useRef<LiveWheelPanSession | null>(null);
  const wheelPanTimerRef = useRef<number | null>(null);
  const isPanningRef = useRef(false);
  const isRightPanningRef = useRef(false);
  const isWheelPanningRef = useRef(false);

  const cachedDomRef = useRef<{
    surface: HTMLElement | null;
    viewportEl: HTMLElement | null;
    selectionEl: HTMLElement | null;
  }>({ surface: null, viewportEl: null, selectionEl: null });

  const resolveCanvasDomElements = useCallback(() => {
    const surface = surfaceRef.current;
    const cache = cachedDomRef.current;
    if (!surface) {
      cache.surface = null;
      cache.viewportEl = null;
      cache.selectionEl = null;
      return { viewportEl: null, selectionEl: null };
    }
    if (cache.surface !== surface) {
      cache.surface = surface;
      cache.viewportEl = null;
      cache.selectionEl = null;
    }
    if (!cache.viewportEl || !cache.viewportEl.isConnected) {
      cache.viewportEl =
        surface.querySelector<HTMLElement>('.react-flow__viewport') ?? null;
    }
    if (!cache.selectionEl || !cache.selectionEl.isConnected) {
      cache.selectionEl =
        surface.querySelector<HTMLElement>('.react-flow__nodesselection') ??
        null;
    }
    return {
      viewportEl: cache.viewportEl,
      selectionEl: cache.selectionEl,
    };
  }, [surfaceRef]);

  const applyDirectDomTransform = useCallback(
    (
      viewportEl: HTMLElement,
      selectionEl: HTMLElement | null,
      x: number,
      y: number,
      zoom: number
    ) => {
      const transformCss = `translate3d(${x}px, ${y}px, 0) scale(${zoom})`;
      viewportEl.style.transform = transformCss;
      if (selectionEl) {
        selectionEl.style.transform = transformCss;
      }
      dotBackgroundRef.current?.applyTransform(x, y, zoom);
    },
    [dotBackgroundRef]
  );

  const lowLodStateRef = useRef<{
    surface: HTMLElement | null;
    isLow: boolean;
  }>({ surface: null, isLow: false });

  const syncCanvasLod = useCallback(
    (zoom: number) => {
      const surface = surfaceRef.current;
      if (!surface) return;
      const state = lowLodStateRef.current;
      if (state.surface !== surface) {
        state.surface = surface;
        state.isLow = surface.getAttribute('data-canvas-lod') === 'low';
      }
      const nextIsLow = zoom < LOW_ZOOM_LOD_THRESHOLD;
      if (state.isLow === nextIsLow) return;
      state.isLow = nextIsLow;
      if (nextIsLow) {
        surface.setAttribute('data-canvas-lod', 'low');
      } else {
        surface.removeAttribute('data-canvas-lod');
      }
    },
    [surfaceRef]
  );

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

  const settleWheelPanRef = useRef<() => Viewport | null>(() => null);
  settleWheelPanRef.current = () => {
    if (wheelPanTimerRef.current !== null) {
      window.clearTimeout(wheelPanTimerRef.current);
      wheelPanTimerRef.current = null;
    }
    const session = liveWheelPanRef.current;
    if (!session) return null;
    liveWheelPanRef.current = null;

    const finalViewport: Viewport = {
      x: session.x,
      y: session.y,
      zoom: session.zoom,
    };
    // Commit once while isWheelPanningRef is still true so synchronous
    // onMoveStart/onMove/onMoveEnd fired by setViewport do not re-toggle pan
    // attributes or double-settle.
    void setViewport(finalViewport);

    isWheelPanningRef.current = false;
    if (!isRightPanningRef.current) {
      isPanningRef.current = false;
      surfaceRef.current?.removeAttribute('data-canvas-panning');
      setCanvasBrowserInteracting(false);
      setMinimapSuspended(false);
    }
    pendingViewport.current = finalViewport;
    pendingViewportDirtyRef.current = true;
    zoomRef.current = finalViewport.zoom;
    syncCanvasLod(finalViewport.zoom);
    notifyCanvasBrowserViewportChange(finalViewport.zoom);
    onViewportSettled?.(finalViewport);
    scheduleViewportSave();
    return finalViewport;
  };

  const handleWheelPanRef = useRef<(event: WheelEvent) => void>(() => {});
  handleWheelPanRef.current = (event: WheelEvent) => {
    const surface = surfaceRef.current;
    if (!surface) return;

    if (isCanvasModifierZoomWheel(event)) {
      settleWheelPanRef.current();
      return;
    }

    const targetEl =
      event.target instanceof Element
        ? event.target
        : event.target instanceof Node
          ? event.target.parentElement
          : null;
    if (!targetEl || targetEl.closest(WHEEL_PAN_IGNORE_SELECTOR)) {
      return;
    }

    if (onlyRenderVisibleRef.current) {
      return;
    }

    const { viewportEl, selectionEl } = resolveCanvasDomElements();
    if (!viewportEl) {
      return;
    }

    if (isRightPanningRef.current) {
      event.preventDefault();
      event.stopImmediatePropagation();
      return;
    }

    event.preventDefault();
    event.stopImmediatePropagation();

    const deltaNormalize = event.deltaMode === 1 ? 20 : 1;
    let dx = event.deltaX * deltaNormalize;
    let dy = event.deltaY * deltaNormalize;
    if (!isMac() && event.shiftKey) {
      dx = event.deltaY * deltaNormalize;
      dy = 0;
    }

    let session = liveWheelPanRef.current;
    if (!session) {
      flushPendingCanvasModifierZoom(surface);
      const viewport = getViewport();
      session = {
        x: viewport.x,
        y: viewport.y,
        zoom: viewport.zoom,
        viewportEl,
        selectionEl,
      };
      liveWheelPanRef.current = session;
      isWheelPanningRef.current = true;
      isPanningRef.current = true;
      surface.setAttribute('data-canvas-panning', '');
      setCanvasBrowserInteracting(true);
      setMinimapSuspended(true);
    } else {
      session.viewportEl = viewportEl;
      session.selectionEl = selectionEl;
    }

    const nextX = session.x - dx * WHEEL_PAN_SPEED;
    const nextY = session.y - dy * WHEEL_PAN_SPEED;
    session.x = nextX;
    session.y = nextY;

    applyDirectDomTransform(
      viewportEl,
      selectionEl,
      nextX,
      nextY,
      session.zoom
    );

    if (wheelPanTimerRef.current !== null) {
      window.clearTimeout(wheelPanTimerRef.current);
    }
    wheelPanTimerRef.current = window.setTimeout(() => {
      wheelPanTimerRef.current = null;
      settleWheelPanRef.current();
    }, WHEEL_PAN_SETTLE_MS);
  };

  useEffect(() => {
    const surface = surfaceRef.current;
    if (!surface) return;

    syncCanvasLod(zoomRef.current);

    const onWheel = (event: WheelEvent) => {
      handleWheelPanRef.current(event);
    };
    const onPointerDown = () => {
      if (liveWheelPanRef.current) {
        settleWheelPanRef.current();
      }
    };

    const unregisterPanFlush = registerCanvasDirectPanFlush(surface, () =>
      settleWheelPanRef.current()
    );
    surface.addEventListener('wheel', onWheel, {
      capture: true,
      passive: false,
    });
    surface.addEventListener('pointerdown', onPointerDown, true);
    return () => {
      unregisterPanFlush();
      surface.removeEventListener('wheel', onWheel, { capture: true });
      surface.removeEventListener('pointerdown', onPointerDown, true);
    };
  }, [surfaceRef, syncCanvasLod, zoomRef]);

  const onRightPan = useCallback(
    (delta: { x: number; y: number; gestureId: number }) => {
      let session = liveRightPanRef.current;
      if (session == null || session.gestureId !== delta.gestureId) {
        if (liveWheelPanRef.current) {
          settleWheelPanRef.current();
        }
        flushPendingCanvasModifierZoom(surfaceRef.current);
        const viewport = getViewport();
        const { viewportEl, selectionEl } = resolveCanvasDomElements();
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
      } else if (
        session.directDom &&
        (!session.viewportEl || !session.viewportEl.isConnected)
      ) {
        const { viewportEl, selectionEl } = resolveCanvasDomElements();
        session.viewportEl = viewportEl;
        session.selectionEl = selectionEl;
        session.directDom = Boolean(viewportEl) && !onlyRenderVisibleRef.current;
      }
      const nextX = session.originX + delta.x;
      const nextY = session.originY + delta.y;
      session.x = nextX;
      session.y = nextY;

      if (session.directDom && session.viewportEl) {
        applyDirectDomTransform(
          session.viewportEl,
          session.selectionEl,
          nextX,
          nextY,
          session.zoom
        );
        return;
      }

      void setViewport({
        x: nextX,
        y: nextY,
        zoom: session.zoom,
      });
    },
    [
      applyDirectDomTransform,
      getViewport,
      onlyRenderVisibleRef,
      resolveCanvasDomElements,
      setViewport,
      surfaceRef,
    ]
  );

  const onRightPanStateChangeRef = useRef<(panning: boolean) => void>(() => {});
  const onRightPanStateChange = useCallback((panning: boolean) => {
    onRightPanStateChangeRef.current(panning);
  }, []);

  onRightPanStateChangeRef.current = (panning) => {
    if (panning) {
      isRightPanningRef.current = true;
      isPanningRef.current = true;
      if (liveWheelPanRef.current) {
        settleWheelPanRef.current();
      }
      flushPendingCanvasModifierZoom(surfaceRef.current);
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
    syncCanvasLod(viewport.zoom);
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
      if (wheelPanTimerRef.current !== null) {
        window.clearTimeout(wheelPanTimerRef.current);
        wheelPanTimerRef.current = null;
      }
      liveWheelPanRef.current = null;
      isWheelPanningRef.current = false;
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

  const markFlowPanStart = useCallback(
    (event: unknown) => {
      if (isPanningRef.current) return;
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
    },
    [setMinimapSuspended, surfaceRef]
  );

  const handleMoveStart = useCallback(
    (event: unknown, viewport: Viewport) => {
      if (isRightPanningRef.current || isWheelPanningRef.current) {
        return;
      }
      zoomRef.current = viewport.zoom;
      syncCanvasLod(viewport.zoom);
      markFlowPanStart(event);
    },
    [markFlowPanStart, syncCanvasLod, zoomRef]
  );

  const handleMove = useCallback(
    (event: unknown, viewport: Viewport) => {
      const zoomChanged = Math.abs(zoomRef.current - viewport.zoom) > 0.001;
      zoomRef.current = viewport.zoom;
      syncCanvasLod(viewport.zoom);
      if (!isPanningRef.current) {
        markFlowPanStart(event);
      }
      if (zoomChanged) {
        notifyCanvasBrowserViewportChange(viewport.zoom);
      }
    },
    [markFlowPanStart, syncCanvasLod, zoomRef]
  );

  const handleMoveEnd = useCallback(
    (_event: unknown, viewport: Viewport) => {
      pendingViewport.current = viewport;
      pendingViewportDirtyRef.current = true;
      zoomRef.current = viewport.zoom;
      syncCanvasLod(viewport.zoom);
      if (isRightPanningRef.current || isWheelPanningRef.current) {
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
      syncCanvasLod,
      zoomRef,
    ]
  );

  const handleFlowInit = useCallback(
    (instance: { getZoom: () => number }) => {
      const zoom = instance.getZoom();
      zoomRef.current = zoom;
      syncCanvasLod(zoom);
      notifyCanvasBrowserViewportChange(zoom);
    },
    [syncCanvasLod, zoomRef]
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
      if (liveWheelPanRef.current) {
        settleWheelPanRef.current();
      }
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
    handleMoveStart,
    handleMove,
    handleMoveEnd,
    handleFlowInit,
    canvasFlowCenter,
    currentCanvasZoom,
    focusCanvasNode,
  };
}
