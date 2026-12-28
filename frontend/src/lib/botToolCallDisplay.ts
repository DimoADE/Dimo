/**
 * Controls how Bot conversations render tool calls:
 * - `'compact'` (default): renders assistant prose and a single live-updating
 *   tool activity line while working.
 * - `'full'`: renders full conversation tool call components including
 *   aggregated tool call batches, matching regular workspace sessions.
 */
import { useSyncExternalStore } from 'react';

import { persistFrontendPreference } from '@/lib/frontendPreferences';

export type BotToolCallDisplayMode = 'compact' | 'full';

export const DEFAULT_BOT_TOOL_CALL_DISPLAY_MODE: BotToolCallDisplayMode =
  'compact';
export const BOT_TOOL_CALL_DISPLAY_KEY = 'dimo:bot-tool-call-display' as const;

const listeners = new Set<() => void>();
let cachedRaw: string | null = null;
let cached: BotToolCallDisplayMode = DEFAULT_BOT_TOOL_CALL_DISPLAY_MODE;
let storageListenerInstalled = false;

function parse(value: string | null): BotToolCallDisplayMode {
  if (value === 'full') return 'full';
  if (value === 'compact') return 'compact';
  return DEFAULT_BOT_TOOL_CALL_DISPLAY_MODE;
}

function read(): BotToolCallDisplayMode {
  let raw: string | null = null;
  try {
    raw = localStorage.getItem(BOT_TOOL_CALL_DISPLAY_KEY);
  } catch {
    return DEFAULT_BOT_TOOL_CALL_DISPLAY_MODE;
  }

  if (raw === cachedRaw) return cached;

  cachedRaw = raw;
  cached = parse(raw);
  return cached;
}

function emit() {
  for (const listener of [...listeners]) {
    listener();
  }
}

function installStorageListener() {
  if (storageListenerInstalled || typeof window === 'undefined') return;

  storageListenerInstalled = true;
  window.addEventListener('storage', (event) => {
    if (event.key !== null && event.key !== BOT_TOOL_CALL_DISPLAY_KEY) {
      return;
    }
    read();
    emit();
  });
}

function write(mode: BotToolCallDisplayMode) {
  const normalized = parse(mode);
  try {
    localStorage.setItem(BOT_TOOL_CALL_DISPLAY_KEY, normalized);
    persistFrontendPreference(BOT_TOOL_CALL_DISPLAY_KEY, normalized);
  } catch {
    // Keep the in-memory value even when persistence is unavailable.
  }

  cachedRaw = normalized;
  cached = normalized;
  emit();
}

export function getBotToolCallDisplayMode(): BotToolCallDisplayMode {
  return read();
}

export function setBotToolCallDisplayMode(mode: BotToolCallDisplayMode): void {
  write(mode);
}

export function resetBotToolCallDisplayMode(): void {
  write(DEFAULT_BOT_TOOL_CALL_DISPLAY_MODE);
}

export function subscribeBotToolCallDisplayMode(
  listener: () => void
): () => void {
  installStorageListener();
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useBotToolCallDisplayMode(): BotToolCallDisplayMode {
  return useSyncExternalStore(
    subscribeBotToolCallDisplayMode,
    getBotToolCallDisplayMode,
    () => DEFAULT_BOT_TOOL_CALL_DISPLAY_MODE
  );
}
