import { useTranslation } from 'react-i18next';
import {
  ArrowUpRight,
  Clock,
  Cpu,
  Eye,
  FolderGit2,
  GitBranch,
  Globe,
  Laptop,
  Send,
  Square,
} from 'lucide-react';
import type {
  BotWorkerRunRecord,
  WorkspaceTopologySnapshot,
} from 'shared/types';
import { Button } from '@/components/ui/button';
import { cn } from '@/lib/utils';

import {
  WORKER_STATUS_META,
  formatUsageLimitCountdown,
  isTerminalWorkerStatus,
} from './statusMeta';

export interface WorkerSwimlaneRowProps {
  worker: BotWorkerRunRecord;
  topology?: WorkspaceTopologySnapshot | null;
  selected?: boolean;
  waitingUntil?: string | null;
  nowMs?: number;
  isActionPending?: boolean;
  onInspect: (worker: BotWorkerRunRecord) => void;
  onSteer: (worker: BotWorkerRunRecord) => void;
  onCancel: (worker: BotWorkerRunRecord) => void;
  onHandOver: (worker: BotWorkerRunRecord) => void;
}

function resolveHostBadge(
  worker: BotWorkerRunRecord,
  topology?: WorkspaceTopologySnapshot | null
): { label: string; isLocal: boolean } {
  if (!worker.targetEnvironmentId) {
    return { label: '', isLocal: true };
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

export function WorkerSwimlaneRow({
  worker,
  topology,
  selected = false,
  waitingUntil,
  nowMs,
  isActionPending = false,
  onInspect,
  onSteer,
  onCancel,
  onHandOver,
}: WorkerSwimlaneRowProps) {
  const { t } = useTranslation('bots');
  const statusMeta = WORKER_STATUS_META[worker.status];
  const terminal = isTerminalWorkerStatus(worker.status);
  const host = resolveHostBadge(worker, topology);
  const projectName = resolveProjectName(worker, topology);
  const countdown =
    worker.status === 'usage_limit_paused'
      ? formatUsageLimitCountdown(waitingUntil, t, nowMs)
      : null;

  const canHandOver =
    worker.status !== 'handed_over' &&
    worker.status !== 'cancelled' &&
    Boolean(worker.conversationId);

  return (
    <div
      data-testid={`worker-swimlane-${worker.id}`}
      className={cn(
        'rounded-md border px-3 py-2.5 transition-colors duration-[120ms]',
        selected
          ? 'border-[var(--border-strong)] bg-[var(--surface-active)]'
          : 'border-[var(--border-subtle)] bg-[var(--surface-content)] hover:bg-[var(--surface-control)]'
      )}
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <span
            className={cn(
              'inline-flex items-center gap-1.5 rounded-full px-2 py-0.5 text-xs font-medium',
              statusMeta.badgeClass
            )}
          >
            <span
              className={cn('h-1.5 w-1.5 rounded-full', statusMeta.dotClass)}
              aria-hidden="true"
            />
            {t(statusMeta.labelKey as never)}
          </span>

          <span className="truncate text-sm font-medium text-foreground">
            {worker.roleLabel ??
              t('workers.defaultName', { id: worker.id.slice(0, 8) })}
          </span>

          <span
            className="inline-flex items-center gap-1 text-xs text-muted-foreground"
            title={
              host.isLocal
                ? t('workers.hostLocalTitle')
                : t('workers.hostRemoteTitle', { label: host.label })
            }
          >
            {host.isLocal ? (
              <Laptop className="h-3 w-3" aria-hidden="true" />
            ) : (
              <Globe className="h-3 w-3" aria-hidden="true" />
            )}
            {host.isLocal
              ? t('workers.hostLocal')
              : t('workers.hostRemote', { label: host.label })}
          </span>

          {projectName && (
            <span className="inline-flex items-center gap-1 text-xs text-muted-foreground">
              <FolderGit2 className="h-3 w-3" aria-hidden="true" />
              <span className="truncate max-w-[160px]">{projectName}</span>
            </span>
          )}

          {worker.gitBranch && (
            <span className="inline-flex items-center gap-1 font-mono text-xs text-muted-foreground">
              <GitBranch className="h-3 w-3" aria-hidden="true" />
              {worker.gitBranch}
            </span>
          )}

          <span className="inline-flex items-center gap-1 text-xs text-muted-foreground">
            <Cpu className="h-3 w-3" aria-hidden="true" />
            <span>{worker.agentId}</span>
            {worker.modelId && (
              <span className="font-mono text-foreground">{worker.modelId}</span>
            )}
          </span>
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
          <Button
            type="button"
            variant="secondary"
            size="xs"
            onClick={() => onInspect(worker)}
          >
            <Eye className="h-3 w-3" aria-hidden="true" />
            {t('workers.inspectTimeline')}
          </Button>
          <Button
            type="button"
            variant="secondary"
            size="xs"
            disabled={terminal || isActionPending}
            onClick={() => onSteer(worker)}
          >
            <Send className="h-3 w-3" aria-hidden="true" />
            {t('workers.steer')}
          </Button>
          <Button
            type="button"
            variant="destructive"
            size="xs"
            disabled={terminal || isActionPending}
            onClick={() => onCancel(worker)}
          >
            <Square className="h-3 w-3" aria-hidden="true" />
            {t('workers.cancel')}
          </Button>
          <Button
            type="button"
            variant="secondary"
            size="xs"
            disabled={!canHandOver || isActionPending}
            onClick={() => onHandOver(worker)}
          >
            <ArrowUpRight className="h-3 w-3" aria-hidden="true" />
            {t('workers.handOver')}
          </Button>
        </div>
      </div>

      {(worker.progressPhase ||
        countdown ||
        worker.errorMessage ||
        worker.resultSummary) && (
        <div className="mt-2 flex flex-wrap items-center gap-2 text-xs">
          {worker.progressPhase && (
            <span className="text-muted-foreground">{worker.progressPhase}</span>
          )}
          {countdown && (
            <span
              data-testid={`worker-countdown-${worker.id}`}
              className="inline-flex items-center gap-1 rounded-full bg-[hsl(var(--warning)/0.14)] px-2 py-0.5 font-medium text-[var(--status-warning-text)]"
            >
              <Clock className="h-3 w-3" aria-hidden="true" />
              {countdown}
            </span>
          )}
          {worker.errorMessage && (
            <span className="text-[var(--status-danger-text)]">
              {worker.errorMessage}
            </span>
          )}
          {!worker.errorMessage &&
            worker.status === 'completed' &&
            worker.resultSummary && (
              <span className="text-muted-foreground">
                {worker.resultSummary}
              </span>
            )}
        </div>
      )}
    </div>
  );
}
