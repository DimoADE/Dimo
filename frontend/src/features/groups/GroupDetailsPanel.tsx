import { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { ArrowUpRight, FolderRoot, Users } from 'lucide-react';
import type { BotItemRecord, BotRecord } from 'shared/types';
import { AgentIcon, getAgentName } from '@/components/agents/AgentIcon';
import { SessionQuota } from '@/components/panels/session-details/SessionQuota';
import { buildSessionDetails } from '@/components/panels/session-details/sessionDetailsModel';
import {
  useConversationSessionFacts,
  useConversationTimeline,
} from '@/features/conversation/useConversationTimeline';
import { GroupAvatar } from '@/features/collaboration/GroupAvatar';
import { MemberBotAvatar } from '@/features/collaboration/MemberBotAvatar';
import {
  translateGroupGovernanceShort,
  translateGroupMemberRole,
  useBotChatEnsureQuery,
} from '@/features/bots/api';
import {
  getBotAvatar,
  useBotAvatarVersion,
  useGroupTagHue,
} from '@/features/bots/api/botAvatarStore';
import {
  SESSION_AGENT_SWITCHED_EVENT,
  type SessionAgentSwitchedDetail,
} from '@/lib/sessionQueryCache';
import { cn } from '@/lib/utils';
import type { GroupSpaceV2Detail } from './useGlobalGroups';

export interface GroupDetailsPanelProps {
  detail: GroupSpaceV2Detail;
  availableBots: BotRecord[];
  sharedItems: BotItemRecord[];
  onNavigateToBot?: (botId: string) => void;
}

function formatTokens(value: number): string {
  return new Intl.NumberFormat().format(value);
}

function MemberSessionSummaryRow({
  botId,
  bot,
  roleLabel,
  onNavigateToBot,
}: {
  botId: string;
  bot?: BotRecord;
  roleLabel: string;
  onNavigateToBot?: (botId: string) => void;
}) {
  const { t } = useTranslation('bots');
  const displayName = bot?.name ?? botId;
  const avatar = getBotAvatar(botId, displayName);
  const chatEnsure = useBotChatEnsureQuery(botId);
  const sessionId =
    chatEnsure.data?.sessionId ?? chatEnsure.data?.conversationId ?? null;
  const conversation = useConversationTimeline(sessionId);
  const rawFacts = useConversationSessionFacts(sessionId);
  const [liveAgentId, setLiveAgentId] = useState<string | null>(null);

  useEffect(() => {
    setLiveAgentId(null);
  }, [botId, sessionId]);

  useEffect(() => {
    if (!sessionId || typeof window === 'undefined') return;
    const onSwitched = (event: Event) => {
      const detail = (event as CustomEvent<SessionAgentSwitchedDetail>)
        .detail;
      if (detail?.sessionId === sessionId && detail.agentId) {
        setLiveAgentId(detail.agentId);
      }
    };
    window.addEventListener(SESSION_AGENT_SWITCHED_EVENT, onSwitched);
    return () => {
      window.removeEventListener(SESSION_AGENT_SWITCHED_EVENT, onSwitched);
    };
  }, [sessionId]);

  const effectiveAgentId =
    liveAgentId ?? rawFacts.agentId ?? bot?.defaultAgentId ?? null;

  const facts = useMemo(
    () =>
      effectiveAgentId
        ? { ...rawFacts, agentId: effectiveAgentId }
        : rawFacts,
    [effectiveAgentId, rawFacts]
  );

  const details = useMemo(
    () =>
      buildSessionDetails({
        facts,
        turns: conversation.timeline,
        sideRows: conversation.sideRows,
        branch: null,
        configOptions: conversation.sessionConfigOptions,
        currentTurnId: conversation.currentTurnId,
      }),
    [
      conversation.currentTurnId,
      conversation.sessionConfigOptions,
      conversation.sideRows,
      conversation.timeline,
      facts,
    ]
  );

  const totalTokens =
    details.kind === 'ready' ? details.usage.totalTokens : null;
  const turnCount =
    details.kind === 'ready' ? details.messages.length : 0;

  return (
    <div className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-[var(--border-subtle)] bg-[var(--surface-content)] px-3 py-2.5 text-xs">
      <div className="flex min-w-0 items-center gap-2.5">
        <MemberBotAvatar
          config={avatar}
          animated={false}
          className="h-8 w-8 shrink-0"
        />
        <div className="min-w-0">
          <div className="flex flex-wrap items-center gap-1.5">
            <span className="truncate font-semibold text-foreground">
              {displayName}
            </span>
            <span className="rounded-full bg-[var(--surface-control)] px-1.5 py-0.5 text-2xs font-medium text-muted-foreground">
              {roleLabel}
            </span>
            {effectiveAgentId ? (
              <span className="inline-flex items-center gap-1 text-2xs text-muted-foreground">
                <AgentIcon
                  agent={effectiveAgentId}
                  className="h-3 w-3 shrink-0"
                />
                <span>{getAgentName(effectiveAgentId)}</span>
              </span>
            ) : null}
          </div>
          <div className="mt-0.5 flex flex-wrap items-center gap-2 text-2xs text-muted-foreground tabular-nums">
            <span>{t('capsule.detailsMessageCount', { count: turnCount })}</span>
            {totalTokens && totalTokens > 0 ? (
              <span>· {formatTokens(totalTokens)} tokens</span>
            ) : null}
          </div>
        </div>
      </div>

      {onNavigateToBot ? (
        <button
          type="button"
          className="inline-flex shrink-0 items-center gap-1 rounded-md border border-[var(--border-subtle)] bg-[var(--surface-control)] px-2 py-1 text-2xs font-medium text-foreground transition-colors hover:bg-[var(--surface-control-hover)]"
          onClick={() => onNavigateToBot(botId)}
        >
          <span>{t('common.open')}</span>
          <ArrowUpRight className="h-3 w-3" aria-hidden="true" />
        </button>
      ) : null}
    </div>
  );
}

function GroupAgentQuotaCard({ agentId }: { agentId: string }) {
  const [quotaActive, setQuotaActive] = useState(false);
  return (
    <section
      className={cn(
        'settings-surface flex flex-col gap-2 rounded-lg p-3',
        !quotaActive && 'hidden'
      )}
      hidden={!quotaActive}
    >
      <SessionQuota agentId={agentId} onActive={setQuotaActive} />
    </section>
  );
}

export function GroupDetailsPanel({
  detail,
  availableBots,
  sharedItems,
  onNavigateToBot,
}: GroupDetailsPanelProps) {
  const { t } = useTranslation('bots');
  useBotAvatarVersion();
  const tagHue = useGroupTagHue(detail.group.id);

  const botsById = useMemo(
    () => new Map(availableBots.map((bot) => [bot.id, bot])),
    [availableBots]
  );

  const memberAvatars = useMemo(
    () =>
      detail.memberships.map((m) =>
        getBotAvatar(m.botId, botsById.get(m.botId)?.name ?? m.botId)
      ),
    [botsById, detail.memberships]
  );

  const uniqueAgents = useMemo(() => {
    const ids = new Set<string>();
    for (const m of detail.memberships) {
      const agentId = botsById.get(m.botId)?.defaultAgentId?.trim();
      if (agentId) ids.add(agentId);
    }
    return Array.from(ids);
  }, [botsById, detail.memberships]);

  return (
    <div
      className="h-full overflow-y-auto px-4 pb-6 pt-16"
      data-testid="group-details-panel"
    >
      <div className="mx-auto flex max-w-3xl flex-col gap-4">
        <section className="settings-surface flex flex-col gap-3 rounded-lg p-4">
          <div className="flex items-center gap-3">
            <GroupAvatar
              avatars={memberAvatars}
              tagHue={tagHue}
              size={44}
            />
            <div className="min-w-0 flex-1">
              <div className="flex flex-wrap items-center gap-2">
                <h2 className="truncate text-sm font-semibold text-foreground">
                  {detail.group.name}
                </h2>
                <span className="rounded-full bg-[var(--surface-control)] px-2 py-0.5 text-2xs font-medium text-muted-foreground">
                  {translateGroupGovernanceShort(t, detail.group.governanceMode)}
                </span>
                <span className="rounded-full bg-[var(--surface-control)] px-2 py-0.5 text-2xs font-medium text-muted-foreground">
                  {t('groups.botsCount', {
                    count: detail.memberships.length,
                  })}
                </span>
              </div>
              <div className="mt-1 flex flex-wrap items-center gap-3 text-2xs text-muted-foreground">
                <span className="inline-flex min-w-0 items-center gap-1 font-mono">
                  <FolderRoot className="h-3 w-3 shrink-0" aria-hidden="true" />
                  <span className="truncate">{detail.group.homePath}</span>
                </span>
                <span>
                  {t('groups.sharedItems.title')}: {sharedItems.length}
                </span>
              </div>
            </div>
          </div>
        </section>

        {uniqueAgents.map((agentId) => (
          <GroupAgentQuotaCard key={agentId} agentId={agentId} />
        ))}

        <section className="settings-surface flex flex-col gap-2.5 rounded-lg p-4">
          <div className="flex items-center gap-1.5">
            <Users className="h-3.5 w-3.5 text-muted-foreground" aria-hidden="true" />
            <h3 className="text-xs font-semibold text-foreground">
              {t('capsule.detailsMemberStats')}
            </h3>
            <span className="rounded-full bg-[var(--surface-control)] px-1.5 py-0.5 text-2xs font-medium text-muted-foreground">
              {detail.memberships.length}
            </span>
          </div>

          <div className="flex flex-col gap-1.5">
            {detail.memberships.map((member) => (
              <MemberSessionSummaryRow
                key={member.botId}
                botId={member.botId}
                bot={botsById.get(member.botId)}
                roleLabel={translateGroupMemberRole(t, member.role)}
                onNavigateToBot={onNavigateToBot}
              />
            ))}
          </div>
        </section>
      </div>
    </div>
  );
}
