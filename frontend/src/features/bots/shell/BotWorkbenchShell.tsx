import { useCallback, useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
  SegmentedControl,
  SegmentedControlItem,
} from '@astryxdesign/core/SegmentedControl';
import type { BotConnectorOffer, BotRecord, BotStatus } from 'shared/types';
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
import { BotMemoryTab } from '../memory';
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
  initialTaskCreateKind?: 'event' | 'schedule' | null;
  createTaskNonce?: number;
  sectionNonce?: number;
  onTabChange?: (tab: BotWorkbenchTabId) => void;
  chatMessages?: BotChatMessage[];
  pendingOffers?: BotConnectorOffer[];
  /** Set false when a parent workbench already subscribes to bot-v2-host-event. */
  subscribeHostEvents?: boolean;
  /** Removes outer rounded card border when embedded directly in a dockview tab. */
  frameless?: boolean;
  onSendChatMessage?: (content: string) => void | Promise<void>;
  onOpenWorkerTimeline?: (
    conversationId: string,
    targetEnvironmentId: string | null
  ) => void;
  onWorkerHandedOver?: (result: WorkerHandOverResult) => void;
  onBotDeleted?: (botId: string) => void;
  onImportedBot?: (bot: BotRecord) => void;
  renderChatTab?: (ctx: { bot: BotRecord }) => React.ReactNode;
  renderItemsTab?: (ctx: { bot: BotRecord }) => React.ReactNode;
  renderFilesTab?: (ctx: { bot: BotRecord }) => React.ReactNode;
  renderMemoryTab?: (ctx: { bot: BotRecord }) => React.ReactNode;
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
type FilesSubTab = 'workspace' | 'memory';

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

export function BotWorkbenchShell({
  bot,
  activeTab,
  defaultTab = 'chat',
  initialSection = null,
  initialTaskCreateKind = null,
  createTaskNonce,
  sectionNonce,
  onTabChange,
  chatMessages,
  pendingOffers = [],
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
  renderMemoryTab,
  renderConnectorsTab,
  renderAutomationsTab,
  renderCoordinatorTimeline,
  renderConversationTimeline,
  className,
}: BotWorkbenchShellProps) {
  const { t } = useTranslation('bots');
  const avatar = useBotAvatar(bot.id, bot.name);
  const [internalSection, setInternalSection] =
    useState<GlassCapsuleSectionId | null>(
      () => initialSection ?? tabToCapsuleSection(defaultTab)
    );
  const [tasksSubTab, setTasksSubTab] = useState<TasksSubTab>(
    defaultTab === 'items' && !initialTaskCreateKind ? 'items' : 'automations'
  );
  const [filesSubTab, setFilesSubTab] = useState<FilesSubTab>(
    defaultTab === 'memory' ? 'memory' : 'workspace'
  );
  const [deleteOpen, setDeleteOpen] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [liveOffers, setLiveOffers] = useState<BotConnectorOffer[]>([]);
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

  useBotHostEvents({
    botId: bot.id,
    enabled: subscribeHostEvents,
    onConnectorOffer: handleConnectorOffer,
  });

  useEffect(() => {
    setSelectedHomeFilePath(null);
    setActionError(null);
  }, [bot.id]);

  useEffect(() => {
    if (activeTab !== undefined) return;
    if (initialSection) {
      setInternalSection(initialSection);
      if (initialSection === 'tasks' && initialTaskCreateKind) {
        setTasksSubTab('automations');
      }
    } else if (sectionNonce !== undefined) {
      setInternalSection(null);
    }
  }, [
    activeTab,
    createTaskNonce,
    initialSection,
    initialTaskCreateKind,
    sectionNonce,
  ]);

  const activeSection =
    activeTab !== undefined ? tabToCapsuleSection(activeTab) : internalSection;

  useEffect(() => {
    if (activeTab === 'items') setTasksSubTab('items');
    else if (activeTab === 'automations') setTasksSubTab('automations');
    else if (activeTab === 'memory') setFilesSubTab('memory');
    else if (activeTab === 'files') setFilesSubTab('workspace');
  }, [activeTab]);

  const badgeCounts = useMemo(
    () => computeBotBadgeCounts(itemsQuery.data ?? []),
    [itemsQuery.data]
  );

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
      if (activeTab === undefined) {
        setInternalSection(next);
      }
      if (!onTabChange) return;
      if (next === null) onTabChange('chat');
      else if (next === 'tasks')
        onTabChange(tasksSubTab === 'items' ? 'items' : 'automations');
      else if (next === 'files')
        onTabChange(filesSubTab === 'memory' ? 'memory' : 'files');
      else if (next === 'details') onTabChange('details');
      else if (next === 'customize') onTabChange('connectors');
    },
    [activeTab, filesSubTab, onTabChange, tasksSubTab]
  );

  const handleOpenHomeFile = useCallback(
    (relativePath: string) => {
      setSelectedHomeFilePath(relativePath);
      setFilesSubTab('workspace');
      selectSection('files');
    },
    [selectSection]
  );

  const handleOpenItems = useCallback(() => {
    setTasksSubTab('items');
    selectSection('tasks');
  }, [selectSection]);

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
        'relative flex h-full min-h-0 flex-1 flex-col overflow-hidden bg-[var(--surface-content)]',
        !frameless && 'rounded-lg border border-[var(--border-subtle)]',
        className
      )}
    >
      <FloatingGlassCapsule
        title={bot.name}
        titleColor={titleColor}
        avatar={
          <MemberBotAvatar
            config={avatar}
            sessionActive={badgeCounts.runningWorkers > 0}
            className="h-7 w-7"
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
          {renderChatTab ? (
            renderChatTab({ bot })
          ) : (
            <BotChatTab
              bot={bot}
              messages={chatMessages}
              pendingOffers={mergedOffers}
              onOpenWorkerTimeline={onOpenWorkerTimeline}
              onSelectItem={handleOpenItems}
              onSendMessage={onSendChatMessage}
              renderCoordinatorTimeline={renderCoordinatorTimeline}
            />
          )}
        </div>

        {activeSection === 'tasks' && (
          <div className="h-full overflow-y-auto px-4 pb-8 pt-16">
            <div className="mx-auto flex w-full max-w-2xl flex-col gap-3">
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
                  botName={bot.name}
                  onOpenConversation={onOpenWorkerTimeline}
                  renderConversationTimeline={renderConversationTimeline}
                  onWorkerHandedOver={onWorkerHandedOver}
                />
              )}
            </div>
          </div>
        )}

        {activeSection === 'files' && (
          <div className="h-full overflow-y-auto px-4 pb-8 pt-16">
            <div className="mx-auto flex w-full max-w-3xl flex-col gap-3">
              <div
                data-testid="bot-files-header"
                className="flex shrink-0 items-center justify-between gap-3"
              >
                <h2 className="text-base font-semibold text-foreground">
                  {t('capsule.files')}
                </h2>
                <SegmentedControl
                  value={filesSubTab}
                  label={t('capsule.files')}
                  size="sm"
                  layout="hug"
                  onChange={(value: string) => {
                    const next = value === 'memory' ? 'memory' : 'workspace';
                    setFilesSubTab(next);
                    onTabChange?.(next === 'memory' ? 'memory' : 'files');
                  }}
                >
                  <SegmentedControlItem
                    value="workspace"
                    label={t('capsule.filesWorkspace')}
                  />
                  <SegmentedControlItem
                    value="memory"
                    label={t('capsule.filesMemory')}
                  />
                </SegmentedControl>
              </div>

              {filesSubTab === 'workspace' ? (
                renderFilesTab ? (
                  renderFilesTab({ bot })
                ) : (
                  <BotHomeFilesTab
                    botId={bot.id}
                    botSlug={bot.slug}
                    homePath={bot.homePath}
                    selectedPath={selectedHomeFilePath ?? undefined}
                    onSelectPath={setSelectedHomeFilePath}
                    onImportedBot={onImportedBot}
                  />
                )
              ) : renderMemoryTab ? (
                renderMemoryTab({ bot })
              ) : (
                <BotMemoryTab
                  botId={bot.id}
                  onOpenHomeFile={handleOpenHomeFile}
                />
              )}
            </div>
          </div>
        )}

        {activeSection === 'details' && (
          <BotDetailsPanel
            bot={bot}
            onOpenWorkerTimeline={onOpenWorkerTimeline}
            onJumpToChat={() => selectSection(null)}
          />
        )}

        {activeSection === 'customize' && (
          <BotCustomizePanel
            bot={bot}
            isUpdatingStatus={updateBotMutation.isPending}
            onStatusChange={(nextStatus) => void handleStatusChange(nextStatus)}
            onOpenDelete={() => setDeleteOpen(true)}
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
