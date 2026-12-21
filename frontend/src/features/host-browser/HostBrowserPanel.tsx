import { useCallback, useLayoutEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useCanvasNodeSurfaceInfo } from '@/components/kanban/canvas/CanvasNodeSurfaceContext';
import { toast } from '@/components/ui/toast';
import { backendCall } from '@/lib/backendTransport';
import {
  hasElectronDesktopRuntime,
  isLocalDesktopHost,
} from '@/lib/desktopShell';
import { cn } from '@/lib/utils';
import { useLayoutStore } from '@/stores/useLayoutStore';
import {
  loadBrowserAddressHistory,
  suggestBrowserAddresses,
  type BrowserAddressHistoryEntry,
  type BrowserAddressSuggestion,
} from './addressSuggestions';
import { updateElectronBrowserTab } from './electronBrowserSurfaceStore';
import { BrowserFindBar } from './BrowserFindBar';
import { BROWSER_HOST_EVENT } from './browserHostEvent';
import { BUILTIN_BROWSER_PLUGIN_ID } from './hostBrowserEngine';
import type { BrowserSurfaceHost } from './browserPanelLifetime';
import { useBrowserPrefs } from './browserPrefsStore';
import { BrowserDownloadBar, BrowserNoticeBar } from './BrowserStatusLayer';
import { completeBrowserAddress } from './completeAddress';
import { BrowserSurfaceViewport } from './panel/BrowserSurfaceViewport';
import { BrowserMoreMenu } from './panel/BrowserMoreMenu';
import { BrowserToolbar } from './panel/BrowserToolbar';
import {
  CONNECTED_CHROME_BG,
  DEFAULT_DEVICE,
  DEFAULT_ZOOM,
  type BrowserDevice,
  type BrowserDispatchFn,
  type BrowserHostEvent,
  type BrowserTab,
  type HostBrowserPanelProps,
} from './panel/types';
import { useBrowserElementPicking } from './panel/useBrowserElementPicking';
import { useBrowserHostEvents } from './panel/useBrowserHostEvents';
import { useBrowserSurfaceOcclusion } from './panel/useBrowserSurfaceOcclusion';
import { useBrowserTabNavigation } from './panel/useBrowserTabNavigation';
import { useBrowserUserData } from './panel/useBrowserUserData';

export {
  elementChipLabel,
  tabStateClearsLoading,
} from './panel/browserHelpers';

export function HostBrowserPanel({
  pluginId = BUILTIN_BROWSER_PLUGIN_ID,
  panelVisible,
  surfaceHost = 'dockview',
  requestedUrl,
  nativeTabId,
  browserProfileId,
  panelApi,
  containerApi,
}: HostBrowserPanelProps) {
  const { t } = useTranslation('panels');
  const canvasSurfaceInfo = useCanvasNodeSurfaceInfo();
  const browserPrefs = useBrowserPrefs();
  const browserSettingsRef = useRef(browserPrefs.settings);
  browserSettingsRef.current = browserPrefs.settings;

  const rootRef = useRef<HTMLDivElement | null>(null);
  const hostRef = useRef<HTMLDivElement | null>(null);
  const addressFieldRef = useRef<HTMLDivElement>(null);
  const tabIdRef = useRef<string | null>(null);
  const mountedRef = useRef(true);
  const surfaceHostRef = useRef<BrowserSurfaceHost>(surfaceHost);
  surfaceHostRef.current = surfaceHost;
  const panelApiRef = useRef(panelApi);
  panelApiRef.current = panelApi;
  const projectKey = useLayoutStore((state) => state.currentProjectKey);
  const projectKeyRef = useRef(projectKey);
  projectKeyRef.current = projectKey;
  const panelId = panelApi?.id ?? '';

  const [tab, setTab] = useState<BrowserTab | null>(null);
  const [address, setAddress] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [historyOpen, setHistoryOpen] = useState(false);
  const [findOpen, setFindOpen] = useState(false);
  const [findToken, setFindToken] = useState(0);
  const [canGoBack, setCanGoBack] = useState(false);
  const [loading, setLoading] = useState(false);
  const [zoom, setZoom] = useState(DEFAULT_ZOOM);
  const [device, setDevice] = useState<BrowserDevice>(DEFAULT_DEVICE);
  const currentTabId = tab?.tabId;
  useLayoutEffect(() => {
    if (currentTabId) updateElectronBrowserTab(currentTabId, { zoom, device });
  }, [currentTabId, zoom, device]);
  const [addressHistory, setAddressHistory] = useState<
    BrowserAddressHistoryEntry[]
  >(() => loadBrowserAddressHistory());
  const [suggestOpen, setSuggestOpen] = useState(false);
  const [suggestIndex, setSuggestIndex] = useState(-1);

  const zoomRef = useRef(DEFAULT_ZOOM);
  zoomRef.current = zoom;
  const loadingRef = useRef(false);
  loadingRef.current = loading;
  const addressFocusedRef = useRef(false);
  const addressDirtyRef = useRef(false);
  const pendingUrlRef = useRef<string | null>(null);
  const pendingEventsRef = useRef<BrowserHostEvent[]>([]);

  const activeProfileId =
    tab?.profileId ||
    browserProfileId ||
    browserPrefs.settings.newTabProfile ||
    'default';
  useLayoutEffect(() => {
    const reload = () =>
      setAddressHistory(loadBrowserAddressHistory(undefined, activeProfileId));
    reload();
    window.addEventListener('dimo:browser-userdata-changed', reload);
    return () =>
      window.removeEventListener('dimo:browser-userdata-changed', reload);
  }, [activeProfileId]);
  const activeProfileIdRef = useRef(activeProfileId);
  activeProfileIdRef.current = activeProfileId;

  const dispatch = useCallback<BrowserDispatchFn>(
    async (operation, input = {}) => {
      return backendCall<unknown>('browser.dispatch', {
        operation,
        input,
      });
    },
    []
  );
  const dispatchRef = useRef<BrowserDispatchFn>(dispatch);
  dispatchRef.current = dispatch;

  const isElectronSurface =
    hasElectronDesktopRuntime() && isLocalDesktopHost();
  const currentUrl = tab?.url || address;
  const retryUrl = completeBrowserAddress(currentUrl || requestedUrl || '');

  const userData = useBrowserUserData({
    dispatch,
    activeProfileId,
    activeProfileIdRef,
    tab,
    tabIdRef,
    currentUrl,
    t,
  });

  const suggestions = suggestBrowserAddresses(address, addressHistory, {
    frequentHistory: userData.frequentHistory,
    bookmarks: userData.bookmarks,
  });

  const surface = useBrowserSurfaceOcclusion({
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
    tabId: tab?.tabId ?? null,
  });

  const picker = useBrowserElementPicking({
    dispatch,
    dispatchRef,
    tabIdRef,
    setError,
  });

  const { applyEventRef } = useBrowserHostEvents({
    eventName: BROWSER_HOST_EVENT,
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
    occludedRef: surface.occludedRef,
    surfaceHostRef,
    projectKeyRef,
    activeProfileIdRef,
    addressFieldRef,
    addressFocusedRef,
    addressDirtyRef,
    pendingUrlRef,
    pendingEventsRef,
    zoomRef,
    freezeGenRef: surface.freezeGenRef,
    lastFreezeRef: surface.lastFreezeRef,
    acceptPickedElement: picker.acceptPickedElement,
    syncBounds: surface.syncBounds,
    setAddress,
    setAddressHistory,
    setTab,
    setError,
    setLoading,
    onHistory: () => {
      if (activeProfileId !== 'ephemeral') setHistoryOpen(true);
    },
    setFindOpen,
    setFindToken,
    setZoom,
  });

  const navigation = useBrowserTabNavigation({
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
    occludedRef: surface.occludedRef,
    dockVisibleRef: surface.dockVisibleRef,
    panelVisibleRef: surface.panelVisibleRef,
    visibleRef: surface.visibleRef,
    lastFreezeRef: surface.lastFreezeRef,
    freezeGenRef: surface.freezeGenRef,
    hideSeqRef: surface.hideSeqRef,
    hideTargetRef: surface.hideTargetRef,
    lastPushedBoundsRef: surface.lastPushedBoundsRef,
    addressDirtyRef,
    pendingUrlRef,
    pendingEventsRef,
    applyEventRef,
    dispatch,
    dispatchRef,
    updateFrozen: surface.updateFrozen,
    syncBounds: surface.syncBounds,
    waitForSurfaceBounds: surface.waitForSurfaceBounds,
    revealSurface: surface.revealSurface,
    setAddress,
    setTab,
    setError,
    setCanGoBack,
    setLoading,
    setZoom,
    setDevice,
    setSuggestOpen,
    t,
  });

  const chooseSuggestion = (suggestion: BrowserAddressSuggestion) => {
    setAddress(suggestion.url);
    setSuggestOpen(false);
    setSuggestIndex(-1);
    const url = completeBrowserAddress(suggestion.url);
    if (!url) {
      toast.error(t('browserPanel.badAddress'));
      return;
    }
    navigation.goToUrl(url);
  };

  const navigate = () => {
    const chosen =
      suggestOpen && suggestIndex >= 0 && suggestions[suggestIndex]
        ? suggestions[suggestIndex].url
        : address;
    setSuggestOpen(false);
    setSuggestIndex(-1);
    const url = completeBrowserAddress(chosen);
    if (!url) {
      toast.error(t('browserPanel.badAddress'));
      return;
    }
    navigation.goToUrl(url);
  };

  return (
    <div
      ref={rootRef}
      className={cn(
        'flex h-full min-h-0 w-full min-w-0 flex-col',
        CONNECTED_CHROME_BG
      )}
      onKeyDown={(event) => {
        if ((!event.metaKey && !event.ctrlKey) || event.altKey) return;
        const key = event.key.toLowerCase();
        if (
          key === 'h' &&
          event.ctrlKey &&
          !event.shiftKey &&
          activeProfileId !== 'ephemeral'
        ) {
          event.preventDefault();
          setHistoryOpen(true);
        } else if (key === 'r' && event.shiftKey && tab) {
          event.preventDefault();
          navigation.runTab('tab.reload', { ignoreCache: true });
        } else if (key === 'f' && !event.shiftKey) {
          event.preventDefault();
          setFindOpen(true);
          setFindToken((token) => token + 1);
        }
      }}
    >
      <BrowserToolbar
        tab={tab}
        canGoBack={canGoBack}
        loading={loading}
        retryUrl={retryUrl}
        address={address}
        currentUrl={currentUrl}
        devtoolsEnabled={browserPrefs.settings.devtools}
        picking={picker.picking}
        suggestions={suggestions}
        suggestOpen={suggestOpen}
        suggestIndex={suggestIndex}
        matchingCredentials={userData.matchingCredentials}
        fillingCredentialId={userData.fillingCredentialId}
        bookmarks={userData.bookmarks}
        addressFieldRef={addressFieldRef}
        addressFocusedRef={addressFocusedRef}
        addressDirtyRef={addressDirtyRef}
        onBack={() => navigation.runTab('tab.back')}
        onForward={() => navigation.runTab('tab.forward')}
        onStopLoading={() => {
          surface.revealSurface();
          navigation.runTab('tab.stop');
          setLoading(false);
        }}
        onReloadOrRetry={navigation.reloadOrRetry}
        onAddressChange={setAddress}
        onSuggestOpenChange={setSuggestOpen}
        onSuggestIndexChange={setSuggestIndex}
        onNavigate={navigate}
        onChooseSuggestion={chooseSuggestion}
        onGoToUrl={navigation.goToUrl}
        onFillCredential={(credentialId) =>
          void userData.handleFillCredential(credentialId)
        }
        onAddBookmarkCurrent={userData.handleAddBookmarkCurrent}
        onRemoveBookmark={userData.handleRemoveBookmark}
        onCaptureScreenshot={navigation.handleCaptureScreenshot}
        onOpenDevtools={() => navigation.runTab('tab.devtools')}
        onTogglePick={picker.togglePick}
        onShareGrant={navigation.handleShareGrant}
        moreMenu={
          <BrowserMoreMenu
            key={tab?.tabId}
            tab={tab}
            currentUrl={currentUrl}
            profileId={activeProfileId}
            zoom={zoom}
            device={device}
            historyOpen={historyOpen}
            setHistoryOpen={setHistoryOpen}
            onFind={() => {
              setFindOpen(true);
              setFindToken((token) => token + 1);
            }}
            onTogglePick={picker.togglePick}
            onNavigate={navigation.goToUrl}
            onSwitchProfile={navigation.switchProfile}
            onApplyZoom={navigation.applyZoom}
            onApplyDevice={navigation.applyDevice}
            onCopyRequestInfo={navigation.copyRequestInfo}
            runTab={navigation.runTab}
          />
        }
      />
      <BrowserFindBar
        open={findOpen}
        focusToken={findToken}
        onClose={() => setFindOpen(false)}
        onFind={async (query, forward) => {
          const tabId = tabIdRef.current;
          if (!tabId) return true;
          const result = (await dispatch('tab.find', {
            tabId,
            query,
            forward,
          })) as { found?: boolean };
          return result.found !== false;
        }}
      />
      <BrowserNoticeBar tabId={tab?.tabId ?? null} />
      <BrowserDownloadBar tabId={tab?.tabId ?? null} />
      <BrowserSurfaceViewport
        hostRef={hostRef}
        error={error}
        tab={tab}
        currentUrl={currentUrl}
        isElectronSurface={isElectronSurface}
        activeProfileId={activeProfileId}
        surfaceHost={surfaceHost}
        panelVisible={panelVisible}
        picking={picker.picking}
        surfaceZIndex={canvasSurfaceInfo?.zIndex}
        frozen={surface.frozen}
        onReloadOrRetry={navigation.reloadOrRetry}
        onHistoryAvailabilityChange={setCanGoBack}
        onSurfacePointerDown={() => setSuggestOpen(false)}
      />
    </div>
  );
}
