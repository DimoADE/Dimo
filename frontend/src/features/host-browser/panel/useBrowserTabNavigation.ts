import {
  useCallback,
  useEffect,
  useRef,
  type Dispatch,
  type MutableRefObject,
  type RefObject,
  type SetStateAction,
} from 'react';
import type { TFunction } from 'i18next';
import { toast } from '@/components/ui/toast';
import { openInSystemBrowser } from '@/hooks/useOpenLink';
import { requestComposerImageInsert } from '@/lib/composerInsert';
import { getInvokeErrorMessage } from '@/lib/errors';
import { GLOBAL_PROJECT_SCOPE } from '@/lib/projectScope';
import { useLayoutStore } from '@/stores/useLayoutStore';
import { writeClipboardViaBridge } from '@/vscode/bridge';
import { useElectronBrowserSurfaceStore } from '../electronBrowserSurfaceStore';
import { clearAgentActivity } from '../browserChromeStore';
import { clearStagedBrowserElements } from '../browserElementRack';
import {
  browserPanelSurfaceKey,
  closeBrowserTabOnce,
  enqueueSurfaceBounds,
  forgetBrowserSurface,
  hiddenBrowserBounds,
  isLiveDockviewContainer,
  markBrowserTabOpen,
  projectLayoutStillHasBrowserPanel,
  recallBrowserSurface,
  rememberBrowserSurface,
  shouldKeepBrowserSurfaceOnUnmount,
  type BrowserSurfaceHost,
  type DockviewContainerApiLike,
} from '../browserPanelLifetime';
import {
  resolveSiteRuleAction,
  updateBrowserSettings,
  type BrowserSettings,
} from '../browserPrefsStore';
import { completeBrowserAddress } from '../completeAddress';
import { prefetchFavicon } from '../faviconCache';
import { faviconFor, provisionalTitle } from './browserHelpers';
import { boundsKey, measureSurface } from './surfaceGeometry';
import {
  DEFAULT_DEVICE,
  DEFAULT_ZOOM,
  type BrowserDevice,
  type BrowserDispatchFn,
  type BrowserHostEvent,
  type BrowserTab,
  type FreezePayload,
  type HostBrowserPanelApi,
  type SurfaceBounds,
} from './types';

interface UseBrowserTabNavigationOptions {
  pluginId: string;
  panelId: string;
  projectKey: string;
  surfaceHost: BrowserSurfaceHost;
  requestedUrl?: string | null;
  nativeTabId?: string | null;
  browserProfileId?: string;
  isElectronSurface: boolean;
  loading: boolean;
  tab: BrowserTab | null;
  currentUrl: string;
  retryUrl: string | null;
  panelApi?: HostBrowserPanelApi;
  panelApiRef: MutableRefObject<HostBrowserPanelApi | undefined>;
  containerApi?: DockviewContainerApiLike;
  surfaceHostRef: MutableRefObject<BrowserSurfaceHost>;
  projectKeyRef: MutableRefObject<string>;
  browserSettingsRef: MutableRefObject<BrowserSettings>;
  activeProfileIdRef: MutableRefObject<string>;
  hostRef: RefObject<HTMLDivElement | null>;
  tabIdRef: MutableRefObject<string | null>;
  mountedRef: MutableRefObject<boolean>;
  occludedRef: MutableRefObject<boolean>;
  dockVisibleRef: MutableRefObject<boolean>;
  panelVisibleRef: MutableRefObject<boolean>;
  visibleRef: MutableRefObject<boolean>;
  lastFreezeRef: MutableRefObject<string | null>;
  freezeGenRef: MutableRefObject<number>;
  hideSeqRef: MutableRefObject<number>;
  hideTargetRef: MutableRefObject<boolean | null>;
  lastPushedBoundsRef: MutableRefObject<string>;
  addressDirtyRef: MutableRefObject<boolean>;
  pendingUrlRef: MutableRefObject<string | null>;
  pendingEventsRef: MutableRefObject<BrowserHostEvent[]>;
  applyEventRef: MutableRefObject<(payload: BrowserHostEvent) => void>;
  dispatch: BrowserDispatchFn;
  dispatchRef: MutableRefObject<BrowserDispatchFn>;
  updateFrozen: (next: string | null) => void;
  syncBounds: () => Promise<void>;
  waitForSurfaceBounds: () => Promise<SurfaceBounds>;
  revealSurface: () => void;
  setAddress: Dispatch<SetStateAction<string>>;
  setTab: Dispatch<SetStateAction<BrowserTab | null>>;
  setError: Dispatch<SetStateAction<string | null>>;
  setCanGoBack: Dispatch<SetStateAction<boolean>>;
  setLoading: Dispatch<SetStateAction<boolean>>;
  setZoom: Dispatch<SetStateAction<number>>;
  setDevice: Dispatch<SetStateAction<BrowserDevice>>;
  setSuggestOpen: Dispatch<SetStateAction<boolean>>;
  t: TFunction<'panels'>;
}

export function useBrowserTabNavigation({
  pluginId,
  panelId,
  projectKey,
  surfaceHost,
  requestedUrl,
  nativeTabId,
  browserProfileId,
  isElectronSurface,
  loading,
  tab,
  currentUrl,
  retryUrl,
  panelApi,
  panelApiRef,
  containerApi,
  surfaceHostRef,
  projectKeyRef,
  browserSettingsRef,
  activeProfileIdRef,
  hostRef,
  tabIdRef,
  mountedRef,
  occludedRef,
  dockVisibleRef,
  panelVisibleRef,
  visibleRef,
  lastFreezeRef,
  freezeGenRef,
  hideSeqRef,
  hideTargetRef,
  lastPushedBoundsRef,
  addressDirtyRef,
  pendingUrlRef,
  pendingEventsRef,
  applyEventRef,
  dispatch,
  dispatchRef,
  updateFrozen,
  syncBounds,
  waitForSurfaceBounds,
  revealSurface,
  setAddress,
  setTab,
  setError,
  setCanGoBack,
  setLoading,
  setZoom,
  setDevice,
  setSuggestOpen,
  t,
}: UseBrowserTabNavigationOptions) {
  const openSeqRef = useRef(0);
  const openedRequestedUrl = useRef(false);
  const latestUnmountRef = useRef({
    surfaceHost,
    containerApi,
    projectKey,
  });
  latestUnmountRef.current = { surfaceHost, containerApi, projectKey };

  const stopForSiteRule = useCallback(
    (url: string) => {
      const decision = resolveSiteRuleAction(url);
      if (decision === 'block') {
        toast.error(t('settings:browser.rules.blockedToast'));
        return true;
      }
      if (decision === 'system') {
        void openInSystemBrowser(url);
        return true;
      }
      return false;
    },
    [t]
  );

  const explainSiteRuleError = useCallback(
    (url: string, cause: unknown) => {
      const message = getInvokeErrorMessage(cause);
      if (message.includes('browser_use_system_browser')) {
        void openInSystemBrowser(url);
        return true;
      }
      if (
        message.includes('browser_blocked_by_policy') ||
        message.includes('browser_navigation_blocked')
      ) {
        toast.error(t('settings:browser.rules.blockedToast'));
        return true;
      }
      return false;
    },
    [t]
  );

  const openTab = useCallback(
    async (url: string, profileId = browserProfileId) => {
      if (stopForSiteRule(url)) return;
      const openSeq = ++openSeqRef.current;
      const previousTabId = tabIdRef.current;
      setError(null);
      pendingUrlRef.current = url;
      if (!addressDirtyRef.current) {
        setAddress(url);
      }
      setLoading(true);
      freezeGenRef.current += 1;
      lastFreezeRef.current = null;
      updateFrozen(null);
      const label = provisionalTitle(url);
      if (label) panelApiRef.current?.setTitle?.(label);
      const icon = faviconFor(url);
      prefetchFavicon(icon);
      if (icon) panelApiRef.current?.updateParameters({ faviconUrl: icon });
      try {
        const bounds = await waitForSurfaceBounds();
        if (!mountedRef.current || openSeqRef.current !== openSeq) return;
        const currentSettings = browserSettingsRef.current;
        let initialGrant = currentSettings.defaultGrant;
        try {
          const origin = new URL(url).origin;
          const remembered = currentSettings.originGrants[origin];
          if (remembered) initialGrant = remembered;
        } catch {
          // keep defaultGrant
        }
        const createBounds =
          isElectronSurface && bounds
            ? {
                ...bounds,
                visible: true,
                width: Math.max(bounds.width, 320),
                height: Math.max(bounds.height, 240),
              }
            : bounds;
        const scopedProjectId =
          projectKeyRef.current &&
          projectKeyRef.current !== GLOBAL_PROJECT_SCOPE
            ? projectKeyRef.current
            : null;
        const created = (await dispatch('tab.create', {
          url,
          openInUi: false,
          grant: initialGrant,
          ...(scopedProjectId ? { projectId: scopedProjectId } : {}),
          ...(profileId || currentSettings.newTabProfile !== 'default'
            ? { profileId: profileId || currentSettings.newTabProfile }
            : {}),
          ...(createBounds ? { bounds: createBounds } : {}),
        })) as BrowserTab;
        if (!mountedRef.current || openSeqRef.current !== openSeq) {
          if (created?.tabId) {
            void closeBrowserTabOnce(dispatchRef.current, created.tabId);
          }
          return;
        }
        if (previousTabId && previousTabId !== created.tabId) {
          clearStagedBrowserElements(previousTabId);
          void closeBrowserTabOnce(dispatchRef.current, previousTabId);
        }
        markBrowserTabOpen(created.tabId);
        tabIdRef.current = created.tabId;
        setCanGoBack(false);
        const nextProfile =
          created.profileId ?? profileId ?? currentSettings.newTabProfile;
        activeProfileIdRef.current = nextProfile;
        setTab(created);
        panelApiRef.current?.updateParameters({
          requestedUrl: url,
          browserProfileId: nextProfile,
          ...(surfaceHostRef.current === 'dockview'
            ? { nativeTabId: created.tabId }
            : {}),
        });
        if (panelId) {
          rememberBrowserSurface(
            browserPanelSurfaceKey(
              projectKeyRef.current,
              panelId,
              surfaceHostRef.current
            ),
            { tabId: created.tabId, url },
            pluginId
          );
        }
        setAddress(created.url);
        addressDirtyRef.current = false;
        const queued = pendingEventsRef.current;
        pendingEventsRef.current = [];
        for (const event of queued) {
          if (event.tabId === created.tabId) applyEventRef.current(event);
        }
        setZoom(DEFAULT_ZOOM);
        setDevice(DEFAULT_DEVICE);
        void dispatch('tab.zoom', {
          tabId: created.tabId,
          factor: DEFAULT_ZOOM,
        });
        await new Promise<void>((resolve) => {
          requestAnimationFrame(() => resolve());
        });
        if (!mountedRef.current || openSeqRef.current !== openSeq) return;
        await syncBounds();
      } catch (cause) {
        if (!mountedRef.current || openSeqRef.current !== openSeq) return;
        setLoading(false);
        if (explainSiteRuleError(url, cause)) return;
        setError(getInvokeErrorMessage(cause));
      }
    },
    [
      addressDirtyRef,
      applyEventRef,
      activeProfileIdRef,
      browserSettingsRef,
      browserProfileId,
      dispatch,
      dispatchRef,
      explainSiteRuleError,
      freezeGenRef,
      isElectronSurface,
      lastFreezeRef,
      mountedRef,
      panelApiRef,
      panelId,
      pendingEventsRef,
      pendingUrlRef,
      pluginId,
      projectKeyRef,
      setAddress,
      setCanGoBack,
      setDevice,
      setError,
      setLoading,
      setTab,
      setZoom,
      stopForSiteRule,
      surfaceHostRef,
      syncBounds,
      tabIdRef,
      updateFrozen,
      waitForSurfaceBounds,
    ]
  );

  useEffect(() => {
    if (!loading) return undefined;
    const timer = window.setTimeout(() => {
      setLoading(false);
      if (!tabIdRef.current) setError(t('browserPanel.loadFailed'));
    }, 20000);
    return () => window.clearTimeout(timer);
  }, [loading, setError, setLoading, t, tabIdRef]);

  useEffect(() => {
    mountedRef.current = true;
    visibleRef.current = panelVisibleRef.current && dockVisibleRef.current;
    return () => {
      mountedRef.current = false;
      visibleRef.current = false;
      openSeqRef.current += 1;
      hideSeqRef.current += 1;
      freezeGenRef.current += 1;
      const tabId = tabIdRef.current;
      if (!tabId) return;
      const {
        surfaceHost: hostKind,
        containerApi: currentContainerApi,
        projectKey: currentProjectKey,
      } = latestUnmountRef.current;
      const layoutState = useLayoutStore.getState();
      const hasLiveContainer = isLiveDockviewContainer(currentContainerApi);
      const keep = shouldKeepBrowserSurfaceOnUnmount({
        surfaceHost: hostKind,
        panelId,
        projectKey: currentProjectKey,
        containerApi: currentContainerApi,
        layoutState,
      });
      if (keep) {
        void enqueueSurfaceBounds(tabId, dispatch, hiddenBrowserBounds());
        if (!hasLiveContainer) {
          window.setTimeout(() => {
            const later = useLayoutStore.getState();
            const delayedProjectKey = latestUnmountRef.current.projectKey;
            if (
              projectLayoutStillHasBrowserPanel(
                later,
                delayedProjectKey,
                panelId
              )
            ) {
              return;
            }
            forgetBrowserSurface(
              browserPanelSurfaceKey(delayedProjectKey, panelId, hostKind)
            );
            clearStagedBrowserElements(tabId);
            void closeBrowserTabOnce(dispatch, tabId);
          }, 50);
        }
        return;
      }
      if (panelId) {
        forgetBrowserSurface(
          browserPanelSurfaceKey(currentProjectKey, panelId, hostKind)
        );
      }
      tabIdRef.current = null;
      clearStagedBrowserElements(tabId);
      void closeBrowserTabOnce(dispatch, tabId);
    };
  }, [
    dispatch,
    dockVisibleRef,
    freezeGenRef,
    hideSeqRef,
    mountedRef,
    panelId,
    panelVisibleRef,
    tabIdRef,
    visibleRef,
  ]);

  useEffect(() => {
    if (openedRequestedUrl.current || tabIdRef.current) return undefined;
    const key = panelId
      ? browserPanelSurfaceKey(projectKey, panelId, surfaceHost)
      : '';
    const remembered = key ? recallBrowserSurface(key) : undefined;
    const existingId = nativeTabId || remembered?.tabId || null;
    const existingUrl =
      completeBrowserAddress(requestedUrl || remembered?.url || '') ||
      remembered?.url ||
      null;
    let cancelled = false;
    if (existingId) {
      openedRequestedUrl.current = true;
      if (existingUrl && !addressDirtyRef.current) {
        setAddress(existingUrl);
      }
      void (async () => {
        try {
          const listed = (await dispatch('tab.list')) as {
            tabs?: BrowserTab[];
          } | null;
          if (cancelled || !mountedRef.current || tabIdRef.current) return;
          let restored: BrowserTab = {
            tabId: existingId,
            url: existingUrl || 'about:blank',
            title: existingUrl
              ? provisionalTitle(existingUrl) || 'Browser'
              : 'Browser',
          };
          if (Array.isArray(listed?.tabs)) {
            const found = listed.tabs.find((item) => item.tabId === existingId);
            if (!found) {
              if (key) forgetBrowserSurface(key);
              if (existingUrl) void openTab(existingUrl);
              return;
            }
            restored = found;
          }
          tabIdRef.current = existingId;
          markBrowserTabOpen(existingId);
          const liveTab =
            useElectronBrowserSurfaceStore.getState().tabs[existingId];
          setZoom(liveTab?.zoom ?? DEFAULT_ZOOM);
          setDevice(liveTab?.device ?? DEFAULT_DEVICE);
          setTab(restored);
          if (restored.url) setAddress(restored.url);
          if (key) {
            rememberBrowserSurface(
              key,
              {
                tabId: existingId,
                url: restored.url || existingUrl || 'about:blank',
              },
              pluginId
            );
          }
          if (!isElectronSurface) {
            await waitForSurfaceBounds();
            if (
              cancelled ||
              !mountedRef.current ||
              tabIdRef.current !== existingId
            ) {
              return;
            }
            const bounds = measureSurface(
              hostRef.current,
              mountedRef.current &&
                panelVisibleRef.current &&
                dockVisibleRef.current,
              occludedRef.current
            );
            lastPushedBoundsRef.current = boundsKey(bounds);
            await enqueueSurfaceBounds(existingId, dispatch, bounds);
          }
        } catch {
          if (cancelled || !mountedRef.current || tabIdRef.current) return;
          if (key) forgetBrowserSurface(key);
          if (existingUrl) void openTab(existingUrl);
        }
      })();
      return () => {
        cancelled = true;
        if (!tabIdRef.current) {
          openedRequestedUrl.current = false;
        }
      };
    }
    if (!existingUrl) return undefined;
    openedRequestedUrl.current = true;
    void openTab(existingUrl);
    return () => {
      cancelled = true;
      if (!tabIdRef.current) {
        openedRequestedUrl.current = false;
      }
    };
  }, [
    addressDirtyRef,
    dispatch,
    dockVisibleRef,
    hostRef,
    isElectronSurface,
    lastPushedBoundsRef,
    mountedRef,
    nativeTabId,
    occludedRef,
    openTab,
    panelId,
    panelVisibleRef,
    pluginId,
    projectKey,
    requestedUrl,
    setAddress,
    setDevice,
    setZoom,
    setTab,
    surfaceHost,
    tabIdRef,
    waitForSurfaceBounds,
  ]);

  const goToUrl = (url: string) => {
    setSuggestOpen(false);
    if (stopForSiteRule(url)) return;
    setError(null);
    addressDirtyRef.current = false;
    setAddress(url);
    pendingUrlRef.current = url;
    setLoading(true);
    freezeGenRef.current += 1;
    lastFreezeRef.current = null;
    hideSeqRef.current += 1;
    hideTargetRef.current = null;
    occludedRef.current = false;
    updateFrozen(null);
    const label = provisionalTitle(url);
    if (label) panelApi?.setTitle?.(label);
    const icon = faviconFor(url);
    prefetchFavicon(icon);
    if (icon) panelApi?.updateParameters({ faviconUrl: icon });
    if (!tabIdRef.current) {
      void openTab(url);
      return;
    }
    const targetTabId = tabIdRef.current;
    void dispatch('tab.navigate', { tabId: targetTabId, url }).then(
      async (next) => {
        if (!mountedRef.current || tabIdRef.current !== targetTabId) return;
        const nextTab = next as BrowserTab;
        setTab(nextTab);
        // A later in-page navigation is the address authority. The navigate
        // response can resolve after that event with the URL we asked for.
        setAddress((current) => (current === url ? nextTab.url : current));
        setCanGoBack(true);
        clearAgentActivity(targetTabId || '');
        await syncBounds();
      },
      (cause: unknown) => {
        if (!mountedRef.current || tabIdRef.current !== targetTabId) return;
        setLoading(false);
        if (explainSiteRuleError(url, cause)) return;
        setError(getInvokeErrorMessage(cause));
      }
    );
  };

  const runTab = (operation: string, input: Record<string, unknown> = {}) => {
    const tabId = tabIdRef.current;
    if (!tabId) return;
    void dispatch(operation, { tabId, ...input }).catch((cause: unknown) =>
      setError(getInvokeErrorMessage(cause))
    );
  };

  const reloadOrRetry = () => {
    revealSurface();
    if (tabIdRef.current) {
      runTab('tab.reload');
      return;
    }
    if (retryUrl) {
      goToUrl(retryUrl);
    }
  };

  const applyZoom = (factor: number) => {
    setZoom(factor);
    runTab('tab.zoom', { factor });
  };

  const applyDevice = (next: BrowserDevice) => {
    setDevice(next);
    runTab('tab.device', { device: next });
  };

  const copyRequestInfo = () => {
    let host = '';
    try {
      host = new URL(currentUrl).host;
    } catch {
      host = currentUrl;
    }
    const text = `GET ${currentUrl}\nHost: ${host}`;
    void writeClipboardViaBridge(text).then((copied) => {
      if (copied) {
        toast.success(t('browserPanel.copiedRequest'));
      }
    });
  };

  const handleCaptureScreenshot = () => {
    const tabId = tabIdRef.current;
    if (!tabId) return;
    void (
      dispatch('surface.freeze', {
        tabId,
      }) as Promise<FreezePayload | null>
    ).then(async (frame) => {
      if (!frame?.mime || !frame.data) return;
      const blob = await fetch(`data:${frame.mime};base64,${frame.data}`).then(
        (response) => response.blob()
      );
      requestComposerImageInsert(
        new File([blob], 'page.jpg', { type: frame.mime })
      );
    });
  };

  const handleShareGrant = (level: 'none' | 'read' | 'control') => {
    const tabId = tabIdRef.current;
    if (!tabId) return;
    void dispatch('grant.set', { tabId, level }).then((next) => {
      const updated = next as BrowserTab;
      setTab(updated);
      const origin = updated.origin || tab?.origin;
      if (origin) {
        const nextGrants = {
          ...browserSettingsRef.current.originGrants,
        };
        if (level === 'none') {
          delete nextGrants[origin];
        } else {
          nextGrants[origin] = level;
        }
        void updateBrowserSettings({ originGrants: nextGrants });
      }
      window.dispatchEvent(
        new CustomEvent('dimo:browser-grant-changed', {
          detail: {
            tabId,
            level,
            origin: origin ?? null,
            grant: updated.grant ?? null,
          },
        })
      );
    });
  };

  return {
    goToUrl,
    switchProfile: (id: string) => {
      if (tab && tab.profileId !== id) void openTab(tab.url, id);
    },
    runTab,
    reloadOrRetry,
    applyZoom,
    applyDevice,
    copyRequestInfo,
    handleCaptureScreenshot,
    handleShareGrant,
  };
}
