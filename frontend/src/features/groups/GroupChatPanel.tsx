import { useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { ChatMessage, ChatMessageBubble } from '@astryxdesign/core/Chat';
import { ArrowUpRight, AtSign } from 'lucide-react';
import type { BotRecord, GroupMembershipV2Record } from 'shared/types';

import { UserMessageMarkdown } from '@/components/NormalizedConversation/UserMessageMarkdown';
import type { AtReferenceMember } from '@/components/tasks/follow-up/composerAtReferences';
import {
  deriveFallbackGroupAvatars,
  getBotAvatar,
  useBotAvatarVersion,
  useGroupTagHue,
} from '@/features/bots/api/botAvatarStore';
import { formatLocaleDateTime } from '@/features/bots/api/botFormatters';
import { CollaborationV2Composer } from '@/features/bots/chat/CollaborationV2Composer';
import { GroupAvatar } from '@/features/collaboration/GroupAvatar';
import { MemberBotAvatar } from '@/features/collaboration/MemberBotAvatar';
import '@/features/collaboration/collaboration.css';
import type { PromptEnhancementContextMessage } from '@/lib/api/config';

import {
  useSendGroupChat,
  type GroupDispatchedTurn,
} from './useGlobalGroups';

interface GroupChatEntry {
  id: string;
  content: string;
  createdAt: string;
  routedBotIds: string[];
  dispatchedTurns: GroupDispatchedTurn[];
}

export interface GroupChatPanelProps {
  groupId: string;
  groupName: string;
  memberships: GroupMembershipV2Record[];
  availableBots: BotRecord[];
  onNavigateToBot?: (botId: string) => void;
}

export function GroupChatPanel({
  groupId,
  groupName,
  memberships,
  availableBots,
  onNavigateToBot,
}: GroupChatPanelProps) {
  const { t, i18n } = useTranslation('bots');
  const sendGroupChat = useSendGroupChat();
  const avatarVersion = useBotAvatarVersion();
  const tagHue = useGroupTagHue(groupId);

  const [entries, setEntries] = useState<GroupChatEntry[]>([]);
  const [sendError, setSendError] = useState<string | null>(null);
  const draftRef = useRef('');
  const replaceDraftRef = useRef<((next: string) => void) | null>(null);
  const logRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    draftRef.current = '';
    setEntries([]);
    setSendError(null);
  }, [groupId]);

  useEffect(() => {
    const el = logRef.current;
    if (!el) return;
    el.scrollTop = el.scrollHeight;
  }, [entries.length]);

  const botsById = useMemo(() => {
    const map = new Map<string, BotRecord>();
    for (const bot of availableBots) {
      map.set(bot.id, bot);
    }
    return map;
  }, [availableBots]);

  const memberBots = useMemo(
    () =>
      memberships
        .map((m) => ({
          membership: m,
          bot: botsById.get(m.botId),
        }))
        .filter(
          (entry): entry is { membership: GroupMembershipV2Record; bot: BotRecord } =>
            Boolean(entry.bot)
        ),
    [botsById, memberships]
  );

  const memberAvatars = useMemo(() => {
    void avatarVersion;
    const resolved = memberBots.map(({ bot }) => getBotAvatar(bot.id, bot.name));
    return resolved.length > 0
      ? resolved
      : deriveFallbackGroupAvatars(groupId, groupName);
  }, [avatarVersion, groupId, groupName, memberBots]);

  const spaceMemberRefs = useMemo<AtReferenceMember[]>(() => {
    void avatarVersion;
    return memberBots.map(({ bot, membership }) => ({
      id: bot.id,
      nickname: bot.slug,
      detail: bot.name,
      avatar: getBotAvatar(bot.id, bot.name),
      isLead: membership.role === 'lead',
    }));
  }, [avatarVersion, memberBots]);

  const promptContextMessages = useMemo<PromptEnhancementContextMessage[]>(
    () =>
      entries.slice(-10).map((entry) => ({
        role: 'user',
        content: entry.content,
        timestamp: entry.createdAt ?? null,
      })),
    [entries]
  );

  const handleInsertMention = (slug: string) => {
    const current = draftRef.current;
    const token = `@${slug} `;
    const nextValue = !current
      ? token
      : current.endsWith(' ')
        ? `${current}${token}`
        : `${current} ${token}`;
    replaceDraftRef.current?.(nextValue);
  };

  const handleSend = async (content: string) => {
    if (sendGroupChat.isPending) return;
    setSendError(null);

    try {
      const result = await sendGroupChat.mutateAsync({
        groupId,
        content,
      });
      setEntries((prev) => [
        ...prev,
        {
          id: `${Date.now()}-${prev.length}`,
          content,
          createdAt: new Date().toISOString(),
          routedBotIds: result.routedBotIds ?? [],
          dispatchedTurns: result.dispatchedTurns ?? [],
        },
      ]);
    } catch (err) {
      setSendError(
        err instanceof Error ? err.message : t('groups.chat.sendError')
      );
      throw err;
    }
  };

  return (
    <section
      aria-label={t('groups.chat.title')}
      className="collaboration-thread flex h-full min-h-0 flex-1 flex-col"
      data-floating-capsule="true"
      data-testid="group-chat-panel"
    >
      <div className="collaboration-thread-body">
        <div ref={logRef} className="collaboration-thread-log">
          {entries.length === 0 ? (
            <div className="collaboration-default-space-empty">
              <GroupAvatar
                avatars={memberAvatars}
                tagHue={tagHue}
                size={56}
              />
              <div className="flex flex-col items-center gap-2 text-center">
                <p className="text-sm font-semibold text-foreground">
                  {groupName}
                </p>
                <span className="collaboration-empty-member-pill">
                  {t('groups.chat.subtitle')}
                </span>
              </div>
            </div>
          ) : (
            <div className="collaboration-thread-content">
              {entries.map((entry) => (
                <article
                  key={entry.id}
                  className="collaboration-message"
                  data-testid={`group-chat-msg-${entry.id}`}
                >
                  <div className="conv-entry-item conv-user-msg flex flex-col items-end gap-1.5">
                    <ChatMessage
                      sender="user"
                      density="compact"
                      className="dimo-user-message"
                    >
                      <div className="collaboration-bubble-outer-row collaboration-bubble-outer-row--user">
                        <div className="collaboration-bubble-shell">
                          <ChatMessageBubble className="conv-user-bubble">
                            <UserMessageMarkdown value={entry.content} />
                          </ChatMessageBubble>
                        </div>
                      </div>
                    </ChatMessage>
                  </div>

                  <ul className="collaboration-receipts">
                    <li className="collaboration-receipt">
                      <span>
                        {entry.routedBotIds.length > 0
                          ? t('groups.chat.routedTo', {
                              count: entry.routedBotIds.length,
                            })
                          : t('groups.chat.noBotsRouted')}{' '}
                        · {formatLocaleDateTime(entry.createdAt, i18n.language)}
                      </span>
                    </li>
                  </ul>

                  {entry.dispatchedTurns.length > 0 && (
                    <div className="flex flex-wrap items-center justify-center gap-1.5 pt-1">
                      {entry.dispatchedTurns.map((turn) => {
                        const bot = botsById.get(turn.botId);
                        const botLabel = bot?.name ?? turn.botId;
                        const avatar = getBotAvatar(turn.botId, botLabel);
                        return onNavigateToBot ? (
                          <button
                            key={`${turn.botId}-${turn.turnId}`}
                            type="button"
                            onClick={() => onNavigateToBot(turn.botId)}
                            className="collaboration-member-chip transition-colors hover:bg-[var(--surface-control-hover)]"
                          >
                            <MemberBotAvatar
                              config={avatar}
                              animated={false}
                              className="h-3.5 w-3.5 shrink-0"
                            />
                            <span>
                              {t('groups.chat.openBot', { name: botLabel })}
                            </span>
                            <ArrowUpRight className="h-3 w-3 text-muted-foreground" />
                          </button>
                        ) : (
                          <span
                            key={`${turn.botId}-${turn.turnId}`}
                            className="collaboration-member-chip"
                          >
                            <MemberBotAvatar
                              config={avatar}
                              animated={false}
                              className="h-3.5 w-3.5 shrink-0"
                            />
                            <span>{botLabel}</span>
                          </span>
                        );
                      })}
                    </div>
                  )}
                </article>
              ))}
            </div>
          )}
        </div>
      </div>

      <CollaborationV2Composer
        scopeKey={groupId}
        sessionId={`group-v2-chat-${groupId}`}
        placeholder={t('groups.chat.composerPlaceholder', {
          name: groupName,
        })}
        sendLabel={t('groups.chat.send')}
        disabled={sendGroupChat.isPending}
        sending={sendGroupChat.isPending}
        error={sendError}
        onErrorChange={setSendError}
        spaceMembers={spaceMemberRefs}
        contextMessages={promptContextMessages}
        externalReplaceDraftRef={replaceDraftRef}
        onDraftChange={(next) => {
          draftRef.current = next;
        }}
        leadingExtra={
          memberBots.length > 0 ? (
            <div className="flex flex-wrap items-center gap-1">
              {memberBots.map(({ bot }) => (
                <button
                  key={bot.id}
                  type="button"
                  onClick={() => handleInsertMention(bot.slug)}
                  aria-label={bot.slug}
                  className="inline-flex h-6 items-center gap-1 rounded-full bg-[var(--surface-control)] px-2 text-2xs text-foreground transition-colors hover:bg-[var(--surface-control-hover)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)]"
                >
                  <MemberBotAvatar
                    config={getBotAvatar(bot.id, bot.name)}
                    animated={false}
                    className="h-3.5 w-3.5 shrink-0"
                  />
                  <AtSign className="h-2.5 w-2.5 text-muted-foreground" />
                  <span className="font-mono">{bot.slug}</span>
                </button>
              ))}
            </div>
          ) : null
        }
        onSend={handleSend}
        testId="group-chat-composer"
      />
    </section>
  );
}
