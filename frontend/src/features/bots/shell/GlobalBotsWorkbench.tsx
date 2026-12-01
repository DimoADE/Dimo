import { useCallback, useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Bot, Plus } from 'lucide-react';
import type { BotConnectorOffer, BotRecord } from 'shared/types';
import { Button } from '@/components/ui/button';
import { EmptyState } from '@/components/ui/empty-state';
import { cn } from '@/lib/utils';
import { useBotHostEvents, useBotMigrationStatusQuery, useBotsBadgeCounts, useBotsQuery, useResolveBotMigrationMutation, type BotWorkbenchTabId, type WorkerHandOverResult } from '../api';
import { useConnectorAccounts } from '../connectors';
import { WorkerTimelineDrawer } from '../items-workers';
import { ConnectorMigrationModal } from '../migration';
import { BotSidebarList } from './BotSidebarList';
import { BotCompactSwitcher, BotMigrationBanner } from './BotWorkbenchChrome';
import { BotWorkbenchShell } from './BotWorkbenchShell';
import { CreateBotDialog } from './CreateBotDialog';

import type { GlassCapsuleSectionId } from './FloatingGlassCapsule';

export interface GlobalBotsWorkbenchProps {
  initialBotId?: string | null;
  initialTab?: BotWorkbenchTabId;
  initialSection?: GlassCapsuleSectionId | null;
  initialTaskCreateKind?: 'event' | 'schedule' | null;
  createTaskNonce?: number;
  sectionNonce?: number;
  onSelectBotId?: (botId: string) => void;
  onOpenWorkspaceConversation?: (
    projectId: string,
    workspaceId: string,
    conversationId: string
  ) => void;
  /** Compact mode replaces the 256px sidebar with an inline bot switcher for narrow panels. */
  compact?: boolean;
  /** Hides both the left sidebar and compact switcher when hosted alongside an external directory (e.g. WorkspaceBotsDockPanel). */
  hideSidebar?: boolean;
}

export function GlobalBotsWorkbench({
  initialBotId = null,
  initialTab = 'chat',
  initialSection = null,
  initialTaskCreateKind = null,
  createTaskNonce,
  sectionNonce,
  onSelectBotId,
  onOpenWorkspaceConversation,
  compact = false,
  hideSidebar = false,
}: GlobalBotsWorkbenchProps) {
  const { t } = useTranslation('bots');
  const { data: bots = [], isLoading, error: loadError } = useBotsQuery();
  const { data: accounts = [] } = useConnectorAccounts();
  const migrationStatusQuery = useBotMigrationStatusQuery();
  const resolveMigrationMutation = useResolveBotMigrationMutation();

  const [selectedBotId, setSelectedBotId] = useState<string | null>(
    initialBotId
  );
  const [createOpen, setCreateOpen] = useState(false);
  const [migrationDismissedLocally, setMigrationDismissedLocally] =
    useState(false);
  const [migrationError, setMigrationError] = useState<string | null>(null);
  const [migrationModalOpen, setMigrationModalOpen] = useState(false);
  const [liveOffers, setLiveOffers] = useState<BotConnectorOffer[]>([]);
  const [timelineTarget, setTimelineTarget] = useState<{
    conversationId: string;
    targetEnvironmentId: string | null;
    targetProjectId?: string | null;
  } | null>(null);

  const botIds = useMemo(() => bots.map((bot) => bot.id), [bots]);
  const countsByBotId = useBotsBadgeCounts(botIds);

  const handleConnectorOffer = useCallback((offer: BotConnectorOffer) => {
    setLiveOffers((prev) =>
      prev.some((existing) => existing.offerId === offer.offerId)
        ? prev
        : [...prev, offer]
    );
  }, []);

  useBotHostEvents({
    botId: selectedBotId,
    onConnectorOffer: handleConnectorOffer,
  });

  useEffect(() => {
    if (initialBotId) {
      setSelectedBotId(initialBotId);
    }
  }, [initialBotId]);

  useEffect(() => {
    if (selectedBotId && bots.some((bot) => bot.id === selectedBotId)) {
      return;
    }
    setSelectedBotId(bots[0]?.id ?? null);
  }, [bots, selectedBotId]);

  const selectedBot: BotRecord | null =
    bots.find((bot) => bot.id === selectedBotId) ?? null;

  const selectedBotOffers = useMemo(
    () =>
      selectedBot
        ? liveOffers.filter((offer) => offer.botId === selectedBot.id)
        : [],
    [liveOffers, selectedBot]
  );

  const migrationStatus = migrationStatusQuery.data;
  const showConnectorMigrationBanner =
    !migrationDismissedLocally &&
    Boolean(migrationStatus?.needsConnectorInheritanceSelection);

  const handleSelectBot = useCallback(
    (bot: BotRecord) => {
      setSelectedBotId(bot.id);
      onSelectBotId?.(bot.id);
    },
    [onSelectBotId]
  );

  const handleBotDeleted = useCallback(
    (deletedBotId: string) => {
      const remaining = bots.filter((bot) => bot.id !== deletedBotId);
      const nextId = remaining[0]?.id ?? null;
      setSelectedBotId(nextId);
      if (nextId) {
        onSelectBotId?.(nextId);
      }
    },
    [bots, onSelectBotId]
  );

  const handleMigrationDone = useCallback(async () => {
    setMigrationError(null);
    setMigrationModalOpen(false);
    try {
      await resolveMigrationMutation.mutateAsync();
      setMigrationDismissedLocally(true);
    } catch (error) {
      setMigrationError(
        error instanceof Error
          ? error.message
          : t('shell.migrationBannerSkipFailed')
      );
    }
  }, [resolveMigrationMutation, t]);

  const handleOpenWorkerTimeline = useCallback(
    (conversationId: string, targetEnvironmentId: string | null) => {
      setTimelineTarget({ conversationId, targetEnvironmentId });
    },
    []
  );

  const handleWorkerHandedOver = useCallback(
    (result: WorkerHandOverResult) => {
      setTimelineTarget({
        conversationId: result.promotedConversationId,
        targetEnvironmentId: result.worker.targetEnvironmentId,
        targetProjectId: result.worker.targetProjectId,
      });
    },
    []
  );

  return (
    <div
      data-testid="global-bots-workbench"
      className={cn(
        'flex h-full min-h-0 w-full',
        hideSidebar
          ? 'flex-col overflow-hidden bg-[var(--surface-content)]'
          : compact
            ? 'flex-col gap-2.5 p-2.5'
            : 'gap-4 p-4'
      )}
    >
      {!hideSidebar &&
        (compact ? (
          <BotCompactSwitcher
            bots={bots}
            selectedBotId={selectedBot?.id ?? null}
            onSelectBot={handleSelectBot}
            onOpenCreate={() => setCreateOpen(true)}
          />
        ) : (
          <BotSidebarList
            bots={bots}
            selectedBotId={selectedBot?.id ?? null}
            countsByBotId={countsByBotId}
            onSelectBot={handleSelectBot}
            onBotCreated={handleSelectBot}
            onOpenCreate={() => setCreateOpen(true)}
          />
        ))}

      <main
        className={cn(
          'flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden',
          !hideSidebar && 'gap-3'
        )}
      >
        {showConnectorMigrationBanner && (
          <div className={hideSidebar ? 'px-4 pt-3' : undefined}>
            <BotMigrationBanner
              botCount={migrationStatus?.migratedBotCount ?? bots.length}
              accountCount={
                migrationStatus?.migratedAccountCount ?? accounts.length
              }
              isResolving={resolveMigrationMutation.isPending}
              error={migrationError}
              onSkip={() => void handleMigrationDone()}
              onReview={() => setMigrationModalOpen(true)}
            />
          </div>
        )}

        {loadError ? (
          <div
            role="alert"
            className="flex flex-1 items-center justify-center px-4 text-xs text-[var(--status-danger-text)]"
          >
            {loadError instanceof Error
              ? loadError.message
              : t('shell.loadError')}
          </div>
        ) : isLoading ? (
          <div className="flex flex-1 items-center justify-center text-xs text-muted-foreground">
            {t('sidebar.loading')}
          </div>
        ) : !selectedBot ? (
          <div className="flex flex-1 items-center justify-center">
            <EmptyState
              icon={<Bot />}
              title={t('sidebar.emptyTitle')}
              description={t('sidebar.emptyHint')}
              action={
                <Button
                  type="button"
                  variant="primary"
                  size="sm"
                  onClick={() => setCreateOpen(true)}
                >
                  <Plus className="h-3.5 w-3.5" aria-hidden="true" />
                  {t('sidebar.createFirst')}
                </Button>
              }
            />
          </div>
        ) : (
          <BotWorkbenchShell
            bot={selectedBot}
            defaultTab={initialTab}
            initialSection={initialSection}
            initialTaskCreateKind={initialTaskCreateKind}
            createTaskNonce={createTaskNonce}
            sectionNonce={sectionNonce}
            pendingOffers={selectedBotOffers}
            subscribeHostEvents={false}
            frameless={hideSidebar}
            onImportedBot={handleSelectBot}
            onBotDeleted={handleBotDeleted}
            onOpenWorkerTimeline={handleOpenWorkerTimeline}
            onWorkerHandedOver={handleWorkerHandedOver}
          />
        )}
      </main>

      <CreateBotDialog
        open={createOpen}
        onOpenChange={setCreateOpen}
        onCreated={handleSelectBot}
      />

      <ConnectorMigrationModal
        open={migrationModalOpen}
        onOpenChange={setMigrationModalOpen}
        bots={bots}
        accounts={accounts}
        onCompleted={() => void handleMigrationDone()}
        onSkip={() => void handleMigrationDone()}
      />

      <WorkerTimelineDrawer
        conversationId={timelineTarget?.conversationId ?? null}
        targetEnvironmentId={timelineTarget?.targetEnvironmentId ?? null}
        onClose={() => setTimelineTarget(null)}
        onOpenInWorkspace={
          onOpenWorkspaceConversation && timelineTarget?.targetProjectId
            ? (workspaceId, conversationId) => {
                onOpenWorkspaceConversation(
                  timelineTarget.targetProjectId!,
                  workspaceId,
                  conversationId
                );
                setTimelineTarget(null);
              }
            : undefined
        }
      />
    </div>
  );
}
