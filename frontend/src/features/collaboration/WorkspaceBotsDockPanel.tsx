import { useCallback, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
  AlertTriangle,
  Bot,
  Cpu,
  MessageSquare,
  Plus,
  Search,
  X,
} from 'lucide-react';
import type { BotRecord, GroupSpaceV2Record } from 'shared/types';
import { getAgentName } from '@/components/agents/AgentIcon';
import {
  SESSION_LIST_ACTION_BUTTON_CLASS,
  SESSION_LIST_ACTION_ICON_CLASS,
} from '@/components/kanban/session-hub/utils';
import { Button } from '@/components/ui/button';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { Input } from '@/components/ui/input';
import { useOptionalPanelActionsContext } from '@/contexts/PanelActionsContext';
import {
  useBotHostEvents,
  useBotsBadgeCounts,
  useBotsQuery,
} from '@/features/bots/api';
import {
  deriveFallbackGroupAvatars,
  deriveMemberBotAvatar,
  getBotAvatar,
  getGroupTagHue,
  useBotAvatarVersion,
} from '@/features/bots/api/botAvatarStore';
import { translateGroupGovernanceShort } from '@/features/bots/api/botFormatters';
import { CreateBotDialog } from '@/features/bots/shell/CreateBotDialog';
import { GroupAvatar } from '@/features/collaboration/GroupAvatar';
import { MemberBotAvatar } from '@/features/collaboration/MemberBotAvatar';
import { CONTACT_AVATAR_PX } from '@/features/collaboration/space/types';
import '@/features/collaboration/collaboration.css';
import { CreateGroupDialog } from '@/features/groups/CreateGroupDialog';
import { useGlobalGroups } from '@/features/groups/useGlobalGroups';
import { cn } from '@/lib/utils';
import { PANEL_IDS } from '@/stores/useLayoutStore';

type ActiveDockTarget =
  | { type: 'bot'; id: string }
  | { type: 'group'; id: string }
  | null;

function botStatusTone(
  status: BotRecord['status'],
  runningWorkers: number
): 'inprogress' | 'done' | 'todo' {
  if (runningWorkers > 0) return 'inprogress';
  if (status === 'active') return 'done';
  return 'todo';
}

export default function WorkspaceBotsDockPanel() {
  const { t } = useTranslation('bots');
  const panelActions = useOptionalPanelActionsContext();
  useBotAvatarVersion();

  const { data: bots = [], isLoading: loadingBots } = useBotsQuery();
  const { data: groups = [], isLoading: loadingGroups } = useGlobalGroups();

  const botIds = useMemo(() => bots.map((bot) => bot.id), [bots]);
  const countsByBotId = useBotsBadgeCounts(botIds);
  useBotHostEvents();

  const [activeTarget, setActiveTarget] = useState<ActiveDockTarget>(null);
  const [createBotOpen, setCreateBotOpen] = useState(false);
  const [createGroupOpen, setCreateGroupOpen] = useState(false);
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState('');

  const normalizedQuery = searchQuery.trim().toLowerCase();

  const visibleBots = useMemo(() => {
    if (!normalizedQuery) return bots;
    return bots.filter(
      (bot) =>
        bot.name.toLowerCase().includes(normalizedQuery) ||
        bot.slug.toLowerCase().includes(normalizedQuery)
    );
  }, [bots, normalizedQuery]);

  const visibleGroups = useMemo(() => {
    if (!normalizedQuery) return groups;
    return groups.filter(
      (group) =>
        group.name.toLowerCase().includes(normalizedQuery) ||
        group.slug.toLowerCase().includes(normalizedQuery)
    );
  }, [groups, normalizedQuery]);

  const openBot = useCallback(
    (bot: BotRecord) => {
      setActiveTarget({ type: 'bot', id: bot.id });
      panelActions?.openOrFocusPanel(PANEL_IDS.COLLABORATION_SPACE, bot.name, {
        targetType: 'bot',
        botId: bot.id,
        spaceId: null,
      });
    },
    [panelActions]
  );

  const openGroup = useCallback(
    (group: GroupSpaceV2Record) => {
      setActiveTarget({ type: 'group', id: group.id });
      panelActions?.openOrFocusPanel(
        PANEL_IDS.COLLABORATION_SPACE,
        group.name,
        {
          targetType: 'group',
          spaceId: group.id,
          botId: null,
        }
      );
    },
    [panelActions]
  );

  const isEmptyAll =
    !loadingBots && !loadingGroups && bots.length === 0 && groups.length === 0;

  return (
    <div
      className="collaboration-bots-dock flex h-full min-h-0 w-full flex-col overflow-hidden"
      data-testid="workspace-bots-dock-panel"
    >
      <aside className="collaboration-pane" aria-label={t('sidebar.title')}>
        <div className="collaboration-pane-body session-hub-list-body collaboration-pane-list-container">
          <div className="collaboration-top-toolbar flex w-full min-w-0 shrink-0 flex-nowrap items-center justify-between gap-2 overflow-hidden px-1 py-0.5">
            {searchOpen ? (
              <div className="flex w-full min-w-0 items-center gap-1">
                <Input
                  value={searchQuery}
                  onChange={(event) => setSearchQuery(event.target.value)}
                  placeholder={t('sidebar.searchPlaceholder')}
                  aria-label={t('sidebar.searchPlaceholder')}
                  className="h-7 min-w-0 flex-1 px-2 text-xs"
                  autoFocus
                />
                <Button
                  type="button"
                  size="icon"
                  variant="ghost"
                  className={SESSION_LIST_ACTION_BUTTON_CLASS}
                  aria-label={t('common.close')}
                  onClick={() => {
                    setSearchQuery('');
                    setSearchOpen(false);
                  }}
                >
                  <X className={SESSION_LIST_ACTION_ICON_CLASS} />
                </Button>
              </div>
            ) : (
              <div className="ml-auto flex min-w-0 flex-nowrap items-center justify-end gap-1">
                <Button
                  type="button"
                  size="icon"
                  variant="ghost"
                  data-testid="collaboration-global-search-button"
                  className={SESSION_LIST_ACTION_BUTTON_CLASS}
                  aria-label={t('common.search')}
                  onClick={() => setSearchOpen(true)}
                >
                  <Search className={SESSION_LIST_ACTION_ICON_CLASS} />
                </Button>

                <DropdownMenu>
                  <DropdownMenuTrigger asChild>
                    <Button
                      type="button"
                      size="icon"
                      variant="ghost"
                      className={SESSION_LIST_ACTION_BUTTON_CLASS}
                      aria-label={t('sidebar.createMenu')}
                    >
                      <Plus className={SESSION_LIST_ACTION_ICON_CLASS} />
                    </Button>
                  </DropdownMenuTrigger>
                  <DropdownMenuContent
                    align="end"
                    onCloseAutoFocus={(event) => event.preventDefault()}
                  >
                    <DropdownMenuItem onSelect={() => setCreateBotOpen(true)}>
                      <Bot className="size-3.5 shrink-0" aria-hidden="true" />
                      <span>{t('sidebar.newBot')}</span>
                    </DropdownMenuItem>
                    <DropdownMenuItem onSelect={() => setCreateGroupOpen(true)}>
                      <MessageSquare
                        className="size-3.5 shrink-0"
                        aria-hidden="true"
                      />
                      <span>{t('groups.newGroup')}</span>
                    </DropdownMenuItem>
                  </DropdownMenuContent>
                </DropdownMenu>
              </div>
            )}
          </div>

          <div className="collaboration-space-list">
            {loadingBots && loadingGroups ? (
              <p className="px-2 py-3 text-xs text-muted-foreground">
                {t('sidebar.loading')}
              </p>
            ) : isEmptyAll ? (
              <div className="collaboration-empty-actions px-3 text-center">
                <MemberBotAvatar
                  config={deriveMemberBotAvatar('dimo-welcome')}
                  className="h-12 w-12"
                />
                <p className="text-xs font-medium text-foreground">
                  {t('sidebar.emptyTitle')}
                </p>
                <p className="text-2xs leading-relaxed text-muted-foreground">
                  {t('sidebar.emptyHint')}
                </p>
                <Button
                  type="button"
                  variant="primary"
                  size="xs"
                  className="mt-1"
                  onClick={() => setCreateBotOpen(true)}
                >
                  <Plus className="h-3 w-3" aria-hidden="true" />
                  {t('sidebar.createFirst')}
                </Button>
              </div>
            ) : (
              <>
                {visibleGroups.map((group) => {
                  const selected =
                    activeTarget?.type === 'group' &&
                    activeTarget.id === group.id;
                  const tagHue = getGroupTagHue(group.id);
                  const modeLabel = translateGroupGovernanceShort(
                    t,
                    group.governanceMode
                  );
                  const fallbackAvatars =
                    bots.length > 0
                      ? bots
                          .slice(0, 3)
                          .map((b) => getBotAvatar(b.id, b.name))
                      : deriveFallbackGroupAvatars(group.id, group.name);

                  return (
                    <div
                      key={group.id}
                      className="collaboration-space"
                      data-space-id={group.id}
                    >
                      <div className="collaboration-space-row-outer">
                        <div
                          className={cn(
                            'workspace-session-row collaboration-space-row flex-1 min-w-0',
                            selected && 'is-selected'
                          )}
                        >
                          <button
                            type="button"
                            data-testid={`dock-group-row-${group.id}`}
                            aria-current={selected ? 'true' : undefined}
                            aria-label={group.name}
                            onClick={() => openGroup(group)}
                            className="workspace-session-row-main collaboration-space-header-main collaboration-contact-row-main"
                          >
                            <GroupAvatar
                              avatars={fallbackAvatars}
                              tagHue={tagHue}
                              size={CONTACT_AVATAR_PX}
                            />
                            <span className="collaboration-member-title-group">
                              <span className="collaboration-contact-name-line">
                                <span className="workspace-session-title">
                                  {group.name}
                                </span>
                              </span>
                              <span className="collaboration-member-subtitle collaboration-member-last-message">
                                {modeLabel}
                              </span>
                            </span>
                          </button>
                        </div>
                      </div>
                    </div>
                  );
                })}

                {visibleBots.map((bot) => {
                  const selected =
                    activeTarget?.type === 'bot' && activeTarget.id === bot.id;
                  const counts = countsByBotId[bot.id] ?? {
                    runningWorkers: 0,
                    needsYouItems: 0,
                  };
                  const tone = botStatusTone(bot.status, counts.runningWorkers);
                  const avatar = getBotAvatar(bot.id, bot.name);
                  const subtitle = bot.defaultModel
                    ? bot.defaultModel
                    : bot.defaultAgentId
                      ? getAgentName(bot.defaultAgentId)
                      : `@${bot.slug}`;

                  return (
                    <div
                      key={bot.id}
                      className="collaboration-chat-direct"
                      data-chat-type="direct"
                    >
                      <div className="collaboration-member-row-outer">
                        <div
                          className={cn(
                            'workspace-session-row collaboration-member-row flex-1 min-w-0',
                            selected && 'is-selected'
                          )}
                        >
                          <button
                            type="button"
                            data-testid={`dock-bot-row-${bot.id}`}
                            aria-current={selected ? 'true' : undefined}
                            aria-label={bot.name}
                            onClick={() => openBot(bot)}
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
                                data-testid={`dock-bot-avatar-${bot.id}`}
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
                                <span className="collaboration-member-name">
                                  {bot.name}
                                </span>
                              </span>
                              <span className="collaboration-member-subtitle collaboration-member-last-message">
                                {subtitle}
                              </span>
                            </span>
                            {(counts.runningWorkers > 0 ||
                              counts.needsYouItems > 0) && (
                              <span className="flex shrink-0 items-center gap-1">
                                {counts.runningWorkers > 0 && (
                                  <span
                                    title={t('sidebar.runningBadge', {
                                      count: counts.runningWorkers,
                                    })}
                                    aria-label={t('sidebar.runningBadge', {
                                      count: counts.runningWorkers,
                                    })}
                                    className="inline-flex h-4 items-center gap-0.5 rounded-full bg-[hsl(var(--info)/0.16)] px-1.5 text-2xs font-medium text-[var(--status-info-text)]"
                                  >
                                    <Cpu
                                      className="h-2.5 w-2.5"
                                      aria-hidden="true"
                                    />
                                    {counts.runningWorkers}
                                  </span>
                                )}
                                {counts.needsYouItems > 0 && (
                                  <span
                                    title={t('sidebar.needsAttentionBadge', {
                                      count: counts.needsYouItems,
                                    })}
                                    aria-label={t(
                                      'sidebar.needsAttentionBadge',
                                      {
                                        count: counts.needsYouItems,
                                      }
                                    )}
                                    className="inline-flex h-4 items-center gap-0.5 rounded-full bg-[hsl(var(--warning)/0.18)] px-1.5 text-2xs font-medium text-[var(--status-warning-text)]"
                                  >
                                    <AlertTriangle
                                      className="h-2.5 w-2.5"
                                      aria-hidden="true"
                                    />
                                    {counts.needsYouItems}
                                  </span>
                                )}
                              </span>
                            )}
                          </button>
                        </div>
                      </div>
                    </div>
                  );
                })}
              </>
            )}
          </div>
        </div>
      </aside>

      <CreateBotDialog
        open={createBotOpen}
        onOpenChange={setCreateBotOpen}
        onCreated={openBot}
      />

      <CreateGroupDialog
        open={createGroupOpen}
        onOpenChange={setCreateGroupOpen}
        availableBots={bots}
        onCreated={(detail) => openGroup(detail.group)}
      />
    </div>
  );
}
