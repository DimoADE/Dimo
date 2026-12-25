import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { AlertTriangle, Bot, Cpu, Plus } from 'lucide-react';
import type { BotRecord } from 'shared/types';
import { Button } from '@/components/ui/button';
import { InlineMarkdownPreview } from '@/features/collaboration/InlineMarkdownPreview';
import {
  MemberBotAvatar,
  getBotNameColor,
} from '@/features/collaboration/MemberBotAvatar';
import { CONTACT_AVATAR_PX } from '@/features/collaboration/space/types';
import '@/features/collaboration/collaboration.css';
import { cn } from '@/lib/utils';
import { useBotsQuery, type BotBadgeCounts } from '../api';
import { getBotAvatar, useBotAvatarVersion } from '../api/botAvatarStore';
import { botStatusTone } from '../lib/botUiUtils';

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
  useBotAvatarVersion();
  const [createOpen, setCreateOpen] = useState(false);
  const botsQuery = useBotsQuery(undefined, { enabled: bots === undefined });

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
        'collaboration-bots-dock settings-sidebar flex h-full w-64 shrink-0 flex-col rounded-lg border border-[var(--border-subtle)] bg-[var(--surface-sidebar)] p-2.5',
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

      <div
        className="collaboration-space-list flex-1 overflow-y-auto space-y-0.5"
        data-overlay-scrollbar="off"
      >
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
            const counts = countsByBotId[bot.id] ?? {
              runningWorkers: 0,
              needsYouItems: 0,
            };
            const tone = botStatusTone(bot.status, counts.runningWorkers);
            const avatar = getBotAvatar(bot.id, bot.name);
            const nameColor = getBotNameColor(avatar);
            const lastMessagePreview = bot.lastMessagePreview?.trim() ?? '';

            return (
              <div key={bot.id} className="collaboration-member-row-outer">
                <div
                  className={cn(
                    'workspace-session-row collaboration-member-row flex-1 min-w-0',
                    selected && 'is-selected'
                  )}
                >
                  <button
                    type="button"
                    data-testid={`bot-sidebar-row-${bot.id}`}
                    aria-current={selected ? 'page' : undefined}
                    onClick={() => onSelectBot(bot)}
                    className="workspace-session-row-main collaboration-contact-row-main"
                  >
                    <span
                      className="workspace-session-icon"
                      style={{
                        width: CONTACT_AVATAR_PX,
                        height: CONTACT_AVATAR_PX,
                      }}
                      aria-hidden="true"
                    >
                      <MemberBotAvatar
                        config={avatar}
                        sessionActive={counts.runningWorkers > 0}
                      />
                      <span
                        className={cn(
                          'workspace-session-status',
                          `workspace-session-status--${tone}`
                        )}
                        data-status={tone}
                      />
                    </span>

                    <span className="collaboration-member-title-group">
                      <span className="collaboration-contact-name-line">
                        <span
                          className="collaboration-member-name"
                          style={nameColor ? { color: nameColor } : undefined}
                        >
                          {bot.name}
                        </span>
                      </span>
                      {lastMessagePreview ? (
                        <span className="collaboration-member-subtitle collaboration-member-last-message">
                          <InlineMarkdownPreview text={lastMessagePreview} />
                        </span>
                      ) : null}
                    </span>

                    <span className="flex shrink-0 items-center gap-1">
                      {counts.runningWorkers > 0 && (
                        <span
                          data-testid={`bot-running-badge-${bot.id}`}
                          title={t('sidebar.runningBadge', {
                            count: counts.runningWorkers,
                          })}
                          aria-label={t('sidebar.runningBadge', {
                            count: counts.runningWorkers,
                          })}
                          className="inline-flex h-5 items-center gap-1 rounded-full bg-[hsl(var(--info)/0.16)] px-1.5 text-2xs font-medium text-[var(--status-info-text)]"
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
                    </span>
                  </button>
                </div>
              </div>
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
