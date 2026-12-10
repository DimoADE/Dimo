import { useCallback, useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
  SegmentedControl,
  SegmentedControlItem,
} from '@astryxdesign/core/SegmentedControl';
import type { BotConnectorOffer, BotRecord, BotStatus } from 'shared/types';
import { useCanvasPanelHeaderSlot } from '@/components/kanban/canvas/CanvasPanelHeaderSlotContext';
import { ConversationErrorBoundary } from '@/components/NormalizedConversation/ConversationErrorBoundary';
import { SurfaceVisibilityProvider } from '@/contexts/SurfaceVisibilityContext';
import {
  DEFAULT_MASTER_BOT_AVATAR,
  MemberBotAvatar,
} from '@/features/collaboration/MemberBotAvatar';
import '@/features/collaboration/collaboration.css';
import { cn } from '@/lib/utils';
import {
  computeBotBadgeCounts,
  useBotHostEvents,
  useBotItemsQuery,
  useUpdateBotMutation,
  type BotWorkbenchTabId,
  type WorkerHandOverResult,
} from '../api';
import { useBotAvatar } from '../api/botAvatarStore';
import { BotAutomationsTab } from '../automations';
import { BotChatTab, type BotChatMessage } from '../chat';
import { BotHomeFilesTab } from '../home-files';
import { BotItemsWorkersTab } from '../items-workers';
import { BotCustomizePanel } from './BotCustomizePanel';
import { BotDetailsPanel } from './BotDetailsPanel';
import { DeleteBotDialog } from './BotLifecycleDialogs';
import {
  FloatingGlassCapsule,
  type GlassCapsuleSectionId,
} from './FloatingGlassCapsule';

export interface BotWorkbenchShellProps {
  bot: BotRecord;
  activeTab?: BotWorkbenchTabId;
  defaultTab?: BotWorkbenchTabId;
  initialSection?: GlassCapsuleSectionId | null;
  initialSelectedItemId?: string | null;
  initialTaskCreateKind?: 'event' | 'schedule' | null;
  createTaskNonce?: number;
  sectionNonce?: number;
  onTabChange?: (tab: BotWorkbenchTabId) => void;
  chatMessages?: BotChatMessage[];
  pendingOffers?: BotConnectorOffer[];
  onOfferDismissed?: (offerId: string) => void;
  onOfferAccepted?: (offer: BotConnectorOffer) => void;
  /** Set false when a parent workbench already subscribes to bot-v2-host-event. */
  subscribeHostEvents?: boolean;
  /** Removes outer rounded card border when embedded directly in a dockview tab. */
  frameless?: boolean;
  onSendChatMessage?: (content: string) => void | Promise<void>;
  onOpenWorkerTimeline?: (
    conversationId: string,
    targetEnvironmentId: string | null,
    targetProjectId?: string | null
  ) => void;
  onWorkerHandedOver?: (result: WorkerHandOverResult) => void;
  onBotDeleted?: (botId: string) => void;
  onImportedBot?: (bot: BotRecord) => void;
  renderChatTab?: (ctx: { bot: BotRecord }) => React.ReactNode;
  renderItemsTab?: (ctx: { bot: BotRecord }) => React.ReactNode;
  renderFilesTab?: (ctx: { bot: BotRecord }) => React.ReactNode;
  renderConnectorsTab?: (ctx: { bot: BotRecord }) => React.ReactNode;
  renderAutomationsTab?: (ctx: { bot: BotRecord }) => React.ReactNode;
  renderCoordinatorTimeline?: (bot: BotRecord) => React.ReactNode;
  renderConversationTimeline?: (
    conversationId: string,
    targetEnvironmentId: string | null
  ) => React.ReactNode;
  className?: string;
}

type TasksSubTab = 'automations' | 'items';

function tabToCapsuleSection(
  tab: BotWorkbenchTabId
): GlassCapsuleSectionId | null {
  switch (tab) {
    case 'chat':
      return null;
    case 'automations':
    case 'items':
      return 'tasks';
    case 'files':
    case 'memory':
      return 'files';
    case 'details':
      return 'details';
    case 'connectors':
      return 'customize';
    default:
      return null;
  }
}

function BotWorkbenchShellInner({
  bot,
  activeTab,
  defaultTab = 'chat',
  initialSection = null,
  initialSelectedItemId = null,
  initialTaskCreateKind = null,
  createTaskNonce,
  sectionNonce,
  onTabChange,
  chatMessages,
  pendingOffers = [],
  onOfferDismissed,
  onOfferAccepted,
  subscribeHostEvents = true,
  frameless = true,
  onSendChatMessage,
  onOpenWorkerTimeline,
  onWorkerHandedOver,
  onBotDeleted,
  onImportedBot,
  renderChatTab,
  renderItemsTab,
  renderFilesTab,
  renderConnectorsTab,
  renderAutomationsTab,
  renderCoordinatorTimeline,
  renderConversationTimeline,
  className,
}: BotWorkbenchShellProps) {
  const { t } = useTranslation('bots');
  const inCanvasHeader = useCanvasPanelHeaderSlot() !== null;
  const avatar = useBotAvatar(bot.id, bot.name);
  const [internalSection, setInternalSection] =
    useState<GlassCapsuleSectionId | null>(
      () => initialSection ?? tabToCapsuleSection(defaultTab)
    );
  const [tasksSubTab, setTasksSubTab] = useState<TasksSubTab>(
    (defaultTab === 'items' || Boolean(initialSelectedItemId)) &&
      !initialTaskCreateKind
      ? 'items'
      : 'automations'
  );
  const [deleteOpen, setDeleteOpen] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [liveOffers, setLiveOffers] = useState<BotConnectorOffer[]>([]);
  const [selectedItemId, setSelectedItemId] = useState<string | null>(
    initialSelectedItemId
  );
  const [selectedHomeFilePath, setSelectedHomeFilePath] = useState<
    string | null
  >(null);

  const itemsQuery = useBotItemsQuery(bot.id);
  const updateBotMutation = useUpdateBotMutation();

  const handleConnectorOffer = useCallback((offer: BotConnectorOffer) => {
    setLiveOffers((prev) =>
      prev.some((existing) => existing.offerId === offer.offerId)
        ? prev
        : [...prev, offer]
    );
  }, []);

  const handleOfferDismissed = useCallback(
    (offerId: string) => {
      setLiveOffers((prev) => prev.filter((item) => item.offerId !== offerId));
      onOfferDismissed?.(offerId);
    },
    [onOfferDismissed]
  );

  const handleOfferAccepted = useCallback(
    (offer: BotConnectorOffer) => {
      setLiveOffers((prev) =>
        prev.filter((item) => item.offerId !== offer.offerId)
      );
      onOfferAccepted?.(offer);
    },
    [onOfferAccepted]
  );

  useBotHostEvents({
    botId: bot.id,
    enabled: subscribeHostEvents,
    onConnectorOffer: handleConnectorOffer,
  });

  useEffect(() => {
    setSelectedHomeFilePath(null);
    setSelectedItemId(initialSelectedItemId ?? null);
    setActionError(null);
  }, [bot.id, initialSelectedItemId]);

  const badgeCounts = useMemo(
    () => computeBotBadgeCounts(itemsQuery.data ?? []),
    [itemsQuery.data]
  );

  const hasAttentionOrWorkingItems = useMemo(
    () =>
      (itemsQuery.data ?? []).some(
        ({ item }) => item.status === 'needs_you' || item.status === 'working'
      ),
    [itemsQuery.data]
  );

  useEffect(() => {
    if (activeTab !== undefined) return;
    if (initialSection) {
      setInternalSection(initialSection);
      if (initialSection === 'tasks') {
        if (initialTaskCreateKind) {
          setTasksSubTab('automations');
        } else if (
          initialSelectedItemId ||
          defaultTab === 'items' ||
          (defaultTab !== 'automations' && hasAttentionOrWorkingItems)
        ) {
          setTasksSubTab('items');
          if (initialSelectedItemId) {
            setSelectedItemId(initialSelectedItemId);
          }
        }
      }
    } else if (sectionNonce !== undefined) {
      setInternalSection(null);
    }
  }, [
    activeTab,
    createTaskNonce,
    defaultTab,
    hasAttentionOrWorkingItems,
    initialSection,
    initialSelectedItemId,
    initialTaskCreateKind,
    sectionNonce,
  ]);

  const activeSection =
    activeTab !== undefined ? tabToCapsuleSection(activeTab) : internalSection;

  useEffect(() => {
    if (activeTab === 'items') setTasksSubTab('items');
    else if (activeTab === 'automations') setTasksSubTab('automations');
  }, [activeTab]);

  const mergedOffers = useMemo(() => {
    const byId = new Map<string, BotConnectorOffer>();
    for (const offer of [...pendingOffers, ...liveOffers]) {
      if (offer.botId === bot.id) {
        byId.set(offer.offerId, offer);
      }
    }
    return Array.from(byId.values());
  }, [bot.id, liveOffers, pendingOffers]);

  const selectSection = useCallback(
    (next: GlassCapsuleSectionId | null) => {
      const openingTasks = next === 'tasks' && activeSection !== 'tasks';
      const nextTasksTab: TasksSubTab = openingTasks
        ? hasAttentionOrWorkingItems
          ? 'items'
          : 'automations'
        : tasksSubTab;
      if (openingTasks) {
        setTasksSubTab(nextTasksTab);
      }
      if (activeTab === undefined) {
        setInternalSection(next);
      }
      if (!onTabChange) return;
      if (next === null) onTabChange('chat');
      else if (next === 'tasks')
        onTabChange(nextTasksTab === 'items' ? 'items' : 'automations');
      else if (next === 'files') onTabChange('files');
      else if (next === 'details') onTabChange('details');
      else if (next === 'customize') onTabChange('connectors');
    },
    [
      activeSection,
      activeTab,
      hasAttentionOrWorkingItems,
      onTabChange,
      tasksSubTab,
    ]
  );

  const handleOpenItems = useCallback(
    (itemId?: string) => {
      setSelectedItemId(itemId ?? null);
      setTasksSubTab('items');
      if (activeTab === undefined) {
        setInternalSection('tasks');
      }
      onTabChange?.('items');
    },
    [activeTab, onTabChange]
  );

  const handleOpenConnectors = useCallback(() => {
    selectSection('customize');
  }, [selectSection]);

  const handleOpenWorkerTimeline = useCallback(
    (
      conversationId: string,
      targetEnvironmentId: string | null,
      targetProjectId?: string | null
    ) => {
      if (!onOpenWorkerTimeline) return;
      if (targetProjectId !== undefined && targetProjectId !== null) {
        onOpenWorkerTimeline(
          conversationId,
          targetEnvironmentId,
          targetProjectId
        );
        return;
      }
      let resolvedProjectId: string | null = targetProjectId ?? null;
      for (const entry of itemsQuery.data ?? []) {
        const matched = entry.workers.find(
          (worker) => worker.conversationId === conversationId
        );
        if (matched?.targetProjectId) {
          resolvedProjectId = matched.targetProjectId;
          break;
        }
      }
      onOpenWorkerTimeline(
        conversationId,
        targetEnvironmentId,
        resolvedProjectId
      );
    },
    [itemsQuery.data, onOpenWorkerTimeline]
  );

  const handleStatusChange = async (nextStatus: BotStatus) => {
    setActionError(null);
    try {
      await updateBotMutation.mutateAsync({
        botId: bot.id,
        request: {
          name: null,
          status: nextStatus,
        },
      });
    } catch (error) {
      setActionError(
        error instanceof Error ? error.message : t('shell.updateError')
      );
    }
  };

  const tasksBadgeCount =
    badgeCounts.needsYouItems > 0
      ? badgeCounts.needsYouItems
      : badgeCounts.runningWorkers;

  const titleColor =
    avatar.color.toLowerCase() === DEFAULT_MASTER_BOT_AVATAR.color
      ? undefined
      : avatar.color;

  return (
    <section
      data-testid="bot-workbench-shell"
      aria-label={t('shell.workbenchAriaLabel', { name: bot.name })}
      className={cn(
        'relative flex h-full min-h-0 flex-1 flex-col overflow-hidden bg-[var(--surface-content)] [container-type:inline-size]',
        !frameless && 'rounded-lg border border-[var(--border-subtle)]',
        className
      )}
    >
      <FloatingGlassCapsule
        title={bot.name}
        titleColor={titleColor}
        status={bot.status}
        avatar={
          <MemberBotAvatar
            config={avatar}
            sessionActive={badgeCounts.runningWorkers > 0}
            className={inCanvasHeader ? 'h-5 w-5' : 'h-7 w-7'}
            data-testid={`bot-header-avatar-${bot.id}`}
          />
        }
        activeSection={activeSection}
        tasksBadgeCount={tasksBadgeCount}
        onSelectSection={selectSection}
        testId="bot-glass-capsule"
      />

      {actionError && (
        <div
          role="alert"
          className="z-20 bg-[hsl(var(--destructive)/0.1)] px-4 py-1.5 text-xs text-[var(--status-danger-text)]"
        >
          {actionError}
        </div>
      )}

      <div className="min-h-0 flex-1 overflow-hidden">
        <div
          className={cn('h-full min-h-0', activeSection !== null && 'hidden')}
          aria-hidden={activeSection !== null || undefined}
        >
          <SurfaceVisibilityProvider visible={activeSection === null}>
            {renderChatTab ? (
              renderChatTab({ bot })
            ) : (
              <BotChatTab
                bot={bot}
                isVisible={activeSection === null}
                messages={chatMessages}
                pendingOffers={mergedOffers}
                onOfferDismissed={handleOfferDismissed}
                onOfferAccepted={(offer) => handleOfferAccepted(offer)}
                onOpenWorkerTimeline={
                  onOpenWorkerTimeline ? handleOpenWorkerTimeline : undefined
                }
                onSelectItem={handleOpenItems}
                onOpenConnectors={handleOpenConnectors}
                onSendMessage={onSendChatMessage}
                renderCoordinatorTimeline={renderCoordinatorTimeline}
              />
            )}
          </SurfaceVisibilityProvider>
        </div>

        {activeSection === 'tasks' && (
          <div
            className={cn(
              'relative h-full overflow-y-auto px-4 pb-8',
              inCanvasHeader ? 'pt-4' : 'pt-16'
            )}
          >
            <div className="mx-auto flex min-h-full w-full max-w-2xl flex-col gap-3">
              <div
                data-testid="bot-tasks-header"
                className="flex shrink-0 items-center justify-between gap-3"
              >
                <h2 className="text-base font-semibold text-foreground">
                  {t('capsule.tasks')}
                </h2>
                <SegmentedControl
                  value={tasksSubTab}
                  label={t('capsule.tasks')}
                  size="sm"
                  layout="hug"
                  onChange={(value: string) => {
                    const next = value === 'items' ? 'items' : 'automations';
                    setTasksSubTab(next);
                    onTabChange?.(next === 'items' ? 'items' : 'automations');
                  }}
                >
                  <SegmentedControlItem
                    value="automations"
                    label={t('capsule.tasksAutomations')}
                  />
                  <SegmentedControlItem
                    value="items"
                    label={
                      tasksBadgeCount > 0
                        ? `${t('capsule.tasksItems')} (${tasksBadgeCount})`
                        : t('capsule.tasksItems')
                    }
                  />
                </SegmentedControl>
              </div>

              {tasksSubTab === 'automations' ? (
                renderAutomationsTab ? (
                  renderAutomationsTab({ bot })
                ) : (
                  <BotAutomationsTab
                    botId={bot.id}
                    botName={bot.name}
                    initialCreateKind={initialTaskCreateKind}
                    createNonce={createTaskNonce}
                  />
                )
              ) : renderItemsTab ? (
                renderItemsTab({ bot })
              ) : (
                <BotItemsWorkersTab
                  botId={bot.id}
                  selectedItemId={selectedItemId}
                  onOpenConversation={
                    onOpenWorkerTimeline ? handleOpenWorkerTimeline : undefined
                  }
                  renderConversationTimeline={renderConversationTimeline}
                  onWorkerHandedOver={onWorkerHandedOver}
                />
              )}
            </div>
          </div>
        )}

        {activeSection === 'files' && (
          <div
            className={cn(
              'flex h-full min-h-0 flex-col overflow-hidden px-4 pb-4',
              inCanvasHeader ? 'pt-4' : 'pt-16'
            )}
          >
            <div className="mx-auto flex h-full min-h-0 w-full max-w-4xl flex-1 flex-col gap-3">
              {renderFilesTab ? (
                <>
                  <div
                    data-testid="bot-files-header"
                    className="flex shrink-0 items-center justify-between gap-3"
                  >
                    <h2 className="text-base font-semibold text-foreground">
                      {t('capsule.files')}
                    </h2>
                  </div>
                  <div className="flex min-h-0 flex-1 flex-col">
                    {renderFilesTab({ bot })}
                  </div>
                </>
              ) : (
                <BotHomeFilesTab
                  botId={bot.id}
                  botSlug={bot.slug}
                  homePath={bot.homePath}
                  headerTitle={
                    <h2 className="text-base font-semibold text-foreground">
                      {t('capsule.files')}
                    </h2>
                  }
                  selectedPath={selectedHomeFilePath ?? undefined}
                  onSelectPath={setSelectedHomeFilePath}
                  onImportedBot={onImportedBot}
                />
              )}
            </div>
          </div>
        )}

        {activeSection === 'details' && (
          <BotDetailsPanel
            bot={bot}
            onOpenWorkerTimeline={
              onOpenWorkerTimeline ? handleOpenWorkerTimeline : undefined
            }
            onJumpToChat={() => selectSection(null)}
          />
        )}

        {activeSection === 'customize' && (
          <BotCustomizePanel
            bot={bot}
            isUpdatingStatus={updateBotMutation.isPending}
            onStatusChange={(nextStatus) => void handleStatusChange(nextStatus)}
            onOpenDelete={() => setDeleteOpen(true)}
            onJumpToChat={() => selectSection(null)}
            renderConnectors={
              renderConnectorsTab
                ? () => renderConnectorsTab({ bot })
                : undefined
            }
          />
        )}
      </div>

      <DeleteBotDialog
        bot={bot}
        open={deleteOpen}
        onOpenChange={setDeleteOpen}
        onDeleted={onBotDeleted}
      />
    </section>
  );
}

export function BotWorkbenchShell(props: BotWorkbenchShellProps) {
  return (
    <ConversationErrorBoundary resetKey={props.bot.id}>
      <BotWorkbenchShellInner {...props} />
    </ConversationErrorBoundary>
  );
}
