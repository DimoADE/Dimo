import { useCallback, useMemo, useState, type ReactNode } from 'react';
import {
  Brain,
  FolderOpen,
  Layers,
  MessageSquare,
  Plug,
  Zap,
} from 'lucide-react';
import type { BotConnectorOffer, BotRecord } from 'shared/types';
import { cn } from '@/lib/utils';
import {
  computeBotBadgeCounts,
  useBotHostEvents,
  useBotItemsQuery,
  type BotWorkbenchTabId,
  type WorkerHandOverResult,
} from '../api';
import { BotAutomationsTab } from '../automations';
import { BotChatTab, type BotChatMessage } from '../chat';
import { BotConnectorsTab } from '../connectors';
import { BotHomeFilesTab } from '../home-files';
import { BotItemsWorkersTab } from '../items-workers';
import { BOT_STATUS_META } from '../items-workers/statusMeta';
import { BotMemoryTab } from '../memory';

export interface BotWorkbenchTabSlotProps {
  bot: BotRecord;
}

export interface BotWorkbenchShellProps {
  bot: BotRecord;
  activeTab?: BotWorkbenchTabId;
  defaultTab?: BotWorkbenchTabId;
  onTabChange?: (tab: BotWorkbenchTabId) => void;
  /** Optional chat messages & send handler for the default Chat tab. */
  chatMessages?: BotChatMessage[];
  pendingOffers?: BotConnectorOffer[];
  onSendChatMessage?: (text: string) => void | Promise<void>;
  /** Shared callback for opening any Worker's unified ConversationTimeline. */
  onOpenWorkerTimeline?: (
    conversationId: string,
    targetEnvironmentId: string | null
  ) => void;
  onWorkerHandedOver?: (result: WorkerHandOverResult) => void;
  onImportedBot?: (bot: BotRecord) => void;
  /** Optional embedded conversation timeline renderers. */
  renderCoordinatorTimeline?: (bot: BotRecord) => ReactNode;
  renderConversationTimeline?: (
    conversationId: string,
    targetEnvironmentId: string | null
  ) => ReactNode;
  /** Tab slot renderers for custom overrides. */
  renderChatTab?: (props: BotWorkbenchTabSlotProps) => ReactNode;
  renderItemsTab?: (props: BotWorkbenchTabSlotProps) => ReactNode;
  renderFilesTab?: (props: BotWorkbenchTabSlotProps) => ReactNode;
  renderMemoryTab?: (props: BotWorkbenchTabSlotProps) => ReactNode;
  renderConnectorsTab?: (props: BotWorkbenchTabSlotProps) => ReactNode;
  renderAutomationsTab?: (props: BotWorkbenchTabSlotProps) => ReactNode;
  className?: string;
}

const WORKBENCH_TABS: ReadonlyArray<{
  id: BotWorkbenchTabId;
  label: string;
  icon: typeof MessageSquare;
}> = [
  { id: 'chat', label: 'Chat', icon: MessageSquare },
  { id: 'items', label: 'Items & Workers', icon: Layers },
  { id: 'files', label: 'Files', icon: FolderOpen },
  { id: 'memory', label: 'Memory', icon: Brain },
  { id: 'connectors', label: 'Connectors', icon: Plug },
  { id: 'automations', label: 'Automations', icon: Zap },
];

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
  const [internalTab, setInternalTab] = useState<BotWorkbenchTabId>(defaultTab);
  const [liveOffers, setLiveOffers] = useState<BotConnectorOffer[]>([]);
  const [selectedHomeFilePath, setSelectedHomeFilePath] = useState<
    string | null
  >(null);

  const currentTab = activeTab ?? internalTab;
  const statusMeta = BOT_STATUS_META[bot.status];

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

  return (
    <section
      data-testid="bot-workbench-shell"
      aria-label={`${bot.name} workbench`}
      className={cn(
        'flex h-full min-h-0 flex-1 flex-col overflow-hidden rounded-lg border border-[var(--border-subtle)] bg-[var(--surface-content)]',
        className
      )}
    >
      <header className="flex flex-wrap items-center justify-between gap-3 border-b border-[var(--border-subtle)] bg-[var(--surface-topbar)] px-4 py-2.5">
        <div className="flex min-w-0 items-center gap-2.5">
          <span
            className={cn(
              'h-2.5 w-2.5 shrink-0 rounded-full',
              statusMeta.dotClass
            )}
            title={`Status: ${statusMeta.label}`}
            aria-label={`Status: ${statusMeta.label}`}
          />
          <div className="min-w-0">
            <div className="flex items-center gap-2">
              <h1 className="truncate text-sm font-semibold text-foreground">
                {bot.name}
              </h1>
              <span className="font-mono text-xs text-muted-foreground">
                @{bot.slug}
              </span>
            </div>
          </div>

          {(bot.defaultAgentId || bot.defaultModel) && (
            <span className="hidden sm:inline-flex items-center gap-1 rounded-full border border-[var(--border-subtle)] bg-[var(--surface-content)] px-2 py-0.5 text-xs text-muted-foreground">
              {bot.defaultAgentId && <span>{bot.defaultAgentId}</span>}
              {bot.defaultModel && (
                <span className="font-mono text-foreground">
                  {bot.defaultModel}
                </span>
              )}
            </span>
          )}
        </div>

        <nav
          role="tablist"
          aria-label="Bot workbench tabs"
          className="flex flex-wrap items-center gap-1"
        >
          {WORKBENCH_TABS.map((tab) => {
            const Icon = tab.icon;
            const selected = currentTab === tab.id;
            const showAttention =
              tab.id === 'items' &&
              (badgeCounts.needsYouItems > 0 || badgeCounts.runningWorkers > 0);

            return (
              <button
                key={tab.id}
                type="button"
                role="tab"
                aria-selected={selected}
                onClick={() => selectTab(tab.id)}
                className={cn(
                  'inline-flex h-8 items-center gap-1.5 rounded-md px-2.5 text-xs font-medium transition-colors duration-[120ms] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)]',
                  selected
                    ? 'bg-[var(--surface-content)] text-foreground border border-[var(--border-subtle)]'
                    : 'text-muted-foreground hover:bg-[var(--surface-control)] hover:text-foreground border border-transparent'
                )}
              >
                <Icon className="h-3.5 w-3.5" aria-hidden="true" />
                <span>{tab.label}</span>
                {showAttention && (
                  <span className="rounded-full bg-[hsl(var(--warning)/0.18)] px-1.5 text-[10px] font-medium text-[var(--status-warning-text)]">
                    {badgeCounts.needsYouItems > 0
                      ? badgeCounts.needsYouItems
                      : badgeCounts.runningWorkers}
                  </span>
                )}
              </button>
            );
          })}
        </nav>
      </header>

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
    </section>
  );
}
