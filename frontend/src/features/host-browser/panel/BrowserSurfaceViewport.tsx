import type { RefObject } from 'react';
import { useTranslation } from 'react-i18next';
import { RotateCw } from 'lucide-react';
import { cn } from '@/lib/utils';
import { BrowserElementRackOverlay } from '../BrowserElementRackOverlay';
import type { BrowserSurfaceHost } from '../browserPanelLifetime';
import { ElectronBrowserWebview } from '../ElectronBrowserWebview';
import { faviconFor } from './browserHelpers';
import { CONNECTED_CHROME_BG, type BrowserTab } from './types';

interface BrowserSurfaceViewportProps {
  hostRef: RefObject<HTMLDivElement | null>;
  error: string | null;
  tab: BrowserTab | null;
  currentUrl: string;
  isElectronSurface: boolean;
  activeProfileId: string;
  surfaceHost: BrowserSurfaceHost;
  panelVisible: boolean;
  picking: boolean;
  surfaceZIndex?: number;
  frozen: string | null;
  onReloadOrRetry: () => void;
  onHistoryAvailabilityChange: (canGoBack: boolean) => void;
  onSurfacePointerDown: () => void;
}

export function BrowserSurfaceViewport({
  hostRef,
  error,
  tab,
  currentUrl,
  isElectronSurface,
  activeProfileId,
  surfaceHost,
  panelVisible,
  picking,
  surfaceZIndex,
  frozen,
  onReloadOrRetry,
  onHistoryAvailabilityChange,
  onSurfacePointerDown,
}: BrowserSurfaceViewportProps) {
  const { t } = useTranslation('panels');

  if (error && !tab) {
    return (
      <div
        className={cn(
          'flex min-h-0 flex-1 flex-col items-center justify-center gap-3 px-6 text-center',
          CONNECTED_CHROME_BG
        )}
      >
        <p className="text-sm font-medium">{error}</p>
        <p className="max-w-md break-all text-xs text-muted-foreground">
          {currentUrl}
        </p>
        <button
          type="button"
          className="inline-flex h-7 items-center gap-1.5 rounded-md border border-border px-2.5 text-xs hover:bg-primary/8"
          onClick={onReloadOrRetry}
        >
          <RotateCw className="h-3.5 w-3.5" />
          {t('browserPanel.reload')}
        </button>
      </div>
    );
  }

  return (
    <div
      ref={hostRef}
      className={cn(
        'relative min-h-0 flex-1 overflow-hidden',
        // Keep the native Tauri child inside the tab: dock sashes sit on the
        // panel edge (1px line, 4px handle) and a HWND paints over them.
        !isElectronSurface && 'mx-[2px] mb-[2px]',
        CONNECTED_CHROME_BG
      )}
      data-testid="host-browser-surface"
    >
      {isElectronSurface && tab ? (
        <ElectronBrowserWebview
          tabId={tab.tabId}
          url={tab.url}
          title={tab.title || undefined}
          favicon={faviconFor(tab.url) || undefined}
          profileId={activeProfileId}
          surfaceHost={surfaceHost}
          panelVisible={panelVisible}
          canHibernate={!picking && !tab.grant}
          surfaceZIndex={surfaceZIndex}
          backgroundColor="var(--surface-content)"
          onHistoryAvailabilityChange={onHistoryAvailabilityChange}
          onSurfacePointerDown={onSurfacePointerDown}
        />
      ) : null}
      {!isElectronSurface && frozen ? (
        <img
          src={frozen}
          alt=""
          draggable={false}
          className="pointer-events-none absolute inset-0 h-full w-full select-none object-fill"
        />
      ) : null}
      {tab ? (
        <BrowserElementRackOverlay
          tabId={tab.tabId}
          surfaceHost={surfaceHost}
          hostRef={hostRef}
          panelVisible={panelVisible}
        />
      ) : null}
    </div>
  );
}
