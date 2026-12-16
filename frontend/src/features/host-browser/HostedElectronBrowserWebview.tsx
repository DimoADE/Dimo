import {
  createElement,
  memo,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from 'react';
import { getDesktopShell } from '@/lib/desktopShell';
import type { BrowserSurfaceHost } from './browserPanelLifetime';
import { registerWebviewAudibleProbe } from './browserTabHibernation';
import {
  getElectronBrowserCallbacks,
  setElectronBrowserTabAudible,
  subscribeLiveSurfaceGeometry,
  touchElectronBrowserTabInteraction,
  updateElectronBrowserTab,
  useElectronBrowserSurfaceStore,
  type LiveSurfaceGeometry,
} from './electronBrowserSurfaceStore';
import {
  computeHostedWebviewStyles,
  type ElectronBrowserRect,
} from './electronBrowserViewportLayout';

export const WEBVIEW_POINTER_DOWN_CHANNEL = 'dimo-browser:pointer-down';
export const MAX_WEBVIEW_CRASH_RECOVERIES = 3;

interface ElectronWebviewElement extends HTMLElement {
  getWebContentsId?: () => number;
  canGoBack?: () => boolean;
  getURL?: () => string;
  getTitle?: () => string;
  isCurrentlyAudible?: () => boolean;
  src?: string;
}

interface IpcMessageEvent extends Event {
  channel?: string;
  args?: unknown[];
}

interface RenderProcessGoneEvent extends Event {
  reason?: string;
}

interface PageTitleUpdatedEvent extends Event {
  title?: string;
}

interface PageFaviconUpdatedEvent extends Event {
  favicons?: string[];
}

export function electronPartitionForProfile(
  profileId: string,
  tabId: string
): string {
  const sanitize = (raw: string) => {
    const cleaned = raw
      .trim()
      .toLowerCase()
      .replace(/[^a-z0-9_-]+/g, '-')
      .replace(/^-+|-+$/g, '');
    return cleaned.length > 0 ? cleaned.slice(0, 64) : 'default';
  };

  const trimmed = profileId.trim();
  if (trimmed === 'ephemeral') {
    return `dimo-browser-ephemeral-${sanitize(tabId || 'session')}`;
  }
  return `persist:dimo-browser-${sanitize(trimmed || 'default')}`;
}

function dispatchHostPointerDown(slotElement: HTMLElement | null): void {
  const target =
    slotElement && slotElement.isConnected
      ? slotElement
      : typeof document !== 'undefined'
        ? document.body
        : null;
  if (!target) return;
  try {
    const EventCtor =
      typeof PointerEvent === 'function' ? PointerEvent : MouseEvent;
    target.dispatchEvent(
      new EventCtor('pointerdown', {
        bubbles: true,
        cancelable: true,
      })
    );
  } catch {
    target.dispatchEvent(
      new Event('pointerdown', { bubbles: true, cancelable: true })
    );
  }
}

function applyLiveGeometryToDom(
  wrapper: HTMLDivElement | null,
  webview: ElectronWebviewElement | null,
  geometry: LiveSurfaceGeometry,
  keepPaintableWhenInactive?: boolean
): void {
  if (!wrapper || !webview) return;
  const { wrapperStyle, webviewStyle } = computeHostedWebviewStyles({
    ...geometry,
    ...(keepPaintableWhenInactive !== undefined
      ? { keepPaintableWhenInactive }
      : {}),
  });

  wrapper.style.position = String(wrapperStyle.position ?? 'fixed');
  wrapper.style.left = String(wrapperStyle.left ?? '0px');
  wrapper.style.top = String(wrapperStyle.top ?? '0px');
  wrapper.style.width = String(wrapperStyle.width ?? '1px');
  wrapper.style.height = String(wrapperStyle.height ?? '1px');
  wrapper.style.zIndex = String(wrapperStyle.zIndex ?? -1);
  wrapper.style.overflow = String(wrapperStyle.overflow ?? 'hidden');
  wrapper.style.borderRadius =
    typeof wrapperStyle.borderRadius === 'number'
      ? `${wrapperStyle.borderRadius}px`
      : String(wrapperStyle.borderRadius ?? '0px');
  wrapper.style.clipPath = wrapperStyle.clipPath
    ? String(wrapperStyle.clipPath)
    : '';
  wrapper.style.visibility = String(wrapperStyle.visibility ?? 'hidden');
  wrapper.style.pointerEvents = String(wrapperStyle.pointerEvents ?? 'none');
  if (wrapperStyle.backgroundColor) {
    wrapper.style.backgroundColor = String(wrapperStyle.backgroundColor);
  }

  webview.style.display = 'flex';
  webview.style.width = String(webviewStyle.width ?? '100%');
  webview.style.height = String(webviewStyle.height ?? '100%');
  webview.style.transformOrigin = webviewStyle.transformOrigin
    ? String(webviewStyle.transformOrigin)
    : '';
  webview.style.transform = webviewStyle.transform
    ? String(webviewStyle.transform)
    : '';
  webview.style.transformStyle = webviewStyle.transformStyle
    ? String(webviewStyle.transformStyle)
    : '';
}

export interface HostedElectronBrowserWebviewProps {
  tabId: string;
  inlineFallback?: boolean;
  panelVisible?: boolean;
  surfaceHost?: BrowserSurfaceHost;
}

/**
 * Renders a single persistent Electron `<webview>` guest either inside the
 * fixed-order root host (for Dockview tabs that reparent across splits) or
 * directly inline inside an Infinite Canvas browser card so CSS stacking,
 * clipping, transforms, and HUD overlays work natively.
 */
export const HostedElectronBrowserWebview = memo(
  function HostedElectronBrowserWebview({
    tabId,
    inlineFallback = false,
    panelVisible = true,
    surfaceHost = 'dockview',
  }: HostedElectronBrowserWebviewProps) {
    const tab = useElectronBrowserSurfaceStore((state) => state.tabs[tabId]);
    const presentation = useElectronBrowserSurfaceStore(
      (state) => state.presentations[tabId]
    );
    const canvasInteracting = useElectronBrowserSurfaceStore(
      (state) => state.canvasInteracting
    );
    const overlayDragging = useElectronBrowserSurfaceStore(
      (state) => state.overlayDragging
    );

    const hasTab = Boolean(tab);
    const tabUrl = tab?.url;
    const tabUrlRef = useRef<string>(tabUrl || 'about:blank');
    tabUrlRef.current = tabUrl || 'about:blank';

    const wrapperRef = useRef<HTMLDivElement | null>(null);
    const webviewRef = useRef<ElectronWebviewElement | null>(null);
    const checkAttachmentRef = useRef<(() => void) | null>(null);
    const attachedWcIdRef = useRef<number | null>(null);
    const hasAttachedRef = useRef(false);
    const lastUrlRef = useRef<string>(tabUrl || 'about:blank');
    const crashCountRef = useRef(0);
    const lastRectRef = useRef<ElectronBrowserRect>({
      x: 0,
      y: 0,
      width: 800,
      height: 600,
    });
    const latestLiveGeometryRef = useRef<LiveSurfaceGeometry | null>(null);
    const surfaceHostRef = useRef(presentation?.surfaceHost ?? 'dockview');
    surfaceHostRef.current = presentation?.surfaceHost ?? 'dockview';

    const [mountSrc, setMountSrc] = useState<string | null>(() =>
      tabUrl && tabUrl.trim().length > 0 ? tabUrl : null
    );
    const [generation, setGeneration] = useState(0);
    const [hasAttached, setHasAttached] = useState(false);

    const profileId = tab?.profileId || 'default';
    const hibernated = Boolean(tab?.hibernated);
    const partition = electronPartitionForProfile(profileId, tabId);
    const effectiveMountSrc =
      mountSrc ?? (tabUrl && tabUrl.trim().length > 0 ? tabUrl : 'about:blank');

    useLayoutEffect(() => {
      if (mountSrc === null && tabUrl && tabUrl.trim().length > 0) {
        setMountSrc(tabUrl);
      }
    }, [mountSrc, tabUrl]);

    useEffect(() => {
      if (tabUrl && tabUrl.trim().length > 0) {
        lastUrlRef.current = tabUrl;
      }
    }, [tabUrl]);

    // Reset initial src while hibernated so waking immediately mounts at the latest URL.
    const prevHibernatedRef = useRef(hibernated);
    useLayoutEffect(() => {
      if (hibernated) {
        hasAttachedRef.current = false;
        setHasAttached(false);
        setMountSrc(null);
      } else if (prevHibernatedRef.current) {
        hasAttachedRef.current = false;
        setHasAttached(false);
        setMountSrc(tabUrlRef.current || lastUrlRef.current || 'about:blank');
        crashCountRef.current = 0;
      }
      prevHibernatedRef.current = hibernated;
    }, [hibernated]);

    if (
      presentation?.rect &&
      presentation.rect.width > 0 &&
      presentation.rect.height > 0
    ) {
      lastRectRef.current = presentation.rect;
    }

    // Subscribe to imperative 60fps geometry updates during canvas pan/zoom/drag.
    useLayoutEffect(() => {
      if (inlineFallback || hibernated) {
        latestLiveGeometryRef.current = null;
        return undefined;
      }
      return subscribeLiveSurfaceGeometry(tabId, (geometry) => {
        latestLiveGeometryRef.current = geometry;
        if (geometry.rect.width > 0 && geometry.rect.height > 0) {
          lastRectRef.current = geometry.rect;
        }
        const store = useElectronBrowserSurfaceStore.getState();
        const effectiveInteractive =
          geometry.interactive &&
          !store.overlayDragging &&
          !(surfaceHostRef.current === 'canvas' && store.canvasInteracting);
        applyLiveGeometryToDom(
          wrapperRef.current,
          webviewRef.current,
          {
            ...geometry,
            interactive: effectiveInteractive,
          },
          !hasAttachedRef.current ? true : undefined
        );
      });
    }, [hibernated, inlineFallback, tabId]);

    // Attach/detach guest WebContents on did-attach & dom-ready, handle pointerdown & crash recovery.
    useEffect(() => {
      if (!hasTab || hibernated) {
        hasAttachedRef.current = false;
        setHasAttached(false);
        return undefined;
      }
      const el = webviewRef.current;
      if (!el) {
        return undefined;
      }

      let disposed = false;

      const unregisterAudibleProbe = registerWebviewAudibleProbe(tabId, () => {
        if (disposed || typeof el.isCurrentlyAudible !== 'function') {
          return false;
        }
        try {
          return Boolean(el.isCurrentlyAudible());
        } catch {
          return false;
        }
      });

      let retryTimer: number | undefined;
      let attempts = 0;
      const attach = () => {
        if (disposed || typeof el.getWebContentsId !== 'function') {
          return;
        }
        let wcId: number;
        try {
          wcId = el.getWebContentsId();
        } catch {
          return;
        }
        if (
          !Number.isFinite(wcId) ||
          wcId <= 0 ||
          attachedWcIdRef.current === wcId
        ) {
          return;
        }
        window.clearTimeout(retryTimer);
        attachedWcIdRef.current = wcId;
        const retry = () => {
          if (disposed || attachedWcIdRef.current !== wcId) return;
          attachedWcIdRef.current = null;
          hasAttachedRef.current = false;
          setHasAttached(false);
          if (attempts < 3) {
            retryTimer = window.setTimeout(attach, 100 * 2 ** attempts++);
          }
        };
        let currentUrl = lastUrlRef.current;
        try {
          currentUrl = el.getURL?.() || currentUrl;
        } catch {
          // did-attach can precede the first committed navigation.
        }
        void getDesktopShell()
          .invoke<{ ok: boolean }>('electron_browser_attach', {
            tabId,
            webContentsId: wcId,
            profileId,
            url: currentUrl,
          })
          .then((result) => {
            if (disposed || attachedWcIdRef.current !== wcId) return;
            if (!result?.ok) return retry();
            attempts = 0;
            hasAttachedRef.current = true;
            setHasAttached(true);
          }, retry);
      };

      const syncHistory = () => {
        if (disposed) return;
        const metadataPatch: { url?: string; title?: string } = {};
        if (typeof el.getURL === 'function') {
          const nextUrl = el.getURL();
          if (nextUrl) {
            lastUrlRef.current = nextUrl;
            metadataPatch.url = nextUrl;
          }
        }
        if (typeof el.getTitle === 'function') {
          try {
            const nextTitle = el.getTitle()?.trim();
            if (nextTitle) {
              metadataPatch.title = nextTitle;
            }
          } catch {
            // Ignore before dom-ready
          }
        }
        if (metadataPatch.url || metadataPatch.title) {
          updateElectronBrowserTab(tabId, metadataPatch);
        }
        if (typeof el.canGoBack === 'function') {
          try {
            getElectronBrowserCallbacks(tabId)?.onHistoryAvailabilityChange?.(
              Boolean(el.canGoBack())
            );
          } catch {
            // Ignore before dom-ready
          }
        }
      };

      const onDidNavigate = () => {
        syncHistory();
        touchElectronBrowserTabInteraction(tabId);
      };

      const onPageTitleUpdated = (event: Event) => {
        if (disposed) return;
        const title = (event as PageTitleUpdatedEvent).title?.trim();
        if (title) {
          updateElectronBrowserTab(tabId, { title });
        }
      };

      const onPageFaviconUpdated = (event: Event) => {
        if (disposed) return;
        const favicons = (event as PageFaviconUpdatedEvent).favicons;
        const nextFavicon = favicons?.find(
          (entry) => typeof entry === 'string' && entry.trim().length > 0
        );
        if (nextFavicon) {
          updateElectronBrowserTab(tabId, { favicon: nextFavicon });
        }
      };

      const onMediaStartedPlaying = () => {
        if (disposed) return;
        setElectronBrowserTabAudible(tabId, true);
      };

      const onMediaPaused = () => {
        if (disposed) return;
        let stillAudible = false;
        if (typeof el.isCurrentlyAudible === 'function') {
          try {
            stillAudible = Boolean(el.isCurrentlyAudible());
          } catch {
            stillAudible = false;
          }
        }
        setElectronBrowserTabAudible(tabId, stillAudible);
      };

      const onDidAttach = () => {
        attach();
      };

      const onDomReady = () => {
        crashCountRef.current = 0;
        attach();
        syncHistory();
        getElectronBrowserCallbacks(tabId)?.onLoadFinished?.();
      };

      const onDidStopLoading = () => {
        syncHistory();
        getElectronBrowserCallbacks(tabId)?.onLoadFinished?.();
      };

      const notifyHostPointerInteraction = () => {
        if (disposed) return;
        touchElectronBrowserTabInteraction(tabId);
        const slotElement = inlineFallback
          ? (webviewRef.current?.parentElement ?? null)
          : (useElectronBrowserSurfaceStore.getState().presentations[tabId]
              ?.slotElement ?? null);
        dispatchHostPointerDown(slotElement);
        getElectronBrowserCallbacks(tabId)?.onPointerDown?.();
      };

      const onIpcMessage = (event: Event) => {
        const ipcEvent = event as IpcMessageEvent;
        if (ipcEvent.channel === WEBVIEW_POINTER_DOWN_CHANNEL) {
          notifyHostPointerInteraction();
        }
      };

      const onFocus = () => {
        notifyHostPointerInteraction();
      };

      const onRenderProcessGone = (event: Event) => {
        if (disposed) return;
        const goneEvent = event as RenderProcessGoneEvent;
        if (goneEvent.reason === 'clean-exit') {
          return;
        }
        if (crashCountRef.current >= MAX_WEBVIEW_CRASH_RECOVERIES) {
          return;
        }
        crashCountRef.current += 1;
        attachedWcIdRef.current = null;
        hasAttachedRef.current = false;
        setHasAttached(false);
        setMountSrc(lastUrlRef.current || tabUrlRef.current || 'about:blank');
        setGeneration((prev) => prev + 1);
      };

      // A moved inline guest may receive a new WebContents without a React remount.
      const onReveal = () => {
        if (!document.hidden && el.isConnected) attach();
      };
      checkAttachmentRef.current = onReveal;
      window.addEventListener('focus', onReveal);
      document.addEventListener('visibilitychange', onReveal);
      el.addEventListener('did-attach', onDidAttach);
      el.addEventListener('dom-ready', onDomReady);
      el.addEventListener('did-navigate', onDidNavigate);
      el.addEventListener('did-navigate-in-page', onDidNavigate);
      el.addEventListener('did-stop-loading', onDidStopLoading);
      el.addEventListener('page-title-updated', onPageTitleUpdated);
      el.addEventListener('page-favicon-updated', onPageFaviconUpdated);
      el.addEventListener('media-started-playing', onMediaStartedPlaying);
      el.addEventListener('media-paused', onMediaPaused);
      el.addEventListener('ipc-message', onIpcMessage);
      el.addEventListener('focus', onFocus);
      el.addEventListener('render-process-gone', onRenderProcessGone);

      attach();

      return () => {
        disposed = true;
        window.clearTimeout(retryTimer);
        checkAttachmentRef.current = null;
        unregisterAudibleProbe();
        window.removeEventListener('focus', onReveal);
        document.removeEventListener('visibilitychange', onReveal);
        el.removeEventListener('did-attach', onDidAttach);
        el.removeEventListener('dom-ready', onDomReady);
        el.removeEventListener('did-navigate', onDidNavigate);
        el.removeEventListener('did-navigate-in-page', onDidNavigate);
        el.removeEventListener('did-stop-loading', onDidStopLoading);
        el.removeEventListener('page-title-updated', onPageTitleUpdated);
        el.removeEventListener('page-favicon-updated', onPageFaviconUpdated);
        el.removeEventListener('media-started-playing', onMediaStartedPlaying);
        el.removeEventListener('media-paused', onMediaPaused);
        el.removeEventListener('ipc-message', onIpcMessage);
        el.removeEventListener('focus', onFocus);
        el.removeEventListener('render-process-gone', onRenderProcessGone);
        setElectronBrowserTabAudible(tabId, false);
        const wcId = attachedWcIdRef.current;
        attachedWcIdRef.current = null;
        hasAttachedRef.current = false;
        if (wcId !== null) {
          void getDesktopShell()
            .invoke('electron_browser_detach', {
              tabId,
              webContentsId: wcId,
            })
            .catch(() => undefined);
        }
      };
    }, [generation, hasTab, hibernated, inlineFallback, profileId, tabId]);

    const visible = inlineFallback ? panelVisible : presentation?.visible;
    useEffect(() => {
      if (visible) checkAttachmentRef.current?.();
    }, [visible]);

    if (!tab || hibernated) {
      return null;
    }

    if (inlineFallback) {
      const inlineInteractive =
        panelVisible &&
        !overlayDragging &&
        !(surfaceHost === 'canvas' && canvasInteracting);
      return createElement('webview', {
        key: `${tabId}:${generation}`,
        ref: webviewRef,
        src: effectiveMountSrc,
        partition,
        allowpopups: 'true',
        'data-testid': 'electron-browser-webview',
        'data-tab-id': tabId,
        'data-generation': String(generation),
        'data-surface-host': surfaceHost,
        className: 'flex h-full w-full border-0',
        style: {
          display: 'flex',
          width: '100%',
          height: '100%',
          border: 0,
          pointerEvents: inlineInteractive ? 'auto' : 'none',
          visibility: panelVisible ? 'visible' : 'hidden',
          backgroundColor: tab.backgroundColor,
        },
      });
    }

    const liveGeometry =
      latestLiveGeometryRef.current &&
      latestLiveGeometryRef.current.geometrySeq >
        (presentation?.geometrySeq ?? 0)
        ? latestLiveGeometryRef.current
        : null;

    const activeGeometry = liveGeometry ?? presentation;
    const isVisible = Boolean(activeGeometry?.visible);
    const effectiveInteractive =
      Boolean(activeGeometry?.interactive) &&
      !overlayDragging &&
      !(presentation?.surfaceHost === 'canvas' && canvasInteracting);

    // Keep unattached `<webview>` guests paintable offscreen on Windows/Linux so
    // Electron always initializes and binds `webContentsId`.
    const keepPaintable = !hasAttached;
    const { wrapperStyle, webviewStyle } = computeHostedWebviewStyles({
      visible: isVisible,
      rect: activeGeometry?.rect ?? lastRectRef.current,
      clipRect: activeGeometry?.clipRect ?? null,
      scale: activeGeometry?.scale ?? 1,
      zIndex: activeGeometry?.zIndex ?? 20,
      cornerRadius: activeGeometry?.cornerRadius ?? 0,
      interactive: effectiveInteractive,
      backgroundColor: tab.backgroundColor,
      ...(keepPaintable ? { keepPaintableWhenInactive: true } : {}),
    });

    return (
      <div
        ref={wrapperRef}
        data-testid="electron-browser-host-wrapper"
        data-tab-id={tabId}
        data-visible={isVisible ? 'true' : 'false'}
        data-surface-host={presentation?.surfaceHost ?? 'dockview'}
        style={wrapperStyle}
      >
        {createElement('webview', {
          key: `${tabId}:${generation}`,
          ref: webviewRef,
          src: effectiveMountSrc,
          partition,
          allowpopups: 'true',
          'data-testid': 'electron-browser-webview',
          'data-tab-id': tabId,
          'data-generation': String(generation),
          className: 'flex border-0',
          style: webviewStyle,
        })}
      </div>
    );
  }
);
