import type {
  BrowserSurfaceHost,
  DockviewContainerApiLike,
} from '../browserPanelLifetime';

export const ICON_BTN =
  'flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-primary/8 hover:text-foreground disabled:pointer-events-none disabled:opacity-40';

export const FIELD_BTN =
  'flex h-6 w-6 shrink-0 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-primary/8 hover:text-foreground disabled:pointer-events-none disabled:opacity-40';

export const CONNECTED_CHROME_BG =
  'bg-[var(--dv-connected-chrome,var(--surface-dialog))]';

export const ZOOM_PRESETS = [0.3, 0.5, 0.75, 1, 1.25, 1.5] as const;
export const DEFAULT_ZOOM = 0.75;

export function stepZoom(
  current: number,
  direction: 'zoom-in' | 'zoom-out' | 'zoom-reset'
): number {
  if (direction === 'zoom-reset') return 1;
  if (direction === 'zoom-in')
    return ZOOM_PRESETS.find((factor) => factor > current + 0.01) ?? current;
  return (
    [...ZOOM_PRESETS].reverse().find((factor) => factor < current - 0.01) ??
    current
  );
}

export type ViewportSize = { width: number; height: number };
export interface BrowserDisplay {
  fitWidth: boolean;
  scheme: 'system' | 'light' | 'dark';
  viewport: ViewportSize | null;
}

export const DEVICE_PRESETS = ['desktop', 'tablet', 'phone'] as const;
export type BrowserDevice = (typeof DEVICE_PRESETS)[number];
export const DEFAULT_DEVICE: BrowserDevice = 'desktop';

/** Longest a hide waits on decode or the next paint. A hide that never
 *  issues leaves the native page sitting over the overlay that asked for it
 *  (Codeg `FREEZE_PAINT_TIMEOUT_MS`). */
export const FREEZE_PAINT_TIMEOUT_MS = 100;

export type SurfaceBounds = {
  x: number;
  y: number;
  width: number;
  height: number;
  scale: number;
  visible: boolean;
};

export type OverlayOcclusionState = {
  hide: boolean;
  rects: Array<{ x: number; y: number; width: number; height: number }>;
};

export type FreezePayload = {
  mime?: string | null;
  data?: string | null;
};

export type BrowserHostEvent = {
  kind?: string;
  tabId?: string;
  sourceTabId?: string;
  projectId?: string;
  conversationId?: string;
  action?: string;
  url?: string;
  origin?: string | null;
  grant?: { level: string } | null;
  title?: string | null;
  favicon?: string | null;
  loading?: boolean;
  requestId?: string;
  payload?: {
    tag?: string;
    label?: string;
    text?: string;
    href?: string;
    selector?: string;
    html?: string;
    cancelled?: boolean;
    seq?: number;
    rect?: { x: number; y: number; width: number; height: number };
    viewport?: { width: number; height: number; dpr?: number };
  };
};

export interface BrowserTab {
  tabId: string;
  url: string;
  title: string;
  origin?: string | null;
  profileId?: string;
  grant?: { level: string } | null;
}

export interface HostBrowserPanelApi {
  id?: string;
  isVisible?: boolean;
  close?: () => void;
  updateParameters: (params: Record<string, unknown>) => void;
  setTitle?: (title: string) => void;
  onDidDimensionsChange?: (cb: () => void) => { dispose: () => void };
  onDidVisibilityChange?: (cb: (event: { isVisible: boolean }) => void) => {
    dispose: () => void;
  };
  group?: {
    element?: HTMLElement;
    api?: {
      onDidDimensionsChange?: (cb: () => void) => { dispose: () => void };
    };
  };
}

export interface HostBrowserPanelProps {
  pluginId?: string;
  panelVisible: boolean;
  surfaceHost?: BrowserSurfaceHost;
  requestedUrl?: string | null;
  nativeTabId?: string | null;
  browserProfileId?: string;
  panelApi?: HostBrowserPanelApi;
  containerApi?: DockviewContainerApiLike;
}

export type BrowserDispatchFn = (
  operation: string,
  input?: Record<string, unknown>
) => Promise<unknown>;
