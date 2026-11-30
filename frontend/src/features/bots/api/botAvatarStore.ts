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
  botName?: string | null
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
  useSyncExternalStore(subscribe, getVersion, getVersion);
  return getBotAvatar(botId, botName);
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

export function getGroupTagHue(groupId: string): string | undefined {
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
  useSyncExternalStore(subscribe, getVersion, getVersion);
  return getGroupTagHue(groupId);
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
