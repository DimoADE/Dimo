import { useTranslation } from 'react-i18next';
import {
  Archive,
  Brain,
  FolderOpen,
  Layers,
  MessageSquare,
  MoreHorizontal,
  Pause,
  Pencil,
  Play,
  Plug,
  Trash2,
  Zap,
} from 'lucide-react';
import type { BotRecord, BotStatus } from 'shared/types';
import { Button } from '@/components/ui/button';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { cn } from '@/lib/utils';
import type { BotBadgeCounts, BotWorkbenchTabId } from '../api';
import { BOT_STATUS_META } from '../items-workers/statusMeta';

const WORKBENCH_TABS: ReadonlyArray<{
  id: BotWorkbenchTabId;
  labelKey: string;
  icon: typeof MessageSquare;
}> = [
  { id: 'chat', labelKey: 'tabs.chat', icon: MessageSquare },
  { id: 'items', labelKey: 'tabs.items', icon: Layers },
  { id: 'files', labelKey: 'tabs.home', icon: FolderOpen },
  { id: 'memory', labelKey: 'tabs.memory', icon: Brain },
  { id: 'connectors', labelKey: 'tabs.connectors', icon: Plug },
  { id: 'automations', labelKey: 'tabs.automations', icon: Zap },
];

export interface BotWorkbenchHeaderProps {
  bot: BotRecord;
  currentTab: BotWorkbenchTabId;
  badgeCounts: BotBadgeCounts;
  isUpdating: boolean;
  onSelectTab: (tab: BotWorkbenchTabId) => void;
  onOpenEdit: () => void;
  onOpenDelete: () => void;
  onStatusChange: (status: BotStatus) => void;
}

export function BotWorkbenchHeader({
  bot,
  currentTab,
  badgeCounts,
  isUpdating,
  onSelectTab,
  onOpenEdit,
  onOpenDelete,
  onStatusChange,
}: BotWorkbenchHeaderProps) {
  const { t } = useTranslation('bots');
  const statusMeta = BOT_STATUS_META[bot.status];
  const statusLabel = t(statusMeta.labelKey as never);

  return (
    <header className="flex flex-wrap items-center justify-between gap-3 border-b border-[var(--border-subtle)] bg-[var(--surface-panel-subtle)] px-4 py-2.5">
      <div className="flex min-w-0 items-center gap-2.5">
        <span
          className={cn(
            'h-2.5 w-2.5 shrink-0 rounded-full',
            statusMeta.dotClass
          )}
          title={`${t('shell.statusLabel')}: ${statusLabel}`}
          aria-label={`${t('shell.statusLabel')}: ${statusLabel}`}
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
          <span className="hidden sm:inline-flex items-center gap-1 text-xs text-muted-foreground">
            {bot.defaultAgentId && bot.defaultModel
              ? t('shell.agentModelMeta', {
                  agent: bot.defaultAgentId,
                  model: bot.defaultModel,
                })
              : bot.defaultAgentId
                ? t('shell.agentDefaultModel', { agent: bot.defaultAgentId })
                : bot.defaultModel}
          </span>
        )}
      </div>

      <div className="flex flex-wrap items-center gap-1.5">
        <nav
          role="tablist"
          aria-label={t('shell.tabsAriaLabel')}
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
                onClick={() => onSelectTab(tab.id)}
                className={cn(
                  'inline-flex h-8 items-center gap-1.5 rounded-md px-2.5 text-xs font-medium transition-colors duration-[120ms] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)]',
                  selected
                    ? 'bg-[var(--surface-content)] text-foreground border border-[var(--border-subtle)]'
                    : 'text-muted-foreground hover:bg-[var(--surface-control)] hover:text-foreground border border-transparent'
                )}
              >
                <Icon className="h-3.5 w-3.5" aria-hidden="true" />
                <span>{t(tab.labelKey as never)}</span>
                {showAttention && (
                  <span className="rounded-full bg-[hsl(var(--warning)/0.18)] px-1.5 text-2xs font-medium text-[var(--status-warning-text)]">
                    {badgeCounts.needsYouItems > 0
                      ? badgeCounts.needsYouItems
                      : badgeCounts.runningWorkers}
                  </span>
                )}
              </button>
            );
          })}
        </nav>

        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button
              type="button"
              variant="ghost"
              size="icon"
              isIconOnly
              label={t('shell.moreActions')}
              data-testid="bot-actions-trigger"
            >
              <MoreHorizontal className="h-4 w-4" aria-hidden="true" />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end">
            <DropdownMenuItem onSelect={onOpenEdit}>
              <Pencil className="mr-2 h-3.5 w-3.5" aria-hidden="true" />
              {t('shell.editBot')}
            </DropdownMenuItem>
            {bot.status === 'active' ? (
              <DropdownMenuItem
                disabled={isUpdating}
                onSelect={() => onStatusChange('paused')}
              >
                <Pause className="mr-2 h-3.5 w-3.5" aria-hidden="true" />
                {t('shell.pauseBot')}
              </DropdownMenuItem>
            ) : (
              <DropdownMenuItem
                disabled={isUpdating}
                onSelect={() => onStatusChange('active')}
              >
                <Play className="mr-2 h-3.5 w-3.5" aria-hidden="true" />
                {t('shell.resumeBot')}
              </DropdownMenuItem>
            )}
            {bot.status !== 'archived' && (
              <DropdownMenuItem
                disabled={isUpdating}
                onSelect={() => onStatusChange('archived')}
              >
                <Archive className="mr-2 h-3.5 w-3.5" aria-hidden="true" />
                {t('shell.archiveBot')}
              </DropdownMenuItem>
            )}
            <DropdownMenuSeparator />
            <DropdownMenuItem
              className="text-[var(--status-danger-text)]"
              onSelect={onOpenDelete}
            >
              <Trash2 className="mr-2 h-3.5 w-3.5" aria-hidden="true" />
              {t('shell.deleteBot')}
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      </div>
    </header>
  );
}
