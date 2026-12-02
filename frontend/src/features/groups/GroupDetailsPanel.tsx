import { useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { ArrowUpRight, ChevronDown, ChevronRight, Users } from 'lucide-react';
import type { BotItemRecord, BotRecord } from 'shared/types';
import { AgentIcon, getAgentName } from '@/components/agents/AgentIcon';
import { SessionQuota } from '@/components/panels/session-details/SessionQuota';
import { MemberBotAvatar } from '@/features/collaboration/MemberBotAvatar';
import {
  translateGroupGovernanceShort,
  translateGroupMemberRole,
} from '@/features/bots/api';
import {
  getBotAvatar,
  useBotAvatarVersion,
} from '@/features/bots/api/botAvatarStore';
import { cn } from '@/lib/utils';
import {
  useGroupUsageSummary,
  type GroupMemberUsageSummary,
  type GroupSpaceV2Detail,
} from './useGlobalGroups';

export interface GroupDetailsPanelProps {
  detail: GroupSpaceV2Detail;
  availableBots: BotRecord[];
  sharedItems: BotItemRecord[];
  onNavigateToBot?: (botId: string) => void;
}

function formatTokens(value: number): string {
  return new Intl.NumberFormat().format(value);
}

function MemberUsageRow({
  botId,
  bot,
  roleLabel,
  memberUsage,
  onNavigateToBot,
}: {
  botId: string;
  bot?: BotRecord;
  roleLabel: string;
  memberUsage: GroupMemberUsageSummary | null;
  onNavigateToBot?: (botId: string) => void;
}) {
  const { t } = useTranslation('bots');
  const displayName = bot?.name ?? botId;
  const avatar = getBotAvatar(botId, displayName);
  const [expanded, setExpanded] = useState(true);

  const effectiveAgentId = bot?.defaultAgentId ?? null;
  const turnCount = memberUsage?.turnCount ?? 0;
  const totalTokens = memberUsage?.totalTokens ?? 0;
  const inputTokens = memberUsage?.inputTokens ?? 0;
  const outputTokens = memberUsage?.outputTokens ?? 0;
  const hasBreakdown = totalTokens > 0;

  return (
    <div
      className="flex flex-col gap-2 px-3.5 py-2.5 text-xs"
      data-testid={`group-details-member-${botId}`}
      data-collapsed={expanded ? 'false' : 'true'}
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <button
          type="button"
          className="flex min-w-0 flex-1 items-center gap-2.5 text-left"
          aria-expanded={expanded}
          aria-label={displayName}
          onClick={() => setExpanded((open) => !open)}
        >
          <span className="shrink-0 text-muted-foreground" aria-hidden="true">
            {expanded ? (
              <ChevronDown className="h-3.5 w-3.5" />
            ) : (
              <ChevronRight className="h-3.5 w-3.5" />
            )}
          </span>
          <MemberBotAvatar
            config={avatar}
            animated={false}
            className="h-7 w-7 shrink-0"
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
              <span>
                {t('capsule.detailsMessageCount', { count: turnCount })}
              </span>
              {totalTokens > 0 ? (
                <span>· {formatTokens(totalTokens)} tokens</span>
              ) : null}
            </div>
          </div>
        </button>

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

      {expanded && hasBreakdown ? (
        <ul className="ml-6 flex flex-col gap-1 border-t border-[var(--border-subtle)] pt-2 text-xs">
          <li className="flex items-center justify-between gap-3">
            <span className="text-muted-foreground">
              {t('groups.details.inputTokens', { defaultValue: 'Input tokens' })}
            </span>
            <span className="font-medium tabular-nums text-foreground">
              {formatTokens(inputTokens)}
            </span>
          </li>
          <li className="flex items-center justify-between gap-3">
            <span className="text-muted-foreground">
              {t('groups.details.outputTokens', {
                defaultValue: 'Output tokens',
              })}
            </span>
            <span className="font-medium tabular-nums text-foreground">
              {formatTokens(outputTokens)}
            </span>
          </li>
        </ul>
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
  const usageSummaryQuery = useGroupUsageSummary(detail.group.id);
  const usageSummary = usageSummaryQuery.data ?? null;

  const botsById = useMemo(
    () => new Map(availableBots.map((bot) => [bot.id, bot])),
    [availableBots]
  );

  const memberUsageByBotId = useMemo(() => {
    const map = new Map<string, GroupMemberUsageSummary>();
    for (const member of usageSummary?.members ?? []) {
      map.set(member.botId, member);
    }
    return map;
  }, [usageSummary]);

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
      className="h-full overflow-y-auto px-4 pb-8 pt-16"
      data-testid="group-details-panel"
    >
      <div className="mx-auto flex w-full max-w-2xl flex-col gap-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 className="text-base font-semibold text-foreground">
            {t('capsule.details')}
          </h2>
          <div className="flex flex-wrap items-center gap-2 text-xs tabular-nums text-muted-foreground">
            <span>
              {translateGroupGovernanceShort(t, detail.group.governanceMode)}
            </span>
            <span aria-hidden="true">·</span>
            <span>
              {t('groups.botsCount', {
                count: detail.memberships.length,
              })}
            </span>
            {sharedItems.length > 0 ? (
              <>
                <span aria-hidden="true">·</span>
                <span>
                  {t('groups.items.title')}: {sharedItems.length}
                </span>
              </>
            ) : null}
          </div>
        </div>

        {detail.memberships.length > 0 ? (
          <section
            className="settings-surface flex flex-col gap-2.5 rounded-lg p-4"
            data-testid="group-details-token-overview"
          >
            <div className="flex flex-wrap items-center justify-between gap-2">
              <h3 className="text-xs font-semibold text-foreground">
                {t('capsule.detailsTokenOverview')}
              </h3>
              <span
                data-testid="group-details-token-scope"
                className="rounded-full border border-[var(--border-subtle)] bg-[var(--surface-panel-subtle)] px-2 py-0.5 text-2xs font-medium text-muted-foreground"
              >
                {t('groups.details.usageScope', {
                  defaultValue: 'Group conversations only',
                })}
              </span>
            </div>
            <div>
              <strong
                data-testid="group-details-total-tokens"
                className="block text-xl font-semibold tabular-nums text-foreground"
              >
                {usageSummary != null
                  ? formatTokens(usageSummary.totalTokens)
                  : '\u2014'}
              </strong>
              <div className="mt-0.5 text-2xs text-muted-foreground">
                {t('capsule.detailsTotalTokens')}
              </div>
            </div>
            {usageSummary && usageSummary.totalTokens > 0 ? (
              <div className="flex flex-wrap items-center gap-4 border-t border-[var(--border-subtle)] pt-2 text-xs tabular-nums text-muted-foreground">
                <span>
                  {t('groups.details.inputTokens', {
                    defaultValue: 'Input tokens',
                  })}
                  :{' '}
                  <strong className="font-medium text-foreground">
                    {formatTokens(usageSummary.totalInputTokens)}
                  </strong>
                </span>
                <span>
                  {t('groups.details.outputTokens', {
                    defaultValue: 'Output tokens',
                  })}
                  :{' '}
                  <strong className="font-medium text-foreground">
                    {formatTokens(usageSummary.totalOutputTokens)}
                  </strong>
                </span>
              </div>
            ) : null}
          </section>
        ) : null}

        {uniqueAgents.map((agentId) => (
          <GroupAgentQuotaCard key={agentId} agentId={agentId} />
        ))}

        <section className="settings-surface flex flex-col overflow-hidden rounded-lg">
          <div className="flex items-center gap-1.5 border-b border-[var(--border-subtle)] px-3.5 py-2.5">
            <Users
              className="h-3.5 w-3.5 text-muted-foreground"
              aria-hidden="true"
            />
            <h3 className="text-xs font-semibold text-foreground">
              {t('capsule.detailsMemberStats')}
            </h3>
            <span className="font-mono text-2xs tabular-nums text-muted-foreground">
              {detail.memberships.length}
            </span>
          </div>

          <div className="divide-y divide-[var(--border-subtle)]">
            {detail.memberships.map((member) => (
              <MemberUsageRow
                key={member.botId}
                botId={member.botId}
                bot={botsById.get(member.botId)}
                roleLabel={translateGroupMemberRole(t, member.role)}
                memberUsage={memberUsageByBotId.get(member.botId) ?? null}
                onNavigateToBot={onNavigateToBot}
              />
            ))}
          </div>
        </section>
      </div>
    </div>
  );
}
