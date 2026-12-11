import { useEffect, useMemo, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { Layers } from 'lucide-react';
import type { BotItemRecord, BotWorkerRunRecord } from 'shared/types';
import { EmptyState } from '@/components/ui/empty-state';
import {
  useBotItemsQuery,
  useBotTopologyQuery,
  useCancelWorkerMutation,
  type WorkerHandOverResult,
  type WorkerTransferResult,
} from '../api';
import { BotHandoffDialog } from './BotHandoffDialog';
import { WorkerInspectorDrawer } from './WorkerInspectorDrawer';
import { WorkerSessionRow } from './WorkerSessionRow';

export type BotItemsStatusFilter =
  | 'all'
  | 'needs_you'
  | 'working'
  | 'waiting'
  | 'open'
  | 'done';

export interface BotItemsWorkersTabProps {
  botId: string;
  initialFilter?: BotItemsStatusFilter;
  selectedItemId?: string | null;
  nowMs?: number;
  onOpenConversation?: (
    conversationId: string,
    targetEnvironmentId: string | null,
    targetProjectId?: string | null
  ) => void;
  renderConversationTimeline?: (
    conversationId: string,
    targetEnvironmentId: string | null
  ) => ReactNode;
  onWorkerHandedOver?: (result: WorkerHandOverResult) => void;
  onWorkerTransferred?: (result: WorkerTransferResult) => void;
}

interface WorkerSessionEntry {
  worker: BotWorkerRunRecord;
  item: BotItemRecord;
}

export function BotItemsWorkersTab({
  botId,
  initialFilter = 'all',
  selectedItemId = null,
  nowMs,
  onOpenConversation,
  renderConversationTimeline,
  onWorkerTransferred,
}: BotItemsWorkersTabProps) {
  const { t } = useTranslation('bots');
  const [selectedWorkerId, setSelectedWorkerId] = useState<string | null>(null);
  const [transferTarget, setTransferTarget] = useState<WorkerSessionEntry | null>(
    null
  );
  const [pendingWorkerId, setPendingWorkerId] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  useEffect(() => {
    setSelectedWorkerId(null);
    setTransferTarget(null);
    setActionError(null);
  }, [botId]);

  const itemsQuery = useBotItemsQuery(botId);
  const topologyQuery = useBotTopologyQuery();
  const cancelMutation = useCancelWorkerMutation();

  const entries = useMemo(() => {
    const raw = itemsQuery.data ?? [];
    if (initialFilter === 'all') return raw;
    return raw.filter((entry) => entry.item.status === initialFilter);
  }, [initialFilter, itemsQuery.data]);

  const workerSessions = useMemo<WorkerSessionEntry[]>(() => {
    const list: WorkerSessionEntry[] = [];
    for (const { item, workers } of entries) {
      for (const worker of workers) {
        list.push({ worker, item });
      }
    }
    return list.sort((a, b) =>
      b.worker.updatedAt.localeCompare(a.worker.updatedAt)
    );
  }, [entries]);

  const selectedWorker = useMemo<BotWorkerRunRecord | null>(() => {
    if (!selectedWorkerId) return null;
    return (
      workerSessions.find((entry) => entry.worker.id === selectedWorkerId)
        ?.worker ?? null
    );
  }, [selectedWorkerId, workerSessions]);

  const handleOpenWorker = (worker: BotWorkerRunRecord) => {
    if (worker.conversationId && onOpenConversation) {
      onOpenConversation(
        worker.conversationId,
        worker.targetEnvironmentId,
        worker.targetProjectId
      );
      return;
    }
    setSelectedWorkerId(worker.id);
  };

  const handleInspectWorker = (worker: BotWorkerRunRecord) => {
    setSelectedWorkerId(worker.id);
  };

  const handleCancelWorker = async (worker: BotWorkerRunRecord) => {
    setActionError(null);
    setPendingWorkerId(worker.id);
    try {
      await cancelMutation.mutateAsync({ workerRunId: worker.id });
    } catch (error) {
      setActionError(
        error instanceof Error
          ? error.message
          : t('workers.inspector.cancelError')
      );
    } finally {
      setPendingWorkerId(null);
    }
  };

  return (
    <div
      className="relative flex min-h-full flex-1 flex-col gap-3"
      data-testid="bot-workers-list"
    >
      {actionError && (
        <div
          role="alert"
          className="rounded-md bg-[hsl(var(--destructive)/0.1)] px-3 py-2 text-xs text-[var(--status-danger-text)]"
        >
          {actionError}
        </div>
      )}

      {itemsQuery.isLoading ? (
        <div className="settings-surface rounded-lg p-6 text-center text-xs text-muted-foreground">
          {t('items.loading')}
        </div>
      ) : workerSessions.length === 0 ? (
        <div className="settings-surface rounded-lg p-6">
          <EmptyState
            size="compact"
            icon={<Layers />}
            title={t('workers.emptyTitle')}
            description={t('workers.emptyHint')}
          />
        </div>
      ) : (
        <div
          role="list"
          aria-label={t('workers.listAria')}
          className="flex flex-col gap-1.5"
        >
          {workerSessions.map(({ worker, item }) => (
            <WorkerSessionRow
              key={worker.id}
              worker={worker}
              item={item}
              topology={topologyQuery.data}
              selected={
                selectedWorkerId === worker.id ||
                (selectedItemId != null && item.id === selectedItemId)
              }
              nowMs={nowMs}
              isActionPending={pendingWorkerId === worker.id}
              onOpen={handleOpenWorker}
              onInspect={handleInspectWorker}
              onCancel={(w) => void handleCancelWorker(w)}
              onTransfer={() => setTransferTarget({ worker, item })}
            />
          ))}
        </div>
      )}

      {selectedWorker && (
        <div className="absolute inset-y-0 right-0 z-30 w-[min(420px,100%)] shadow-xl">
          <WorkerInspectorDrawer
            worker={selectedWorker}
            onClose={() => setSelectedWorkerId(null)}
            onOpenConversation={(convId, envId) =>
              onOpenConversation?.(
                convId,
                envId,
                selectedWorker.targetProjectId
              )
            }
            renderConversationTimeline={renderConversationTimeline}
            onTransferred={(result) => {
              setSelectedWorkerId(null);
              onWorkerTransferred?.(result);
            }}
          />
        </div>
      )}

      {transferTarget ? (
        <BotHandoffDialog
          open={Boolean(transferTarget)}
          onOpenChange={(open) => {
            if (!open) setTransferTarget(null);
          }}
          mode="bot-to-bot"
          title={
            transferTarget.item.title.trim() ||
            transferTarget.worker.roleLabel ||
            t('workers.defaultName', {
              id: transferTarget.worker.id.slice(0, 8),
            })
          }
          subtitle={
            transferTarget.worker.gitBranch ??
            transferTarget.worker.worktreePath
          }
          workerRunId={transferTarget.worker.id}
          excludeBotId={transferTarget.worker.botId}
          onSuccess={(result) => {
            setSelectedWorkerId((current) =>
              current === transferTarget.worker.id ? null : current
            );
            onWorkerTransferred?.(result as WorkerTransferResult);
          }}
        />
      ) : null}
    </div>
  );
}
