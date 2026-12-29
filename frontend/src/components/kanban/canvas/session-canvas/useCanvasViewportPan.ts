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
const PROGRAMMATIC_SETTLE_GUARD_MS = 300;
const VIEWPORT_MATCH_EPSILON = 0.01;
const ZOOM_MATCH_EPSILON = 0.0005;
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
  dirty: boolean;
  viewportEl: HTMLElement;
  selectionEl: HTMLElement | null;
}

interface CachedCanvasDomElements {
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
  const liveWheelPanRef = useRef<LiveWheelPanSession | null>(null);
  const liveZoomRef = useRef<Viewport | null>(null);
  const liveZoomDomRef = useRef<CachedCanvasDomElements | null>(null);
  const wheelPanTimerRef = useRef<number | null>(null);
  const wheelPanRafRef = useRef<number | null>(null);
  const isPanningRef = useRef(false);
  const isRightPanningRef = useRef(false);
  const isWheelPanningRef = useRef(false);
  const isZoomingRef = useRef(false);
  const lastProgrammaticSettleRef = useRef<{
    viewport: Viewport;
    expiresAt: number;
  } | null>(null);

  const cachedDomRef = useRef<{
    surface: HTMLElement | null;
    viewportEl: HTMLElement | null;
    selectionEl: HTMLElement | null;
  }>({ surface: null, viewportEl: null, selectionEl: null });

  const resolveCanvasDomElements = useCallback(
    (forceSelectionLookup = false): CachedCanvasDomElements => {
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
      if (forceSelectionLookup || selectedIdsRef.current.size > 1) {
        if (!cache.selectionEl || !cache.selectionEl.isConnected) {
          cache.selectionEl =
            surface.querySelector<HTMLElement>('.react-flow__nodesselection') ??
            null;
        }
      } else {
        cache.selectionEl = null;
      }
      return {
        viewportEl: cache.viewportEl,
        selectionEl: cache.selectionEl,
      };
    },
    [selectedIdsRef, surfaceRef]
  );

  const applyDirectDomTransform = useCallback(
    (
      viewportEl: HTMLElement,
      selectionEl: HTMLElement | null,
      x: number,
      y: number,
      zoom: number,
      isInteractive = true
    ) => {
      const transformCss = `translate3d(${x}px, ${y}px, 0) scale(${zoom})`;
      viewportEl.style.transform = transformCss;
      if (selectionEl) {
        selectionEl.style.transform = transformCss;
      }
      dotBackgroundRef.current?.applyTransform(x, y, zoom, isInteractive);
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

  const panMinimapSuspendedRef = useRef(false);
  const zoomMinimapSuspendedRef = useRef(false);
  const dragMinimapSuspendedRef = useRef(false);
  const manualMinimapSuspendedRef = useRef(false);
  const minimapSuspendedRef = useRef(false);
  const minimapSuspendedListenersRef = useRef(new Set<() => void>());

  const syncMinimapSuspended = useCallback(() => {
    const next =
      panMinimapSuspendedRef.current ||
      zoomMinimapSuspendedRef.current ||
      dragMinimapSuspendedRef.current ||
      manualMinimapSuspendedRef.current;
    if (minimapSuspendedRef.current === next) return;
    minimapSuspendedRef.current = next;
    for (const listener of minimapSuspendedListenersRef.current) {
      listener();
    }
  }, []);

  const setPanMinimapSuspended = useCallback(
    (suspended: boolean) => {
      if (panMinimapSuspendedRef.current === suspended) return;
      panMinimapSuspendedRef.current = suspended;
      syncMinimapSuspended();
    },
    [syncMinimapSuspended]
  );

  const setZoomMinimapSuspended = useCallback(
    (suspended: boolean) => {
      if (zoomMinimapSuspendedRef.current === suspended) return;
      zoomMinimapSuspendedRef.current = suspended;
      syncMinimapSuspended();
    },
    [syncMinimapSuspended]
  );

  const setDragMinimapSuspended = useCallback(
    (active: boolean) => {
      if (dragMinimapSuspendedRef.current === active) return;
      dragMinimapSuspendedRef.current = active;
      syncMinimapSuspended();
    },
    [syncMinimapSuspended]
  );

  const setMinimapSuspended = useCallback(
    (suspended: boolean) => {
      if (manualMinimapSuspendedRef.current === suspended) return;
      manualMinimapSuspendedRef.current = suspended;
      syncMinimapSuspended();
    },
    [syncMinimapSuspended]
  );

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

  const markProgrammaticSettle = useCallback((viewport: Viewport) => {
    lastProgrammaticSettleRef.current = {
      viewport,
      expiresAt: Date.now() + PROGRAMMATIC_SETTLE_GUARD_MS,
    };
  }, []);

  const isDuplicateProgrammaticMoveEnd = useCallback(
    (viewport: Viewport): boolean => {
      const guard = lastProgrammaticSettleRef.current;
      if (!guard) return false;
      if (Date.now() > guard.expiresAt) {
        lastProgrammaticSettleRef.current = null;
        return false;
      }
      const matches =
        Math.abs(guard.viewport.x - viewport.x) <= VIEWPORT_MATCH_EPSILON &&
        Math.abs(guard.viewport.y - viewport.y) <= VIEWPORT_MATCH_EPSILON &&
        Math.abs(guard.viewport.zoom - viewport.zoom) <= ZOOM_MATCH_EPSILON;
      if (matches) {
        lastProgrammaticSettleRef.current = null;
        return true;
      }
      return false;
    },
    []
  );

  const getLiveViewport = useCallback((): Viewport => {
    if (liveZoomRef.current) {
      return liveZoomRef.current;
    }
    const wheelSession = liveWheelPanRef.current;
    if (wheelSession) {
      return {
        x: wheelSession.x,
        y: wheelSession.y,
        zoom: wheelSession.zoom,
      };
    }
    const rightSession = liveRightPanRef.current;
    if (rightSession?.directDom) {
      return {
        x: rightSession.x,
        y: rightSession.y,
        zoom: rightSession.zoom,
      };
    }
    return getViewport();
  }, [getViewport]);

  const applyDirectDomZoom = useCallback(
    (next: Viewport) => {
      const surface = surfaceRef.current;
      let dom = liveZoomDomRef.current;
      if (!dom || !dom.viewportEl?.isConnected) {
        dom = resolveCanvasDomElements();
        liveZoomDomRef.current = dom;
      }

      liveZoomRef.current = next;
      isZoomingRef.current = true;

      if (dom.viewportEl) {
        applyDirectDomTransform(
          dom.viewportEl,
          dom.selectionEl,
          next.x,
          next.y,
          next.zoom,
          true
        );
      } else {
        dotBackgroundRef.current?.applyTransform(
          next.x,
          next.y,
          next.zoom,
          true
        );
      }

      surface?.setAttribute('data-canvas-zooming', '');
      syncCanvasLod(next.zoom);
      setCanvasBrowserInteracting(true);
      setZoomMinimapSuspended(true);
      zoomRef.current = next.zoom;
      pendingViewport.current = next;
      pendingViewportDirtyRef.current = true;
    },
    [
      applyDirectDomTransform,
      dotBackgroundRef,
      pendingViewport,
      pendingViewportDirtyRef,
      resolveCanvasDomElements,
      setZoomMinimapSuspended,
      surfaceRef,
      syncCanvasLod,
      zoomRef,
    ]
  );

  const settleDirectDomZoom = useCallback(
    (finalViewport: Viewport) => {
      const dom = liveZoomDomRef.current;
      liveZoomDomRef.current = null;
      liveZoomRef.current = null;

      surfaceRef.current?.removeAttribute('data-canvas-zooming');

      if (dom?.viewportEl?.isConnected) {
        applyDirectDomTransform(
          dom.viewportEl,
          dom.selectionEl,
          finalViewport.x,
          finalViewport.y,
          finalViewport.zoom,
          false
        );
      } else {
        dotBackgroundRef.current?.applyTransform(
          finalViewport.x,
          finalViewport.y,
          finalViewport.zoom,
          false
        );
      }

      markProgrammaticSettle(finalViewport);
      isZoomingRef.current = true;
      try {
        // Commit once while isZoomingRef is true so synchronous
        // onMoveStart/onMove/onMoveEnd fired by setViewport do not re-toggle
        // pan attributes or double-settle.
        void setViewport(finalViewport);
      } finally {
        isZoomingRef.current = false;
      }

      pendingViewport.current = finalViewport;
      pendingViewportDirtyRef.current = true;
      zoomRef.current = finalViewport.zoom;
      syncCanvasLod(finalViewport.zoom);
      notifyCanvasBrowserViewportChange(finalViewport.zoom);
      if (
        !isPanningRef.current &&
        !isRightPanningRef.current &&
        !isWheelPanningRef.current
      ) {
        setCanvasBrowserInteracting(false);
      }
      setZoomMinimapSuspended(false);
      onViewportSettled?.(finalViewport);
      scheduleViewportSave();
    },
    [
      applyDirectDomTransform,
      dotBackgroundRef,
      markProgrammaticSettle,
      onViewportSettled,
      pendingViewport,
      pendingViewportDirtyRef,
      scheduleViewportSave,
      setViewport,
      setZoomMinimapSuspended,
      surfaceRef,
      syncCanvasLod,
      zoomRef,
    ]
  );

  const flushWheelPanFrameRef = useRef<() => void>(() => {});
  flushWheelPanFrameRef.current = () => {
    wheelPanRafRef.current = null;
    const session = liveWheelPanRef.current;
    if (!session || !session.dirty) return;
    session.dirty = false;
    if (!session.viewportEl.isConnected) {
      const { viewportEl, selectionEl } = resolveCanvasDomElements();
      if (!viewportEl) return;
      session.viewportEl = viewportEl;
      session.selectionEl = selectionEl;
    }
    applyDirectDomTransform(
      session.viewportEl,
      session.selectionEl,
      session.x,
      session.y,
      session.zoom,
      true
    );
  };

  const settleWheelPanRef = useRef<() => Viewport | null>(() => null);
  settleWheelPanRef.current = () => {
    if (wheelPanTimerRef.current !== null) {
      window.clearTimeout(wheelPanTimerRef.current);
      wheelPanTimerRef.current = null;
    }
    if (wheelPanRafRef.current !== null) {
      window.cancelAnimationFrame(wheelPanRafRef.current);
      wheelPanRafRef.current = null;
    }
    const session = liveWheelPanRef.current;
    if (!session) return null;
    liveWheelPanRef.current = null;

    const finalViewport: Viewport = {
      x: session.x,
      y: session.y,
      zoom: session.zoom,
    };

    if (session.dirty && session.viewportEl.isConnected) {
      applyDirectDomTransform(
        session.viewportEl,
        session.selectionEl,
        finalViewport.x,
        finalViewport.y,
        finalViewport.zoom,
        false
      );
    } else {
      dotBackgroundRef.current?.applyTransform(
        finalViewport.x,
        finalViewport.y,
        finalViewport.zoom,
        false
      );
    }

    markProgrammaticSettle(finalViewport);
    try {
      // Commit once while isWheelPanningRef is still true so synchronous
      // onMoveStart/onMove/onMoveEnd fired by setViewport do not re-toggle pan
      // attributes or double-settle.
      void setViewport(finalViewport);
    } finally {
      isWheelPanningRef.current = false;
    }

    if (!isRightPanningRef.current) {
      isPanningRef.current = false;
      surfaceRef.current?.removeAttribute('data-canvas-panning');
      if (!isZoomingRef.current) {
        setCanvasBrowserInteracting(false);
      }
      setPanMinimapSuspended(false);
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

    if (isRightPanningRef.current) {
      event.preventDefault();
      event.stopImmediatePropagation();
      return;
    }

    let session = liveWheelPanRef.current;
    if (!session) {
      const { viewportEl, selectionEl } = resolveCanvasDomElements();
      if (!viewportEl) {
        return;
      }

      event.preventDefault();
      event.stopImmediatePropagation();

      flushPendingCanvasModifierZoom(surface);
      const viewport = getViewport();
      session = {
        x: viewport.x,
        y: viewport.y,
        zoom: viewport.zoom,
        dirty: false,
        viewportEl,
        selectionEl,
      };
      liveWheelPanRef.current = session;
      isWheelPanningRef.current = true;
      isPanningRef.current = true;
      surface.setAttribute('data-canvas-panning', '');
      setCanvasBrowserInteracting(true);
      setPanMinimapSuspended(true);
    } else {
      event.preventDefault();
      event.stopImmediatePropagation();
    }

    const deltaNormalize = event.deltaMode === 1 ? 20 : 1;
    let dx = event.deltaX * deltaNormalize;
    let dy = event.deltaY * deltaNormalize;
    if (!isMac() && event.shiftKey) {
      dx = event.deltaY * deltaNormalize;
      dy = 0;
    }

    session.x -= dx * WHEEL_PAN_SPEED;
    session.y -= dy * WHEEL_PAN_SPEED;
    session.dirty = true;

    if (wheelPanRafRef.current === null) {
      wheelPanRafRef.current = window.requestAnimationFrame(() => {
        flushWheelPanFrameRef.current();
      });
    }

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
      if (liveZoomRef.current) {
        flushPendingCanvasModifierZoom(surface);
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
        const { viewportEl, selectionEl } = resolveCanvasDomElements(true);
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
        const { viewportEl, selectionEl } = resolveCanvasDomElements(true);
        session.viewportEl = viewportEl;
        session.selectionEl = selectionEl;
        session.directDom =
          Boolean(viewportEl) && !onlyRenderVisibleRef.current;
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
          session.zoom,
          true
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
        setPanMinimapSuspended(true);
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
      dotBackgroundRef.current?.applyTransform(
        finalViewport.x,
        finalViewport.y,
        finalViewport.zoom,
        false
      );
      markProgrammaticSettle(finalViewport);
      try {
        // Commit once while isRightPanningRef is still true so the synchronous
        // onMove/onMoveEnd fired by setViewport does not re-toggle pan
        // attributes or suspend/remount the minimap.
        void setViewport(finalViewport);
      } finally {
        isRightPanningRef.current = false;
      }
    } else {
      isRightPanningRef.current = false;
    }
    isPanningRef.current = false;
    if (!isZoomingRef.current) {
      setCanvasBrowserInteracting(false);
    }
    setPanMinimapSuspended(false);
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
      if (wheelPanRafRef.current !== null) {
        window.cancelAnimationFrame(wheelPanRafRef.current);
        wheelPanRafRef.current = null;
      }
      liveWheelPanRef.current = null;
      isWheelPanningRef.current = false;
      liveRightPanRef.current = null;
      isRightPanningRef.current = false;
      liveZoomRef.current = null;
      liveZoomDomRef.current = null;
      isZoomingRef.current = false;
      isPanningRef.current = false;
      lastProgrammaticSettleRef.current = null;
      surfaceRef.current?.removeAttribute('data-canvas-panning');
      surfaceRef.current?.removeAttribute('data-canvas-drag-panning');
      surfaceRef.current?.removeAttribute('data-canvas-zooming');
      setCanvasBrowserInteracting(false);
      panMinimapSuspendedRef.current = false;
      zoomMinimapSuspendedRef.current = false;
      if (includeMinimap) {
        dragMinimapSuspendedRef.current = false;
        manualMinimapSuspendedRef.current = false;
      }
      syncMinimapSuspended();
    },
    [surfaceRef, syncMinimapSuspended]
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
        setPanMinimapSuspended(true);
      }
    },
    [setPanMinimapSuspended, surfaceRef]
  );

  const handleMoveStart = useCallback(
    (event: unknown, viewport: Viewport) => {
      if (
        isRightPanningRef.current ||
        isWheelPanningRef.current ||
        isZoomingRef.current
      ) {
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
      if (
        isRightPanningRef.current ||
        isWheelPanningRef.current ||
        isZoomingRef.current
      ) {
        return;
      }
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
      if (
        isRightPanningRef.current ||
        isWheelPanningRef.current ||
        isZoomingRef.current
      ) {
        pendingViewport.current = viewport;
        pendingViewportDirtyRef.current = true;
        zoomRef.current = viewport.zoom;
        syncCanvasLod(viewport.zoom);
        return;
      }
      if (!isPanningRef.current && isDuplicateProgrammaticMoveEnd(viewport)) {
        return;
      }
      pendingViewport.current = viewport;
      pendingViewportDirtyRef.current = true;
      zoomRef.current = viewport.zoom;
      syncCanvasLod(viewport.zoom);
      isPanningRef.current = false;
      surfaceRef.current?.removeAttribute('data-canvas-panning');
      setCanvasBrowserInteracting(false);
      setPanMinimapSuspended(false);
      notifyCanvasBrowserViewportChange(viewport.zoom);
      scheduleViewportSave();
    },
    [
      isDuplicateProgrammaticMoveEnd,
      pendingViewport,
      pendingViewportDirtyRef,
      scheduleViewportSave,
      setPanMinimapSuspended,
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
    const zoom = getLiveViewport().zoom;
    zoomRef.current = zoom;
    return zoom;
  }, [getLiveViewport, zoomRef]);

  const focusCanvasNode = useCallback(
    (node: SessionCanvasNode) => {
      if (liveWheelPanRef.current) {
        settleWheelPanRef.current();
      }
      if (liveZoomRef.current) {
        flushPendingCanvasModifierZoom(surfaceRef.current);
      }
      const rect = worldRect(documentRef.current.nodes, node);
      const zoom = currentCanvasZoom();
      void setCenter(rect.x + rect.width / 2, rect.y + rect.height / 2, {
        duration: 280,
        zoom,
      });
    },
    [currentCanvasZoom, documentRef, setCenter, surfaceRef]
  );

  return {
    suspendMinimapStore,
    setMinimapSuspended,
    setDragMinimapSuspended,
    getLiveViewport,
    applyDirectDomZoom,
    settleDirectDomZoom,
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
