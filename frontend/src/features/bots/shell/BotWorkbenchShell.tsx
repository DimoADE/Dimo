import { useCallback, useEffect, useMemo, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import type { BotConnectorOffer, BotRecord, BotStatus } from 'shared/types';
import { cn } from '@/lib/utils';
import {
  computeBotBadgeCounts,
  useBotHostEvents,
  useBotItemsQuery,
  useUpdateBotMutation,
  type BotWorkbenchTabId,
  type WorkerHandOverResult,
} from '../api';
import { BotAutomationsTab } from '../automations';
import { BotChatTab, type BotChatMessage } from '../chat';
import { BotConnectorsTab } from '../connectors';
import { BotHomeFilesTab } from '../home-files';
import { BotItemsWorkersTab } from '../items-workers';
import { BotMemoryTab } from '../memory';
import { DeleteBotDialog, EditBotDialog } from './BotLifecycleDialogs';
import { BotWorkbenchHeader } from './BotWorkbenchHeader';

export interface BotWorkbenchTabSlotProps {
  bot: BotRecord;
}

export interface BotWorkbenchShellProps {
  bot: BotRecord;
  activeTab?: BotWorkbenchTabId;
  defaultTab?: BotWorkbenchTabId;
  onTabChange?: (tab: BotWorkbenchTabId) => void;
  chatMessages?: BotChatMessage[];
  pendingOffers?: BotConnectorOffer[];
  onSendChatMessage?: (text: string) => void | Promise<void>;
  onOpenWorkerTimeline?: (
    conversationId: string,
    targetEnvironmentId: string | null
  ) => void;
  onWorkerHandedOver?: (result: WorkerHandOverResult) => void;
  onImportedBot?: (bot: BotRecord) => void;
  onBotDeleted?: (botId: string) => void;
  /** Disable internal host-event subscription when parent workbench already subscribes. */
  subscribeHostEvents?: boolean;
  renderCoordinatorTimeline?: (bot: BotRecord) => ReactNode;
  renderConversationTimeline?: (
    conversationId: string,
    targetEnvironmentId: string | null
  ) => ReactNode;
  renderChatTab?: (props: BotWorkbenchTabSlotProps) => ReactNode;
  renderItemsTab?: (props: BotWorkbenchTabSlotProps) => ReactNode;
  renderFilesTab?: (props: BotWorkbenchTabSlotProps) => ReactNode;
  renderMemoryTab?: (props: BotWorkbenchTabSlotProps) => ReactNode;
  renderConnectorsTab?: (props: BotWorkbenchTabSlotProps) => ReactNode;
  renderAutomationsTab?: (props: BotWorkbenchTabSlotProps) => ReactNode;
  className?: string;
}

export function BotWorkbenchShell({
  bot,
  activeTab,
  defaultTab = 'chat',
  onTabChange,
  chatMessages,
  pendingOffers = [],
  onSendChatMessage,
  onOpenWorkerTimeline,
  onWorkerHandedOver,
  onImportedBot,
  onBotDeleted,
  subscribeHostEvents = true,
  renderCoordinatorTimeline,
  renderConversationTimeline,
  renderChatTab,
  renderItemsTab,
  renderFilesTab,
  renderMemoryTab,
  renderConnectorsTab,
  renderAutomationsTab,
  className,
}: BotWorkbenchShellProps) {
  const { t } = useTranslation('bots');
  const [internalTab, setInternalTab] = useState<BotWorkbenchTabId>(defaultTab);
  const [liveOffers, setLiveOffers] = useState<BotConnectorOffer[]>([]);
  const [selectedHomeFilePath, setSelectedHomeFilePath] = useState<
    string | null
  >(null);
  const [editOpen, setEditOpen] = useState(false);
  const [deleteOpen, setDeleteOpen] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);

  const updateBotMutation = useUpdateBotMutation();

  useEffect(() => {
    setSelectedHomeFilePath(null);
    setActionError(null);
  }, [bot.id]);

  useEffect(() => {
    if (activeTab === undefined) {
      setInternalTab(defaultTab);
    }
  }, [activeTab, defaultTab]);

  const currentTab = activeTab ?? internalTab;

  const itemsQuery = useBotItemsQuery(bot.id);
  const badgeCounts = useMemo(
    () => computeBotBadgeCounts(itemsQuery.data ?? []),
    [itemsQuery.data]
  );

  const handleConnectorOffer = useCallback((offer: BotConnectorOffer) => {
    setLiveOffers((prev) =>
      prev.some((existing) => existing.offerId === offer.offerId)
        ? prev
        : [...prev, offer]
    );
  }, []);

  useBotHostEvents({
    enabled: subscribeHostEvents,
    botId: bot.id,
    onConnectorOffer: handleConnectorOffer,
  });

  const mergedOffers = useMemo(() => {
    const map = new Map<string, BotConnectorOffer>();
    for (const offer of pendingOffers) {
      map.set(offer.offerId, offer);
    }
    for (const offer of liveOffers) {
      if (offer.botId === bot.id) {
        map.set(offer.offerId, offer);
      }
    }
    return Array.from(map.values());
  }, [bot.id, liveOffers, pendingOffers]);

  const selectTab = useCallback(
    (tab: BotWorkbenchTabId) => {
      if (activeTab === undefined) {
        setInternalTab(tab);
      }
      onTabChange?.(tab);
    },
    [activeTab, onTabChange]
  );

  const handleOpenHomeFile = useCallback(
    (relativePath: string) => {
      setSelectedHomeFilePath(relativePath);
      selectTab('files');
    },
    [selectTab]
  );

  const handleStatusChange = async (nextStatus: BotStatus) => {
    setActionError(null);
    try {
      await updateBotMutation.mutateAsync({
        botId: bot.id,
        request: {
          name: null,
          defaultAgentId: null,
          defaultModel: null,
          status: nextStatus,
        },
      });
    } catch (error) {
      setActionError(
        error instanceof Error ? error.message : t('shell.updateError')
      );
    }
  };

  return (
    <section
      data-testid="bot-workbench-shell"
      aria-label={t('shell.workbenchAriaLabel', { name: bot.name })}
      className={cn(
        'flex h-full min-h-0 flex-1 flex-col overflow-hidden rounded-lg border border-[var(--border-subtle)] bg-[var(--surface-content)]',
        className
      )}
    >
      <BotWorkbenchHeader
        bot={bot}
        currentTab={currentTab}
        badgeCounts={badgeCounts}
        isUpdating={updateBotMutation.isPending}
        onSelectTab={selectTab}
        onOpenEdit={() => setEditOpen(true)}
        onOpenDelete={() => setDeleteOpen(true)}
        onStatusChange={(nextStatus) => void handleStatusChange(nextStatus)}
      />

      {actionError && (
        <div
          role="alert"
          className="bg-[hsl(var(--destructive)/0.1)] px-4 py-1.5 text-xs text-[var(--status-danger-text)]"
        >
          {actionError}
        </div>
      )}

      <div className="min-h-0 flex-1 overflow-hidden">
        {currentTab === 'chat' &&
          (renderChatTab ? (
            renderChatTab({ bot })
          ) : (
            <BotChatTab
              bot={bot}
              messages={chatMessages}
              pendingOffers={mergedOffers}
              onOpenWorkerTimeline={onOpenWorkerTimeline}
              onSelectItem={() => selectTab('items')}
              onSendMessage={onSendChatMessage}
              renderCoordinatorTimeline={renderCoordinatorTimeline}
            />
          ))}

        {currentTab === 'items' &&
          (renderItemsTab ? (
            renderItemsTab({ bot })
          ) : (
            <BotItemsWorkersTab
              botId={bot.id}
              botName={bot.name}
              onOpenConversation={onOpenWorkerTimeline}
              renderConversationTimeline={renderConversationTimeline}
              onWorkerHandedOver={onWorkerHandedOver}
            />
          ))}

        {currentTab === 'files' &&
          (renderFilesTab ? (
            renderFilesTab({ bot })
          ) : (
            <div className="h-full overflow-y-auto p-4">
              <BotHomeFilesTab
                botId={bot.id}
                botSlug={bot.slug}
                homePath={bot.homePath}
                selectedPath={selectedHomeFilePath ?? undefined}
                onSelectPath={setSelectedHomeFilePath}
                onImportedBot={onImportedBot}
              />
            </div>
          ))}

        {currentTab === 'memory' &&
          (renderMemoryTab ? (
            renderMemoryTab({ bot })
          ) : (
            <div className="h-full overflow-y-auto p-4">
              <BotMemoryTab
                botId={bot.id}
                onOpenHomeFile={handleOpenHomeFile}
              />
            </div>
          ))}

        {currentTab === 'connectors' &&
          (renderConnectorsTab ? (
            renderConnectorsTab({ bot })
          ) : (
            <div className="h-full overflow-y-auto p-4">
              <BotConnectorsTab botId={bot.id} botName={bot.name} />
            </div>
          ))}

        {currentTab === 'automations' &&
          (renderAutomationsTab ? (
            renderAutomationsTab({ bot })
          ) : (
            <div className="h-full overflow-y-auto p-4">
              <BotAutomationsTab botId={bot.id} botName={bot.name} />
            </div>
          ))}
      </div>

      <EditBotDialog bot={bot} open={editOpen} onOpenChange={setEditOpen} />
      <DeleteBotDialog
        bot={bot}
        open={deleteOpen}
        onOpenChange={setDeleteOpen}
        onDeleted={onBotDeleted}
      />
    </section>
  );
}
