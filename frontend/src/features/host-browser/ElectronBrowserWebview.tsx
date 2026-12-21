import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { Moon, Pin, PinOff } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { getDesktopShell } from '@/lib/desktopShell';
import {
  getAgentActivity,
  subscribeBrowserChrome,
} from './browserChromeStore';
import type { BrowserSurfaceHost } from './browserPanelLifetime';
import {
  AUDIBLE_RECHECK_INTERVAL_MS,
  CANVAS_HIBERNATE_DELAY_MS,
  computeNextHibernateDelayMs,
  DOCKVIEW_HIBERNATE_IDLE_MS,
  HIBERNATE_AGENT_ACTIVITY_GRACE_MS,
  HIBERNATE_INTERACTION_GRACE_MS,
  isWebviewRuntimeAudible,
} from './browserTabHibernation';
import {
  acquireElectronBrowserSurface,
  registerElectronBrowserCallbacks,
  registerElectronBrowserTab,
  setElectronBrowserTabAudible,
  setElectronBrowserTabKeepAwake,
  subscribeCanvasBrowserViewportChange,
  touchElectronBrowserTabActive,
  touchElectronBrowserTabAgentActivity,
  updateElectronBrowserTab,
  useElectronBrowserSurfaceStore,
  wakeElectronBrowserTab,
  type ElectronBrowserSurfaceLease,
} from './electronBrowserSurfaceStore';
import {
  isSurfaceRectIntersectingClip,
  resolveHostBrowserZIndex,
  type ElectronBrowserClipRect,
  type ElectronBrowserRect,
} from './electronBrowserViewportLayout';
import {
  HostedElectronBrowserWebview,
  electronPartitionForProfile,
} from './HostedElectronBrowserWebview';

export const ELECTRON_BROWSER_WAKE_TAB_EVENT = 'electron-browser-wake-tab';

export {
  CANVAS_HIBERNATE_DELAY_MS,
  DOCKVIEW_HIBERNATE_IDLE_MS,
  HIBERNATE_AGENT_ACTIVITY_GRACE_MS,
  HIBERNATE_INTERACTION_GRACE_MS,
  electronPartitionForProfile,
};

const CANVAS_HIBERNATE_VIEWPORT_MARGIN_PX = 120;
const DOCKVIEW_CLIP_SELECTOR =
  '.dv-content-container, .dv-groupview, .workspace-stage-host';
const CANVAS_CLIP_SELECTOR =
  '[data-testid="workspace-canvas-stage"], [data-canvas-surface], .react-flow, .workspace-stage-host';

interface FreezeThumbnailPayload {
  mime?: string;
  data?: string;
}

export interface ElectronBrowserWebviewProps {
  tabId: string;
  url: string;
  profileId: string;
  surfaceHost: BrowserSurfaceHost;
  panelVisible: boolean;
  title?: string;
  favicon?: string;
  canHibernate?: boolean;
  keepAwake?: boolean;
  hibernateDelayMs?: number;
  interactionGraceMs?: number;
  agentActivityGraceMs?: number;
  surfaceZIndex?: number | null;
  backgroundColor?: string;
  onHistoryAvailabilityChange?: (canGoBack: boolean) => void;
  onSurfacePointerDown?: () => void;
  onKeepAwakeChange?: (keepAwake: boolean) => void;
}

function resolveStageClipRect(
  element: HTMLElement,
  surfaceHost: BrowserSurfaceHost
): ElectronBrowserClipRect | null {
  const selector =
    surfaceHost === 'canvas' ? CANVAS_CLIP_SELECTOR : DOCKVIEW_CLIP_SELECTOR;
  let clip: ElectronBrowserClipRect | null = null;
  let parent = element.parentElement;
  while (
    parent &&
    parent !== document.body &&
    parent !== document.documentElement
  ) {
    if (parent.matches(selector)) {
      const bounds = parent.getBoundingClientRect();
      if (bounds.width > 0 && bounds.height > 0) {
        if (!clip) {
          clip = {
            left: bounds.left,
            top: bounds.top,
            right: bounds.right,
            bottom: bounds.bottom,
          };
        } else {
          clip = {
            left: Math.max(clip.left, bounds.left),
            top: Math.max(clip.top, bounds.top),
            right: Math.min(clip.right, bounds.right),
            bottom: Math.min(clip.bottom, bounds.bottom),
          };
        }
      }
    }
    parent = parent.parentElement;
  }
  return clip;
}

function resolveDockviewCornerRadius(element: HTMLElement): number {
  const group = element.closest('.dv-groupview') as HTMLElement | null;
  if (!group) return 0;
  const isBottomCorner =
    group.getAttribute('data-stage-bottommost') === 'true' &&
    (group.getAttribute('data-stage-leftmost') === 'true' ||
      group.getAttribute('data-stage-rightmost') === 'true');
  return isBottomCorner ? 14 : 0;
}

/**
 * Slot controller for an Electron Host Browser surface.
 *
 * - On Infinite Canvas (`surfaceHost === 'canvas'`), renders `<webview>`
 *   directly inline inside the canvas node so CSS z-index, clipping, transforms,
 *   minimap/HUD overlays, and sibling cards compose natively without any
 *   Tauri-era occlusion or freeze-frame patchwork.
 * - In Dockview (`surfaceHost === 'dockview'`), leases a persistent root-mounted
 *   `<webview>` from `<ElectronBrowserHost />` so dragging tabs across split
 *   panes never reparents or reloads the guest WebContents.
 */
export function ElectronBrowserWebview({
  tabId,
  url,
  profileId,
  surfaceHost,
  panelVisible,
  title,
  favicon,
  canHibernate = true,
  keepAwake,
  hibernateDelayMs,
  interactionGraceMs = HIBERNATE_INTERACTION_GRACE_MS,
  agentActivityGraceMs = HIBERNATE_AGENT_ACTIVITY_GRACE_MS,
  surfaceZIndex,
  backgroundColor,
  onHistoryAvailabilityChange,
  onSurfacePointerDown,
  onKeepAwakeChange,
}: ElectronBrowserWebviewProps) {
  const { t } = useTranslation('panels');
  const hostMounted = useElectronBrowserSurfaceStore(
    (state) => state.hostMounted
  );
  const tabMeta = useElectronBrowserSurfaceStore((state) => state.tabs[tabId]);

  const effectiveHibernateDelayMs =
    hibernateDelayMs ??
    (surfaceHost === 'canvas'
      ? CANVAS_HIBERNATE_DELAY_MS
      : DOCKVIEW_HIBERNATE_IDLE_MS);
  const effectiveKeepAwake = Boolean(keepAwake ?? tabMeta?.keepAwake);
  const isTabAudible = Boolean(tabMeta?.audible);
  const lastInteractionAt = tabMeta?.lastInteractionAt ?? 0;
  const lastAgentActivityAt = tabMeta?.lastAgentActivityAt ?? 0;
  const wakeSeq = tabMeta?.wakeSeq ?? 0;

  const renderInline = surfaceHost === 'canvas' || !hostMounted;

  const slotRef = useRef<HTMLDivElement | null>(null);
  const leaseRef = useRef<ElectronBrowserSurfaceLease | null>(null);
  const lastUrlTabIdRef = useRef<string>(tabId);
  const lastUrlRef = useRef<string>(url || 'about:blank');
  const prevUrlForWakeRef = useRef<string>(url || '');
  const lastSeenWakeSeqRef = useRef<number>(wakeSeq);
  const latestUrlPropRef = useRef<string>(url);
  latestUrlPropRef.current = url;
  const hiddenSinceRef = useRef<number | null>(null);

  const [hibernated, setHibernated] = useState(false);
  const [hibernatedSnapshot, setHibernatedSnapshot] = useState<string | null>(
    null
  );
  const [inCanvasViewport, setInCanvasViewport] = useState(true);

  const hibernatedRef = useRef(false);
  hibernatedRef.current = hibernated;
  const panelVisibleRef = useRef(panelVisible);
  panelVisibleRef.current = panelVisible;
  const surfaceZIndexRef = useRef(surfaceZIndex);
  surfaceZIndexRef.current = surfaceZIndex;

  // Wake immediately on programmatic URL change while hibernated.
  useEffect(() => {
    const trimmed = url?.trim() ?? '';
    if (trimmed.length > 0) {
      lastUrlRef.current = trimmed;
    }
    if (trimmed !== prevUrlForWakeRef.current) {
      prevUrlForWakeRef.current = trimmed;
      if (trimmed.length > 0 && hibernatedRef.current) {
        hiddenSinceRef.current = null;
        wakeElectronBrowserTab(tabId, { reason: 'user', url: trimmed });
        setHibernated(false);
      }
    }
  }, [tabId, url]);

  // Wake immediately when toolbar actions (reload/navigate/back/forward) or
  // external callers bump the tab's wake sequence.
  useEffect(() => {
    if (wakeSeq > lastSeenWakeSeqRef.current) {
      lastSeenWakeSeqRef.current = wakeSeq;
      hiddenSinceRef.current = null;
      if (hibernatedRef.current) {
        setHibernated(false);
      }
    }
  }, [wakeSeq]);

  // Propagate recent agent activity from browserChromeStore into the hibernation
  // grace window so active MCP/agent turns do not hibernate underneath an agent.
  useEffect(() => {
    const syncAgentActivity = () => {
      const latestAt = getAgentActivity(tabId)[0]?.at ?? 0;
      if (latestAt > 0) {
        touchElectronBrowserTabAgentActivity(tabId, latestAt);
      }
    };
    syncAgentActivity();
    return subscribeBrowserChrome(syncAgentActivity);
  }, [tabId]);

  // Subscribe to main->renderer wake events emitted when dimo-browser MCP RPCs
  // target a detached (hibernated) UI tab, re-attaching within the 3s window.
  useEffect(() => {
    const events = getDesktopShell().events;
    if (!events?.listen) {
      return undefined;
    }
    let disposed = false;
    let unlisten: (() => void) | undefined;

    try {
      void Promise.resolve(
        events.listen(ELECTRON_BROWSER_WAKE_TAB_EVENT, (payload) => {
          if (disposed) return;
          const wakeTabId = (payload as { tabId?: unknown } | null)?.tabId;
          if (typeof wakeTabId !== 'string' || wakeTabId !== tabId) {
            return;
          }
          hiddenSinceRef.current = null;
          wakeElectronBrowserTab(tabId, { reason: 'agent' });
          setHibernated(false);
        })
      )
        .then((dispose) => {
          if (disposed) {
            dispose();
          } else {
            unlisten = dispose;
          }
        })
        .catch(() => undefined);
    } catch {
      return undefined;
    }

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [tabId]);

  // Register tab metadata in store; canvas tabs are marked `inline: true` so
  // root ElectronBrowserHost never mounts a duplicate `<webview>`.
  useLayoutEffect(() => {
    if (lastUrlTabIdRef.current !== tabId) {
      lastUrlTabIdRef.current = tabId;
      lastUrlRef.current = url || 'about:blank';
    } else if (url && url.trim().length > 0) {
      lastUrlRef.current = url;
    }
    registerElectronBrowserTab({
      tabId,
      url: url || lastUrlRef.current || 'about:blank',
      profileId,
      title,
      favicon,
      backgroundColor,
      hibernated,
      inline: surfaceHost === 'canvas',
      ...(keepAwake !== undefined ? { keepAwake } : {}),
    });
  }, [
    backgroundColor,
    favicon,
    hibernated,
    keepAwake,
    profileId,
    surfaceHost,
    tabId,
    title,
    url,
  ]);

  // Register callbacks for history and guest pointerdown notifications.
  useEffect(() => {
    const callbacks = {
      onHistoryAvailabilityChange,
      onPointerDown: onSurfacePointerDown,
    };
    return registerElectronBrowserCallbacks(tabId, callbacks);
  }, [onHistoryAvailabilityChange, onSurfacePointerDown, tabId]);

  // Reset local hibernation state on logical tabId switch.
  useEffect(() => {
    const nextUrl = latestUrlPropRef.current || 'about:blank';
    setHibernated(false);
    setHibernatedSnapshot(null);
    setInCanvasViewport(true);
    hiddenSinceRef.current = null;
    lastUrlRef.current = nextUrl;
    prevUrlForWakeRef.current = latestUrlPropRef.current?.trim() ?? '';
    lastSeenWakeSeqRef.current =
      useElectronBrowserSurfaceStore.getState().tabs[tabId]?.wakeSeq ?? 0;
  }, [tabId]);

  // Track whether a canvas browser card is outside the stage viewport for idle
  // hibernation and auto-wake whenever the user pans back into view.
  useLayoutEffect(() => {
    if (surfaceHost !== 'canvas') {
      return undefined;
    }
    const el = slotRef.current;
    if (!el) return undefined;

    const checkViewport = () => {
      // Skip forced layout reads while the canvas is actively panning/dragging;
      // pan-end / drag-end fires notifyCanvasBrowserViewportChange again once idle.
      if (useElectronBrowserSurfaceStore.getState().canvasInteracting) {
        return;
      }
      const target = slotRef.current;
      if (!target) return;
      const domRect = target.getBoundingClientRect();
      const rect: ElectronBrowserRect = {
        x: Math.round(domRect.x),
        y: Math.round(domRect.y),
        width: Math.max(0, Math.round(domRect.width)),
        height: Math.max(0, Math.round(domRect.height)),
      };
      const clipRect = resolveStageClipRect(target, 'canvas');
      const withinHibernateMargin =
        rect.width > 0 &&
        rect.height > 0 &&
        isSurfaceRectIntersectingClip(
          rect,
          clipRect,
          CANVAS_HIBERNATE_VIEWPORT_MARGIN_PX
        );
      setInCanvasViewport((prev) =>
        prev === withinHibernateMargin ? prev : withinHibernateMargin
      );
    };

    checkViewport();

    let disposed = false;
    let rafScheduled = false;
    let rafId: number | null = null;
    const scheduleCheck = () => {
      if (
        disposed ||
        rafScheduled ||
        !panelVisibleRef.current ||
        !slotRef.current
      ) {
        return;
      }
      rafScheduled = true;
      rafId = window.requestAnimationFrame(() => {
        rafScheduled = false;
        rafId = null;
        if (disposed || !panelVisibleRef.current) return;
        checkViewport();
      });
    };

    const unsubscribeViewport =
      subscribeCanvasBrowserViewportChange(scheduleCheck);
    const resizeObserver =
      typeof ResizeObserver !== 'undefined'
        ? new ResizeObserver(checkViewport)
        : null;
    resizeObserver?.observe(el);
    window.addEventListener('resize', checkViewport);
    window.addEventListener('scroll', scheduleCheck, {
      capture: true,
      passive: true,
    });

    return () => {
      disposed = true;
      if (rafScheduled && rafId !== null) {
        window.cancelAnimationFrame(rafId);
      }
      rafScheduled = false;
      rafId = null;
      unsubscribeViewport();
      resizeObserver?.disconnect();
      window.removeEventListener('resize', checkViewport);
      window.removeEventListener('scroll', scheduleCheck, true);
    };
  }, [panelVisible, surfaceHost, tabId]);

  // Smart idle hibernation for both Infinite Canvas (offscreen) and Dockview
  // (background tab): release the guest Chromium process after the idle window
  // while respecting audible playback, keep-awake pins, and recent interaction.
  const effectivelyVisibleForHibernate =
    surfaceHost === 'canvas' ? panelVisible && inCanvasViewport : panelVisible;

  useEffect(() => {
    if (!canHibernate || effectiveKeepAwake) {
      hiddenSinceRef.current = null;
      if (hibernated) {
        updateElectronBrowserTab(tabId, { hibernated: false });
        setHibernated(false);
      }
      return undefined;
    }

    if (effectivelyVisibleForHibernate) {
      hiddenSinceRef.current = null;
      touchElectronBrowserTabActive(tabId);
      if (hibernated) {
        updateElectronBrowserTab(tabId, { hibernated: false });
        setHibernated(false);
      }
      return undefined;
    }

    if (hibernated) {
      return undefined;
    }

    const now = Date.now();
    if (hiddenSinceRef.current === null) {
      hiddenSinceRef.current = now;
    }

    let cancelled = false;
    let timer: number | null = null;

    const scheduleCheck = () => {
      if (cancelled) return;
      const checkNow = Date.now();
      const latestTab = useElectronBrowserSurfaceStore.getState().tabs[tabId];
      const runtimeAudible = isWebviewRuntimeAudible(tabId);
      if (runtimeAudible && !latestTab?.audible) {
        setElectronBrowserTabAudible(tabId, true);
      }
      const currentlyAudible =
        Boolean(latestTab?.audible) || isTabAudible || runtimeAudible;
      const currentlyKeepAwake = Boolean(keepAwake ?? latestTab?.keepAwake);
      const currentLastInteractionAt =
        latestTab?.lastInteractionAt ?? lastInteractionAt;
      const currentLastAgentActivityAt = Math.max(
        latestTab?.lastAgentActivityAt ?? lastAgentActivityAt,
        getAgentActivity(tabId)[0]?.at ?? 0
      );

      if (currentlyKeepAwake) {
        return;
      }

      if (currentlyAudible) {
        const recheckMs = Math.max(
          50,
          Math.min(effectiveHibernateDelayMs, AUDIBLE_RECHECK_INTERVAL_MS)
        );
        timer = window.setTimeout(scheduleCheck, recheckMs);
        return;
      }

      const remainingMs = computeNextHibernateDelayMs({
        now: checkNow,
        hiddenSince: hiddenSinceRef.current ?? checkNow,
        lastInteractionAt: currentLastInteractionAt,
        lastAgentActivityAt: currentLastAgentActivityAt,
        idleDelayMs: effectiveHibernateDelayMs,
        interactionGraceMs,
        agentActivityGraceMs,
        canHibernate,
        keepAwake: currentlyKeepAwake,
        audible: currentlyAudible,
      });

      if (remainingMs === null) {
        return;
      }

      if (remainingMs > 0) {
        timer = window.setTimeout(scheduleCheck, remainingMs);
        return;
      }

      void (async () => {
        let dataUrl: string | null = null;
        try {
          const frame =
            await getDesktopShell().invoke<FreezeThumbnailPayload | null>(
              'electron_browser_capture_thumbnail',
              { tabId }
            );
          if (frame?.data) {
            const mime = frame.mime || 'image/jpeg';
            dataUrl = `data:${mime};base64,${frame.data}`;
          }
        } catch {
          // Hibernation proceeds even if thumbnail capture is unavailable.
        }
        if (cancelled) return;
        const postCaptureTab =
          useElectronBrowserSurfaceStore.getState().tabs[tabId];
        const postCaptureAgentAt = Math.max(
          postCaptureTab?.lastAgentActivityAt ?? 0,
          getAgentActivity(tabId)[0]?.at ?? 0
        );
        const postCaptureRemaining = computeNextHibernateDelayMs({
          now: Date.now(),
          hiddenSince: hiddenSinceRef.current ?? Date.now(),
          lastInteractionAt: postCaptureTab?.lastInteractionAt ?? 0,
          lastAgentActivityAt: postCaptureAgentAt,
          idleDelayMs: effectiveHibernateDelayMs,
          interactionGraceMs,
          agentActivityGraceMs,
          canHibernate,
          keepAwake: Boolean(keepAwake ?? postCaptureTab?.keepAwake),
          audible:
            Boolean(postCaptureTab?.audible) || isWebviewRuntimeAudible(tabId),
        });
        if (postCaptureRemaining === null || postCaptureRemaining > 0) {
          scheduleCheck();
          return;
        }
        setHibernatedSnapshot(dataUrl);
        updateElectronBrowserTab(tabId, { hibernated: true });
        setHibernated(true);
      })();
    };

    scheduleCheck();

    return () => {
      cancelled = true;
      if (timer !== null) {
        window.clearTimeout(timer);
      }
    };
  }, [
    agentActivityGraceMs,
    canHibernate,
    effectiveHibernateDelayMs,
    effectiveKeepAwake,
    effectivelyVisibleForHibernate,
    hibernated,
    interactionGraceMs,
    isTabAudible,
    keepAwake,
    lastAgentActivityAt,
    lastInteractionAt,
    surfaceHost,
    tabId,
    url,
  ]);

  // Dockview surface lease: synchronize slot geometry -> root ElectronBrowserHost.
  useLayoutEffect(() => {
    const el = slotRef.current;
    if (!el || hibernated || renderInline) {
      leaseRef.current?.release();
      leaseRef.current = null;
      return undefined;
    }

    let lease = acquireElectronBrowserSurface(tabId);
    leaseRef.current = lease;

    const syncGeometry = () => {
      const target = slotRef.current;
      if (!target) return;

      const domRect = target.getBoundingClientRect();
      const rect: ElectronBrowserRect = {
        x: Math.round(domRect.x),
        y: Math.round(domRect.y),
        width: Math.max(0, Math.round(domRect.width)),
        height: Math.max(0, Math.round(domRect.height)),
      };
      const clipRect = resolveStageClipRect(target, 'dockview');
      const zIndex = resolveHostBrowserZIndex(
        'dockview',
        surfaceZIndexRef.current
      );
      const cornerRadius = resolveDockviewCornerRadius(target);
      const intersectsStage = isSurfaceRectIntersectingClip(rect, clipRect, 0);
      const visible =
        panelVisibleRef.current &&
        !hibernatedRef.current &&
        rect.width > 0 &&
        rect.height > 0 &&
        intersectsStage;

      const presented = lease.present({
        rect,
        clipRect,
        visible,
        scale: 1,
        zIndex,
        cornerRadius,
        interactive: visible,
        surfaceHost: 'dockview',
        slotElement: target,
      });
      if (visible && !presented) {
        lease.release();
        lease = acquireElectronBrowserSurface(tabId);
        leaseRef.current = lease;
        lease.present({
          rect,
          clipRect,
          visible,
          scale: 1,
          zIndex,
          cornerRadius,
          interactive: visible,
          surfaceHost: 'dockview',
          slotElement: target,
        });
      }
    };

    let disposed = false;
    let rafId: number | null = null;
    const scheduleSyncGeometry = () => {
      if (
        disposed ||
        rafId !== null ||
        !panelVisibleRef.current ||
        hibernatedRef.current ||
        !slotRef.current
      ) {
        return;
      }
      rafId = window.requestAnimationFrame(() => {
        rafId = null;
        if (disposed || !panelVisibleRef.current || hibernatedRef.current) {
          return;
        }
        syncGeometry();
      });
    };

    syncGeometry();

    const resizeObserver =
      typeof ResizeObserver !== 'undefined'
        ? new ResizeObserver(syncGeometry)
        : null;
    if (resizeObserver) {
      resizeObserver.observe(el);
      const groupEl = el.closest('.dv-groupview');
      if (groupEl) resizeObserver.observe(groupEl);
      const stageEl = el.closest('.workspace-stage-host');
      if (stageEl) resizeObserver.observe(stageEl);
    }

    window.addEventListener('resize', syncGeometry);
    window.addEventListener('scroll', scheduleSyncGeometry, {
      capture: true,
      passive: true,
    });

    return () => {
      disposed = true;
      if (rafId !== null) {
        window.cancelAnimationFrame(rafId);
        rafId = null;
      }
      resizeObserver?.disconnect();
      window.removeEventListener('resize', syncGeometry);
      window.removeEventListener('scroll', scheduleSyncGeometry, true);
      lease.release();
      if (leaseRef.current === lease) {
        leaseRef.current = null;
      }
    };
  }, [
    backgroundColor,
    hibernated,
    panelVisible,
    renderInline,
    surfaceZIndex,
    tabId,
  ]);

  const handleToggleKeepAwake = () => {
    const next = !effectiveKeepAwake;
    setElectronBrowserTabKeepAwake(tabId, next);
    onKeepAwakeChange?.(next);
    if (next && hibernated) {
      setHibernated(false);
    }
  };

  const preservedUrl = tabMeta?.url || lastUrlRef.current || 'about:blank';
  const preservedTitle = title || tabMeta?.title || preservedUrl;
  const preservedFavicon = favicon || tabMeta?.favicon;

  return (
    <div
      ref={slotRef}
      data-testid="electron-browser-surface-slot"
      data-browser-surface-slot={tabId}
      data-surface-host={surfaceHost}
      className={
        hibernated
          ? 'relative h-full w-full overflow-hidden bg-background'
          : 'relative flex h-full w-full overflow-hidden'
      }
    >
      {hibernated ? (
        <>
          <button
            type="button"
            data-testid="electron-browser-hibernated"
            data-hibernated-url={preservedUrl}
            onClick={() => {
              hiddenSinceRef.current = null;
              wakeElectronBrowserTab(tabId, { reason: 'user' });
              setHibernated(false);
            }}
            className="relative block h-full w-full cursor-pointer overflow-hidden border-0 bg-background p-0 text-left"
          >
            {hibernatedSnapshot ? (
              <img
                src={hibernatedSnapshot}
                alt=""
                draggable={false}
                className="h-full w-full select-none object-cover opacity-90"
              />
            ) : (
              <div className="flex h-full w-full flex-col items-center justify-center gap-2 px-6 text-center">
                <div className="flex items-center gap-2 text-muted-foreground">
                  {preservedFavicon ? (
                    <img
                      src={preservedFavicon}
                      alt=""
                      draggable={false}
                      className="h-4 w-4 rounded-sm object-contain"
                    />
                  ) : (
                    <Moon className="h-4 w-4" aria-hidden="true" />
                  )}
                  <span className="max-w-md truncate text-sm font-medium text-foreground">
                    {preservedTitle}
                  </span>
                </div>
                <span className="max-w-md truncate text-xs text-muted-foreground">
                  {preservedUrl}
                </span>
              </div>
            )}
          </button>
          <button
            type="button"
            data-testid="electron-browser-keep-awake-toggle"
            aria-pressed={effectiveKeepAwake}
            title={
              effectiveKeepAwake
                ? t('browserPanel.keepAwakeAllowHibernation')
                : t('browserPanel.keepAwakeEnableTitle')
            }
            onClick={handleToggleKeepAwake}
            className="absolute right-2 top-2 inline-flex h-7 items-center gap-1 rounded-md border border-border/70 bg-background/85 px-2 text-xs text-muted-foreground shadow-sm backdrop-blur-sm transition-colors hover:bg-background hover:text-foreground"
          >
            {effectiveKeepAwake ? (
              <PinOff className="h-3.5 w-3.5" aria-hidden="true" />
            ) : (
              <Pin className="h-3.5 w-3.5" aria-hidden="true" />
            )}
            <span>{t('browserPanel.keepAwake')}</span>
          </button>
        </>
      ) : renderInline ? (
        <HostedElectronBrowserWebview
          tabId={tabId}
          inlineFallback
          panelVisible={panelVisible}
          surfaceHost={surfaceHost}
        />
      ) : null}
    </div>
  );
}
