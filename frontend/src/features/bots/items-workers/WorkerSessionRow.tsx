import { useTranslation } from 'react-i18next';
import {
  ArrowUpRight,
  Bot,
  Clock,
  Eye,
  FolderGit2,
  GitBranch,
  Globe,
  Laptop,
  Square,
} from 'lucide-react';
import type {
  BotItemRecord,
  BotWorkerRunRecord,
  BotWorkerStatus,
  WorkspaceTopologySnapshot,
} from 'shared/types';

import { AgentIcon } from '@/components/agents/AgentIcon';
import type { WorkspaceSessionStatusTone } from '@/components/workspace-session-list/workspaceSessionListModel';
import {
  getBotAvatar,
  useBotAvatarVersion,
} from '@/features/bots/api/botAvatarStore';
import { MemberBotAvatar } from '@/features/collaboration/MemberBotAvatar';
import { sessionTitleIsCjk } from '@/lib/sessionTitle';
import { cn } from '@/lib/utils';

import {
  WORKER_STATUS_META,
  formatUsageLimitCountdown,
  isTerminalWorkerStatus,
} from './statusMeta';

export interface WorkerDispatcherInfo {
  botId: string;
  name: string;
}

export interface WorkerSessionRowProps {
  worker: BotWorkerRunRecord;
  item: BotItemRecord;
  topology?: WorkspaceTopologySnapshot | null;
  /** Optional dispatcher bot metadata (shown on Group Workers list). */
  dispatcher?: WorkerDispatcherInfo | null;
  selected?: boolean;
  nowMs?: number;
  isActionPending?: boolean;
  onOpen: (worker: BotWorkerRunRecord) => void;
  onInspect: (worker: BotWorkerRunRecord) => void;
  onCancel: (worker: BotWorkerRunRecord) => void;
  onHandOver: (worker: BotWorkerRunRecord) => void;
}

function workerStatusToSessionTone(
  status: BotWorkerStatus
): WorkspaceSessionStatusTone {
  switch (status) {
    case 'preparing':
    case 'running':
      return 'inprogress';
    case 'waiting_for_input':
    case 'usage_limit_paused':
      return 'inreview';
    case 'completed':
    case 'handed_over':
      return 'done';
    case 'failed':
    case 'cancelled':
    default:
      return 'todo';
  }
}

function resolveHostInfo(
  worker: BotWorkerRunRecord,
  topology?: WorkspaceTopologySnapshot | null
): { label: string | null; isLocal: boolean } {
  if (!worker.targetEnvironmentId) {
    return { label: null, isLocal: true };
  }
  const host = topology?.hosts.find(
    (entry) => entry.environmentId === worker.targetEnvironmentId
  );
  if (host) {
    return { label: host.label, isLocal: host.isLocal };
  }
  return { label: worker.targetEnvironmentId, isLocal: false };
}

function resolveProjectName(
  worker: BotWorkerRunRecord,
  topology?: WorkspaceTopologySnapshot | null
): string | null {
  if (!worker.targetProjectId) return null;
  const project = topology?.projects.find(
    (entry) => entry.projectId === worker.targetProjectId
  );
  return project?.name ?? worker.targetProjectId;
}

function resolveWorktreeLabel(worker: BotWorkerRunRecord): string | null {
  if (worker.gitBranch?.trim()) {
    return worker.gitBranch.trim();
  }
  if (worker.worktreePath?.trim()) {
    const normalized = worker.worktreePath
      .replaceAll('\\', '/')
      .replace(/\/+$/, '');
    const segments = normalized.split('/');
    return segments[segments.length - 1] || normalized;
  }
  return null;
}

export function WorkerSessionRow({
  worker,
  item,
  topology,
  dispatcher = null,
  selected = false,
  nowMs,
  isActionPending = false,
  onOpen,
  onInspect,
  onCancel,
  onHandOver,
}: WorkerSessionRowProps) {
  const { t } = useTranslation('bots');
  const avatarVersion = useBotAvatarVersion();
  const title =
    item.title.trim() ||
    worker.roleLabel?.trim() ||
    t('workers.defaultName', { id: worker.id.slice(0, 8) });

  const tone = workerStatusToSessionTone(worker.status);
  const statusMeta = WORKER_STATUS_META[worker.status];
  const statusLabel = t(statusMeta.labelKey as never);
  const terminal = isTerminalWorkerStatus(worker.status);
  const host = resolveHostInfo(worker, topology);
  const hostLabel = host.label ?? t('workers.hostLocal');
  const projectName = resolveProjectName(worker, topology);
  const worktreeLabel = resolveWorktreeLabel(worker);
  const countdown =
    worker.status === 'usage_limit_paused'
      ? formatUsageLimitCountdown(item.waitingUntil, t, nowMs)
      : null;

  const canHandOver =
    worker.status !== 'handed_over' &&
    worker.status !== 'cancelled' &&
    Boolean(worker.conversationId);

  const subtitleNote =
    worker.errorMessage ||
    (!terminal && worker.progressPhase ? worker.progressPhase : null) ||
    (worker.status === 'completed'
      ? worker.progressPhase || worker.resultSummary
      : null);

  return (
    <div role="listitem" className="max-w-full min-w-0">
      <div
        data-testid={`worker-session-row-${worker.id}`}
        className={cn(
          'workspace-session-row workspace-session-row--full has-actions',
          selected && 'is-selected'
        )}
      >
        <button
          type="button"
          onClick={() => onOpen(worker)}
          aria-label={`${title}, ${statusLabel}`}
          className="workspace-session-row-main cursor-pointer touch-auto"
        >
          <span className="workspace-session-icon" aria-hidden="true">
            {worker.agentId ? (
              <AgentIcon agent={worker.agentId} className="h-4 w-4" />
            ) : (
              <Bot className="h-4 w-4 text-muted-foreground" />
            )}
          </span>

          <span className="workspace-session-card-content">
            <span
              className={cn(
                'workspace-session-card-title',
                sessionTitleIsCjk(title) && 'is-cjk'
              )}
            >
              {title}
            </span>

            <span
              role="img"
              aria-label={statusLabel}
              title={statusLabel}
              data-testid={`worker-status-dot-${worker.id}`}
              className={cn(
                'workspace-session-card-status workspace-session-status',
                worker.status === 'failed'
                  ? 'bg-destructive'
                  : `workspace-session-status--${tone}`
              )}
            />

            <span className="workspace-session-card-workspace">
              <span
                className={cn(
                  'workspace-session-row-marker',
                  worker.status === 'failed'
                    ? 'bg-destructive'
                    : statusMeta.dotClass
                )}
                aria-hidden="true"
              />
              <span className="flex min-w-0 flex-1 items-center gap-1.5 overflow-hidden">
                {dispatcher ? (
                  <>
                    <span
                      data-testid={`worker-dispatcher-${worker.id}`}
                      className="inline-flex shrink-0 items-center gap-1 text-foreground/80"
                      title={t('workers.dispatcherTitle', {
                        name: dispatcher.name,
                      })}
                    >
                      <MemberBotAvatar
                        config={getBotAvatar(
                          dispatcher.botId,
                          dispatcher.name,
                          avatarVersion
                        )}
                        animated={false}
                        className="h-3.5 w-3.5 shrink-0"
                      />
                      <span className="max-w-[140px] truncate">
                        {t('workers.dispatchedBy', { name: dispatcher.name })}
                      </span>
                    </span>
                    <span className="opacity-50" aria-hidden="true">
                      ·
                    </span>
                  </>
                ) : null}

                <span
                  data-testid={`worker-host-${worker.id}`}
                  className="inline-flex shrink-0 items-center gap-1"
                  title={
                    host.isLocal
                      ? t('workers.hostLocalTitle')
                      : t('workers.hostRemoteTitle', { label: hostLabel })
                  }
                >
                  {host.isLocal ? (
                    <Laptop className="h-3 w-3 shrink-0" aria-hidden="true" />
                  ) : (
                    <Globe className="h-3 w-3 shrink-0" aria-hidden="true" />
                  )}
                  <span className="truncate">{hostLabel}</span>
                </span>

                {projectName ? (
                  <>
                    <span className="opacity-50" aria-hidden="true">
                      /
                    </span>
                    <span
                      data-testid={`worker-project-${worker.id}`}
                      className="inline-flex min-w-0 items-center gap-1 truncate"
                      title={projectName}
                    >
                      <FolderGit2
                        className="h-3 w-3 shrink-0"
                        aria-hidden="true"
                      />
                      <span className="truncate">{projectName}</span>
                    </span>
                  </>
                ) : null}

                {worktreeLabel ? (
                  <>
                    <span className="opacity-50" aria-hidden="true">
                      ·
                    </span>
                    <span
                      data-testid={`worker-worktree-${worker.id}`}
                      className="inline-flex min-w-0 items-center gap-1 truncate font-mono"
                      title={worker.worktreePath ?? worktreeLabel}
                    >
                      <GitBranch
                        className="h-3 w-3 shrink-0"
                        aria-hidden="true"
                      />
                      <span className="truncate">{worktreeLabel}</span>
                    </span>
                  </>
                ) : null}
              </span>
            </span>

            {(subtitleNote || countdown) && (
              <span className="col-span-full flex items-center gap-2 pl-6 text-2xs text-muted-foreground">
                {countdown ? (
                  <span
                    data-testid={`worker-countdown-${worker.id}`}
                    className="inline-flex shrink-0 items-center gap-1 font-medium text-[var(--status-warning-text)] tabular-nums"
                  >
                    <Clock className="h-3 w-3" aria-hidden="true" />
                    {countdown}
                  </span>
                ) : null}
                {subtitleNote ? (
                  <span
                    className={cn(
                      'min-w-0 flex-1 truncate',
                      worker.errorMessage && 'text-[var(--status-danger-text)]'
                    )}
                  >
                    {subtitleNote}
                  </span>
                ) : null}
              </span>
            )}
          </span>
        </button>

        <span className="workspace-session-row-actions">
          <button
            type="button"
            className="workspace-session-row-action"
            aria-label={t('workers.inspectTimeline')}
            title={t('workers.inspectTimeline')}
            onClick={(event) => {
              event.stopPropagation();
              onInspect(worker);
            }}
          >
            <Eye className="h-3.5 w-3.5" aria-hidden="true" />
          </button>

          {!terminal ? (
            <button
              type="button"
              className="workspace-session-row-action"
              aria-label={t('workers.cancel')}
              title={t('workers.cancel')}
              disabled={isActionPending}
              onClick={(event) => {
                event.stopPropagation();
                onCancel(worker);
              }}
            >
              <Square className="h-3.5 w-3.5" aria-hidden="true" />
            </button>
          ) : null}

          {canHandOver ? (
            <button
              type="button"
              className="workspace-session-row-action"
              aria-label={t('workers.handOver')}
              title={t('workers.handOver')}
              disabled={isActionPending}
              onClick={(event) => {
                event.stopPropagation();
                onHandOver(worker);
              }}
            >
              <ArrowUpRight className="h-3.5 w-3.5" aria-hidden="true" />
            </button>
          ) : null}
        </span>
      </div>
    </div>
  );
}
