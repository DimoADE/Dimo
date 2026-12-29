import { useSyncExternalStore } from 'react';
import {
  deriveMemberBotAvatar,
  randomMemberBotAvatar,
  readMemberBotAvatars,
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

const MEMBER_BOT_AVATARS_STORAGE_KEY = 'dimo-collaboration-member-avatars';
const SPACE_TAGS_STORAGE_KEY = 'dimo-collaboration-space-tags';
const SUPERVISOR_BOT_STORAGE_KEY = 'dimo.botV2.supervisorBotId';
const MASTER_BOOTSTRAPPED_STORAGE_KEY = 'dimo.botV2.masterBootstrapped';
const UNREAD_COUNTS_STORAGE_KEY = 'dimo.botV2.unreadCounts';
const MESSAGE_REACTIONS_STORAGE_KEY = 'dimo.botV2.messageReactions';

type ReactionStoreMap = Record<string, Record<string, SpaceReaction[]>>;

const EMPTY_AVATARS: Record<string, MemberBotAvatarConfig> = {};
const EMPTY_SPACE_TAGS: Record<string, SpaceTagConfig> = {};
const EMPTY_UNREAD_MAP: Record<string, number> = {};
const EMPTY_REACTION_STORE: ReactionStoreMap = {};
const EMPTY_SCOPE_REACTIONS: Record<string, SpaceReaction[]> = {};

interface StorageSlice<T> {
  key: string;
  listeners: Set<Listener>;
  version: number;
  initialized: boolean;
  cachedRaw: string | null;
  cachedValue: T;
  parse: (raw: string | null, prev: T) => T;
}

function readRawStorage(key: string): string | null {
  if (typeof window === 'undefined') return null;
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

function readSlice<T>(slice: StorageSlice<T>): T {
  const raw = readRawStorage(slice.key);
  if (slice.initialized && raw === slice.cachedRaw) {
    return slice.cachedValue;
  }
  const next = slice.parse(raw, slice.cachedValue);
  slice.initialized = true;
  slice.cachedRaw = raw;
  slice.cachedValue = next;
  return next;
}

function emitSliceChange<T>(slice: StorageSlice<T>): void {
  slice.version += 1;
  for (const listener of slice.listeners) {
    listener();
  }
}

function commitSlice<T>(slice: StorageSlice<T>, nextValue: T): void {
  slice.initialized = true;
  slice.cachedValue = nextValue;
  slice.cachedRaw = readRawStorage(slice.key);
  emitSliceChange(slice);
}

function invalidateSlice<T>(slice: StorageSlice<T>): void {
  slice.initialized = false;
  slice.cachedRaw = null;
  emitSliceChange(slice);
}

function parseAvatarsSlice(
  raw: string | null,
  prev: Record<string, MemberBotAvatarConfig>
): Record<string, MemberBotAvatarConfig> {
  if (!raw) return EMPTY_AVATARS;
  const parsed = readMemberBotAvatars();
  const keys = Object.keys(parsed);
  if (keys.length === 0) return EMPTY_AVATARS;
  // Preserve object references for unchanged entries so useBotAvatar(otherBotId) stays stable.
  const next: Record<string, MemberBotAvatarConfig> = {};
  for (const key of keys) {
    const incoming = parsed[key];
    const existing = prev[key];
    if (
      existing &&
      existing.color === incoming.color &&
      existing.shape === incoming.shape &&
      existing.expression === incoming.expression
    ) {
      next[key] = existing;
    } else {
      next[key] = incoming;
    }
  }
  return next;
}

function parseGroupTagsSlice(
  raw: string | null,
  prev: Record<string, SpaceTagConfig>
): Record<string, SpaceTagConfig> {
  if (!raw) return EMPTY_SPACE_TAGS;
  const parsed = readSpaceTags();
  const keys = Object.keys(parsed);
  if (keys.length === 0) return EMPTY_SPACE_TAGS;
  const next: Record<string, SpaceTagConfig> = {};
  for (const key of keys) {
    const incoming = parsed[key];
    const existing = prev[key];
    if (existing && existing.colorId === incoming.colorId) {
      next[key] = existing;
    } else {
      next[key] = incoming;
    }
  }
  return next;
}

function parseSupervisorSlice(raw: string | null): string | null {
  const trimmed = raw?.trim() ?? '';
  return trimmed || null;
}

function parseUnreadSlice(raw: string | null): Record<string, number> {
  if (!raw) return EMPTY_UNREAD_MAP;
  try {
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      return EMPTY_UNREAD_MAP;
    }
    const next: Record<string, number> = {};
    let hasEntries = false;
    for (const [key, value] of Object.entries(
      parsed as Record<string, unknown>
    )) {
      if (typeof value === 'number' && Number.isFinite(value) && value > 0) {
        next[key] = Math.floor(value);
        hasEntries = true;
      }
    }
    return hasEntries ? next : EMPTY_UNREAD_MAP;
  } catch {
    return EMPTY_UNREAD_MAP;
  }
}

function parseReactionsSlice(raw: string | null): ReactionStoreMap {
  if (!raw) return EMPTY_REACTION_STORE;
  try {
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      return EMPTY_REACTION_STORE;
    }
    const result: ReactionStoreMap = {};
    let hasScopes = false;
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
      let hasMsgs = false;
      for (const [msgId, rawList] of Object.entries(
        rawScope as Record<string, unknown>
      )) {
        const cleaned = reactionsFromUnknown(rawList);
        if (cleaned.length > 0) {
          scopeMap[msgId] = cleaned;
          hasMsgs = true;
        }
      }
      if (hasMsgs) {
        result[scopeKey] = scopeMap;
        hasScopes = true;
      }
    }
    return hasScopes ? result : EMPTY_REACTION_STORE;
  } catch {
    return EMPTY_REACTION_STORE;
  }
}

const avatarsSlice: StorageSlice<Record<string, MemberBotAvatarConfig>> = {
  key: MEMBER_BOT_AVATARS_STORAGE_KEY,
  listeners: new Set<Listener>(),
  version: 0,
  initialized: false,
  cachedRaw: null,
  cachedValue: EMPTY_AVATARS,
  parse: parseAvatarsSlice,
};

const groupTagsSlice: StorageSlice<Record<string, SpaceTagConfig>> = {
  key: SPACE_TAGS_STORAGE_KEY,
  listeners: new Set<Listener>(),
  version: 0,
  initialized: false,
  cachedRaw: null,
  cachedValue: EMPTY_SPACE_TAGS,
  parse: parseGroupTagsSlice,
};

const supervisorSlice: StorageSlice<string | null> = {
  key: SUPERVISOR_BOT_STORAGE_KEY,
  listeners: new Set<Listener>(),
  version: 0,
  initialized: false,
  cachedRaw: null,
  cachedValue: null,
  parse: parseSupervisorSlice,
};

const unreadSlice: StorageSlice<Record<string, number>> = {
  key: UNREAD_COUNTS_STORAGE_KEY,
  listeners: new Set<Listener>(),
  version: 0,
  initialized: false,
  cachedRaw: null,
  cachedValue: EMPTY_UNREAD_MAP,
  parse: parseUnreadSlice,
};

const reactionsSlice: StorageSlice<ReactionStoreMap> = {
  key: MESSAGE_REACTIONS_STORAGE_KEY,
  listeners: new Set<Listener>(),
  version: 0,
  initialized: false,
  cachedRaw: null,
  cachedValue: EMPTY_REACTION_STORE,
  parse: parseReactionsSlice,
};

const ALL_SLICES: ReadonlyArray<StorageSlice<unknown>> = [
  avatarsSlice as StorageSlice<unknown>,
  groupTagsSlice as StorageSlice<unknown>,
  supervisorSlice as StorageSlice<unknown>,
  unreadSlice as StorageSlice<unknown>,
  reactionsSlice as StorageSlice<unknown>,
];

let storageListenerInstalled = false;

function ensureStorageListener(): void {
  if (storageListenerInstalled || typeof window === 'undefined') return;
  storageListenerInstalled = true;
  window.addEventListener('storage', (event: StorageEvent) => {
    if (event.key === null) {
      for (const slice of ALL_SLICES) {
        invalidateSlice(slice);
      }
      return;
    }
    for (const slice of ALL_SLICES) {
      if (slice.key === event.key) {
        invalidateSlice(slice);
        break;
      }
    }
  });
}

function subscribeSlice<T>(
  slice: StorageSlice<T>,
  listener: Listener
): () => void {
  ensureStorageListener();
  slice.listeners.add(listener);
  return () => {
    slice.listeners.delete(listener);
  };
}

const subscribeAvatars = (listener: Listener) =>
  subscribeSlice(avatarsSlice, listener);
const getAvatarsVersion = () => avatarsSlice.version;

const subscribeGroupTags = (listener: Listener) =>
  subscribeSlice(groupTagsSlice, listener);

const subscribeSupervisor = (listener: Listener) =>
  subscribeSlice(supervisorSlice, listener);

const subscribeUnread = (listener: Listener) =>
  subscribeSlice(unreadSlice, listener);

const subscribeReactions = (listener: Listener) =>
  subscribeSlice(reactionsSlice, listener);

const derivedAvatarCache = new Map<string, MemberBotAvatarConfig>();
const MAX_DERIVED_AVATAR_CACHE = 512;

function getDerivedAvatarCached(seed: string): MemberBotAvatarConfig {
  const cached = derivedAvatarCache.get(seed);
  if (cached) return cached;
  const derived = deriveMemberBotAvatar(seed);
  if (derivedAvatarCache.size >= MAX_DERIVED_AVATAR_CACHE) {
    const oldestKey = derivedAvatarCache.keys().next().value;
    if (oldestKey !== undefined) {
      derivedAvatarCache.delete(oldestKey);
    }
  }
  derivedAvatarCache.set(seed, derived);
  return derived;
}

/** Resolve a Bot v2 avatar from V1's shared localStorage map with deterministic fallback. */
export function getBotAvatar(
  botId: string,
  botName?: string | null,
  _version?: number
): MemberBotAvatarConfig {
  const stored = readSlice(avatarsSlice);
  const identity = botId.trim();
  const nick = botName?.trim() ?? '';
  if (identity && stored[identity]) return stored[identity];
  if (nick && stored[nick]) return stored[nick];
  return getDerivedAvatarCached(nick || identity || 'bot');
}

/** Save a Bot v2 avatar into V1's shared avatar map and notify avatar subscribers. */
export function saveBotAvatar(
  botId: string,
  config: MemberBotAvatarConfig
): void {
  const key = botId.trim();
  if (!key) return;
  const current = readSlice(avatarsSlice);
  const prev = current[key];
  if (
    prev &&
    prev.color === config.color &&
    prev.shape === config.shape &&
    prev.expression === config.expression
  ) {
    return;
  }
  const next: Record<string, MemberBotAvatarConfig> = {
    ...current,
    [key]: {
      color: config.color,
      shape: config.shape,
      expression: config.expression,
    },
  };
  writeMemberBotAvatars(next);
  commitSlice(avatarsSlice, next);
}

/** Reactive hook for a single Bot's V1 avatar config. */
export function useBotAvatar(
  botId: string,
  botName?: string | null
): MemberBotAvatarConfig {
  return useSyncExternalStore(
    subscribeAvatars,
    () => getBotAvatar(botId, botName),
    () => getBotAvatar(botId, botName)
  );
}

/** Reactive hook returning the current V1 bot avatar version counter. */
export function useBotAvatarVersion(): number {
  return useSyncExternalStore(
    subscribeAvatars,
    getAvatarsVersion,
    getAvatarsVersion
  );
}

/** Look up a Group's V1 tag preset config if configured. */
export function getGroupTagConfig(groupId: string): SpaceTagConfig | undefined {
  const tags = readSlice(groupTagsSlice);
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
  const current = readSlice(groupTagsSlice);
  if (!colorId) {
    if (!(key in current)) return;
    const next = { ...current };
    delete next[key];
    writeSpaceTags(next);
    commitSlice(
      groupTagsSlice,
      Object.keys(next).length > 0 ? next : EMPTY_SPACE_TAGS
    );
  } else {
    if (current[key]?.colorId === colorId) return;
    const next = {
      ...current,
      [key]: { colorId },
    };
    writeSpaceTags(next);
    commitSlice(groupTagsSlice, next);
  }
}

export function useGroupTagHue(groupId: string): string | undefined {
  return useSyncExternalStore(
    subscribeGroupTags,
    () => getGroupTagHue(groupId),
    () => undefined
  );
}

/** Read the globally pinned Supervisor Bot ID from localStorage. */
export function getSupervisorBotId(): string | null {
  return readSlice(supervisorSlice);
}

/** Persist or clear the Supervisor Bot ID and notify supervisor subscribers. */
export function setSupervisorBotId(botId: string | null): void {
  if (typeof window === 'undefined') return;
  const trimmed = botId?.trim() ?? '';
  const next = trimmed || null;
  try {
    if (!next) {
      window.localStorage.removeItem(SUPERVISOR_BOT_STORAGE_KEY);
    } else {
      window.localStorage.setItem(SUPERVISOR_BOT_STORAGE_KEY, next);
    }
  } catch {
    // Ignore storage quota errors
  }
  commitSlice(supervisorSlice, next);
}

/** Reactive hook returning the currently assigned Supervisor Bot ID, if any. */
export function useSupervisorBotId(): string | null {
  return useSyncExternalStore(
    subscribeSupervisor,
    getSupervisorBotId,
    () => null
  );
}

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
  return readSlice(unreadSlice)[key] ?? 0;
}

export function markThreadUnread(threadKey: string, count = 1): void {
  const key = threadKey.trim();
  if (!key) return;
  const current = readSlice(unreadSlice);
  const nextCount = Math.max(1, Math.floor(count));
  if (current[key] === nextCount) return;
  const next: Record<string, number> = {
    ...current,
    [key]: nextCount,
  };
  writeUnreadMap(next);
  commitSlice(unreadSlice, next);
}

export function markThreadRead(threadKey: string): void {
  const key = threadKey.trim();
  if (!key) return;
  const current = readSlice(unreadSlice);
  if (!(key in current)) return;
  const next = { ...current };
  delete next[key];
  writeUnreadMap(next);
  commitSlice(
    unreadSlice,
    Object.keys(next).length > 0 ? next : EMPTY_UNREAD_MAP
  );
}

export function useUnreadCount(threadKey: string): number {
  return useSyncExternalStore(
    subscribeUnread,
    () => getUnreadCount(threadKey),
    () => 0
  );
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
  if (!key) return EMPTY_SCOPE_REACTIONS;
  return readSlice(reactionsSlice)[key] ?? EMPTY_SCOPE_REACTIONS;
}

export function toggleBotMessageReaction(
  scopeKey: string,
  messageId: string,
  emoji: string
): void {
  const sKey = scopeKey.trim();
  const mKey = messageId.trim();
  if (!sKey || !mKey) return;
  const prevStore = readSlice(reactionsSlice);
  const nextStore: ReactionStoreMap = { ...prevStore };
  const scopeMap: Record<string, SpaceReaction[]> = {
    ...(prevStore[sKey] ?? {}),
  };
  const next = toggleSpaceReaction(scopeMap[mKey] ?? [], emoji);
  if (next.length === 0) {
    delete scopeMap[mKey];
  } else {
    scopeMap[mKey] = next;
  }
  if (Object.keys(scopeMap).length === 0) {
    delete nextStore[sKey];
  } else {
    nextStore[sKey] = scopeMap;
  }
  const finalStore =
    Object.keys(nextStore).length > 0 ? nextStore : EMPTY_REACTION_STORE;
  writeReactionStore(finalStore);
  commitSlice(reactionsSlice, finalStore);
}

export function useBotMessageReactions(
  scopeKey: string
): Record<string, SpaceReaction[]> {
  return useSyncExternalStore(
    subscribeReactions,
    () => getScopeMessageReactions(scopeKey),
    () => EMPTY_SCOPE_REACTIONS
  );
}

/** Derive fallback member avatars for a Group row when memberships are not yet loaded. */
export function deriveFallbackGroupAvatars(
  groupId: string,
  groupName: string
): MemberBotAvatarConfig[] {
  return [
    getDerivedAvatarCached(`${groupId}:${groupName}:a`),
    getDerivedAvatarCached(`${groupId}:${groupName}:b`),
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

  let avatarsChanged = false;
  const currentAvatars = readSlice(avatarsSlice);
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
      avatarsChanged = true;
    }
  }
  if (avatarsChanged) {
    writeMemberBotAvatars(nextAvatars);
    commitSlice(avatarsSlice, nextAvatars);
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
      commitSlice(supervisorSlice, backendSupervisor.id);
    }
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
  const current = readSlice(groupTagsSlice);
  const next = { ...current };
  let changed = false;

  for (const group of groups) {
    if (group.tagHue === undefined) continue;
    const raw = group.tagHue?.trim();
    if (!raw) {
      if (group.id in next) {
        delete next[group.id];
        changed = true;
      }
      continue;
    }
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
    commitSlice(
      groupTagsSlice,
      Object.keys(next).length > 0 ? next : EMPTY_SPACE_TAGS
    );
  }
}

export {
  SPACE_TAG_PRESETS,
  deriveMemberBotAvatar,
  randomMemberBotAvatar,
  type MemberBotAvatarConfig,
  type SpaceReaction,
};
