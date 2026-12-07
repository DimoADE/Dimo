import { formatSessionComposerCommand } from '@/components/tasks/follow-up/sessionComposerStructuredTokens';
import { stagePickedBrowserElement } from '../browserElementRack';
import { faviconForPage } from '../faviconCache';
import { fileFromPickedFrame } from '../pickHandoff';
import type { BrowserHostEvent, FreezePayload } from './types';

export function provisionalTitle(url: string): string | null {
  try {
    const host = new URL(url).hostname.replace(/^www\./, '');
    return host || null;
  } catch {
    return null;
  }
}

export function faviconFor(url: string): string | null {
  return faviconForPage(url);
}

export function sameSite(left: string, right: string): boolean {
  try {
    const a = new URL(left).hostname.replace(/^www\./, '');
    const b = new URL(right).hostname.replace(/^www\./, '');
    return a.length > 0 && a === b;
  } catch {
    return false;
  }
}

export function tabStateClearsLoading(
  payload: { loading?: boolean; url?: string; title?: string | null },
  pendingUrl: string | null
): boolean {
  if (payload.loading !== false) return false;
  const url = payload.url?.trim();
  if (!url) return false;
  return !pendingUrl || sameSite(url, pendingUrl);
}

export function elementChipLabel(payload: BrowserHostEvent['payload']): string {
  const raw = payload?.tag?.trim() || payload?.label?.trim() || 'el';
  const tag =
    raw
      .split(/[.#\s[:]/, 1)[0]
      ?.replace(/[^a-zA-Z0-9_-]/g, '')
      .slice(0, 8) || 'el';
  return `@${tag}`;
}

export function stagePickedElement(
  payload: BrowserHostEvent['payload'],
  tabId: string | null
): string {
  const label = elementChipLabel(payload);
  const markdown =
    [payload?.html, payload?.href, payload?.text, payload?.selector]
      .filter((part): part is string => Boolean(part && part.trim()))
      .join('\n') || label;
  const description =
    payload?.text?.trim() ||
    payload?.label?.trim() ||
    payload?.selector?.trim() ||
    '';
  return stagePickedBrowserElement({
    tabId,
    label,
    tokenValue: formatSessionComposerCommand({
      type: '@',
      key: label,
      value: markdown,
    }),
    selector: payload?.selector,
    description,
  });
}

export async function capturePickedElementImage(
  payload: BrowserHostEvent['payload'],
  capture: () => Promise<FreezePayload | null>,
  cloak?: (hidden: boolean) => Promise<void>
): Promise<File | null> {
  try {
    await cloak?.(true);
    return await fileFromPickedFrame(await capture(), {
      rect: payload?.rect,
      viewport: payload?.viewport,
      tag: payload?.tag,
    });
  } finally {
    await cloak?.(false);
  }
}

export function pickFingerprint(
  payload: BrowserHostEvent['payload']
): string | null {
  if (typeof payload?.seq === 'number') return `seq:${payload.seq}`;
  if (!payload || payload.cancelled) return null;
  const rect = payload.rect;
  return `${payload.selector ?? ''}:${payload.tag ?? ''}:${rect?.x ?? ''}:${rect?.y ?? ''}:${rect?.width ?? ''}:${rect?.height ?? ''}`;
}
