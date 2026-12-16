import fs from 'node:fs';
import path from 'node:path';

import type { WebContents } from 'electron';

export const PERSISTENT_PARTITION_PREFIX = 'persist:dimo-browser-';
export const EPHEMERAL_BROWSER_PARTITION = 'dimo-browser-ephemeral';
export const LEGACY_EPHEMERAL_PARTITION_PREFIX = 'dimo-browser-ephemeral-';

const SAFE_BROWSER_PERMISSIONS = new Set<string>([
  'clipboard-sanitized-write',
  'fullscreen',
  'pointerLock',
  'loopback-network',
]);

export interface BrowserBoundsInput {
  x?: number;
  y?: number;
  width?: number;
  height?: number;
  scale?: number;
  visible?: boolean;
}

export class BrowserRpcError extends Error {
  readonly code: string;

  constructor(code: string, message: string) {
    super(message);
    this.code = code;
    this.name = 'BrowserRpcError';
  }
}

export function isSafeBrowserPermission(
  permission: string | undefined
): boolean {
  return (
    typeof permission === 'string' && SAFE_BROWSER_PERMISSIONS.has(permission)
  );
}

export function isLoopbackCertificateUrl(rawUrl: string): boolean {
  try {
    const parsed = new URL(rawUrl);
    if (parsed.protocol !== 'https:') {
      return false;
    }
    const host = parsed.hostname.toLowerCase();
    return (
      host === 'localhost' ||
      host === '127.0.0.1' ||
      host === '::1' ||
      host === '[::1]' ||
      host.endsWith('.localhost')
    );
  } catch {
    return false;
  }
}

export function isIgnoredLoadUrlError(error: unknown): boolean {
  if (!error || typeof error !== 'object') {
    return false;
  }
  const err = error as { errno?: unknown; code?: unknown; message?: unknown };
  if (err.errno === -3 || err.code === 'ERR_ABORTED') {
    return true;
  }
  return (
    typeof err.message === 'string' && err.message.includes('ERR_ABORTED')
  );
}

export function isUiOwnedBounds(bounds: BrowserBoundsInput | undefined): boolean {
  if (!bounds) {
    return false;
  }
  return (
    bounds.visible === true &&
    typeof bounds.width === 'number' &&
    bounds.width >= 32 &&
    typeof bounds.height === 'number' &&
    bounds.height >= 32
  );
}

export type HostBrowserShortcutAction =
  | 'find'
  | 'focus-address'
  | 'reload'
  | 'hard-reload'
  | 'history'
  | 'close-tab'
  | 'zoom-in'
  | 'zoom-out'
  | 'zoom-reset';

export function matchHostBrowserShortcut(input: {
  type?: string;
  key?: string;
  control?: boolean;
  meta?: boolean;
  alt?: boolean;
  shift?: boolean;
}): HostBrowserShortcutAction | null {
  if (input.type !== 'keyDown' || input.alt) {
    return null;
  }
  const primary = Boolean(input.control || input.meta);
  if (!primary) {
    return null;
  }
  const key = (input.key ?? '').toLowerCase();
  if (key === 'f' && !input.shift) return 'find';
  if (key === 'l' && !input.shift) return 'focus-address';
  if (key === 'r') return input.shift ? 'hard-reload' : 'reload';
  if (key === 'h' && !input.shift && input.control) return 'history';
  if (key === 'w' && !input.shift) return 'close-tab';
  if (key === '=' || key === '+') return 'zoom-in';
  if (key === '-' || key === '_') return 'zoom-out';
  if (key === '0' && !input.shift) return 'zoom-reset';
  return null;
}

export async function safeLoadUrl(wc: WebContents, url: string): Promise<void> {
  try {
    await wc.loadURL(url);
  } catch (error) {
    if (isIgnoredLoadUrlError(error)) {
      return;
    }
    throw error;
  }
}

export function sanitizePartitionSegment(raw: string): string {
  const cleaned = raw
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9_-]+/g, '-')
    .replace(/^-+|-+$/g, '');
  return cleaned.length > 0 ? cleaned.slice(0, 64) : 'default';
}

export function partitionForProfile(profileId: string, _tabId?: string): string {
  const trimmed = profileId.trim();
  if (trimmed === 'ephemeral') {
    return EPHEMERAL_BROWSER_PARTITION;
  }
  return `${PERSISTENT_PARTITION_PREFIX}${sanitizePartitionSegment(trimmed || 'default')}`;
}

export function normalizeAllowedWebviewPartition(partition: string): string | null {
  const trimmed = partition.trim();
  if (trimmed.startsWith(PERSISTENT_PARTITION_PREFIX)) {
    return trimmed.length > PERSISTENT_PARTITION_PREFIX.length ? trimmed : null;
  }
  if (trimmed === EPHEMERAL_BROWSER_PARTITION) {
    return EPHEMERAL_BROWSER_PARTITION;
  }
  if (
    trimmed.startsWith(LEGACY_EPHEMERAL_PARTITION_PREFIX) &&
    trimmed.length > LEGACY_EPHEMERAL_PARTITION_PREFIX.length
  ) {
    // Collapse legacy per-tab ephemeral partition names onto the single shared
    // in-memory ephemeral session so Chromium never accumulates permanent
    // BrowserContext/Session handles across ephemeral tabs.
    return EPHEMERAL_BROWSER_PARTITION;
  }
  return null;
}

export function isAllowedWebviewPartition(partition: string): boolean {
  return normalizeAllowedWebviewPartition(partition) !== null;
}

export function isAllowedBrowserUrl(rawUrl: string): boolean {
  const trimmed = rawUrl.trim();
  if (trimmed === 'about:blank') {
    return true;
  }
  try {
    const parsed = new URL(trimmed);
    return parsed.protocol === 'http:' || parsed.protocol === 'https:';
  } catch {
    return false;
  }
}

export function resolveUniqueDownloadPath(
  downloadsDir: string,
  rawFilename: string,
  reserved?: ReadonlySet<string>,
  existsSync: (filePath: string) => boolean = fs.existsSync
): { savePath: string; filename: string } {
  const baseName = path.basename(rawFilename.trim() || 'download');
  const sanitized = baseName.replace(/[\\/:*?"<>|]+/g, '_').trim() || 'download';
  const ext = path.extname(sanitized);
  const stem = ext ? sanitized.slice(0, -ext.length) : sanitized;
  let filename = sanitized;
  let savePath = path.join(downloadsDir, filename);
  let counter = 1;
  while (existsSync(savePath) || reserved?.has(savePath)) {
    filename = `${stem} (${counter})${ext}`;
    savePath = path.join(downloadsDir, filename);
    counter += 1;
  }
  return { savePath, filename };
}

export function normalizeConsoleLevel(
  rawLevel: number | string
): 'debug' | 'log' | 'info' | 'warn' | 'error' {
  if (typeof rawLevel === 'string') {
    const lower = rawLevel.trim().toLowerCase();
    if (lower === 'error') return 'error';
    if (lower === 'warning' || lower === 'warn') return 'warn';
    if (lower === 'info') return 'info';
    if (lower === 'verbose' || lower === 'debug') return 'debug';
    return 'log';
  }
  switch (rawLevel) {
    case 0:
      return 'debug';
    case 1:
      return 'info';
    case 2:
      return 'warn';
    case 3:
      return 'error';
    default:
      return 'log';
  }
}

export interface BrowserNavigationPolicy {
  allowed: boolean;
  preferSystem: boolean;
}
