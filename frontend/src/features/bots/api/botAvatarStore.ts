import { useSyncExternalStore } from 'react';
import {
  deriveMemberBotAvatar,
  randomMemberBotAvatar,
  readMemberBotAvatars,
  resolveMemberBotAvatar,
  writeMemberBotAvatars,
  type MemberBotAvatarConfig,
} from '@/features/collaboration/MemberBotAvatar';
import {
  SPACE_TAG_PRESETS,
  readSpaceTags,
  writeSpaceTags,
  type SpaceTagConfig,
} from '@/features/collaboration/spaceModel';
import {
  reactionsFromUnknown,
  toggleSpaceReaction,
  type SpaceReaction,
} from '@/features/collaboration/spaceReactions';

type Listener = () => void;

const listeners = new Set<Listener>();
let storeVersion = 0;

function emitChange() {
  storeVersion += 1;
  for (const listener of listeners) {
    listener();
  }
}

function subscribe(listener: Listener): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function getVersion(): number {
  return storeVersion;
}

/** Resolve a Bot v2 avatar from V1's shared localStorage map with deterministic fallback. */
export function getBotAvatar(
  botId: string,
  botName?: string | null,
  _version?: number
): MemberBotAvatarConfig {
  return resolveMemberBotAvatar({
    identityMemberId: botId,
    nickname: botName ?? undefined,
  });
}

/** Save a Bot v2 avatar into V1's shared avatar map and notify all subscribers. */
export function saveBotAvatar(
  botId: string,
  config: MemberBotAvatarConfig
): void {
  const key = botId.trim();
  if (!key) return;
  const current = readMemberBotAvatars();
  writeMemberBotAvatars({
    ...current,
    [key]: config,
  });
  emitChange();
}

/** Reactive hook for a single Bot's V1 avatar config. */
export function useBotAvatar(
  botId: string,
  botName?: string | null
): MemberBotAvatarConfig {
  const version = useSyncExternalStore(subscribe, getVersion, getVersion);
  return getBotAvatar(botId, botName, version);
}

/** Reactive hook returning the current V1 bot avatar map. */
export function useBotAvatarVersion(): number {
  return useSyncExternalStore(subscribe, getVersion, getVersion);
}

/** Look up a Group's V1 tag preset hue ("h s% l%") if configured. */
export function getGroupTagConfig(groupId: string): SpaceTagConfig | undefined {
  const tags = readSpaceTags();
  return tags[groupId];
}

export function getGroupTagHue(
  groupId: string,
  _version?: number
): string | undefined {
  const config = getGroupTagConfig(groupId);
  if (!config) return undefined;
  return SPACE_TAG_PRESETS.find((preset) => preset.id === config.colorId)?.hue;
}

/** Save or clear a Group's V1 tag preset color. */
export function saveGroupTag(groupId: string, colorId: string | null): void {
  const key = groupId.trim();
  if (!key) return;
  const current = readSpaceTags();
  if (!colorId) {
    const next = { ...current };
    delete next[key];
    writeSpaceTags(next);
  } else {
    writeSpaceTags({
      ...current,
      [key]: { colorId },
    });
  }
  emitChange();
}

export function useGroupTagHue(groupId: string): string | undefined {
  return useSyncExternalStore(
    subscribe,
    () => getGroupTagHue(groupId),
    () => undefined
  );
}

const SUPERVISOR_BOT_STORAGE_KEY = 'dimo.botV2.supervisorBotId';

/** Read the globally pinned Supervisor Bot ID from localStorage. */
export function getSupervisorBotId(): string | null {
  if (typeof window === 'undefined') return null;
  try {
    const raw = window.localStorage.getItem(SUPERVISOR_BOT_STORAGE_KEY);
    const trimmed = raw?.trim() ?? '';
    return trimmed || null;
  } catch {
    return null;
  }
}

/** Persist or clear the Supervisor Bot ID and notify subscribers. */
export function setSupervisorBotId(botId: string | null): void {
  if (typeof window === 'undefined') return;
  try {
    const trimmed = botId?.trim() ?? '';
    if (!trimmed) {
      window.localStorage.removeItem(SUPERVISOR_BOT_STORAGE_KEY);
    } else {
      window.localStorage.setItem(SUPERVISOR_BOT_STORAGE_KEY, trimmed);
    }
  } catch {
    // Ignore storage quota errors
  }
  emitChange();
}

/** Reactive hook returning the currently assigned Supervisor Bot ID, if any. */
export function useSupervisorBotId(): string | null {
  return useSyncExternalStore(subscribe, getSupervisorBotId, () => null);
}

const MASTER_BOOTSTRAPPED_STORAGE_KEY = 'dimo.botV2.masterBootstrapped';

/** Whether the default Master Supervisor Bot has already been seeded once. */
export function isDefaultMasterBootstrapped(): boolean {
  if (typeof window === 'undefined') return true;
  try {
    return window.localStorage.getItem(MASTER_BOOTSTRAPPED_STORAGE_KEY) === '1';
  } catch {
    return false;
  }
}

/** Mark the default Master Supervisor Bot bootstrap as completed. */
export function markDefaultMasterBootstrapped(): void {
  if (typeof window === 'undefined') return;
  try {
    window.localStorage.setItem(MASTER_BOOTSTRAPPED_STORAGE_KEY, '1');
  } catch {
    // Ignore storage quota errors
  }
}

const UNREAD_COUNTS_STORAGE_KEY = 'dimo.botV2.unreadCounts';

function readUnreadMap(): Record<string, number> {
  if (typeof window === 'undefined') return {};
  try {
    const raw = window.localStorage.getItem(UNREAD_COUNTS_STORAGE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      return {};
    }
    const next: Record<string, number> = {};
    for (const [key, value] of Object.entries(
      parsed as Record<string, unknown>
    )) {
      if (typeof value === 'number' && Number.isFinite(value) && value > 0) {
        next[key] = Math.floor(value);
      }
    }
    return next;
  } catch {
    return {};
  }
}

function writeUnreadMap(next: Record<string, number>): void {
  if (typeof window === 'undefined') return;
  try {
    window.localStorage.setItem(
      UNREAD_COUNTS_STORAGE_KEY,
      JSON.stringify(next)
    );
  } catch {
    // Ignore storage quota errors
  }
}

export function getUnreadCount(threadKey: string, _version?: number): number {
  const key = threadKey.trim();
  if (!key) return 0;
  return readUnreadMap()[key] ?? 0;
}

export function markThreadUnread(threadKey: string, count = 1): void {
  const key = threadKey.trim();
  if (!key) return;
  const current = readUnreadMap();
  current[key] = Math.max(1, Math.floor(count));
  writeUnreadMap(current);
  emitChange();
}

export function markThreadRead(threadKey: string): void {
  const key = threadKey.trim();
  if (!key) return;
  const current = readUnreadMap();
  if (!(key in current)) return;
  delete current[key];
  writeUnreadMap(current);
  emitChange();
}

export function useUnreadCount(threadKey: string): number {
  const version = useSyncExternalStore(subscribe, getVersion, getVersion);
  return getUnreadCount(threadKey, version);
}

const MESSAGE_REACTIONS_STORAGE_KEY = 'dimo.botV2.messageReactions';

type ReactionStoreMap = Record<string, Record<string, SpaceReaction[]>>;

function readReactionStore(): ReactionStoreMap {
  if (typeof window === 'undefined') return {};
  try {
    const raw = window.localStorage.getItem(MESSAGE_REACTIONS_STORAGE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      return {};
    }
    const result: ReactionStoreMap = {};
    for (const [scopeKey, rawScope] of Object.entries(
      parsed as Record<string, unknown>
    )) {
      if (
        !rawScope ||
        typeof rawScope !== 'object' ||
        Array.isArray(rawScope)
      ) {
        continue;
      }
      const scopeMap: Record<string, SpaceReaction[]> = {};
      for (const [msgId, rawList] of Object.entries(
        rawScope as Record<string, unknown>
      )) {
        const cleaned = reactionsFromUnknown(rawList);
        if (cleaned.length > 0) {
          scopeMap[msgId] = cleaned;
        }
      }
      if (Object.keys(scopeMap).length > 0) {
        result[scopeKey] = scopeMap;
      }
    }
    return result;
  } catch {
    return {};
  }
}

function writeReactionStore(store: ReactionStoreMap): void {
  if (typeof window === 'undefined') return;
  try {
    window.localStorage.setItem(
      MESSAGE_REACTIONS_STORAGE_KEY,
      JSON.stringify(store)
    );
  } catch {
    // Ignore storage quota errors
  }
}

export function getScopeMessageReactions(
  scopeKey: string,
  _version?: number
): Record<string, SpaceReaction[]> {
  const key = scopeKey.trim();
  if (!key) return {};
  return readReactionStore()[key] ?? {};
}

export function toggleBotMessageReaction(
  scopeKey: string,
  messageId: string,
  emoji: string
): void {
  const sKey = scopeKey.trim();
  const mKey = messageId.trim();
  if (!sKey || !mKey) return;
  const store = readReactionStore();
  const scopeMap = { ...(store[sKey] ?? {}) };
  const next = toggleSpaceReaction(scopeMap[mKey] ?? [], emoji);
  if (next.length === 0) {
    delete scopeMap[mKey];
  } else {
    scopeMap[mKey] = next;
  }
  if (Object.keys(scopeMap).length === 0) {
    delete store[sKey];
  } else {
    store[sKey] = scopeMap;
  }
  writeReactionStore(store);
  emitChange();
}

export function useBotMessageReactions(
  scopeKey: string
): Record<string, SpaceReaction[]> {
  const version = useSyncExternalStore(subscribe, getVersion, getVersion);
  return getScopeMessageReactions(scopeKey, version);
}

/** Derive fallback member avatars for a Group row when memberships are not yet loaded. */
export function deriveFallbackGroupAvatars(
  groupId: string,
  groupName: string
): MemberBotAvatarConfig[] {
  return [
    deriveMemberBotAvatar(`${groupId}:${groupName}:a`),
    deriveMemberBotAvatar(`${groupId}:${groupName}:b`),
  ];
}

export function parseBotAvatarJson(
  raw: string | null | undefined
): MemberBotAvatarConfig | null {
  if (!raw || !raw.trim()) return null;
  try {
    const parsed = JSON.parse(raw) as Partial<MemberBotAvatarConfig> | null;
    if (
      parsed &&
      typeof parsed === 'object' &&
      typeof parsed.color === 'string' &&
      typeof parsed.shape === 'string' &&
      typeof parsed.expression === 'string'
    ) {
      return {
        color: parsed.color,
        shape: parsed.shape,
        expression: parsed.expression,
      };
    }
  } catch {
    // Ignore malformed JSON
  }
  return null;
}

export function serializeBotAvatarJson(config: MemberBotAvatarConfig): string {
  return JSON.stringify({
    color: config.color,
    shape: config.shape,
    expression: config.expression,
  });
}

/**
 * Synchronize backend-persisted `avatarJson` and `isSupervisor` from `BotRecord[]`
 * into the shared local cache so UI components stay reactive across restarts/devices.
 */
export function hydrateBotMetaFromBackend(
  bots: ReadonlyArray<{
    id: string;
    avatarJson?: string | null;
    isSupervisor?: boolean;
  }>
): void {
  if (bots.length === 0) return;

  let changed = false;
  const currentAvatars = readMemberBotAvatars();
  const nextAvatars = { ...currentAvatars };
  for (const bot of bots) {
    const parsed = parseBotAvatarJson(bot.avatarJson);
    if (!parsed) continue;
    const prev = nextAvatars[bot.id];
    if (
      !prev ||
      prev.color !== parsed.color ||
      prev.shape !== parsed.shape ||
      prev.expression !== parsed.expression
    ) {
      nextAvatars[bot.id] = parsed;
      changed = true;
    }
  }
  if (changed) {
    writeMemberBotAvatars(nextAvatars);
  }

  const backendSupervisor = bots.find((bot) => bot.isSupervisor === true);
  if (backendSupervisor) {
    const currentSupervisor = getSupervisorBotId();
    if (currentSupervisor !== backendSupervisor.id) {
      if (typeof window !== 'undefined') {
        try {
          window.localStorage.setItem(
            SUPERVISOR_BOT_STORAGE_KEY,
            backendSupervisor.id
          );
        } catch {
          // Ignore storage quota errors
        }
      }
      changed = true;
    }
  }

  if (changed) {
    emitChange();
  }
}

/**
 * Synchronize backend-persisted `tagHue` (preset ID or hue) from `GroupSpaceV2Record[]`
 * into the shared local space-tag cache.
 */
export function hydrateGroupTagHuesFromBackend(
  groups: ReadonlyArray<{ id: string; tagHue?: string | null }>
): void {
  if (groups.length === 0) return;
  const current = readSpaceTags();
  const next = { ...current };
  let changed = false;

  for (const group of groups) {
    const raw = group.tagHue?.trim();
    if (!raw) continue;
    // Match either preset id (e.g. "indigo") or raw hue string
    const matchedPreset = SPACE_TAG_PRESETS.find(
      (preset) => preset.id === raw || preset.hue === raw
    );
    const colorId = matchedPreset?.id ?? raw;
    if (next[group.id]?.colorId !== colorId) {
      next[group.id] = { colorId };
      changed = true;
    }
  }

  if (changed) {
    writeSpaceTags(next);
    emitChange();
  }
}

export {
  SPACE_TAG_PRESETS,
  deriveMemberBotAvatar,
  randomMemberBotAvatar,
  type MemberBotAvatarConfig,
  type SpaceReaction,
};

