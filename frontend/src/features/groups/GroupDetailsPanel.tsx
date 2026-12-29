import { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
  ArrowUpRight,
  BarChart3,
  ChevronDown,
  ChevronRight,
  History,
  MessageSquarePlus,
  Users,
} from 'lucide-react';
import type { BotItemRecord, BotRecord } from 'shared/types';
import { AgentIcon, getAgentName } from '@/components/agents/AgentIcon';
import { useCanvasPanelHeaderSlot } from '@/components/kanban/canvas/CanvasPanelHeaderSlotContext';
import { SessionQuota } from '@/components/panels/session-details/SessionQuota';
import { Button } from '@/components/ui/button';
import {
  formatLocaleDateTime,
  translateBotStatus,
  translateGroupGovernanceShort,
  translateGroupMemberRole,
} from '@/features/bots/api';
import {
  getBotAvatar,
  useBotAvatarVersion,
} from '@/features/bots/api/botAvatarStore';
import { BOT_STATUS_META } from '@/features/bots/items-workers/statusMeta';
import { MemberBotAvatar } from '@/features/collaboration/MemberBotAvatar';
import { cn } from '@/lib/utils';
import {
  useGroupChatSessions,
  useGroupUsageSummary,
  useNewGroupChatSession,
  useSwitchGroupChatSession,
  type GroupMemberUsageSummary,
  type GroupSpaceV2Detail,
} from './useGlobalGroups';

export interface GroupDetailsPanelProps {
  detail: GroupSpaceV2Detail;
  availableBots: BotRecord[];
  sharedItems: BotItemRecord[];
  onNavigateToBot?: (botId: string) => void;
  onJumpToChat?: () => void;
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
              {t('groups.details.inputTokens', {
                defaultValue: 'Input tokens',
              })}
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
  onJumpToChat,
}: GroupDetailsPanelProps) {
  const { t, i18n } = useTranslation('bots');
  const inCanvasHeader = useCanvasPanelHeaderSlot() !== null;
  useBotAvatarVersion();
  const usageSummaryQuery = useGroupUsageSummary(detail.group.id);
  const chatSessionsQuery = useGroupChatSessions(detail.group.id);
  const newSessionMutation = useNewGroupChatSession();
  const switchSessionMutation = useSwitchGroupChatSession();

  const [sessionError, setSessionError] = useState<string | null>(null);

  useEffect(() => {
    setSessionError(null);
  }, [detail.group.id]);

  const usageSummary = usageSummaryQuery.data ?? null;
  const sessions = chatSessionsQuery.data ?? [];
  const isSessionActionPending =
    newSessionMutation.isPending || switchSessionMutation.isPending;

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

  const handleCreateSession = async () => {
    setSessionError(null);
    try {
      await newSessionMutation.mutateAsync(detail.group.id);
      onJumpToChat?.();
    } catch (error) {
      setSessionError(
        error instanceof Error
          ? error.message
          : t('capsule.detailsSwitchSessionError')
      );
    }
  };

  const handleSwitchSession = async (
    targetSessionId: string,
    isActive: boolean
  ) => {
    if (isActive) {
      onJumpToChat?.();
      return;
    }
    setSessionError(null);
    try {
      await switchSessionMutation.mutateAsync({
        groupId: detail.group.id,
        sessionId: targetSessionId,
      });
      onJumpToChat?.();
    } catch (error) {
      setSessionError(
        error instanceof Error
          ? error.message
          : t('capsule.detailsSwitchSessionError')
      );
    }
  };

  const statusMeta = BOT_STATUS_META[detail.group.status];

  return (
    <div
      className={cn(
        'h-full overflow-y-auto px-4 pb-8',
        inCanvasHeader ? 'pt-4' : 'pt-16'
      )}
      data-testid="group-details-panel"
    >
      <div className="mx-auto flex w-full max-w-2xl flex-col gap-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 className="text-base font-semibold text-foreground">
            {t('capsule.details')}
          </h2>
          <div className="flex flex-wrap items-center gap-2.5 text-xs tabular-nums text-muted-foreground">
            <span className="inline-flex items-center gap-1.5">
              <span
                className={cn('h-1.5 w-1.5 rounded-full', statusMeta.dotClass)}
              />
              {translateBotStatus(t, detail.group.status)}
            </span>
            <span>
              {translateGroupGovernanceShort(t, detail.group.governanceMode)}
            </span>
            <span>
              {t('groups.botsCount', {
                count: detail.memberships.length,
              })}
            </span>
            {sharedItems.length > 0 ? (
              <span>
                {t('groups.items.title')}: {sharedItems.length}
              </span>
            ) : null}
          </div>
        </div>

        <section
          className="settings-surface flex flex-col overflow-hidden rounded-lg"
          data-testid="group-sessions-history-section"
        >
          <div className="flex items-center justify-between gap-2 px-3.5 py-2.5">
            <div className="flex items-center gap-1.5">
              <History
                className="h-3.5 w-3.5 text-muted-foreground"
                aria-hidden="true"
              />
              <h3 className="text-xs font-semibold text-foreground">
                {t('capsule.detailsSessionsHistoryTitle')}
              </h3>
              <span className="font-mono text-2xs tabular-nums text-muted-foreground">
                {sessions.length}
              </span>
            </div>
            <Button
              type="button"
              variant="secondary"
              size="xs"
              data-testid="group-new-session-btn"
              disabled={isSessionActionPending}
              onClick={() => void handleCreateSession()}
            >
              <MessageSquarePlus className="h-3 w-3" aria-hidden="true" />
              <span>
                {newSessionMutation.isPending
                  ? t('capsule.detailsCreatingSession')
                  : t('capsule.detailsNewSession')}
              </span>
            </Button>
          </div>

          {sessionError ? (
            <p
              role="alert"
              className="px-3.5 pb-2.5 text-xs text-[var(--status-danger-text)]"
            >
              {sessionError}
            </p>
          ) : null}

          {sessions.length === 0 ? (
            <p className="px-3.5 py-4 text-xs text-muted-foreground">
              {t('capsule.detailsNoSession')}
            </p>
          ) : (
            <div className="divide-y divide-[var(--border-subtle)]">
              {sessions.map((session) => (
                <button
                  key={session.conversationId}
                  type="button"
                  data-testid={`group-session-row-${session.conversationId}`}
                  disabled={isSessionActionPending}
                  onClick={() =>
                    void handleSwitchSession(
                      session.conversationId,
                      session.isActive
                    )
                  }
                  className={cn(
                    'flex w-full items-center justify-between gap-2 px-3.5 py-2.5 text-left text-xs transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring',
                    session.isActive
                      ? 'bg-[var(--surface-panel-subtle)] text-foreground'
                      : 'text-foreground hover:bg-[var(--surface-control-hover)]'
                  )}
                >
                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span className="truncate font-medium">
                        {session.name?.trim() ||
                          t('capsule.detailsSessionFallbackName')}
                      </span>
                      {session.isActive ? (
                        <span className="rounded-full bg-[hsl(var(--primary)/0.14)] px-1.5 py-0.5 text-2xs font-medium text-[hsl(var(--primary))]">
                          {t('capsule.detailsActiveSession')}
                        </span>
                      ) : null}
                    </div>
                    <p className="mt-0.5 truncate text-2xs tabular-nums text-muted-foreground">
                      {t('capsule.detailsSessionMessages', {
                        count: session.messageCount,
                      })}{' '}
                      · {formatLocaleDateTime(session.updatedAt, i18n.language)}
                    </p>
                  </div>
                  <ArrowUpRight
                    className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
                    aria-hidden="true"
                  />
                </button>
              ))}
            </div>
          )}
        </section>

        {detail.memberships.length > 0 ? (
          <section
            className="settings-surface flex flex-col overflow-hidden rounded-lg"
            data-testid="group-details-token-overview"
          >
            <div className="flex flex-wrap items-center justify-between gap-2 px-3.5 py-2.5">
              <div className="flex items-center gap-1.5">
                <BarChart3
                  className="h-3.5 w-3.5 text-muted-foreground"
                  aria-hidden="true"
                />
                <h3 className="text-xs font-semibold text-foreground">
                  {t('capsule.detailsTokenStatsTitle')}
                </h3>
              </div>
              <span
                data-testid="group-details-token-scope"
                className="rounded-full border border-[var(--border-subtle)] bg-[var(--surface-panel-subtle)] px-2 py-0.5 text-2xs font-medium text-muted-foreground"
              >
                {t('groups.details.usageScope', {
                  defaultValue: 'Group conversations only',
                })}
              </span>
            </div>

            <div className="flex flex-col gap-2.5 px-3.5 pb-3.5 pt-1">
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
            </div>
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
