import { overlayCoversSurface } from '@/lib/nativeSurfaceOverlay';
import {
  clipBrowserSurfaceRect,
  snapBrowserSurfaceRect,
} from '../browserSurfaceBounds';
import {
  FREEZE_PAINT_TIMEOUT_MS,
  type OverlayOcclusionState,
  type SurfaceBounds,
} from './types';

export function measureSurface(
  host: HTMLElement | null,
  panelVisible: boolean,
  occluded: boolean
): SurfaceBounds {
  if (!host) {
    return {
      x: 0,
      y: 0,
      width: 1,
      height: 1,
      scale: window.devicePixelRatio || 1,
      visible: false,
    };
  }
  const rect = host.getBoundingClientRect();
  const clipped = clipBrowserSurfaceRect(host, rect);
  const scale = window.devicePixelRatio || 1;
  const snapped = snapBrowserSurfaceRect(clipped, scale);
  const unclippedEnough =
    clipped.right - clipped.left >= 2 && clipped.bottom - clipped.top >= 2;
  const laidOut = unclippedEnough && snapped.width >= 2 && snapped.height >= 2;
  return {
    ...snapped,
    scale,
    visible: panelVisible && laidOut && !occluded,
  };
}

export function overlayCoversBrowser(
  host: HTMLElement | null,
  occlusion: OverlayOcclusionState
): boolean {
  if (occlusion.hide) return true;
  if (!host || occlusion.rects.length === 0) return false;
  const surface = host.getBoundingClientRect();
  if (surface.width < 2 || surface.height < 2) return false;
  return overlayCoversSurface(
    {
      x: surface.left,
      y: surface.top,
      width: surface.width,
      height: surface.height,
    },
    occlusion.rects
  );
}

export function boundsKey(bounds: SurfaceBounds): string {
  return `${Math.round(bounds.x)}:${Math.round(bounds.y)}:${Math.round(bounds.width)}:${Math.round(bounds.height)}:${bounds.visible}`;
}

export function boundedPaintWork(work: Promise<unknown>): Promise<void> {
  return new Promise((resolve) => {
    const timer = window.setTimeout(resolve, FREEZE_PAINT_TIMEOUT_MS);
    const done = () => {
      window.clearTimeout(timer);
      resolve();
    };
    work.then(done, done);
  });
}

/** Warm `url` off screen so the freeze `<img>` paints in the commit it is
 *  added in. Best effort: engines without `decode()`, a failed decode, and a
 *  decode that never settles all paint cold rather than skip the hide. */
export async function decodeOffscreen(url: string): Promise<void> {
  if (typeof Image === 'undefined') return;
  try {
    const image = new Image();
    image.src = url;
    if (typeof image.decode === 'function') {
      await boundedPaintWork(image.decode());
    }
  } catch {
    /* paint it cold */
  }
}

export function nextPaint(): Promise<void> {
  return new Promise((resolve) => {
    if (typeof requestAnimationFrame !== 'function') {
      resolve();
      return;
    }
    const timer = window.setTimeout(resolve, FREEZE_PAINT_TIMEOUT_MS);
    requestAnimationFrame(() =>
      requestAnimationFrame(() => {
        window.clearTimeout(timer);
        resolve();
      })
    );
  });
}

export function nextFrame(): Promise<void> {
  return new Promise((resolve) => {
    if (typeof requestAnimationFrame !== 'function') {
      resolve();
      return;
    }
    const timer = window.setTimeout(resolve, 32);
    requestAnimationFrame(() => {
      window.clearTimeout(timer);
      resolve();
    });
  });
}
