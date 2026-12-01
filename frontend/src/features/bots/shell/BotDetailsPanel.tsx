import { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { ArrowUpRight, History, Layers, MessageSquarePlus } from 'lucide-react';
import type { BotRecord, BotWorkerRunRecord } from 'shared/types';
import { AgentIcon, getAgentName } from '@/components/agents/AgentIcon';
import { SessionDetailsView } from '@/components/panels/session-details/SessionDetailsView';
import { SessionQuota } from '@/components/panels/session-details/SessionQuota';
import { buildSessionDetails } from '@/components/panels/session-details/sessionDetailsModel';
import { Button } from '@/components/ui/button';
import { useOptionalPanelActionsContext } from '@/contexts/PanelActionsContext';
import {
  useConversationSessionFacts,
  useConversationTimeline,
} from '@/features/conversation/useConversationTimeline';
import { MemberBotAvatar } from '@/features/collaboration/MemberBotAvatar';
import { requestConversationScrollToTurn } from '@/lib/conversationScroll';
import {
  SESSION_AGENT_SWITCHED_EVENT,
  type SessionAgentSwitchedDetail,
} from '@/lib/sessionQueryCache';
import { cn } from '@/lib/utils';
import {
  formatLocaleDateTime,
  translateBotStatus,
  translateWorkerStatus,
  useBotChatEnsureQuery,
  useBotChatSessionsQuery,
  useBotItemsQuery,
  useNewBotChatSessionMutation,
  useSwitchBotChatSessionMutation,
} from '../api';
import { useBotAvatar } from '../api/botAvatarStore';
import { BOT_STATUS_META } from '../items-workers/statusMeta';

export interface BotDetailsPanelProps {
  bot: BotRecord;
  onOpenWorkerTimeline?: (
    conversationId: string,
    targetEnvironmentId: string | null
  ) => void;
  onJumpToChat?: () => void;
}

export function BotDetailsPanel({
  bot,
  onOpenWorkerTimeline,
  onJumpToChat,
}: BotDetailsPanelProps) {
  const { t, i18n } = useTranslation('bots');
  const avatar = useBotAvatar(bot.id, bot.name);
  const chatEnsure = useBotChatEnsureQuery(bot.id);
  const chatSessions = useBotChatSessionsQuery(bot.id);
  const newSessionMutation = useNewBotChatSessionMutation();
  const switchSessionMutation = useSwitchBotChatSessionMutation();
  const itemsQuery = useBotItemsQuery(bot.id);
  const panelActions = useOptionalPanelActionsContext();
  const [quotaActive, setQuotaActive] = useState(false);
  const [liveAgentId, setLiveAgentId] = useState<string | null>(null);
  const [sessionError, setSessionError] = useState<string | null>(null);

  const sessionId =
    chatEnsure.data?.sessionId ?? chatEnsure.data?.conversationId ?? null;
  const conversation = useConversationTimeline(sessionId);
  const rawFacts = useConversationSessionFacts(sessionId);

  useEffect(() => {
    setLiveAgentId(null);
    setSessionError(null);
  }, [bot.id, sessionId]);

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
    liveAgentId ?? rawFacts.agentId ?? bot.defaultAgentId ?? null;

  const facts = useMemo(
    () =>
      effectiveAgentId
        ? { ...rawFacts, agentId: effectiveAgentId }
        : rawFacts,
    [effectiveAgentId, rawFacts]
  );

  const detailsModel = useMemo(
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

  const recentWorkers = useMemo<BotWorkerRunRecord[]>(() => {
    const all: BotWorkerRunRecord[] = [];
    for (const entry of itemsQuery.data ?? []) {
      for (const worker of entry.workers) {
        all.push(worker);
      }
    }
    return all.slice(0, 12);
  }, [itemsQuery.data]);

  const sessions = chatSessions.data ?? [];
  const isSessionActionPending =
    newSessionMutation.isPending || switchSessionMutation.isPending;

  const handleCreateSession = async () => {
    setSessionError(null);
    try {
      await newSessionMutation.mutateAsync(bot.id);
      onJumpToChat?.();
    } catch (error) {
      setSessionError(
        error instanceof Error
          ? error.message
          : t('capsule.detailsSwitchSessionError')
      );
    }
  };

  const handleSwitchSession = async (targetConversationId: string) => {
    if (targetConversationId === sessionId) {
      onJumpToChat?.();
      return;
    }
    setSessionError(null);
    try {
      await switchSessionMutation.mutateAsync({
        botId: bot.id,
        conversationId: targetConversationId,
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

  const statusMeta = BOT_STATUS_META[bot.status];
  const agentName = effectiveAgentId ? getAgentName(effectiveAgentId) : null;

  return (
    <div
      className="h-full overflow-y-auto px-4 pb-6 pt-16"
      data-testid="bot-details-panel"
    >
      <div className="mx-auto flex max-w-3xl flex-col gap-4">
        <section className="settings-surface flex flex-col gap-3 rounded-lg p-4">
          <div className="flex items-center gap-3">
            <MemberBotAvatar
              config={avatar}
              animated={false}
              className="h-11 w-11 shrink-0"
            />
            <div className="min-w-0 flex-1">
              <div className="flex flex-wrap items-center gap-2">
                <h2 className="truncate text-sm font-semibold text-foreground">
                  {bot.name}
                </h2>
                <span className="inline-flex items-center gap-1.5 rounded-full bg-[var(--surface-control)] px-2 py-0.5 text-2xs font-medium text-muted-foreground">
                  <span className={`h-1.5 w-1.5 rounded-full ${statusMeta.dotClass}`} />
                  {translateBotStatus(t, bot.status)}
                </span>
              </div>
              {agentName || bot.defaultModel ? (
                <div className="mt-1 flex flex-wrap items-center gap-3 text-xs text-muted-foreground">
                  <span className="inline-flex items-center gap-1.5">
                    {effectiveAgentId ? (
                      <AgentIcon
                        agent={effectiveAgentId}
                        className="h-3.5 w-3.5 shrink-0"
                      />
                    ) : null}
                    <span>
                      {agentName && bot.defaultModel
                        ? `${agentName} · ${bot.defaultModel}`
                        : agentName || bot.defaultModel}
                    </span>
                  </span>
                </div>
              ) : null}
            </div>
          </div>
        </section>

        <section
          className="settings-surface flex flex-col gap-2.5 rounded-lg p-4"
          data-testid="bot-sessions-history-section"
        >
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-center gap-1.5">
              <History
                className="h-3.5 w-3.5 text-muted-foreground"
                aria-hidden="true"
              />
              <h3 className="text-xs font-semibold text-foreground">
                {t('capsule.detailsSessionsHistoryTitle')}
              </h3>
              <span className="rounded-full bg-[var(--surface-control)] px-1.5 py-0.5 text-2xs font-medium text-muted-foreground">
                {sessions.length}
              </span>
            </div>
            <Button
              type="button"
              variant="secondary"
              size="xs"
              data-testid="bot-new-session-btn"
              disabled={isSessionActionPending}
              onClick={() => void handleCreateSession()}
            >
              <MessageSquarePlus className="h-3.5 w-3.5" aria-hidden="true" />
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
              className="text-xs text-[var(--status-danger-text)]"
            >
              {sessionError}
            </p>
          ) : null}

          {sessions.length === 0 ? (
            <p className="text-xs text-muted-foreground">
              {t('capsule.detailsNoSession')}
            </p>
          ) : (
            <div className="flex flex-col gap-1.5">
              {sessions.map((item) => {
                const isActive =
                  item.isActive || item.conversationId === sessionId;
                return (
                  <button
                    key={item.conversationId}
                    type="button"
                    data-testid={`bot-session-row-${item.conversationId}`}
                    disabled={isSessionActionPending}
                    onClick={() => void handleSwitchSession(item.conversationId)}
                    className={cn(
                      'flex items-center justify-between gap-2 rounded-md border px-3 py-2 text-left text-xs transition-colors',
                      isActive
                        ? 'border-[hsl(var(--primary)/0.35)] bg-[var(--surface-control)] text-foreground'
                        : 'border-[var(--border-subtle)] bg-[var(--surface-content)] text-foreground hover:bg-[var(--surface-control-hover)]'
                    )}
                  >
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center gap-2">
                        <span className="truncate font-medium">
                          {item.name?.trim() ||
                            t('capsule.detailsSessionFallbackName')}
                        </span>
                        {isActive ? (
                          <span className="rounded-full bg-[hsl(var(--primary)/0.14)] px-1.5 py-0.5 text-2xs font-medium text-[hsl(var(--primary))]">
                            {t('capsule.detailsActiveSession')}
                          </span>
                        ) : null}
                      </div>
                      <p className="mt-0.5 truncate text-2xs text-muted-foreground">
                        {t('capsule.detailsSessionMessages', {
                          count: item.messageCount,
                        })}{' '}
                        · {formatLocaleDateTime(item.updatedAt, i18n.language)}
                      </p>
                    </div>
                    <ArrowUpRight
                      className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
                      aria-hidden="true"
                    />
                  </button>
                );
              })}
            </div>
          )}
        </section>

        <section className="flex flex-col gap-2">
          <h3 className="px-1 text-xs font-semibold uppercase tracking-wide text-muted-foreground">
            {t('capsule.detailsSessionTitle')}
          </h3>
          {sessionId ? (
            <div className="collaboration-assistant-details-session !max-w-none">
              <SessionDetailsView
                model={detailsModel}
                showMessages
                showFacts
                quota={
                  <SessionQuota
                    agentId={facts.agentId}
                    onActive={setQuotaActive}
                  />
                }
                quotaActive={quotaActive}
                onJumpToMessage={(turnId) => {
                  onJumpToChat?.();
                  requestConversationScrollToTurn(sessionId, turnId);
                }}
                onOpenFile={(path) => {
                  panelActions?.openFilePreview(path);
                }}
              />
            </div>
          ) : (
            <div className="settings-surface rounded-lg p-4 text-xs text-muted-foreground">
              {t('capsule.detailsNoSession')}
            </div>
          )}
        </section>

        <section className="settings-surface flex flex-col gap-2.5 rounded-lg p-4">
          <div className="flex items-center gap-1.5">
            <Layers className="h-3.5 w-3.5 text-muted-foreground" aria-hidden="true" />
            <h3 className="text-xs font-semibold text-foreground">
              {t('capsule.detailsWorkersTitle')}
            </h3>
            <span className="rounded-full bg-[var(--surface-control)] px-1.5 py-0.5 text-2xs font-medium text-muted-foreground">
              {recentWorkers.length}
            </span>
          </div>

          {recentWorkers.length === 0 ? (
            <p className="text-xs text-muted-foreground">
              {t('capsule.detailsNoWorkers')}
            </p>
          ) : (
            <div className="flex flex-col gap-1.5">
              {recentWorkers.map((worker) => (
                <div
                  key={worker.id}
                  className="flex items-center justify-between gap-2 rounded-md border border-[var(--border-subtle)] bg-[var(--surface-content)] px-3 py-2 text-xs"
                >
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center gap-2">
                      <span className="truncate font-medium text-foreground">
                        {worker.roleLabel}
                      </span>
                      <span className="rounded-full bg-[var(--surface-control)] px-1.5 py-0.5 text-2xs text-muted-foreground">
                        {translateWorkerStatus(t, worker.status)}
                      </span>
                    </div>
                    {worker.progressPhase ? (
                      <p className="mt-0.5 truncate text-2xs text-muted-foreground">
                        {worker.progressPhase}
                      </p>
                    ) : null}
                  </div>
                  {worker.conversationId && onOpenWorkerTimeline ? (
                    <button
                      type="button"
                      className="inline-flex shrink-0 items-center gap-1 rounded-md border border-[var(--border-subtle)] bg-[var(--surface-control)] px-2 py-1 text-2xs font-medium text-foreground transition-colors hover:bg-[var(--surface-control-hover)]"
                      onClick={() =>
                        onOpenWorkerTimeline(
                          worker.conversationId!,
                          worker.targetEnvironmentId
                        )
                      }
                    >
                      <span>{t('common.open')}</span>
                      <ArrowUpRight className="h-3 w-3" aria-hidden="true" />
                    </button>
                  ) : null}
                </div>
              ))}
            </div>
          )}
        </section>
      </div>
    </div>
  );
}
