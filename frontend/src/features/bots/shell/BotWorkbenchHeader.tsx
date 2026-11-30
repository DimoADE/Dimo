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
import { AgentIcon, getAgentName } from '@/components/agents/AgentIcon';
import { Button } from '@/components/ui/button';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { MemberBotAvatar } from '@/features/collaboration/MemberBotAvatar';
import '@/features/collaboration/collaboration.css';
import { cn } from '@/lib/utils';
import type { BotBadgeCounts, BotWorkbenchTabId } from '../api';
import { useBotAvatar } from '../api/botAvatarStore';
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
  const avatar = useBotAvatar(bot.id, bot.name);
  const statusMeta = BOT_STATUS_META[bot.status];
  const statusLabel = t(statusMeta.labelKey as never);
  const agentDisplay = bot.defaultAgentId
    ? getAgentName(bot.defaultAgentId)
    : null;

  return (
    <header className="flex flex-wrap items-center justify-between gap-3 border-b border-[var(--border-subtle)] bg-[var(--surface-panel-subtle)] px-4 py-2">
      <div className="flex min-w-0 items-center gap-2.5">
        <span
          className="relative inline-flex h-9 w-9 shrink-0 items-center justify-center"
          title={`${t('shell.statusLabel')}: ${statusLabel}`}
        >
          <MemberBotAvatar
            config={avatar}
            sessionActive={badgeCounts.runningWorkers > 0}
            className="h-9 w-9"
            data-testid={`bot-header-avatar-${bot.id}`}
          />
          <span
            className={cn(
              'absolute bottom-0 right-0 h-2.5 w-2.5 rounded-full ring-2 ring-[var(--surface-panel-subtle)]',
              statusMeta.dotClass
            )}
            aria-label={`${t('shell.statusLabel')}: ${statusLabel}`}
          />
        </span>

        <div className="min-w-0">
          <div className="flex items-center gap-2">
            <h1 className="truncate text-sm font-semibold text-foreground">
              {bot.name}
            </h1>
            {(agentDisplay || bot.defaultModel) && (
              <span className="hidden sm:inline-flex items-center gap-1.5 text-xs text-muted-foreground">
                {bot.defaultAgentId ? (
                  <AgentIcon
                    agent={bot.defaultAgentId}
                    className="h-3.5 w-3.5 shrink-0 opacity-85"
                  />
                ) : null}
                <span>
                  {agentDisplay && bot.defaultModel
                    ? t('shell.agentModelMeta', {
                        agent: agentDisplay,
                        model: bot.defaultModel,
                      })
                    : agentDisplay
                      ? agentDisplay
                      : bot.defaultModel}
                </span>
              </span>
            )}
          </div>
        </div>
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
