import { useEffect, useMemo, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { Layers } from 'lucide-react';
import type { BotItemRecord, BotWorkerRunRecord } from 'shared/types';
import { EmptyState } from '@/components/ui/empty-state';
import {
  useBotItemsQuery,
  useBotTopologyQuery,
  useCancelWorkerMutation,
  useHandOverWorkerMutation,
  type WorkerHandOverResult,
} from '../api';
import { NeedsYouResolutionCard } from './NeedsYouResolutionCard';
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
  botName?: string;
  initialFilter?: BotItemsStatusFilter;
  nowMs?: number;
  onOpenConversation?: (
    conversationId: string,
    targetEnvironmentId: string | null
  ) => void;
  renderConversationTimeline?: (
    conversationId: string,
    targetEnvironmentId: string | null
  ) => ReactNode;
  onWorkerHandedOver?: (result: WorkerHandOverResult) => void;
}

interface WorkerSessionEntry {
  worker: BotWorkerRunRecord;
  item: BotItemRecord;
}

export function BotItemsWorkersTab({
  botId,
  nowMs,
  onOpenConversation,
  renderConversationTimeline,
  onWorkerHandedOver,
}: BotItemsWorkersTabProps) {
  const { t } = useTranslation('bots');
  const [selectedWorkerId, setSelectedWorkerId] = useState<string | null>(null);
  const [pendingWorkerId, setPendingWorkerId] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  useEffect(() => {
    setSelectedWorkerId(null);
    setActionError(null);
  }, [botId]);

  const itemsQuery = useBotItemsQuery(botId);
  const topologyQuery = useBotTopologyQuery();
  const cancelMutation = useCancelWorkerMutation();
  const handOverMutation = useHandOverWorkerMutation();

  const entries = useMemo(() => itemsQuery.data ?? [], [itemsQuery.data]);

  const needsYouItems = useMemo(
    () =>
      entries
        .map((entry) => entry.item)
        .filter((item) => item.status === 'needs_you'),
    [entries]
  );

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
      onOpenConversation(worker.conversationId, worker.targetEnvironmentId);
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

  const handleHandOverWorker = async (worker: BotWorkerRunRecord) => {
    setActionError(null);
    setPendingWorkerId(worker.id);
    try {
      const result = await handOverMutation.mutateAsync(worker.id);
      onWorkerHandedOver?.(result);
    } catch (error) {
      setActionError(
        error instanceof Error
          ? error.message
          : t('workers.inspector.handOverError')
      );
    } finally {
      setPendingWorkerId(null);
    }
  };

  return (
    <div
      className="relative flex flex-col gap-3"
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

      {needsYouItems.length > 0 && (
        <div className="flex flex-col gap-2">
          {needsYouItems.map((item) => (
            <div
              key={item.id}
              data-testid={`worker-needs-you-${item.id}`}
              className="settings-surface flex flex-col gap-2 rounded-lg p-3"
            >
              <div className="text-xs font-semibold text-foreground">
                {item.title}
              </div>
              <NeedsYouResolutionCard item={item} />
            </div>
          ))}
        </div>
      )}

      {itemsQuery.isLoading ? (
        <div className="settings-surface rounded-lg p-6 text-center text-xs text-muted-foreground">
          {t('items.loading')}
        </div>
      ) : workerSessions.length === 0 ? (
        needsYouItems.length === 0 ? (
          <div className="settings-surface rounded-lg p-6">
            <EmptyState
              size="compact"
              icon={<Layers />}
              title={t('workers.emptyTitle')}
              description={t('workers.emptyHint')}
            />
          </div>
        ) : null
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
              selected={selectedWorkerId === worker.id}
              nowMs={nowMs}
              isActionPending={pendingWorkerId === worker.id}
              onOpen={handleOpenWorker}
              onInspect={handleInspectWorker}
              onCancel={(w) => void handleCancelWorker(w)}
              onHandOver={(w) => void handleHandOverWorker(w)}
            />
          ))}
        </div>
      )}

      {selectedWorker && (
        <div className="fixed inset-y-0 right-0 z-30 w-[420px] max-w-[90vw] shadow-xl">
          <WorkerInspectorDrawer
            worker={selectedWorker}
            onClose={() => setSelectedWorkerId(null)}
            onOpenConversation={onOpenConversation}
            renderConversationTimeline={renderConversationTimeline}
            onHandedOver={onWorkerHandedOver}
          />
        </div>
      )}
    </div>
  );
}
