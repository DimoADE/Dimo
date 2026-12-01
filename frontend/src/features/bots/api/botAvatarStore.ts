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

export {
  SPACE_TAG_PRESETS,
  deriveMemberBotAvatar,
  randomMemberBotAvatar,
  type MemberBotAvatarConfig,
};
