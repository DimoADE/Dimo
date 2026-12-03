import { useEffect, useMemo, useState, type ReactNode } from 'react';
import { useQueries } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import { Check, Layers, X } from 'lucide-react';
import type {
  BotItemRecord,
  BotRecord,
  BotWorkerRunRecord,
  GroupMembershipV2Record,
} from 'shared/types';

import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { EmptyState } from '@/components/ui/empty-state';
import {
  botV2Keys,
  useBotTopologyQuery,
  useBotV2Api,
  useCancelWorkerMutation,
  useHandOverWorkerMutation,
  useUpdateBotItemMutation,
  type BotItemWithWorkers,
  type WorkerHandOverResult,
} from '@/features/bots/api';
import {
  getBotAvatar,
  useBotAvatarVersion,
} from '@/features/bots/api/botAvatarStore';
import { NeedsYouResolutionCard } from '@/features/bots/items-workers/NeedsYouResolutionCard';
import { WorkerInspectorDrawer } from '@/features/bots/items-workers/WorkerInspectorDrawer';
import { WorkerSessionRow } from '@/features/bots/items-workers/WorkerSessionRow';
import { MemberBotAvatar } from '@/features/collaboration/MemberBotAvatar';
import { cn } from '@/lib/utils';

import { useGroupSharedItems } from './useGlobalGroups';

export interface GroupSharedItemsPanelProps {
  groupId: string;
  memberships: GroupMembershipV2Record[];
  availableBots: BotRecord[];
  selectedItemId?: string | null;
  nowMs?: number;
  onSelectItem?: (item: BotItemRecord) => void;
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
}

interface GroupWorkerSessionEntry {
  worker: BotWorkerRunRecord;
  item: BotItemRecord;
}

function ItemOwnerBadge({
  itemId,
  botId,
  botName,
  avatarVersion,
}: {
  itemId: string;
  botId: string;
  botName: string;
  avatarVersion: number;
}) {
  const avatar = getBotAvatar(botId, botName, avatarVersion);
  return (
    <span
      data-testid={`group-item-owner-${itemId}`}
      className="inline-flex max-w-[160px] shrink-0 items-center gap-1 rounded-md bg-[var(--surface-control)] px-1.5 py-0.5 text-2xs text-foreground"
    >
      <MemberBotAvatar
        config={avatar}
        animated={false}
        className="h-3.5 w-3.5 shrink-0"
      />
      <span className="truncate">{botName}</span>
    </span>
  );
}

export function GroupSharedItemsPanel({
  groupId,
  memberships,
  availableBots,
  selectedItemId = null,
  nowMs,
  onSelectItem,
  onOpenConversation,
  renderConversationTimeline,
  onWorkerHandedOver,
}: GroupSharedItemsPanelProps) {
  const { t } = useTranslation('bots');
  const api = useBotV2Api();
  const avatarVersion = useBotAvatarVersion();

  const [selectedWorkerId, setSelectedWorkerId] = useState<string | null>(null);
  const [pendingWorkerId, setPendingWorkerId] = useState<string | null>(null);
  const [pendingItemId, setPendingItemId] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  useEffect(() => {
    setSelectedWorkerId(null);
    setActionError(null);
  }, [groupId]);

  const itemsQuery = useGroupSharedItems(groupId);
  const topologyQuery = useBotTopologyQuery();
  const cancelMutation = useCancelWorkerMutation();
  const handOverMutation = useHandOverWorkerMutation();
  const updateItemMutation = useUpdateBotItemMutation();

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

  const needsYouItems = useMemo(
    () =>
      entries
        .map((entry) => entry.item)
        .filter((item) => item.status === 'needs_you'),
    [entries]
  );

  const standaloneItems = useMemo(
    () =>
      entries
        .filter(
          (entry) =>
            entry.workers.length === 0 &&
            entry.item.status !== 'needs_you' &&
            entry.item.status !== 'dismissed'
        )
        .map((entry) => entry.item),
    [entries]
  );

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

  const handleUpdateStandaloneItem = async (
    item: BotItemRecord,
    nextStatus: 'done' | 'dismissed'
  ) => {
    setActionError(null);
    setPendingItemId(item.id);
    try {
      await updateItemMutation.mutateAsync({
        itemId: item.id,
        expectedVersion: item.version,
        title: null,
        summary: null,
        status: nextStatus,
        priority: null,
        needsYouReason: null,
        needsYouPayload: null,
        waitingUntil: null,
        waitingEventTopic: null,
      });
    } catch (error) {
      setActionError(
        error instanceof Error ? error.message : t('items.updateError')
      );
    } finally {
      setPendingItemId(null);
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

      {needsYouItems.length > 0 && (
        <div className="flex flex-col gap-2">
          {needsYouItems.map((item) => {
            const ownerName = botNameMap.get(item.botId) ?? item.botId;
            return (
              <div
                key={item.id}
                data-testid={`worker-needs-you-${item.id}`}
                className={cn(
                  'settings-surface flex flex-col gap-2 rounded-lg p-3',
                  selectedItemId === item.id &&
                    'ring-1 ring-[var(--accent-primary)]'
                )}
              >
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="min-w-0 flex-1 truncate text-xs font-semibold text-foreground">
                    {item.title}
                  </div>
                  <ItemOwnerBadge
                    itemId={item.id}
                    botId={item.botId}
                    botName={ownerName}
                    avatarVersion={avatarVersion}
                  />
                </div>
                <NeedsYouResolutionCard item={item} />
              </div>
            );
          })}
        </div>
      )}

      {standaloneItems.length > 0 && (
        <div
          role="list"
          aria-label={t('items.listAria')}
          className="flex flex-col gap-1.5"
        >
          {standaloneItems.map((item) => {
            const busy = pendingItemId === item.id;
            const ownerName = botNameMap.get(item.botId) ?? item.botId;
            return (
              <div
                key={item.id}
                role="listitem"
                data-testid={`group-shared-item-${item.id}`}
                className={cn(
                  'settings-surface flex items-center justify-between gap-2 rounded-lg px-3 py-2.5',
                  selectedItemId === item.id &&
                    'ring-1 ring-[var(--accent-primary)]'
                )}
              >
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-2">
                    {onSelectItem ? (
                      <button
                        type="button"
                        onClick={() => onSelectItem(item)}
                        className="truncate text-left text-xs font-medium text-foreground hover:underline"
                      >
                        {item.title}
                      </button>
                    ) : (
                      <span className="truncate text-xs font-medium text-foreground">
                        {item.title}
                      </span>
                    )}
                    <Badge variant="outline" className="text-2xs">
                      {t(`items.status.${item.status}`)}
                    </Badge>
                    <ItemOwnerBadge
                      itemId={item.id}
                      botId={item.botId}
                      botName={ownerName}
                      avatarVersion={avatarVersion}
                    />
                  </div>
                  {item.summary ? (
                    <p className="mt-0.5 line-clamp-2 text-xs text-muted-foreground">
                      {item.summary}
                    </p>
                  ) : null}
                </div>
                {item.status !== 'done' ? (
                  <div className="flex shrink-0 items-center gap-1">
                    <Button
                      type="button"
                      variant="ghost"
                      size="xs"
                      disabled={busy}
                      aria-label={t('items.status.done')}
                      onClick={() =>
                        void handleUpdateStandaloneItem(item, 'done')
                      }
                    >
                      <Check className="h-3.5 w-3.5" aria-hidden="true" />
                    </Button>
                    <Button
                      type="button"
                      variant="ghost"
                      size="xs"
                      disabled={busy}
                      aria-label={t('items.status.dismissed')}
                      onClick={() =>
                        void handleUpdateStandaloneItem(item, 'dismissed')
                      }
                    >
                      <X className="h-3.5 w-3.5" aria-hidden="true" />
                    </Button>
                  </div>
                ) : null}
              </div>
            );
          })}
        </div>
      )}

      {itemsQuery.isLoading ? (
        <div className="settings-surface rounded-lg p-6 text-center text-xs text-muted-foreground">
          {t('items.loading')}
        </div>
      ) : workerSessions.length === 0 ? (
        needsYouItems.length === 0 && standaloneItems.length === 0 ? (
          <div className="settings-surface rounded-lg p-6">
            <EmptyState
              size="compact"
              icon={<Layers />}
              title={t('workers.emptyTitle')}
              description={t('groups.workers.emptyHint')}
            />
          </div>
        ) : null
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
                onHandOver={(w) => void handleHandOverWorker(w)}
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
            onHandedOver={onWorkerHandedOver}
          />
        </div>
      )}
    </div>
  );
}
