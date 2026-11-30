import { useEffect, useState } from 'react';
import { Bot, KeyRound, Plus } from 'lucide-react';
import type { BotRecord } from 'shared/types';

import { Button } from '@/components/ui/button';
import { EmptyState } from '@/components/ui/empty-state';

import { useBotHostEvents, useBotsQuery } from '../api';
import { useBotConnectorBindings, useConnectorAccounts } from '../connectors';
import { ConnectorMigrationModal } from '../migration';
import { BotSidebarList } from './BotSidebarList';
import { BotWorkbenchShell } from './BotWorkbenchShell';
import { CreateBotDialog } from './CreateBotDialog';

const CONNECTOR_MIGRATION_RESOLVED_KEY =
  'dimo:bot-v2:connector-migration-resolved';

function readMigrationResolvedFlag(): boolean {
  try {
    return window.localStorage.getItem(CONNECTOR_MIGRATION_RESOLVED_KEY) === '1';
  } catch {
    return false;
  }
}

function writeMigrationResolvedFlag(): void {
  try {
    window.localStorage.setItem(CONNECTOR_MIGRATION_RESOLVED_KEY, '1');
  } catch {
    // Ignore storage unavailability in sandboxed environments.
  }
}

export interface GlobalBotsWorkbenchProps {
  initialBotId?: string | null;
  onSelectBotId?: (botId: string) => void;
}

export function GlobalBotsWorkbench({
  initialBotId = null,
  onSelectBotId,
}: GlobalBotsWorkbenchProps) {
  const { data: bots = [], isLoading } = useBotsQuery();
  const { data: accounts = [] } = useConnectorAccounts();

  const [selectedBotId, setSelectedBotId] = useState<string | null>(
    initialBotId
  );
  const [createOpen, setCreateOpen] = useState(false);
  const [migrationResolved, setMigrationResolved] = useState<boolean>(
    readMigrationResolvedFlag
  );
  const [migrationModalOpen, setMigrationModalOpen] = useState(false);

  useBotHostEvents({ botId: selectedBotId });

  useEffect(() => {
    if (initialBotId && bots.some((bot) => bot.id === initialBotId)) {
      setSelectedBotId(initialBotId);
      return;
    }
    if (selectedBotId && bots.some((bot) => bot.id === selectedBotId)) {
      return;
    }
    setSelectedBotId(bots[0]?.id ?? null);
  }, [bots, initialBotId, selectedBotId]);

  const selectedBot: BotRecord | null =
    bots.find((bot) => bot.id === selectedBotId) ?? null;

  const { data: selectedBindings = [] } = useBotConnectorBindings(
    selectedBot?.id ?? ''
  );

  const showConnectorMigrationBanner =
    !migrationResolved &&
    bots.length > 0 &&
    accounts.length > 0 &&
    selectedBindings.length === 0;

  const handleSelectBot = (bot: BotRecord) => {
    setSelectedBotId(bot.id);
    onSelectBotId?.(bot.id);
  };

  const handleMigrationDone = () => {
    writeMigrationResolvedFlag();
    setMigrationResolved(true);
    setMigrationModalOpen(false);
  };

  return (
    <div
      data-testid="global-bots-workbench"
      className="flex h-full min-h-0 w-full gap-4 p-4"
    >
      <BotSidebarList
        bots={bots}
        selectedBotId={selectedBot?.id ?? null}
        onSelectBot={handleSelectBot}
        onBotCreated={handleSelectBot}
      />

      <main className="flex min-h-0 min-w-0 flex-1 flex-col gap-3">
        {showConnectorMigrationBanner && (
          <div className="settings-surface flex flex-wrap items-center justify-between gap-2 rounded-lg border border-[var(--border-subtle)] px-3.5 py-2.5 text-xs">
            <div className="flex items-center gap-2 text-foreground">
              <KeyRound
                className="h-4 w-4 shrink-0 text-muted-foreground"
                aria-hidden="true"
              />
              <span>
                {accounts.length} Vault connector account
                {accounts.length === 1 ? '' : 's'} ready to assign to your Bots.
              </span>
            </div>
            <div className="flex items-center gap-2">
              <Button
                type="button"
                variant="secondary"
                size="xs"
                onClick={handleMigrationDone}
              >
                Dismiss
              </Button>
              <Button
                type="button"
                variant="primary"
                size="xs"
                onClick={() => setMigrationModalOpen(true)}
              >
                Choose Bot Connectors
              </Button>
            </div>
          </div>
        )}

        {isLoading ? (
          <div className="settings-surface flex flex-1 items-center justify-center rounded-lg text-xs text-muted-foreground">
            Loading Bots…
          </div>
        ) : !selectedBot ? (
          <div className="settings-surface flex flex-1 items-center justify-center rounded-lg">
            <EmptyState
              icon={<Bot />}
              title="Create your first Global Bot"
              description="Workspace-independent Bots hold durable memory, coordinate parallel coding workers, and manage scoped MCP & IM connectors."
              action={
                <Button
                  type="button"
                  variant="primary"
                  size="sm"
                  onClick={() => setCreateOpen(true)}
                >
                  <Plus className="h-3.5 w-3.5" aria-hidden="true" />
                  New Bot
                </Button>
              }
            />
          </div>
        ) : (
          <BotWorkbenchShell
            bot={selectedBot}
            onImportedBot={handleSelectBot}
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
        onCompleted={handleMigrationDone}
        onSkip={handleMigrationDone}
      />
    </div>
  );
}
