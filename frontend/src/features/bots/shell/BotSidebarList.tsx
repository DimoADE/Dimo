import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { AlertTriangle, Bot, Cpu, Plus } from 'lucide-react';
import type { BotRecord } from 'shared/types';
import { Button } from '@/components/ui/button';
import { cn } from '@/lib/utils';
import { useBotsQuery, type BotBadgeCounts } from '../api';
import { BOT_STATUS_META } from '../items-workers/statusMeta';

import { CreateBotDialog } from './CreateBotDialog';

export interface BotSidebarListProps {
  /** Optional externally provided bot list; defaults to `useBotsQuery()`. */
  bots?: BotRecord[];
  selectedBotId: string | null;
  countsByBotId?: Record<string, BotBadgeCounts>;
  onSelectBot: (bot: BotRecord) => void;
  onBotCreated?: (bot: BotRecord) => void;
  /** When supplied, clicking "New Bot" delegates to the parent's single dialog. */
  onOpenCreate?: () => void;
  className?: string;
}

export function BotSidebarList({
  bots,
  selectedBotId,
  countsByBotId = {},
  onSelectBot,
  onBotCreated,
  onOpenCreate,
  className,
}: BotSidebarListProps) {
  const { t } = useTranslation('bots');
  const [createOpen, setCreateOpen] = useState(false);
  const botsQuery = useBotsQuery();

  const resolvedBots = bots ?? botsQuery.data ?? [];

  const handleCreated = (created: BotRecord) => {
    onBotCreated?.(created);
    onSelectBot(created);
  };

  const handleNewClick = () => {
    if (onOpenCreate) {
      onOpenCreate();
    } else {
      setCreateOpen(true);
    }
  };

  return (
    <aside
      aria-label={t('sidebar.title')}
      className={cn(
        'settings-sidebar flex h-full w-64 shrink-0 flex-col rounded-lg border border-[var(--border-subtle)] bg-[var(--surface-sidebar)] p-2.5',
        className
      )}
    >
      <div className="mb-2 flex items-center justify-between gap-2 px-1">
        <div className="flex items-center gap-1.5 text-xs font-semibold text-foreground">
          <Bot
            className="h-3.5 w-3.5 text-muted-foreground"
            aria-hidden="true"
          />
          <span>{t('sidebar.title')}</span>
          <span className="rounded-full bg-[var(--surface-control)] px-1.5 py-0.5 text-2xs font-medium text-muted-foreground">
            {resolvedBots.length}
          </span>
        </div>

        <Button
          type="button"
          variant="secondary"
          size="xs"
          onClick={handleNewClick}
        >
          <Plus className="h-3 w-3" aria-hidden="true" />
          {t('sidebar.newBot')}
        </Button>
      </div>

      <div className="flex-1 overflow-y-auto space-y-1">
        {!bots && botsQuery.isLoading ? (
          <div className="px-2 py-3 text-xs text-muted-foreground">
            {t('sidebar.loading')}
          </div>
        ) : resolvedBots.length === 0 ? (
          <div className="rounded-md bg-[var(--surface-control)] px-3 py-4 text-center text-xs text-muted-foreground">
            {t('sidebar.emptyHint')}
          </div>
        ) : (
          resolvedBots.map((bot) => {
            const selected = bot.id === selectedBotId;
            const statusMeta = BOT_STATUS_META[bot.status];
            const statusLabel = t(statusMeta.labelKey as never);
            const counts = countsByBotId[bot.id] ?? {
              runningWorkers: 0,
              needsYouItems: 0,
            };

            return (
              <button
                key={bot.id}
                type="button"
                data-testid={`bot-sidebar-row-${bot.id}`}
                aria-current={selected ? 'page' : undefined}
                onClick={() => onSelectBot(bot)}
                className={cn(
                  'flex w-full items-center justify-between gap-2 rounded-md px-2.5 py-2 text-left transition-colors duration-[120ms] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)]',
                  selected
                    ? 'bg-primary text-[var(--primary-control-foreground)]'
                    : 'text-foreground hover:bg-[var(--surface-control-hover)]'
                )}
              >
                <div className="flex min-w-0 items-center gap-2">
                  <span
                    className={cn(
                      'h-2 w-2 shrink-0 rounded-full',
                      statusMeta.dotClass
                    )}
                    title={`${t('shell.statusLabel')}: ${statusLabel}`}
                    aria-label={`${t('shell.statusLabel')}: ${statusLabel}`}
                  />
                  <div className="min-w-0">
                    <div className="truncate text-sm font-medium leading-tight">
                      {bot.name}
                    </div>
                    <div
                      className={cn(
                        'truncate font-mono text-2xs leading-tight mt-0.5',
                        selected ? 'opacity-80' : 'text-muted-foreground'
                      )}
                    >
                      @{bot.slug}
                    </div>
                  </div>
                </div>

                <div className="flex shrink-0 items-center gap-1">
                  {counts.runningWorkers > 0 && (
                    <span
                      data-testid={`bot-running-badge-${bot.id}`}
                      title={t('sidebar.runningBadge', {
                        count: counts.runningWorkers,
                      })}
                      aria-label={t('sidebar.runningBadge', {
                        count: counts.runningWorkers,
                      })}
                      className={cn(
                        'inline-flex h-5 items-center gap-1 rounded-full px-1.5 text-2xs font-medium',
                        selected
                          ? 'bg-[var(--surface-control)]'
                          : 'bg-[hsl(var(--info)/0.16)] text-[var(--status-info-text)]'
                      )}
                    >
                      <Cpu className="h-2.5 w-2.5" aria-hidden="true" />
                      {counts.runningWorkers}
                    </span>
                  )}

                  {counts.needsYouItems > 0 && (
                    <span
                      data-testid={`bot-needs-you-badge-${bot.id}`}
                      title={t('sidebar.needsAttentionBadge', {
                        count: counts.needsYouItems,
                      })}
                      aria-label={t('sidebar.needsAttentionBadge', {
                        count: counts.needsYouItems,
                      })}
                      className="inline-flex h-5 items-center gap-1 rounded-full bg-[hsl(var(--warning)/0.18)] px-1.5 text-2xs font-medium text-[var(--status-warning-text)]"
                    >
                      <AlertTriangle
                        className="h-2.5 w-2.5"
                        aria-hidden="true"
                      />
                      {counts.needsYouItems}
                    </span>
                  )}
                </div>
              </button>
            );
          })
        )}
      </div>

      {!onOpenCreate && (
        <CreateBotDialog
          open={createOpen}
          onOpenChange={setCreateOpen}
          onCreated={handleCreated}
        />
      )}
    </aside>
  );
}
