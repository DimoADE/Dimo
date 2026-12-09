import { useSyncExternalStore } from 'react';
import type { TFunction } from 'i18next';

const FORWARD_STORAGE_KEY = 'dimo.bot_v2.message_forwards.v1';

export interface ForwardedTargetRecord {
  botId: string;
  botName: string;
  forwardedAt: string;
}

export interface ParsedForwardedMessage {
  fromLabel: string;
  content: string;
  note: string | null;
}

type ForwardStoreMap = Record<string, Record<string, ForwardedTargetRecord[]>>;

const EMPTY_SCOPE_FORWARDS: Record<string, ForwardedTargetRecord[]> = {};
const EMPTY_STORE: ForwardStoreMap = {};

let cachedRaw: string | null = null;
let cachedStore: ForwardStoreMap = EMPTY_STORE;
const listeners = new Set<() => void>();

function readForwardStore(): ForwardStoreMap {
  if (typeof window === 'undefined' || !window.localStorage) {
    return cachedStore;
  }
  try {
    const raw = window.localStorage.getItem(FORWARD_STORAGE_KEY);
    if (raw === cachedRaw) return cachedStore;
    cachedRaw = raw;
    if (!raw) {
      cachedStore = EMPTY_STORE;
      return cachedStore;
    }
    const parsed = JSON.parse(raw) as unknown;
    if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
      cachedStore = parsed as ForwardStoreMap;
      return cachedStore;
    }
  } catch {
    // Ignore malformed localStorage entries.
  }
  cachedStore = EMPTY_STORE;
  return cachedStore;
}

function writeForwardStore(next: ForwardStoreMap): void {
  cachedStore = next;
  if (typeof window !== 'undefined' && window.localStorage) {
    try {
      const serialized = JSON.stringify(next);
      window.localStorage.setItem(FORWARD_STORAGE_KEY, serialized);
      cachedRaw = serialized;
    } catch {
      // Ignore storage quota errors.
    }
  }
  for (const listener of listeners) {
    listener();
  }
}

function subscribeForwards(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function getScopeMessageForwards(
  scopeKey: string
): Record<string, ForwardedTargetRecord[]> {
  const key = scopeKey.trim();
  if (!key) return EMPTY_SCOPE_FORWARDS;
  return readForwardStore()[key] ?? EMPTY_SCOPE_FORWARDS;
}

export function recordMessageForwards(
  scopeKey: string,
  messageId: string,
  targets: ReadonlyArray<{ botId: string; botName: string }>
): void {
  const sKey = scopeKey.trim();
  const mKey = messageId.trim();
  if (!sKey || !mKey || targets.length === 0) return;

  const prevStore = readForwardStore();
  const prevScope = prevStore[sKey] ?? {};
  const existing = prevScope[mKey] ?? [];
  const merged = [...existing];
  const now = new Date().toISOString();

  for (const target of targets) {
    const botId = target.botId.trim();
    const botName = target.botName.trim() || botId;
    if (!botId) continue;
    const idx = merged.findIndex((item) => item.botId === botId);
    if (idx >= 0) {
      merged[idx] = { botId, botName, forwardedAt: now };
    } else {
      merged.push({ botId, botName, forwardedAt: now });
    }
  }

  writeForwardStore({
    ...prevStore,
    [sKey]: {
      ...prevScope,
      [mKey]: merged,
    },
  });
}

export function useScopeMessageForwards(
  scopeKey: string
): Record<string, ForwardedTargetRecord[]> {
  return useSyncExternalStore(
    subscribeForwards,
    () => getScopeMessageForwards(scopeKey),
    () => EMPTY_SCOPE_FORWARDS
  );
}

/**
 * Formats a forwarded message payload for the receiving Bot conversation.
 * Preserves full readability for the receiving LLM while allowing Dimo's UI
 * to render a crisp "Forwarded from <name>" header badge.
 */
export function formatForwardedMessagePayload(params: {
  fromLabel: string;
  content: string;
  note?: string | null;
}): string {
  const safeFrom = params.fromLabel
    .trim()
    .replace(/\\/g, '\\\\')
    .replace(/"/g, '\\"')
    .replace(/[\r\n]+/g, ' ');
  const body = params.content.trim();
  const note = params.note?.trim() ?? '';
  const envelope = `[dimo:forwarded from="${safeFrom || 'Bot'}"]\n${body}\n[/dimo:forwarded]`;
  return note ? `${envelope}\n\n${note}` : envelope;
}

const FORWARDED_ENVELOPE_RE =
  /^\[dimo:forwarded from="((?:\\.|[^"\\])*)"\]\r?\n([\s\S]*?)\r?\n\[\/dimo:forwarded\](?:\r?\n\r?\n([\s\S]*))?$/;

/**
 * Parses a forwarded message envelope on the receiving end so SpaceMessageBody
 * can render a clean "Forwarded from ..." badge instead of raw markup.
 */
export function parseForwardedMessagePayload(
  raw: string
): ParsedForwardedMessage | null {
  const trimmed = raw.trim();
  const match = FORWARDED_ENVELOPE_RE.exec(trimmed);
  if (!match) return null;
  const fromLabel = match[1].replace(/\\"/g, '"').replace(/\\\\/g, '\\').trim();
  const content = match[2] ?? '';
  const note = match[3]?.trim() ? match[3].trim() : null;
  if (!fromLabel) return null;
  return { fromLabel, content, note };
}

/**
 * Formats the sender-side forwarded indicator, e.g.
 * "已转发至 kuna" or "已转发至 kuna、小助 等 2 个助手".
 */
export function formatForwardedTargetsLabel(
  targets: readonly ForwardedTargetRecord[],
  t: TFunction
): string {
  if (targets.length === 0) return '';
  if (targets.length === 1) {
    return t('bots:chat.forward.forwardedSingle', {
      name: targets[0].botName,
      defaultValue: `已转发至 ${targets[0].botName}`,
    });
  }
  const previewNames = targets
    .slice(0, 2)
    .map((item) => item.botName)
    .join(
      t('bots:chat.forward.nameSeparator', {
        defaultValue: '、',
      })
    );
  return t('bots:chat.forward.forwardedMultiple', {
    names: previewNames,
    count: targets.length,
    defaultValue: `已转发至 ${previewNames} 等 ${targets.length} 个助手`,
  });
}
