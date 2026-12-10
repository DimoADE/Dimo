import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type MutableRefObject,
  type RefObject,
} from 'react';
import { useWorkspaceOverlay } from '@/contexts/WorkspaceOverlayContext';
import { nativeSurfaceDestinationProgress } from '@/lib/nativeSurfaceHandoff';
import { isWindowFocused } from '@/stores/windowFocusStore';
import { enqueueSurfaceBounds } from '../browserPanelLifetime';
import { canvasLayerCoversBrowser } from '../browserSurfaceBounds';
import { freezeFrameSrc } from '../pickHandoff';
import {
  boundsKey,
  decodeOffscreen,
  measureSurface,
  nextFrame,
  nextPaint,
  overlayCoversBrowser,
} from './surfaceGeometry';
import type {
  BrowserDispatchFn,
  FreezePayload,
  HostBrowserPanelApi,
  OverlayOcclusionState,
} from './types';

interface UseBrowserSurfaceOcclusionOptions {
  isElectronSurface: boolean;
  panelVisible: boolean;
  panelApi?: HostBrowserPanelApi;
  rootRef: RefObject<HTMLDivElement | null>;
  hostRef: RefObject<HTMLDivElement | null>;
  tabIdRef: MutableRefObject<string | null>;
  mountedRef: MutableRefObject<boolean>;
  dispatchRef: MutableRefObject<BrowserDispatchFn>;
  loadingRef: MutableRefObject<boolean>;
  loading: boolean;
  error: string | null;
  tabId: string | null;
}

export function useBrowserSurfaceOcclusion({
  isElectronSurface,
  panelVisible,
  panelApi,
  rootRef,
  hostRef,
  tabIdRef,
  mountedRef,
  dispatchRef,
  loadingRef,
  loading,
  error,
  tabId,
}: UseBrowserSurfaceOcclusionOptions) {
  const overlay = useWorkspaceOverlay();
  const latestOverlayOcclusionRef = useRef<OverlayOcclusionState>({
    hide: false,
    rects: [],
  });
  const pendingOverlayAckRef = useRef(false);
  const occludedRef = useRef(false);
  const dockVisibleRef = useRef(panelApi?.isVisible ?? true);
  if (typeof panelApi?.isVisible === 'boolean') {
    dockVisibleRef.current = panelApi.isVisible;
  }
  const panelVisibleRef = useRef(panelVisible);
  panelVisibleRef.current = panelVisible;
  const visibleRef = useRef(panelVisible && dockVisibleRef.current);
  visibleRef.current =
    mountedRef.current && panelVisibleRef.current && dockVisibleRef.current;

  const [frozen, setFrozen] = useState<string | null>(null);
  const frozenRef = useRef<string | null>(null);
  const lastFreezeRef = useRef<string | null>(null);
  const freezeGenRef = useRef(0);
  const freezeInFlightRef = useRef<Promise<string | null> | null>(null);
  const hideTargetRef = useRef<boolean | null>(null);
  const hideSeqRef = useRef(0);
  const lastPushedBoundsRef = useRef('');
  const captureFreezeRef = useRef<() => Promise<string | null>>(
    async () => null
  );
  const reconcileOcclusionRef = useRef<() => void>(() => {});

  const updateFrozen = useCallback((next: string | null) => {
    frozenRef.current = next;
    setFrozen(next);
  }, []);

  const syncBounds = useCallback(async () => {
    if (isElectronSurface) return;
    const currentTabId = tabIdRef.current;
    if (!currentTabId || !mountedRef.current) return;
    const bounds = measureSurface(
      hostRef.current,
      mountedRef.current && panelVisibleRef.current && dockVisibleRef.current,
      occludedRef.current
    );
    lastPushedBoundsRef.current = boundsKey(bounds);
    await enqueueSurfaceBounds(currentTabId, dispatchRef.current, bounds);
  }, [dispatchRef, hostRef, isElectronSurface, mountedRef, tabIdRef]);

  const waitForSurfaceBounds = useCallback(async () => {
    if (isElectronSurface) {
      return measureSurface(hostRef.current, visibleRef.current, false);
    }
    for (let i = 0; i < 12; i += 1) {
      const bounds = measureSurface(
        hostRef.current,
        visibleRef.current,
        occludedRef.current
      );
      if (bounds.visible && bounds.width >= 32 && bounds.height >= 32) {
        return bounds;
      }
      await nextFrame();
    }
    return measureSurface(
      hostRef.current,
      visibleRef.current,
      occludedRef.current
    );
  }, [hostRef, isElectronSurface]);

  const waitForStableSurfaceBounds = useCallback(async () => {
    let previousSignature = '';
    let matches = 0;
    for (let i = 0; i < 24; i += 1) {
      const bounds = measureSurface(hostRef.current, visibleRef.current, false);
      const laidOut = bounds.width >= 32 && bounds.height >= 32;
      const progress = nativeSurfaceDestinationProgress({
        signature: boundsKey({ ...bounds, visible: true }),
        laidOut,
        previousSignature,
        matches,
      });
      previousSignature = progress.previousSignature;
      matches = progress.matches;
      if (progress.ready) return bounds;
      await nextFrame();
    }
    return measureSurface(hostRef.current, visibleRef.current, false);
  }, [hostRef]);

  useLayoutEffect(() => {
    if (isElectronSurface) return undefined;
    let disposed = false;
    let scheduled = false;
    let reconcileRafId: number | null = null;
    let pendingReconcile = false;

    const flush = () => {
      if (disposed || !mountedRef.current) return;
      const currentTabId = tabIdRef.current;
      if (!currentTabId) return;
      const bounds = measureSurface(
        hostRef.current,
        mountedRef.current && panelVisibleRef.current && dockVisibleRef.current,
        occludedRef.current
      );
      const signature = boundsKey(bounds);
      if (signature === lastPushedBoundsRef.current) return;
      lastPushedBoundsRef.current = signature;
      void enqueueSurfaceBounds(currentTabId, dispatchRef.current, bounds);
    };

    const schedule = () => {
      if (disposed || scheduled) return;
      scheduled = true;
      queueMicrotask(() => {
        scheduled = false;
        flush();
      });
    };

    const runReconcileAndFlush = () => {
      if (disposed || !mountedRef.current) return;
      if (visibleRef.current && !document.hidden && isWindowFocused()) {
        reconcileOcclusionRef.current();
      }
      flush();
    };

    const scheduleReconcile = () => {
      if (disposed) return;
      if (
        !visibleRef.current ||
        (typeof document !== 'undefined' && document.hidden) ||
        !isWindowFocused()
      ) {
        schedule();
        return;
      }
      if (pendingReconcile) return;
      pendingReconcile = true;
      if (typeof window.requestAnimationFrame === 'function') {
        reconcileRafId = window.requestAnimationFrame(() => {
          reconcileRafId = null;
          pendingReconcile = false;
          runReconcileAndFlush();
        });
      } else {
        queueMicrotask(() => {
          pendingReconcile = false;
          runReconcileAndFlush();
        });
      }
    };

    const observer = new ResizeObserver(scheduleReconcile);
    const root = rootRef.current;
    const host = hostRef.current;
    if (root) observer.observe(root);
    if (host) observer.observe(host);
    const parent = root?.parentElement;
    if (parent) observer.observe(parent);
    const groupEl = panelApi?.group?.element;
    if (groupEl) observer.observe(groupEl);
    const canvasRoot =
      host?.closest('[data-canvas-surface]') ??
      root?.closest('[data-canvas-surface]') ??
      host?.closest('.react-flow') ??
      root?.closest('.react-flow');
    if (canvasRoot instanceof HTMLElement) {
      observer.observe(canvasRoot);
    }

    // Observe only the shallow React Flow viewport transform and top-level node
    // list container (never `subtree: true`) so streaming content inside canvas
    // nodes never triggers occlusion layout reads.
    let viewportObserver: MutationObserver | null = null;
    if (canvasRoot && typeof MutationObserver !== 'undefined') {
      const flowViewport = canvasRoot.querySelector('.react-flow__viewport');
      const flowNodes = canvasRoot.querySelector('.react-flow__nodes');
      if (flowViewport || flowNodes) {
        viewportObserver = new MutationObserver(scheduleReconcile);
        if (flowViewport) {
          viewportObserver.observe(flowViewport, {
            attributes: true,
            attributeFilter: ['style'],
          });
        }
        if (flowNodes) {
          viewportObserver.observe(flowNodes, {
            childList: true,
          });
        }
      }
    }

    const handleVisibilityOrFocus = () => {
      if (visibleRef.current && !document.hidden && isWindowFocused()) {
        scheduleReconcile();
      } else {
        schedule();
      }
    };

    const handleScrollOrLayout = () => {
      if (!visibleRef.current || document.hidden || !isWindowFocused()) return;
      scheduleReconcile();
    };

    window.addEventListener('resize', scheduleReconcile);
    window.addEventListener('scroll', handleScrollOrLayout, {
      capture: true,
      passive: true,
    });
    window.addEventListener('focus', handleVisibilityOrFocus);
    window.addEventListener('blur', handleVisibilityOrFocus);
    window.addEventListener('pointerup', handleScrollOrLayout, {
      capture: true,
      passive: true,
    });
    document.addEventListener('visibilitychange', handleVisibilityOrFocus);
    window.visualViewport?.addEventListener('resize', scheduleReconcile);
    window.visualViewport?.addEventListener('scroll', handleScrollOrLayout);
    const disposePanel = panelApi?.onDidDimensionsChange?.(scheduleReconcile);
    const disposeGroup =
      panelApi?.group?.api?.onDidDimensionsChange?.(scheduleReconcile);
    const disposeVisibility = panelApi?.onDidVisibilityChange?.((event) => {
      dockVisibleRef.current = event.isVisible;
      visibleRef.current =
        mountedRef.current && panelVisibleRef.current && dockVisibleRef.current;
      scheduleReconcile();
    });

    if (visibleRef.current && !document.hidden && isWindowFocused()) {
      reconcileOcclusionRef.current();
    }
    schedule();
    return () => {
      disposed = true;
      scheduled = false;
      pendingReconcile = false;
      if (reconcileRafId !== null) {
        window.cancelAnimationFrame(reconcileRafId);
        reconcileRafId = null;
      }
      observer.disconnect();
      viewportObserver?.disconnect();
      window.removeEventListener('resize', scheduleReconcile);
      window.removeEventListener('scroll', handleScrollOrLayout, true);
      window.removeEventListener('focus', handleVisibilityOrFocus);
      window.removeEventListener('blur', handleVisibilityOrFocus);
      window.removeEventListener('pointerup', handleScrollOrLayout, true);
      document.removeEventListener('visibilitychange', handleVisibilityOrFocus);
      window.visualViewport?.removeEventListener('resize', scheduleReconcile);
      window.visualViewport?.removeEventListener(
        'scroll',
        handleScrollOrLayout
      );
      disposePanel?.dispose();
      disposeGroup?.dispose();
      disposeVisibility?.dispose();
    };
  }, [
    dispatchRef,
    error,
    hostRef,
    isElectronSurface,
    mountedRef,
    panelApi,
    rootRef,
    tabId,
    tabIdRef,
  ]);

  useLayoutEffect(() => {
    panelVisibleRef.current = panelVisible;
    visibleRef.current =
      mountedRef.current && panelVisibleRef.current && dockVisibleRef.current;
    void syncBounds();
  }, [mountedRef, panelVisible, syncBounds]);

  const captureFreeze = useCallback((): Promise<string | null> => {
    if (freezeInFlightRef.current) return freezeInFlightRef.current;
    const currentTabId = tabIdRef.current;
    if (!currentTabId || occludedRef.current) {
      return Promise.resolve(lastFreezeRef.current);
    }
    const gen = freezeGenRef.current;
    let work: Promise<string | null> | null = null;
    work = (async () => {
      try {
        const frame = (await dispatchRef.current('surface.freeze', {
          tabId: currentTabId,
        })) as FreezePayload | null;
        if (freezeGenRef.current !== gen) return lastFreezeRef.current;
        const src = freezeFrameSrc(frame) ?? lastFreezeRef.current;
        if (src) {
          lastFreezeRef.current = src;
          await decodeOffscreen(src);
        }
        return freezeGenRef.current === gen ? src : lastFreezeRef.current;
      } finally {
        if (freezeInFlightRef.current === work) {
          freezeInFlightRef.current = null;
        }
      }
    })();
    freezeInFlightRef.current = work;
    return work;
  }, [dispatchRef, tabIdRef]);
  captureFreezeRef.current = captureFreeze;

  useLayoutEffect(() => {
    if (isElectronSurface) return undefined;
    return overlay.registerNativeSurfaceHost();
  }, [isElectronSurface, overlay]);

  const reconcileOcclusion = useCallback(() => {
    if (isElectronSurface) return;
    const ackIfPending = () => {
      if (pendingOverlayAckRef.current) {
        pendingOverlayAckRef.current = false;
        overlay.ackOverlayReady();
      }
    };
    if (!mountedRef.current) {
      ackIfPending();
      return;
    }
    const hide =
      overlayCoversBrowser(
        hostRef.current,
        latestOverlayOcclusionRef.current
      ) || canvasLayerCoversBrowser(hostRef.current);
    if (
      occludedRef.current === hide &&
      hideTargetRef.current == null &&
      (hide || !frozenRef.current)
    ) {
      ackIfPending();
      return;
    }
    if (hideTargetRef.current === hide) {
      ackIfPending();
      return;
    }
    hideSeqRef.current += 1;
    const seq = hideSeqRef.current;
    hideTargetRef.current = hide;
    if (!hide) {
      occludedRef.current = true;
      void (async () => {
        await syncBounds();
        if (!mountedRef.current || hideSeqRef.current !== seq) return;
        await waitForStableSurfaceBounds();
        if (!mountedRef.current || hideSeqRef.current !== seq) return;
        occludedRef.current = false;
        await syncBounds();
        if (!mountedRef.current || hideSeqRef.current !== seq) return;
        await nextPaint();
        if (!mountedRef.current || hideSeqRef.current !== seq) return;
        updateFrozen(null);
        hideTargetRef.current = null;
        ackIfPending();
      })();
      return;
    }
    void (async () => {
      let src = lastFreezeRef.current;
      if (freezeInFlightRef.current) {
        src = (await freezeInFlightRef.current) ?? src;
      } else if (!src) {
        src = await captureFreezeRef.current();
      }
      if (!mountedRef.current || hideSeqRef.current !== seq) return;
      if (src) {
        lastFreezeRef.current = src;
        await decodeOffscreen(src);
        if (!mountedRef.current || hideSeqRef.current !== seq) return;
        updateFrozen(src);
        await nextPaint();
        if (!mountedRef.current || hideSeqRef.current !== seq) return;
      }
      occludedRef.current = true;
      await syncBounds();
      if (!mountedRef.current || hideSeqRef.current !== seq) return;
      hideTargetRef.current = null;
      ackIfPending();
    })();
  }, [
    hostRef,
    isElectronSurface,
    mountedRef,
    overlay,
    syncBounds,
    updateFrozen,
    waitForStableSurfaceBounds,
  ]);
  reconcileOcclusionRef.current = reconcileOcclusion;

  useLayoutEffect(() => {
    if (isElectronSurface) return undefined;
    return overlay.subscribeNativeSurfaceOcclusion((occlusion) => {
      latestOverlayOcclusionRef.current = occlusion;
      pendingOverlayAckRef.current = true;
      reconcileOcclusion();
    });
  }, [isElectronSurface, overlay, reconcileOcclusion]);

  useEffect(() => {
    if (isElectronSurface) return undefined;
    const prefetch = () => {
      if (
        !tabIdRef.current ||
        occludedRef.current ||
        !visibleRef.current ||
        loadingRef.current
      ) {
        return;
      }
      void captureFreezeRef.current();
    };
    window.addEventListener('pointerdown', prefetch, true);
    return () => window.removeEventListener('pointerdown', prefetch, true);
  }, [isElectronSurface, loadingRef, tabIdRef]);

  useEffect(() => {
    if (
      isElectronSurface ||
      loading ||
      !tabId ||
      !panelVisible ||
      occludedRef.current
    ) {
      return;
    }
    void captureFreezeRef.current();
  }, [isElectronSurface, loading, panelVisible, tabId]);

  const revealSurface = useCallback(() => {
    hideSeqRef.current += 1;
    hideTargetRef.current = null;
    occludedRef.current = false;
    updateFrozen(null);
    void syncBounds();
  }, [syncBounds, updateFrozen]);

  return {
    frozen,
    occludedRef,
    dockVisibleRef,
    panelVisibleRef,
    visibleRef,
    lastFreezeRef,
    freezeGenRef,
    hideSeqRef,
    hideTargetRef,
    lastPushedBoundsRef,
    updateFrozen,
    syncBounds,
    waitForSurfaceBounds,
    waitForStableSurfaceBounds,
    revealSurface,
  };
}
