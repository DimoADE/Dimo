import { useCallback, useEffect, useMemo, useState } from 'react';
import i18n from '@/i18n';
import type { BotHostEvent, BotRecord, GroupSpaceV2Record } from 'shared/types';

import {
  hydrateBotMetaFromBackend,
  parseBotAvatarJson,
} from '@/features/bots/api/botAvatarStore';
import { listBots } from '@/features/bots/api/botV2Api';
import { BOT_V2_HOST_EVENT_CHANNEL } from '@/features/bots/api/botV2Types';
import {
  collaborationCall,
  listenCollaborationSpaceChanged,
} from '@/features/collaboration/collaborationApi';
import {
  readMemberBotAvatars,
  resolveMemberBotAvatar,
  type MemberBotAvatarConfig,
} from '@/features/collaboration/MemberBotAvatar';
import { loadSidebarItems } from '@/features/collaboration/threadApi';
import { backendListen } from '@/lib/backendTransport';
import { getBackendTransport } from '@/lib/transport';

export interface CollaborationBotOption {
  memberId: string;
  displayName: string;
  slug?: string | null;
  conversationId?: string | null;
  avatar: MemberBotAvatarConfig;
}

export interface CollaborationSpaceOption {
  spaceId: string;
  displayName: string;
}

const BUILTIN_BOT_LABELS: Record<string, { zh: string; en: string }> = {
  'triage-bot': { zh: '值班分诊助手', en: 'Triage Bot' },
  'release-bot': { zh: '发布汇总助手', en: 'Release Bot' },
  'reviewer-bot': { zh: '代码审查官', en: 'Reviewer Bot' },
  'oncall-bot': { zh: '值班响应助手', en: 'On-Call Bot' },
};

function defaultUiLanguage(): string {
  return i18n.resolvedLanguage ?? i18n.language ?? 'en';
}

export function humanizeBotIdentifier(
  rawId: string,
  language = defaultUiLanguage()
): string {
  const trimmed = rawId.trim();
  if (!trimmed) {
    return language.startsWith('zh') ? '默认助手' : 'Assistant';
  }
  const preset = BUILTIN_BOT_LABELS[trimmed.toLowerCase()];
  if (preset) {
    return language.startsWith('zh') ? preset.zh : preset.en;
  }
  if (/^[0-9a-f]{8}-[0-9a-f-]{27}$/i.test(trimmed)) {
    return `Bot ${trimmed.slice(0, 6)}`;
  }
  return trimmed;
}

export function resolveStaticBotIdentity(
  memberId: string,
  bots: readonly CollaborationBotOption[] = [],
  language = defaultUiLanguage()
): CollaborationBotOption {
  const trimmed = memberId.trim();
  const normalized = trimmed.toLowerCase();
  const matched = bots.find(
    (bot) =>
      bot.memberId.toLowerCase() === normalized ||
      (bot.slug && bot.slug.toLowerCase() === normalized) ||
      bot.displayName.toLowerCase() === normalized
  );
  if (matched) {
    return matched;
  }
  const displayName = humanizeBotIdentifier(trimmed, language);
  return {
    memberId: trimmed || 'triage-bot',
    displayName,
    avatar: resolveMemberBotAvatar({
      identityMemberId: trimmed || 'triage-bot',
      nickname: displayName,
    }),
  };
}

async function loadBotV2Roster(): Promise<{
  bots: BotRecord[] | null;
  groups: GroupSpaceV2Record[] | null;
}> {
  let transport: ReturnType<typeof getBackendTransport> | null = null;
  try {
    transport = getBackendTransport();
  } catch {
    return { bots: null, groups: null };
  }
  if (!transport || typeof transport.call !== 'function') {
    return { bots: null, groups: null };
  }

  const [rawBots, rawGroups] = await Promise.all([
    listBots(transport, {}).catch(() => null),
    (
      transport.call('group_v2.list', {}) as Promise<GroupSpaceV2Record[]>
    ).catch(() => null),
  ]);

  const bots = Array.isArray(rawBots) ? rawBots : null;
  const groups = Array.isArray(rawGroups) ? rawGroups : null;
  if (bots && bots.length > 0) {
    hydrateBotMetaFromBackend(bots);
  }
  return { bots, groups };
}

export function useCollaborationBotRoster(
  workspaceId = 'default',
  language = defaultUiLanguage()
) {
  const [bots, setBots] = useState<CollaborationBotOption[]>([]);
  const [spaces, setSpaces] = useState<CollaborationSpaceOption[]>([]);

  const reload = useCallback(async () => {
    const [botV2, sidebarItems] = await Promise.all([
      loadBotV2Roster(),
      loadSidebarItems(collaborationCall, workspaceId || 'default').catch(
        () => null
      ),
    ]);

    if (botV2.bots === null && botV2.groups === null && sidebarItems === null) {
      return;
    }

    const storedAvatars = readMemberBotAvatars();
    const seenBotIds = new Set<string>();
    const nextBots: CollaborationBotOption[] = [];
    const seenSpaceIds = new Set<string>();
    const nextSpaces: CollaborationSpaceOption[] = [];

    for (const bot of botV2.bots ?? []) {
      const id = (bot.id ?? '').trim();
      if (!id || seenBotIds.has(id)) continue;
      seenBotIds.add(id);
      const displayName =
        bot.name?.trim() ||
        bot.slug?.trim() ||
        humanizeBotIdentifier(id, language);
      const avatar =
        parseBotAvatarJson(bot.avatarJson) ??
        resolveMemberBotAvatar({
          identityMemberId: id,
          nickname: displayName,
          stored: storedAvatars,
        });
      nextBots.push({
        memberId: id,
        displayName,
        slug: bot.slug ?? null,
        conversationId: null,
        avatar,
      });
    }

    for (const group of botV2.groups ?? []) {
      const spaceId = (group.id ?? '').trim();
      if (!spaceId || seenSpaceIds.has(spaceId)) continue;
      seenSpaceIds.add(spaceId);
      nextSpaces.push({
        spaceId,
        displayName: group.name?.trim() || group.slug?.trim() || spaceId,
      });
    }

    const registerMember = (
      member:
        | {
            member_id?: string | null;
            identity_member_id?: string | null;
            conversation_id?: string | null;
            name?: string | null;
          }
        | null
        | undefined
    ) => {
      if (!member) return;
      const id = (member.identity_member_id || member.member_id || '').trim();
      if (!id || seenBotIds.has(id)) return;
      seenBotIds.add(id);
      const displayName =
        member.name?.trim() || humanizeBotIdentifier(id, language);
      nextBots.push({
        memberId: id,
        displayName,
        conversationId: member.conversation_id ?? null,
        avatar: resolveMemberBotAvatar({
          identityMemberId: id,
          nickname: displayName,
          conversationId: member.conversation_id ?? null,
          stored: storedAvatars,
        }),
      });
    };

    for (const item of sidebarItems ?? []) {
      if (item.member) {
        registerMember(item.member);
      }
      for (const preview of item.members_preview ?? []) {
        registerMember(preview);
      }
      const spaceId = (item.space_id ?? '').trim();
      if (spaceId && !seenSpaceIds.has(spaceId)) {
        seenSpaceIds.add(spaceId);
        nextSpaces.push({
          spaceId,
          displayName: item.name?.trim() || spaceId,
        });
      }
    }

    setBots(nextBots);
    setSpaces(nextSpaces);
  }, [language, workspaceId]);

  useEffect(() => {
    void reload();
    let unlistenCollab: (() => void) | null = null;
    let unlistenBots: (() => void) | null = null;
    let active = true;
    void listenCollaborationSpaceChanged(() => {
      if (active) void reload();
    })
      .then((fn) => {
        if (active) unlistenCollab = fn;
        else fn();
      })
      .catch(() => undefined);
    void backendListen(BOT_V2_HOST_EVENT_CHANNEL, (payload) => {
      if (!active || !payload || typeof payload !== 'object') return;
      const kind = (payload as Partial<BotHostEvent>).kind;
      if (
        kind === 'bot_changed' ||
        kind === 'bot_deleted' ||
        kind === 'group_space_changed'
      ) {
        void reload();
      }
    })
      .then((fn) => {
        if (active) unlistenBots = fn;
        else fn();
      })
      .catch(() => undefined);
    return () => {
      active = false;
      unlistenCollab?.();
      unlistenBots?.();
    };
  }, [reload]);

  const botOptions = useMemo<CollaborationBotOption[]>(() => {
    if (bots.length > 0) return bots;
    const storedAvatars = readMemberBotAvatars();
    return Object.keys(BUILTIN_BOT_LABELS).map((id) => {
      const displayName = humanizeBotIdentifier(id, language);
      return {
        memberId: id,
        displayName,
        avatar: resolveMemberBotAvatar({
          identityMemberId: id,
          nickname: displayName,
          stored: storedAvatars,
        }),
      };
    });
  }, [bots, language]);

  const resolveBotIdentity = useCallback(
    (memberId: string): CollaborationBotOption =>
      resolveStaticBotIdentity(memberId, botOptions, language),
    [botOptions, language]
  );

  const resolveSpaceName = useCallback(
    (spaceId: string): string => {
      const trimmed = spaceId.trim();
      if (!trimmed) {
        return language.startsWith('zh') ? '协作群组' : 'Collaboration Group';
      }
      return (
        spaces.find((item) => item.spaceId === trimmed)?.displayName ?? trimmed
      );
    },
    [language, spaces]
  );

  return {
    bots: botOptions,
    spaces,
    resolveBotIdentity,
    resolveSpaceName,
    reloadRoster: reload,
  };
}
