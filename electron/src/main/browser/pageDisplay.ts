import type { WebContents } from 'electron';
import { applyDevicePreset, applyPageColorScheme } from './cdp';
import { BrowserRpcError } from './policy';

export interface PageDisplay {
  scheme: 'system' | 'dark' | 'light';
  fitWidth: boolean;
  viewport: { width: number; height: number } | null;
}

export function parsePageDisplay(raw: unknown): PageDisplay {
  const { scheme, fitWidth, viewport } = (raw ?? {}) as Partial<PageDisplay>;
  if (
    (scheme !== 'system' && scheme !== 'light' && scheme !== 'dark') ||
    typeof fitWidth !== 'boolean' ||
    (viewport !== null &&
      (!viewport ||
        ![viewport.width, viewport.height].every(
          (n) => Number.isInteger(n) && n >= 100 && n <= 7680
        )))
  ) {
    throw new BrowserRpcError(
      'browser_invalid',
      'Invalid page display settings'
    );
  }
  return { scheme, fitWidth, viewport };
}

// Runs in a dedicated isolated world. Restore the site's own zoom before measuring.
function fitDocument(enabled: boolean) {
  const scope = window as Window & { stopFitting?: () => void };
  scope.stopFitting?.();
  if (!enabled) return;
  const root = document.documentElement;
  if (!root) return;
  const style = root.style;
  const original = style.getPropertyValue('zoom');
  const priority = style.getPropertyPriority('zoom');
  let frame = 0;
  let stopped = false;
  const restore = () => style.setProperty('zoom', original, priority);
  const measure = () => {
    frame = 0;
    const previous = Number(getComputedStyle(root).zoom) || 1;
    const top = scrollY;
    restore();
    const base = Number(getComputedStyle(root).zoom) || 1;
    const box = document.scrollingElement ?? root;
    const ratio = box.clientWidth / box.scrollWidth;
    if (ratio > 0 && ratio < 0.99)
      style.setProperty('zoom', String(base * ratio), 'important');
    const next = Number(getComputedStyle(root).zoom) || 1;
    if (top && previous !== next)
      window.scrollTo({ top: (top * next) / previous, behavior: 'instant' });
  };
  const schedule = () => {
    if (!stopped && !frame && !document.hidden)
      frame = requestAnimationFrame(measure);
  };
  scope.stopFitting = () => {
    stopped = true;
    cancelAnimationFrame(frame);
    window.removeEventListener('resize', schedule);
    document.removeEventListener('visibilitychange', schedule);
    window.removeEventListener('load', schedule);
    restore();
    delete scope.stopFitting;
  };
  window.addEventListener('resize', schedule);
  document.addEventListener('visibilitychange', schedule);
  window.addEventListener('load', schedule);
  void document.fonts.ready.then(schedule);
  measure();
}

export async function applyFitWidth(wc: WebContents, enabled: boolean) {
  await wc.executeJavaScriptInIsolatedWorld(1202, [
    { code: `(${fitDocument.toString()})(${enabled})` },
  ]);
}

export class TabDisplay {
  private current?: PageDisplay;
  private pending = Promise.resolve();

  restoreFit(wc: WebContents) {
    if (this.current?.fitWidth)
      void applyFitWidth(wc, true).catch(() => undefined);
  }

  apply(wc: WebContents, device: string, display?: PageDisplay) {
    const work = this.pending.then(async () => {
      if (wc.isDestroyed()) return;
      const next = display ?? this.current;
      if (!next) return;
      const previous = this.current;
      if (next.viewport || previous?.viewport) {
        await applyDevicePreset(wc, device, next.viewport);
      }
      if (
        next.scheme !== 'system' ||
        (previous?.scheme !== undefined && previous.scheme !== 'system')
      ) {
        await applyPageColorScheme(wc, next.scheme);
      }
      if (next.fitWidth || previous?.fitWidth)
        await applyFitWidth(wc, next.fitWidth);
      this.current = next;
    });
    this.pending = work.catch(() => undefined);
    return work;
  }
}
