import { memo, useEffect, useRef } from 'react';
import { useReactFlow, useStore, type Viewport } from '@xyflow/react';
import { isMac } from '@/utils/platform';
import {
  isCanvasModifierZoomWheel,
  nextCanvasModifierZoom,
} from './canvasModifierZoom';

type CanvasDirectPanFlushHandler = () => Viewport | null;

const directPanFlushRegistry = new WeakMap<
  HTMLElement,
  CanvasDirectPanFlushHandler
>();

const modifierZoomFlushEntries = new Set<{
  domNode: HTMLElement;
  flush: () => void;
}>();

/**
 * Registers a synchronous flush callback for direct-DOM pan gestures (e.g.
 * direct-DOM wheel pan) on a canvas surface so modifier-wheel zoom commits any
 * pending pan offset before reading the base viewport.
 */
export function registerCanvasDirectPanFlush(
  surface: HTMLElement,
  flush: CanvasDirectPanFlushHandler
): () => void {
  directPanFlushRegistry.set(surface, flush);
  return () => {
    if (directPanFlushRegistry.get(surface) === flush) {
      directPanFlushRegistry.delete(surface);
    }
  };
}

/**
 * Flushes any queued rAF modifier-zoom frame and clears cached zoom state on
 * the canvas surface before a direct-DOM pan gesture begins.
 */
export function flushPendingCanvasModifierZoom(
  surface: HTMLElement | null
): void {
  if (!surface) return;
  for (const entry of modifierZoomFlushEntries) {
    if (surface.contains(entry.domNode)) {
      entry.flush();
    }
  }
}

function flushPendingCanvasDirectPan(domNode: HTMLElement): Viewport | null {
  let current: HTMLElement | null = domNode;
  while (current) {
    const flush = directPanFlushRegistry.get(current);
    if (flush) {
      return flush();
    }
    current = current.parentElement;
  }
  return null;
}

const ZOOM_SETTLE_MS = 100;

export interface CanvasModifierWheelZoomProps {
  minZoom: number;
  maxZoom: number;
  getLiveViewport?: () => Viewport;
  onZoomFrame?: (next: Viewport) => void;
  onZoomSettle?: (finalViewport: Viewport) => void;
}

/**
 * React Flow refuses wheel gestures whose target sits inside `.nowheel`.
 * Expanded canvas nodes use that class so a plain scroll moves the thread
 * instead of the board. Capture Ctrl/Cmd+wheel on the flow root first and
 * zoom toward the pointer even when it is over a node.
 */
export const CanvasModifierWheelZoom = memo(function CanvasModifierWheelZoom({
  minZoom,
  maxZoom,
  getLiveViewport,
  onZoomFrame,
  onZoomSettle,
}: CanvasModifierWheelZoomProps) {
  const { getViewport, setViewport } = useReactFlow();
  const domNode = useStore((state) => state.domNode);
  const getViewportRef = useRef(getViewport);
  const setViewportRef = useRef(setViewport);
  const getLiveViewportRef = useRef(getLiveViewport);
  const onZoomFrameRef = useRef(onZoomFrame);
  const onZoomSettleRef = useRef(onZoomSettle);
  getViewportRef.current = getViewport;
  setViewportRef.current = setViewport;
  getLiveViewportRef.current = getLiveViewport;
  onZoomFrameRef.current = onZoomFrame;
  onZoomSettleRef.current = onZoomSettle;

  useEffect(() => {
    if (!domNode) return;

    let cachedBounds: DOMRect | null = null;
    let rafId: number | null = null;
    let settleTimerId: number | null = null;
    let lastAppliedViewport: Viewport | null = null;
    let pendingViewport: Viewport | null = null;
    let hasUnsettledDirectZoom = false;

    const invalidateBounds = () => {
      cachedBounds = null;
    };

    const resizeObserver =
      typeof ResizeObserver !== 'undefined'
        ? new ResizeObserver(invalidateBounds)
        : null;
    resizeObserver?.observe(domNode);
    window.addEventListener('resize', invalidateBounds);

    const clearSettleTimer = () => {
      if (settleTimerId !== null) {
        window.clearTimeout(settleTimerId);
        settleTimerId = null;
      }
    };

    const applyViewportFrame = (next: Viewport) => {
      lastAppliedViewport = next;
      if (onZoomFrameRef.current && onZoomSettleRef.current) {
        hasUnsettledDirectZoom = true;
        onZoomFrameRef.current(next);
      } else {
        void setViewportRef.current(next);
      }
    };

    const flushZoomFrame = () => {
      rafId = null;
      const next = pendingViewport;
      pendingViewport = null;
      if (!next) {
        return;
      }
      applyViewportFrame(next);
    };

    const settleZoom = () => {
      settleTimerId = null;
      if (rafId !== null) {
        window.cancelAnimationFrame(rafId);
        rafId = null;
      }
      if (pendingViewport) {
        const next = pendingViewport;
        pendingViewport = null;
        lastAppliedViewport = next;
        if (onZoomFrameRef.current && onZoomSettleRef.current) {
          hasUnsettledDirectZoom = true;
        } else {
          void setViewportRef.current(next);
        }
      }
      const finalViewport = lastAppliedViewport;
      const shouldSettleDirect =
        hasUnsettledDirectZoom && Boolean(finalViewport);
      hasUnsettledDirectZoom = false;
      lastAppliedViewport = null;
      cachedBounds = null;
      if (shouldSettleDirect && finalViewport) {
        onZoomSettleRef.current?.(finalViewport);
      }
    };

    const flushPendingZoom = () => {
      clearSettleTimer();
      settleZoom();
    };

    const zoomFlushEntry = { domNode, flush: flushPendingZoom };
    modifierZoomFlushEntries.add(zoomFlushEntry);

    const onWheel = (event: WheelEvent) => {
      if (!isCanvasModifierZoomWheel(event)) return;
      event.preventDefault();
      event.stopPropagation();

      const flushedPanViewport = flushPendingCanvasDirectPan(domNode);
      if (flushedPanViewport) {
        pendingViewport = null;
        lastAppliedViewport = flushedPanViewport;
      }

      if (!cachedBounds) {
        cachedBounds = domNode.getBoundingClientRect();
      }
      const baseViewport =
        pendingViewport ??
        lastAppliedViewport ??
        (getLiveViewportRef.current
          ? getLiveViewportRef.current()
          : getViewportRef.current());
      const next = nextCanvasModifierZoom({
        viewport: baseViewport,
        pointerX: event.clientX - cachedBounds.left,
        pointerY: event.clientY - cachedBounds.top,
        deltaY: event.deltaY,
        deltaMode: event.deltaMode,
        pinchBoost: event.ctrlKey && isMac(),
        minZoom,
        maxZoom,
      });

      if (next === baseViewport) {
        if (
          hasUnsettledDirectZoom ||
          pendingViewport !== null ||
          lastAppliedViewport !== null
        ) {
          clearSettleTimer();
          settleTimerId = window.setTimeout(settleZoom, ZOOM_SETTLE_MS);
        }
        return;
      }

      pendingViewport = next;
      if (rafId === null) {
        rafId = window.requestAnimationFrame(flushZoomFrame);
      }
      clearSettleTimer();
      settleTimerId = window.setTimeout(settleZoom, ZOOM_SETTLE_MS);
    };

    domNode.addEventListener('wheel', onWheel, {
      capture: true,
      passive: false,
    });
    return () => {
      modifierZoomFlushEntries.delete(zoomFlushEntry);
      flushPendingZoom();
      resizeObserver?.disconnect();
      window.removeEventListener('resize', invalidateBounds);
      domNode.removeEventListener('wheel', onWheel, { capture: true });
    };
  }, [domNode, maxZoom, minZoom]);

  return null;
});
