import { useEffect, useMemo, useState, type ReactNode } from 'react';
import { useQueries } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import { Layers } from 'lucide-react';
import type {
  BotItemRecord,
  BotRecord,
  BotWorkerRunRecord,
  GroupMembershipV2Record,
} from 'shared/types';

import { EmptyState } from '@/components/ui/empty-state';
import {
  botV2Keys,
  useBotTopologyQuery,
  useBotV2Api,
  useCancelWorkerMutation,
  type BotItemWithWorkers,
  type WorkerHandOverResult,
  type WorkerTransferResult,
} from '@/features/bots/api';
import { BotHandoffDialog } from '@/features/bots/items-workers/BotHandoffDialog';
import { WorkerInspectorDrawer } from '@/features/bots/items-workers/WorkerInspectorDrawer';
import { WorkerSessionRow } from '@/features/bots/items-workers/WorkerSessionRow';

import { useGroupSharedItems } from './useGlobalGroups';

export interface GroupSharedItemsPanelProps {
  groupId: string;
  memberships: GroupMembershipV2Record[];
  availableBots: BotRecord[];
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

interface GroupWorkerSessionEntry {
  worker: BotWorkerRunRecord;
  item: BotItemRecord;
}

export function GroupSharedItemsPanel({
  groupId,
  memberships,
  availableBots,
  selectedItemId = null,
  nowMs,
  onOpenConversation,
  renderConversationTimeline,
  onWorkerTransferred,
}: GroupSharedItemsPanelProps) {
  const { t } = useTranslation('bots');
  const api = useBotV2Api();

  const [selectedWorkerId, setSelectedWorkerId] = useState<string | null>(null);
  const [transferTarget, setTransferTarget] =
    useState<GroupWorkerSessionEntry | null>(null);
  const [pendingWorkerId, setPendingWorkerId] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  useEffect(() => {
    setSelectedWorkerId(null);
    setTransferTarget(null);
    setActionError(null);
  }, [groupId]);

  const itemsQuery = useGroupSharedItems(groupId);
  const topologyQuery = useBotTopologyQuery();
  const cancelMutation = useCancelWorkerMutation();

  const sharedItems = useMemo(
    () => (Array.isArray(itemsQuery.data) ? itemsQuery.data : []),
    [itemsQuery.data]
  );

  const botNameMap = useMemo(() => {
    const map = new Map<string, string>();
    for (const bot of availableBots) {
      map.set(bot.id, bot.name);
    }
    for (const member of memberships) {
      if (!map.has(member.botId)) {
        map.set(member.botId, member.botId);
      }
    }
    return map;
  }, [availableBots, memberships]);

  const itemBotIds = useMemo(() => {
    const ids = new Set<string>();
    for (const item of sharedItems) {
      if (item.botId) {
        ids.add(item.botId);
      }
    }
    return Array.from(ids).sort();
  }, [sharedItems]);

  const workerQueries = useQueries({
    queries: itemBotIds.map((botId) => ({
      queryKey: botV2Keys.itemsForGroup(botId, groupId),
      queryFn: async () => {
        try {
          return await api.listBotItems({ botId, groupId });
        } catch {
          return [] as BotItemWithWorkers[];
        }
      },
      enabled: Boolean(groupId && botId),
      staleTime: 30_000,
    })),
  });

  const entries = useMemo<BotItemWithWorkers[]>(() => {
    const enrichedByItemId = new Map<string, BotItemWithWorkers>();
    for (const query of workerQueries) {
      for (const entry of query.data ?? []) {
        enrichedByItemId.set(entry.item.id, entry);
      }
    }
    return sharedItems.map((item) => {
      const enriched = enrichedByItemId.get(item.id);
      if (enriched) {
        return enriched;
      }
      return { item, workers: [] };
    });
  }, [sharedItems, workerQueries]);

  const workerSessions = useMemo<GroupWorkerSessionEntry[]>(() => {
    const list: GroupWorkerSessionEntry[] = [];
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
      data-testid="group-shared-items-panel"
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
            description={t('groups.workers.emptyHint')}
          />
        </div>
      ) : (
        <div
          role="list"
          aria-label={t('workers.listAria')}
          className="flex flex-col gap-1.5"
        >
          {workerSessions.map(({ worker, item }) => {
            const dispatcherBotId = worker.botId || item.botId;
            const dispatcherName =
              botNameMap.get(dispatcherBotId) ?? dispatcherBotId;
            return (
              <WorkerSessionRow
                key={worker.id}
                worker={worker}
                item={item}
                topology={topologyQuery.data}
                dispatcher={{ botId: dispatcherBotId, name: dispatcherName }}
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
            );
          })}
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
          bots={availableBots}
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
