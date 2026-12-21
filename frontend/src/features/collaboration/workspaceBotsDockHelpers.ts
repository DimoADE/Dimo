import type { TFunction } from 'i18next';
import type {
  BotChatSessionSummary,
  BotRecord,
  GroupSpaceV2Record,
} from 'shared/types';
import type { ContactListSort } from '@/features/collaboration/contactChrome';
import type { MemberBotAvatarConfig } from '@/features/bots/api/botAvatarStore';
import { formatCompactRelativeTime } from '@/features/bots/api/botFormatters';

export const DOCK_CHROME_SCOPE = 'global-bot-v2';
export const BOT_DRAG_MIME = 'application/x-dimo-bot-id';

export type ActiveDockTarget =
  | { type: 'bot'; id: string; conversationId?: string | null }
  | { type: 'group'; id: string; sessionId?: string | null }
  | null;

export type DockListEntry =
  | {
      kind: 'group';
      key: string;
      id: string;
      name: string;
      slug: string;
      updatedAt: string;
      groupId?: string | null;
      group: GroupSpaceV2Record;
    }
  | {
      kind: 'bot';
      key: string;
      id: string;
      name: string;
      slug: string;
      updatedAt: string;
      groupId?: string | null;
      bot: BotRecord;
    };

export type InlineRenameState =
  | {
      kind: 'bot';
      id: string;
      name: string;
      avatar: MemberBotAvatarConfig;
    }
  | {
      kind: 'group';
      id: string;
      name: string;
    };

export function parseTimestamp(value: string | null | undefined): number {
  const parsed = Date.parse(value ?? '');
  return Number.isFinite(parsed) ? parsed : 0;
}

export function formatCompactAge(
  iso: string | null | undefined,
  t: TFunction<'bots'>
): string {
  return formatCompactRelativeTime(iso, t);
}

export function compareEntriesByName(
  left: DockListEntry,
  right: DockListEntry
): number {
  return left.name.localeCompare(right.name, 'zh-CN');
}

export function sortEntries(
  entries: DockListEntry[],
  sort: ContactListSort
): DockListEntry[] {
  if (sort === 'name') {
    return [...entries].sort((left, right) => {
      const byName = compareEntriesByName(left, right);
      return byName !== 0 ? byName : left.key.localeCompare(right.key);
    });
  }
  if (sort === 'activity') {
    return [...entries].sort((left, right) => {
      const delta =
        parseTimestamp(right.updatedAt) - parseTimestamp(left.updatedAt);
      if (delta !== 0) return delta;
      const byName = compareEntriesByName(left, right);
      return byName !== 0 ? byName : left.key.localeCompare(right.key);
    });
  }
  return entries;
}

/**
 * Splits a bot or group's session summaries into:
 * - `primarySession`: entered directly by clicking the parent Bot/Group row (never listed below)
 * - `childSessions`: secondary sessions rendered in the nested list beneath the row
 *
 * Also defensively strips any `excludedConversationIds` (dispatched Worker runs).
 */
export function partitionChatSessions(
  sessions: readonly BotChatSessionSummary[] | undefined,
  excludedConversationIds?: ReadonlySet<string>
): {
  primarySession: BotChatSessionSummary | null;
  childSessions: BotChatSessionSummary[];
} {
  if (!sessions || sessions.length === 0) {
    return { primarySession: null, childSessions: [] };
  }
  const filtered =
    excludedConversationIds && excludedConversationIds.size > 0
      ? sessions.filter(
          (session) => !excludedConversationIds.has(session.conversationId)
        )
      : [...sessions];
  if (filtered.length === 0) {
    return { primarySession: null, childSessions: [] };
  }

  let primarySession =
    filtered.find((session) => session.isPrimary === true) ?? null;
  if (!primarySession) {
    primarySession = filtered.reduce((earliest, candidate) => {
      const earliestTs = parseTimestamp(earliest.createdAt);
      const candidateTs = parseTimestamp(candidate.createdAt);
      return candidateTs < earliestTs ? candidate : earliest;
    }, filtered[0]);
  }

  const childSessions = filtered.filter(
    (session) => session.conversationId !== primarySession.conversationId
  );
  return { primarySession, childSessions };
}

