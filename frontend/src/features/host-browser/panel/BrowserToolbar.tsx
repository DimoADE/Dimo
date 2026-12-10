import type { MutableRefObject, RefObject } from 'react';
import { useTranslation } from 'react-i18next';
import { ArrowLeft, ArrowRight, Pin, PinOff, RotateCw, X } from 'lucide-react';
import { hasElectronDesktopRuntime } from '@/lib/desktopShell';
import { cn } from '@/lib/utils';
import type { BrowserAddressSuggestion } from '../addressSuggestions';
import type {
  BrowserBookmarkItem,
  BrowserCredentialSummary,
} from '../BrowserUserDataControls';
import {
  toggleElectronBrowserTabKeepAwake,
  useElectronBrowserSurfaceStore,
  wakeElectronBrowserTab,
} from '../electronBrowserSurfaceStore';
import { BrowserAddressBar } from './BrowserAddressBar';
import { BrowserMoreMenu } from './BrowserMoreMenu';
import {
  CONNECTED_CHROME_BG,
  ICON_BTN,
  type BrowserDevice,
  type BrowserTab,
} from './types';

interface BrowserToolbarProps {
  tab: BrowserTab | null;
  canGoBack: boolean;
  loading: boolean;
  retryUrl: string | null;
  address: string;
  currentUrl: string;
  devtoolsEnabled: boolean;
  picking: boolean;
  zoom: number;
  device: BrowserDevice;
  suggestions: BrowserAddressSuggestion[];
  suggestOpen: boolean;
  suggestIndex: number;
  matchingCredentials: BrowserCredentialSummary[];
  fillingCredentialId: string | null;
  bookmarks: BrowserBookmarkItem[];
  addressFieldRef: RefObject<HTMLDivElement | null>;
  addressFocusedRef: MutableRefObject<boolean>;
  addressDirtyRef: MutableRefObject<boolean>;
  onBack: () => void;
  onForward: () => void;
  onStopLoading: () => void;
  onReloadOrRetry: () => void;
  onAddressChange: (value: string) => void;
  onSuggestOpenChange: (open: boolean) => void;
  onSuggestIndexChange: (updater: number | ((index: number) => number)) => void;
  onNavigate: () => void;
  onChooseSuggestion: (suggestion: BrowserAddressSuggestion) => void;
  onGoToUrl: (url: string) => void;
  onFillCredential: (credentialId: string) => void;
  onAddBookmarkCurrent: () => void;
  onRemoveBookmark: (id?: string, url?: string) => void;
  onCaptureScreenshot: () => void;
  onOpenDevtools: () => void;
  onTogglePick: () => void;
  onShareGrant: (level: 'none' | 'read' | 'control') => void;
  onApplyZoom: (factor: number) => void;
  onApplyDevice: (device: BrowserDevice) => void;
  onCopyRequestInfo: () => void;
}

export function BrowserToolbar({
  tab,
  canGoBack,
  loading,
  retryUrl,
  address,
  currentUrl,
  devtoolsEnabled,
  picking,
  zoom,
  device,
  suggestions,
  suggestOpen,
  suggestIndex,
  matchingCredentials,
  fillingCredentialId,
  bookmarks,
  addressFieldRef,
  addressFocusedRef,
  addressDirtyRef,
  onBack,
  onForward,
  onStopLoading,
  onReloadOrRetry,
  onAddressChange,
  onSuggestOpenChange,
  onSuggestIndexChange,
  onNavigate,
  onChooseSuggestion,
  onGoToUrl,
  onFillCredential,
  onAddBookmarkCurrent,
  onRemoveBookmark,
  onCaptureScreenshot,
  onOpenDevtools,
  onTogglePick,
  onShareGrant,
  onApplyZoom,
  onApplyDevice,
  onCopyRequestInfo,
}: BrowserToolbarProps) {
  const { t } = useTranslation('panels');
  const isElectronSurface = hasElectronDesktopRuntime();
  const keepAwake = useElectronBrowserSurfaceStore((state) =>
    tab ? Boolean(state.tabs[tab.tabId]?.keepAwake) : false
  );

  const wakeTabIfNeeded = (nextUrl?: string) => {
    if (isElectronSurface && tab) {
      wakeElectronBrowserTab(tab.tabId, {
        reason: 'user',
        ...(nextUrl ? { url: nextUrl } : {}),
      });
    }
  };

  return (
    <div
      role="toolbar"
      className={cn(
        'relative flex h-10 max-h-10 min-h-10 shrink-0 items-center gap-1 overflow-visible px-1.5',
        CONNECTED_CHROME_BG
      )}
    >
      <button
        type="button"
        className={ICON_BTN}
        title={t('browserPanel.back')}
        aria-label={t('browserPanel.back')}
        disabled={!tab || !canGoBack}
        onClick={() => {
          wakeTabIfNeeded();
          onBack();
        }}
      >
        <ArrowLeft className="h-4 w-4" />
      </button>
      <button
        type="button"
        className={ICON_BTN}
        title={t('browserPanel.forward')}
        aria-label={t('browserPanel.forward')}
        disabled={!tab}
        onClick={() => {
          wakeTabIfNeeded();
          onForward();
        }}
      >
        <ArrowRight className="h-4 w-4" />
      </button>
      <button
        type="button"
        className={ICON_BTN}
        title={loading ? t('browserPanel.stop') : t('browserPanel.reload')}
        aria-label={loading ? t('browserPanel.stop') : t('browserPanel.reload')}
        disabled={!tab && (loading || !retryUrl)}
        onClick={() => {
          if (loading) {
            onStopLoading();
            return;
          }
          wakeTabIfNeeded();
          onReloadOrRetry();
        }}
      >
        {loading ? (
          <X className="h-4 w-4" />
        ) : (
          <RotateCw className="h-4 w-4" />
        )}
      </button>
      <BrowserAddressBar
        address={address}
        currentUrl={currentUrl}
        tab={tab}
        devtoolsEnabled={devtoolsEnabled}
        picking={picking}
        suggestions={suggestions}
        suggestOpen={suggestOpen}
        suggestIndex={suggestIndex}
        matchingCredentials={matchingCredentials}
        fillingCredentialId={fillingCredentialId}
        bookmarks={bookmarks}
        addressFieldRef={addressFieldRef}
        addressFocusedRef={addressFocusedRef}
        addressDirtyRef={addressDirtyRef}
        onAddressChange={onAddressChange}
        onSuggestOpenChange={onSuggestOpenChange}
        onSuggestIndexChange={onSuggestIndexChange}
        onNavigate={() => {
          wakeTabIfNeeded();
          onNavigate();
        }}
        onChooseSuggestion={(suggestion) => {
          wakeTabIfNeeded(suggestion.url);
          onChooseSuggestion(suggestion);
        }}
        onGoToUrl={(url) => {
          wakeTabIfNeeded(url);
          onGoToUrl(url);
        }}
        onFillCredential={onFillCredential}
        onAddBookmarkCurrent={onAddBookmarkCurrent}
        onRemoveBookmark={onRemoveBookmark}
        onCaptureScreenshot={onCaptureScreenshot}
        onOpenDevtools={onOpenDevtools}
        onTogglePick={onTogglePick}
        onShareGrant={onShareGrant}
      />
      {isElectronSurface && tab ? (
        <button
          type="button"
          data-testid="browser-toolbar-keep-awake"
          className={cn(ICON_BTN, keepAwake && 'text-primary')}
          title={
            keepAwake
              ? t('browserPanel.keepAwakeDisableTitle')
              : t('browserPanel.keepAwakeEnableTitle')
          }
          aria-label={
            keepAwake
              ? t('browserPanel.keepAwakeDisableTitle')
              : t('browserPanel.keepAwakeEnableTitle')
          }
          aria-pressed={keepAwake}
          onClick={() => {
            toggleElectronBrowserTabKeepAwake(tab.tabId);
          }}
        >
          {keepAwake ? (
            <PinOff className="h-3.5 w-3.5" aria-hidden="true" />
          ) : (
            <Pin className="h-3.5 w-3.5" aria-hidden="true" />
          )}
        </button>
      ) : null}
      <BrowserMoreMenu
        disabled={!tab}
        currentUrl={currentUrl}
        zoom={zoom}
        device={device}
        onApplyZoom={onApplyZoom}
        onApplyDevice={onApplyDevice}
        onCopyRequestInfo={onCopyRequestInfo}
      />
      {loading ? (
        <div
          aria-hidden
          className="pointer-events-none absolute inset-x-0 bottom-0 h-0.5 overflow-hidden"
        >
          <div className="h-full w-1/3 animate-[browser-loading_1.2s_ease-in-out_infinite] bg-primary" />
        </div>
      ) : null}
    </div>
  );
}
