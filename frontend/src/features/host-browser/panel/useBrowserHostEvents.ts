import {
  useCallback,
  useEffect,
  useRef,
  type Dispatch,
  type MutableRefObject,
  type RefObject,
  type SetStateAction,
} from 'react';
import { backendListen } from '@/lib/backendTransport';
import {
  recordBrowserAddressVisit,
  saveBrowserAddressHistory,
  type BrowserAddressHistoryEntry,
} from '../addressSuggestions';
import { applyBrowserHostEvent } from '../browserChromeStore';
import {
  browserPanelSurfaceKey,
  rememberBrowserSurface,
  type BrowserSurfaceHost,
} from '../browserPanelLifetime';
import { shouldApplyNavigatedAddress } from '../completeAddress';
import { prefetchFavicon, rememberCachedFavicon } from '../faviconCache';
import { requestBrowserTabOpen } from '../openBrowserTab';
import {
  faviconFor,
  provisionalTitle,
  tabStateClearsLoading,
} from './browserHelpers';
import {
  DEFAULT_ZOOM,
  ZOOM_PRESETS,
  type BrowserDispatchFn,
  type BrowserHostEvent,
  type BrowserTab,
  type HostBrowserPanelApi,
} from './types';

interface UseBrowserHostEventsOptions {
  eventName: string;
  pluginId: string;
  panelId: string;
  panelApi?: HostBrowserPanelApi;
  isElectronSurface: boolean;
  loading: boolean;
  tab: BrowserTab | null;
  dispatch: BrowserDispatchFn;
  dispatchRef: MutableRefObject<BrowserDispatchFn>;
  tabIdRef: MutableRefObject<string | null>;
  mountedRef: MutableRefObject<boolean>;
  occludedRef: MutableRefObject<boolean>;
  surfaceHostRef: MutableRefObject<BrowserSurfaceHost>;
  projectKeyRef: MutableRefObject<string>;
  activeProfileIdRef: MutableRefObject<string>;
  addressFieldRef: RefObject<HTMLDivElement | null>;
  addressFocusedRef: MutableRefObject<boolean>;
  addressDirtyRef: MutableRefObject<boolean>;
  pendingUrlRef: MutableRefObject<string | null>;
  pendingEventsRef: MutableRefObject<BrowserHostEvent[]>;
  zoomRef: MutableRefObject<number>;
  freezeGenRef: MutableRefObject<number>;
  lastFreezeRef: MutableRefObject<string | null>;
  acceptPickedElement: (payload: BrowserHostEvent['payload']) => void;
  syncBounds: () => Promise<void>;
  setAddress: Dispatch<SetStateAction<string>>;
  setAddressHistory: Dispatch<SetStateAction<BrowserAddressHistoryEntry[]>>;
  setTab: Dispatch<SetStateAction<BrowserTab | null>>;
  setError: Dispatch<SetStateAction<string | null>>;
  setLoading: Dispatch<SetStateAction<boolean>>;
  setFindOpen: Dispatch<SetStateAction<boolean>>;
  setFindToken: Dispatch<SetStateAction<number>>;
  setZoom: Dispatch<SetStateAction<number>>;
}

export function useBrowserHostEvents({
  eventName,
  pluginId,
  panelId,
  panelApi,
  isElectronSurface,
  loading,
  tab,
  dispatch,
  dispatchRef,
  tabIdRef,
  mountedRef,
  occludedRef,
  surfaceHostRef,
  projectKeyRef,
  activeProfileIdRef,
  addressFieldRef,
  addressFocusedRef,
  addressDirtyRef,
  pendingUrlRef,
  pendingEventsRef,
  zoomRef,
  freezeGenRef,
  lastFreezeRef,
  acceptPickedElement,
  syncBounds,
  setAddress,
  setAddressHistory,
  setTab,
  setError,
  setLoading,
  setFindOpen,
  setFindToken,
  setZoom,
}: UseBrowserHostEventsOptions) {
  const applyEventRef = useRef<(payload: BrowserHostEvent) => void>(() => {});

  applyEventRef.current = (payload: BrowserHostEvent) => {
    if (payload.kind === 'pick') {
      acceptPickedElement(payload.payload);
      return;
    }
    if (payload.kind === 'tab.shortcut') {
      const action = payload.action;
      if (action === 'find') {
        setFindOpen(true);
        setFindToken((token) => token + 1);
      } else if (action === 'focus-address') {
        const input = addressFieldRef.current?.querySelector('input');
        if (input instanceof HTMLInputElement) {
          input.focus();
          input.select();
        }
      } else if (action === 'reload') {
        const tabId = tabIdRef.current;
        if (tabId) {
          void dispatchRef
            .current('tab.reload', { tabId })
            .catch(() => undefined);
        }
      } else if (action === 'close-tab') {
        panelApi?.close?.();
      } else if (
        action === 'zoom-in' ||
        action === 'zoom-out' ||
        action === 'zoom-reset'
      ) {
        const current = zoomRef.current;
        let next: number = DEFAULT_ZOOM;
        if (action === 'zoom-in') {
          next =
            ZOOM_PRESETS.find((preset) => preset > current + 0.01) ??
            ZOOM_PRESETS[ZOOM_PRESETS.length - 1];
        } else if (action === 'zoom-out') {
          next =
            [...ZOOM_PRESETS]
              .reverse()
              .find((preset) => preset < current - 0.01) ?? ZOOM_PRESETS[0];
        }
        setZoom(next);
        const tabId = tabIdRef.current;
        if (tabId) {
          void dispatchRef
            .current('tab.zoom', { tabId, factor: next })
            .catch(() => undefined);
        }
      }
      return;
    }
    if (payload.kind === 'tab.state') {
      if (payload.loading === true) {
        setLoading(true);
        freezeGenRef.current += 1;
        lastFreezeRef.current = null;
      }
      if (tabStateClearsLoading(payload, pendingUrlRef.current)) {
        pendingUrlRef.current = null;
        setLoading(false);
        setError(null);
        if (mountedRef.current && !occludedRef.current) {
          void syncBounds();
        }
      }
    }
    if (payload.kind === 'tab.state' || payload.kind === 'tab.chrome') {
      if (payload.url) {
        const icon = payload.favicon?.trim() || faviconFor(payload.url);
        const hostTitle = provisionalTitle(payload.url);
        const tabId = tabIdRef.current;
        if (payload.favicon?.trim()) {
          rememberCachedFavicon(payload.url, payload.favicon);
        }
        prefetchFavicon(icon);
        panelApi?.updateParameters({
          ...(icon ? { faviconUrl: icon } : {}),
          requestedUrl: payload.url,
          ...(surfaceHostRef.current === 'dockview'
            ? { nativeTabId: tabId }
            : {}),
        });
        if (hostTitle) {
          panelApi?.setTitle?.(hostTitle);
        }
        if (tabId && panelId) {
          rememberBrowserSurface(
            browserPanelSurfaceKey(
              projectKeyRef.current,
              panelId,
              surfaceHostRef.current
            ),
            { tabId, url: payload.url },
            pluginId
          );
        }
        if (
          shouldApplyNavigatedAddress({
            engineUrl: payload.url,
            addressFocused: addressFocusedRef.current,
            addressDirty: addressDirtyRef.current,
          })
        ) {
          setAddress(payload.url);
          addressDirtyRef.current = false;
        }
        if (payload.kind === 'tab.state' && payload.loading === false) {
          setAddressHistory((current) => {
            const next = recordBrowserAddressVisit(
              {
                url: payload.url || '',
                title: payload.title,
                favicon: icon,
              },
              current
            );
            saveBrowserAddressHistory(next);
            return next;
          });
          if (
            tabId &&
            payload.url &&
            activeProfileIdRef.current &&
            activeProfileIdRef.current !== 'ephemeral'
          ) {
            void dispatchRef
              .current('userdata.history.record', {
                profileId: activeProfileIdRef.current,
                url: payload.url,
                title: payload.title ?? undefined,
                favicon: icon ?? undefined,
              })
              .catch(() => undefined);
          }
        }
      }
      const pageTitle = payload.title?.trim();
      const titleIsStale =
        Boolean(pendingUrlRef.current) && !payload.url?.trim();
      if (pageTitle && !titleIsStale) panelApi?.setTitle?.(pageTitle);
    }
    if (payload.kind === 'tab.grant') {
      setTab((current) => {
        if (!current || current.tabId !== payload.tabId) return current;
        return {
          ...current,
          origin: payload.origin || current.origin,
          grant: payload.grant ?? null,
        };
      });
      return;
    }
    setTab((current) => {
      if (!current || current.tabId !== payload.tabId) return current;
      return {
        ...current,
        url: payload.url || current.url,
        title: payload.title || current.title,
      };
    });
  };

  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    void backendListen<BrowserHostEvent>(eventName, (payload) => {
      applyBrowserHostEvent(payload);
      if (payload.kind === 'tab.open') {
        const source = payload.sourceTabId;
        if (source && tabIdRef.current && source !== tabIdRef.current) {
          return;
        }
        requestBrowserTabOpen({
          url: payload.url,
          nativeTabId: payload.tabId,
          sourceTabId: payload.sourceTabId,
        });
        return;
      }
      if (!tabIdRef.current) {
        pendingEventsRef.current.push(payload);
        return;
      }
      const eventTabId =
        payload.tabId || (payload as { tab_id?: string }).tab_id;
      if (eventTabId && eventTabId !== tabIdRef.current) return;
      applyEventRef.current(payload);
    }).then((stop) => {
      if (cancelled) {
        stop();
        return;
      }
      unlisten = stop;
    });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [eventName, pendingEventsRef, tabIdRef]);

  useEffect(() => {
    const onGrantChanged = (event: Event) => {
      const detail = (
        event as CustomEvent<{
          tabId?: string;
          level?: string;
          origin?: string | null;
          grant?: { level: string } | null;
        }>
      ).detail;
      if (!detail?.tabId || detail.tabId !== tabIdRef.current) return;
      setTab((current) => {
        if (!current || current.tabId !== detail.tabId) return current;
        return {
          ...current,
          origin: detail.origin || current.origin,
          grant:
            detail.level === 'none'
              ? null
              : (detail.grant ??
                (detail.level ? { level: detail.level } : null)),
        };
      });
    };
    window.addEventListener('dimo:browser-grant-changed', onGrantChanged);
    return () =>
      window.removeEventListener('dimo:browser-grant-changed', onGrantChanged);
  }, [setTab, tabIdRef]);

  const refreshChrome = useCallback(
    async (tabId: string) => {
      try {
        const chrome = (await dispatch('tab.chrome', { tabId })) as {
          favicon?: string;
          title?: string;
          url?: string;
        };
        const pageUrl = chrome.url?.trim();
        if (
          pageUrl &&
          shouldApplyNavigatedAddress({
            engineUrl: pageUrl,
            addressFocused: addressFocusedRef.current,
            addressDirty: addressDirtyRef.current,
          })
        ) {
          setAddress(pageUrl);
          addressDirtyRef.current = false;
          const hostTitle = provisionalTitle(pageUrl);
          if (hostTitle && !chrome.title?.trim())
            panelApi?.setTitle?.(hostTitle);
          panelApi?.updateParameters({
            requestedUrl: pageUrl,
            ...(surfaceHostRef.current === 'dockview'
              ? { nativeTabId: tabId }
              : {}),
            ...(chrome.favicon ? { faviconUrl: chrome.favicon } : {}),
          });
        }
        if (chrome.favicon) {
          prefetchFavicon(chrome.favicon);
          if (pageUrl) rememberCachedFavicon(pageUrl, chrome.favicon);
          panelApi?.updateParameters({ faviconUrl: chrome.favicon });
        }
        const pageTitle = chrome.title?.trim();
        if (pageTitle) panelApi?.setTitle?.(pageTitle);
        return Boolean(pageTitle && chrome.favicon);
      } catch {
        return false;
      }
    },
    [
      addressDirtyRef,
      addressFocusedRef,
      dispatch,
      panelApi,
      setAddress,
      surfaceHostRef,
    ]
  );

  useEffect(() => {
    const tabId = tabIdRef.current;
    if (!tabId || isElectronSurface) return undefined;
    let stopped = false;
    let timer = 0;
    let attempts = 0;
    const maxAttempts = 6;
    const pull = () => {
      if (stopped) return;
      attempts += 1;
      void refreshChrome(tabId).then((done) => {
        if (stopped || done || attempts >= maxAttempts) {
          stopped = true;
          return;
        }
        timer = window.setTimeout(pull, 450);
      });
    };
    pull();
    return () => {
      stopped = true;
      window.clearTimeout(timer);
    };
  }, [isElectronSurface, loading, refreshChrome, tab?.tabId, tab?.url, tabIdRef]);

  return {
    applyEventRef,
  };
}
