import { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
  ArrowUpRight,
  BarChart3,
  Bot,
  ChevronDown,
  ChevronRight,
  History,
  MessageSquarePlus,
} from 'lucide-react';
import type {
  BotChatSessionSummary,
  BotItemRecord,
  BotRecord,
  BotWorkerRunRecord,
} from 'shared/types';
import { AgentIcon, getAgentName } from '@/components/agents/AgentIcon';
import { useCanvasPanelHeaderSlot } from '@/components/kanban/canvas/CanvasPanelHeaderSlotContext';
import {
  SessionUsageBody,
  hasReportedUsage,
} from '@/components/panels/session-details/SessionDetailsView';
import { buildSessionDetails } from '@/components/panels/session-details/sessionDetailsModel';
import { Button } from '@/components/ui/button';
import { Loader } from '@/components/ui/loader';
import {
  useConversationSessionFacts,
  useConversationTimeline,
} from '@/features/conversation/useConversationTimeline';
import {
  SESSION_AGENT_SWITCHED_EVENT,
  type SessionAgentSwitchedDetail,
} from '@/lib/sessionQueryCache';
import { cn } from '@/lib/utils';
import {
  formatLocaleDateTime,
  translateWorkerStatus,
  useBotChatEnsureQuery,
  useBotChatSessionsQuery,
  useBotItemsQuery,
  useNewBotChatSessionMutation,
  useSwitchBotChatSessionMutation,
  type BotItemWithWorkers,
} from '../api';
import { WORKER_STATUS_META } from '../items-workers/statusMeta';

export interface BotDetailsPanelProps {
  bot: BotRecord;
  onOpenWorkerTimeline?: (
    conversationId: string,
    targetEnvironmentId: string | null,
    targetProjectId?: string | null
  ) => void;
  onJumpToChat?: () => void;
}

export interface DispatchedWorkerEntry {
  worker: BotWorkerRunRecord;
  item: BotItemRecord;
}

export interface BotSessionHistoryGroup {
  session: BotChatSessionSummary;
  workers: DispatchedWorkerEntry[];
}

function parseTimestampMs(raw: string | null | undefined): number | null {
  if (!raw) return null;
  const parsed = Date.parse(raw);
  return Number.isFinite(parsed) ? parsed : null;
}

/**
 * Groups dispatched Bot Workers under their parent Bot conversation for the
 * 2-level Session History view, while excluding any Worker conversation IDs
 * from appearing as top-level Bot sessions.
 */
export function groupBotSessionsWithWorkers(
  sessions: readonly BotChatSessionSummary[],
  itemsWithWorkers: readonly BotItemWithWorkers[],
  activeSessionId?: string | null
): BotSessionHistoryGroup[] {
  const allWorkers: DispatchedWorkerEntry[] = [];
  const workerConversationIds = new Set<string>();

  for (const entry of itemsWithWorkers) {
    for (const worker of entry.workers) {
      allWorkers.push({ worker, item: entry.item });
      const convId = worker.conversationId?.trim();
      if (convId) {
        workerConversationIds.add(convId);
      }
    }
  }

  const botSessions = sessions.filter(
    (session) => !workerConversationIds.has(session.conversationId)
  );
  if (botSessions.length === 0) {
    return [];
  }

  const buckets = new Map<string, DispatchedWorkerEntry[]>(
    botSessions.map((session) => [session.conversationId, []])
  );

  const parsedSessions = botSessions.map((session) => ({
    session,
    createdMs: parseTimestampMs(session.createdAt),
    updatedMs: parseTimestampMs(session.updatedAt),
  }));

  const fallbackSession =
    botSessions.find(
      (session) =>
        session.isActive ||
        (activeSessionId != null && session.conversationId === activeSessionId)
    ) ?? botSessions[0];

  for (const entry of allWorkers) {
    const sourceRef = entry.item.sourceRef?.trim() ?? '';
    let matchedConversationId: string | null = null;

    if (sourceRef.length > 0) {
      const explicitMatch = botSessions.find(
        (session) =>
          session.conversationId === sourceRef ||
          (session.conversationId.length >= 8 &&
            sourceRef.includes(session.conversationId))
      );
      if (explicitMatch) {
        matchedConversationId = explicitMatch.conversationId;
      }
    }

    if (!matchedConversationId) {
      const workerCreatedMs = parseTimestampMs(entry.worker.createdAt);
      if (workerCreatedMs != null) {
        let bestWindow: { id: string; createdMs: number } | null = null;
        let bestPrior: { id: string; createdMs: number } | null = null;

        for (const candidate of parsedSessions) {
          if (candidate.createdMs == null) continue;
          if (
            candidate.updatedMs != null &&
            candidate.createdMs <= workerCreatedMs &&
            workerCreatedMs <= candidate.updatedMs
          ) {
            if (!bestWindow || candidate.createdMs > bestWindow.createdMs) {
              bestWindow = {
                id: candidate.session.conversationId,
                createdMs: candidate.createdMs,
              };
            }
          }
          if (candidate.createdMs <= workerCreatedMs) {
            if (!bestPrior || candidate.createdMs > bestPrior.createdMs) {
              bestPrior = {
                id: candidate.session.conversationId,
                createdMs: candidate.createdMs,
              };
            }
          }
        }

        matchedConversationId = bestWindow?.id ?? bestPrior?.id ?? null;
      }
    }

    const targetId = matchedConversationId ?? fallbackSession.conversationId;
    buckets.get(targetId)?.push(entry);
  }

  for (const workerList of buckets.values()) {
    workerList.sort((a, b) => {
      const aTime =
        parseTimestampMs(a.worker.updatedAt) ??
        parseTimestampMs(a.worker.createdAt) ??
        0;
      const bTime =
        parseTimestampMs(b.worker.updatedAt) ??
        parseTimestampMs(b.worker.createdAt) ??
        0;
      return bTime - aTime;
    });
  }

  return botSessions.map((session) => ({
    session,
    workers: buckets.get(session.conversationId) ?? [],
  }));
}

export function BotDetailsPanel({
  bot,
  onOpenWorkerTimeline,
  onJumpToChat,
}: BotDetailsPanelProps) {
  const { t, i18n } = useTranslation('bots');
  const { t: tPanels } = useTranslation('panels');
  const inCanvasHeader = useCanvasPanelHeaderSlot() !== null;
  const chatEnsure = useBotChatEnsureQuery(bot.id);
  const chatSessions = useBotChatSessionsQuery(bot.id);
  const botItems = useBotItemsQuery(bot.id);
  const newSessionMutation = useNewBotChatSessionMutation();
  const switchSessionMutation = useSwitchBotChatSessionMutation();

  const [liveAgentId, setLiveAgentId] = useState<string | null>(null);
  const [sessionError, setSessionError] = useState<string | null>(null);
  const [expandedSessionIds, setExpandedSessionIds] = useState<
    ReadonlySet<string>
  >(() => new Set());

  const sessionId =
    chatEnsure.data?.sessionId ?? chatEnsure.data?.conversationId ?? null;
  const conversation = useConversationTimeline(sessionId);
  const rawFacts = useConversationSessionFacts(sessionId);

  useEffect(() => {
    setLiveAgentId(null);
    setSessionError(null);
  }, [bot.id, sessionId]);

  useEffect(() => {
    setExpandedSessionIds(new Set());
  }, [bot.id]);

  useEffect(() => {
    if (!sessionId || typeof window === 'undefined') return;
    const onSwitched = (event: Event) => {
      const detail = (event as CustomEvent<SessionAgentSwitchedDetail>).detail;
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
      effectiveAgentId ? { ...rawFacts, agentId: effectiveAgentId } : rawFacts,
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

  const sessionGroups = useMemo(
    () =>
      groupBotSessionsWithWorkers(
        chatSessions.data ?? [],
        botItems.data ?? [],
        sessionId
      ),
    [botItems.data, chatSessions.data, sessionId]
  );

  const isSessionActionPending =
    newSessionMutation.isPending || switchSessionMutation.isPending;

  const toggleSessionExpanded = (conversationId: string) => {
    setExpandedSessionIds((prev) => {
      const next = new Set(prev);
      if (next.has(conversationId)) {
        next.delete(conversationId);
      } else {
        next.add(conversationId);
      }
      return next;
    });
  };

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

  const anySessionHasWorkers = sessionGroups.some(
    (group) => group.workers.length > 0
  );
  const readyModel = detailsModel.kind === 'ready' ? detailsModel : null;
  const hasUsage = readyModel
    ? hasReportedUsage(readyModel.usage) || readyModel.usage.byModel.length > 0
    : false;

  return (
    <div
      className={cn(
        'h-full overflow-y-auto px-4 pb-8',
        inCanvasHeader ? 'pt-4' : 'pt-16'
      )}
      data-testid="bot-details-panel"
    >
      <div className="mx-auto flex w-full max-w-2xl flex-col gap-4">
        <div
          className="flex flex-wrap items-center justify-between gap-2"
          data-testid="bot-details-header"
        >
          <h2 className="text-base font-semibold text-foreground">
            {t('capsule.details')}
          </h2>
        </div>

        <section
          className="settings-surface flex flex-col overflow-hidden rounded-lg"
          data-testid="bot-sessions-history-section"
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
                {sessionGroups.length}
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
              className="px-3.5 pt-2.5 text-xs text-[var(--status-danger-text)]"
            >
              {sessionError}
            </p>
          ) : null}

          {sessionGroups.length === 0 ? (
            <p className="px-3.5 py-4 text-xs text-muted-foreground">
              {t('capsule.detailsNoSession')}
            </p>
          ) : (
            <div className="divide-y divide-[var(--border-subtle)]">
              {sessionGroups.map(({ session, workers }) => {
                const isActive =
                  session.isActive || session.conversationId === sessionId;
                const hasWorkers = workers.length > 0;
                const isExpanded =
                  hasWorkers && expandedSessionIds.has(session.conversationId);
                const sessionAgentId =
                  (isActive ? liveAgentId?.trim() : null) ||
                  session.agentId?.trim() ||
                  (isActive ? effectiveAgentId?.trim() : null) ||
                  bot.defaultAgentId?.trim() ||
                  null;

                return (
                  <div
                    key={session.conversationId}
                    data-testid={`bot-session-group-${session.conversationId}`}
                  >
                    <div
                      className={cn(
                        'flex items-center transition-colors',
                        isActive
                          ? 'bg-[var(--surface-panel-subtle)] text-foreground'
                          : 'text-foreground hover:bg-[var(--surface-control-hover)]'
                      )}
                    >
                      {anySessionHasWorkers ? (
                        <div className="flex shrink-0 items-center pl-2">
                          {hasWorkers ? (
                            <button
                              type="button"
                              data-testid={`bot-session-toggle-${session.conversationId}`}
                              aria-expanded={isExpanded}
                              aria-label={
                                isExpanded
                                  ? t('capsule.detailsSessionWorkersCollapse', {
                                      count: workers.length,
                                    })
                                  : t('capsule.detailsSessionWorkersExpand', {
                                      count: workers.length,
                                    })
                              }
                              onClick={() =>
                                toggleSessionExpanded(session.conversationId)
                              }
                              className="flex h-6 w-6 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-[var(--surface-control)] hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                            >
                              {isExpanded ? (
                                <ChevronDown
                                  className="h-3.5 w-3.5"
                                  aria-hidden="true"
                                />
                              ) : (
                                <ChevronRight
                                  className="h-3.5 w-3.5"
                                  aria-hidden="true"
                                />
                              )}
                            </button>
                          ) : (
                            <span
                              className="h-6 w-6 shrink-0"
                              aria-hidden="true"
                            />
                          )}
                        </div>
                      ) : null}

                      <button
                        type="button"
                        data-testid={`bot-session-row-${session.conversationId}`}
                        disabled={isSessionActionPending}
                        onClick={() =>
                          void handleSwitchSession(session.conversationId)
                        }
                        className={cn(
                          'flex min-w-0 flex-1 items-center justify-between gap-2 py-2.5 text-left text-xs focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring',
                          anySessionHasWorkers ? 'pl-1.5 pr-3.5' : 'px-3.5'
                        )}
                      >
                        <div className="flex min-w-0 flex-1 items-center gap-2.5">
                          <span
                            data-testid={`bot-session-agent-icon-${session.conversationId}`}
                            data-agent-id={sessionAgentId ?? ''}
                            title={
                              sessionAgentId
                                ? getAgentName(sessionAgentId)
                                : undefined
                            }
                            className="flex shrink-0 items-center justify-center"
                          >
                            {sessionAgentId ? (
                              <AgentIcon
                                agent={sessionAgentId}
                                className="h-4 w-4 shrink-0"
                              />
                            ) : (
                              <Bot
                                className="h-4 w-4 shrink-0 text-muted-foreground"
                                aria-hidden="true"
                              />
                            )}
                          </span>
                          <div className="min-w-0 flex-1">
                            <div className="flex flex-wrap items-center gap-1.5">
                              <span className="truncate font-medium">
                                {session.name?.trim() ||
                                  t('capsule.detailsSessionFallbackName')}
                              </span>
                              {isActive ? (
                                <span className="rounded-full bg-[hsl(var(--primary)/0.14)] px-1.5 py-0.5 text-2xs font-medium text-[hsl(var(--primary))]">
                                  {t('capsule.detailsActiveSession')}
                                </span>
                              ) : null}
                              {hasWorkers ? (
                                <span className="rounded-full bg-[var(--surface-control)] px-1.5 py-0.5 text-2xs font-medium tabular-nums text-muted-foreground">
                                  {t('capsule.detailsSessionWorkersCount', {
                                    count: workers.length,
                                  })}
                                </span>
                              ) : null}
                            </div>
                            <p className="mt-0.5 truncate text-2xs tabular-nums text-muted-foreground">
                              {t('capsule.detailsSessionMessages', {
                                count: session.messageCount,
                              })}{' '}
                              ·{' '}
                              {formatLocaleDateTime(
                                session.updatedAt,
                                i18n.language
                              )}
                            </p>
                          </div>
                        </div>
                        <ArrowUpRight
                          className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
                          aria-hidden="true"
                        />
                      </button>
                    </div>

                    {isExpanded ? (
                      <div
                        data-testid={`bot-session-workers-${session.conversationId}`}
                        className="border-t border-[var(--border-subtle)] bg-[var(--surface-panel-subtle)]/55 py-1.5 pl-8 pr-3"
                      >
                        <ul className="flex flex-col gap-0.5 border-l border-[var(--border-subtle)] pl-2.5">
                          {workers.map(({ worker, item }) => {
                            const workerStatusMeta =
                              WORKER_STATUS_META[worker.status];
                            const workerTitle =
                              worker.roleLabel?.trim() ||
                              item.title.trim() ||
                              t('workers.defaultName', {
                                id: worker.id.slice(0, 8),
                              });
                            const secondaryTitle =
                              worker.roleLabel?.trim() &&
                              item.title.trim() &&
                              item.title.trim() !== worker.roleLabel.trim()
                                ? item.title.trim()
                                : null;
                            const workerMetaParts = [
                              secondaryTitle,
                              worker.gitBranch?.trim() || null,
                              formatLocaleDateTime(
                                worker.updatedAt,
                                i18n.language
                              ),
                            ].filter((part): part is string => Boolean(part));
                            const canOpen = Boolean(
                              worker.conversationId && onOpenWorkerTimeline
                            );

                            return (
                              <li key={worker.id}>
                                <button
                                  type="button"
                                  data-testid={`bot-session-worker-row-${worker.id}`}
                                  disabled={!canOpen}
                                  onClick={() => {
                                    if (worker.conversationId) {
                                      onOpenWorkerTimeline?.(
                                        worker.conversationId,
                                        worker.targetEnvironmentId,
                                        worker.targetProjectId
                                      );
                                    }
                                  }}
                                  className={cn(
                                    'flex w-full items-center justify-between gap-2 rounded-md px-2 py-1.5 text-left text-xs transition-colors',
                                    canOpen
                                      ? 'text-foreground hover:bg-[var(--surface-control-hover)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring'
                                      : 'cursor-default text-muted-foreground opacity-80'
                                  )}
                                >
                                  <div className="flex min-w-0 flex-1 items-start gap-2">
                                    <span
                                      className="mt-0.5 shrink-0"
                                      aria-hidden="true"
                                    >
                                      {worker.agentId ? (
                                        <AgentIcon
                                          agent={worker.agentId}
                                          className="h-3.5 w-3.5"
                                        />
                                      ) : (
                                        <Bot className="h-3.5 w-3.5 text-muted-foreground" />
                                      )}
                                    </span>
                                    <div className="min-w-0 flex-1">
                                      <div className="flex flex-wrap items-center gap-1.5">
                                        <span className="truncate font-medium text-foreground">
                                          {workerTitle}
                                        </span>
                                        <span
                                          className={cn(
                                            'inline-flex shrink-0 items-center gap-1 rounded-full px-1.5 py-0.5 text-2xs font-medium',
                                            workerStatusMeta.badgeClass
                                          )}
                                        >
                                          <span
                                            className={cn(
                                              'h-1.5 w-1.5 rounded-full',
                                              workerStatusMeta.dotClass
                                            )}
                                            aria-hidden="true"
                                          />
                                          {translateWorkerStatus(
                                            t,
                                            worker.status
                                          )}
                                        </span>
                                      </div>
                                      <p className="mt-0.5 truncate text-2xs tabular-nums text-muted-foreground">
                                        {workerMetaParts.join(' · ')}
                                      </p>
                                    </div>
                                  </div>
                                  {canOpen ? (
                                    <ArrowUpRight
                                      className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
                                      aria-hidden="true"
                                    />
                                  ) : null}
                                </button>
                              </li>
                            );
                          })}
                        </ul>
                      </div>
                    ) : null}
                  </div>
                );
              })}
            </div>
          )}
        </section>

        <section
          className="settings-surface flex flex-col overflow-hidden rounded-lg"
          data-testid="bot-token-stats-section"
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
              data-testid="bot-token-stats-scope"
              className="rounded-full border border-[var(--border-subtle)] bg-[var(--surface-panel-subtle)] px-2 py-0.5 text-2xs font-medium text-muted-foreground"
            >
              {sessionGroups.length > 1
                ? t('capsule.detailsTokenScopeActiveOfTotal', {
                    count: sessionGroups.length,
                    defaultValue: 'Current session · {{count}} bot sessions',
                  })
                : t('capsule.detailsTokenScopeActiveSession', {
                    defaultValue: 'Current session',
                  })}
            </span>
          </div>

          <div className="px-3.5 pb-3.5 pt-1">
            {!sessionId ? (
              <p className="text-xs text-muted-foreground">
                {tPanels('sessionDetails.usageEmpty')}
              </p>
            ) : detailsModel.kind === 'loading' ? (
              <div className="flex justify-center py-4">
                <Loader size={20} />
                <span className="sr-only">
                  {tPanels('sessionDetails.loading')}
                </span>
              </div>
            ) : detailsModel.kind === 'error' ? (
              <p className="text-xs text-[var(--status-danger-text)]">
                {detailsModel.message || tPanels('sessionDetails.loadFailed')}
              </p>
            ) : readyModel && hasUsage ? (
              <SessionUsageBody
                model={readyModel}
                usageMode="model"
                missing={tPanels('sessionDetails.missing')}
              />
            ) : (
              <p className="text-xs text-muted-foreground">
                {tPanels('sessionDetails.usageEmpty')}
              </p>
            )}
          </div>
        </section>
      </div>
    </div>
  );
}
