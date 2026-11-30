import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type MutableRefObject,
} from 'react';
import { useTranslation } from 'react-i18next';
import { useInRouterContext, useNavigate } from 'react-router-dom';
import {
  AlertTriangle,
  Bot,
  Cpu,
  ExternalLink,
  Plus,
  Users,
} from 'lucide-react';
import type { BotRecord, GroupSpaceV2Record } from 'shared/types';
import { Button } from '@/components/ui/button';
import { useOptionalPanelActionsContext } from '@/contexts/PanelActionsContext';
import {
  useBotHostEvents,
  useBotsBadgeCounts,
  useBotsQuery,
} from '@/features/bots/api';
import { BOT_STATUS_META } from '@/features/bots/items-workers/statusMeta';
import { CreateBotDialog } from '@/features/bots/shell/CreateBotDialog';
import { CreateGroupDialog } from '@/features/groups/CreateGroupDialog';
import { useGlobalGroups } from '@/features/groups/useGlobalGroups';
import { paths } from '@/lib/paths';
import { cn } from '@/lib/utils';
import { PANEL_IDS } from '@/stores/useLayoutStore';

type ActiveDockTarget =
  | { type: 'bot'; id: string }
  | { type: 'group'; id: string }
  | null;

function OpenFullWorkbenchButton({ label }: { label: string }) {
  const navigate = useNavigate();
  return (
    <Button
      type="button"
      variant="ghost"
      size="icon"
      className="h-6 w-6 text-muted-foreground hover:text-foreground"
      aria-label={label}
      title={label}
      onClick={() => navigate(paths.bots())}
    >
      <ExternalLink className="h-3.5 w-3.5" aria-hidden="true" />
    </Button>
  );
}

function RouterAwareNavigateBridge({
  navigateRef,
}: {
  navigateRef: MutableRefObject<((to: string) => void) | null>;
}) {
  const navigate = useNavigate();
  useEffect(() => {
    navigateRef.current = navigate;
    return () => {
      navigateRef.current = null;
    };
  }, [navigate, navigateRef]);
  return null;
}

export default function WorkspaceBotsDockPanel() {
  const { t } = useTranslation('bots');
  const inRouter = useInRouterContext();
  const panelActions = useOptionalPanelActionsContext();
  const navigateRef = useRef<((to: string) => void) | null>(null);

  const { data: bots = [], isLoading: loadingBots } = useBotsQuery();
  const { data: groups = [], isLoading: loadingGroups } = useGlobalGroups();

  const botIds = useMemo(() => bots.map((bot) => bot.id), [bots]);
  const countsByBotId = useBotsBadgeCounts(botIds);
  useBotHostEvents();

  const [activeTarget, setActiveTarget] = useState<ActiveDockTarget>(null);
  const [createBotOpen, setCreateBotOpen] = useState(false);
  const [createGroupOpen, setCreateGroupOpen] = useState(false);

  const openBot = useCallback(
    (bot: BotRecord) => {
      setActiveTarget({ type: 'bot', id: bot.id });
      if (panelActions) {
        panelActions.openOrFocusPanel(PANEL_IDS.COLLABORATION_SPACE, bot.name, {
          targetType: 'bot',
          botId: bot.id,
          spaceId: null,
        });
      } else {
        navigateRef.current?.(paths.bot(bot.id));
      }
    },
    [panelActions]
  );

  const openGroup = useCallback(
    (group: GroupSpaceV2Record) => {
      setActiveTarget({ type: 'group', id: group.id });
      if (panelActions) {
        panelActions.openOrFocusPanel(
          PANEL_IDS.COLLABORATION_SPACE,
          group.name,
          {
            targetType: 'group',
            spaceId: group.id,
            botId: null,
          }
        );
      } else {
        navigateRef.current?.(paths.group(group.id));
      }
    },
    [panelActions]
  );

  return (
    <div
      className="flex h-full min-h-0 w-full flex-col overflow-hidden"
      data-testid="workspace-bots-dock-panel"
    >
      {inRouter && !panelActions && (
        <RouterAwareNavigateBridge navigateRef={navigateRef} />
      )}

      <header className="flex shrink-0 items-center justify-between gap-2 border-b border-[var(--border-subtle)] px-3 py-2">
        <div className="flex min-w-0 items-center gap-1.5 text-xs font-semibold text-foreground">
          <Bot
            className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
            aria-hidden="true"
          />
          <span className="truncate">{t('sidebar.title')}</span>
          {bots.length > 0 && (
            <span className="rounded-full bg-[var(--surface-control)] px-1.5 py-0.5 text-2xs font-medium text-muted-foreground">
              {bots.length}
            </span>
          )}
        </div>

        <div className="flex shrink-0 items-center gap-0.5">
          <Button
            type="button"
            variant="ghost"
            size="icon"
            className="h-6 w-6 text-muted-foreground hover:text-foreground"
            aria-label={t('sidebar.newBot')}
            title={t('sidebar.newBot')}
            onClick={() => setCreateBotOpen(true)}
          >
            <Plus className="h-3.5 w-3.5" aria-hidden="true" />
          </Button>
          {inRouter && (
            <OpenFullWorkbenchButton label={t('sidebar.openFullWorkbench')} />
          )}
        </div>
      </header>

      <div className="min-h-0 flex-1 overflow-y-auto px-2 py-2">
        <section aria-label={t('sidebar.title')}>
          {loadingBots ? (
            <p className="px-2 py-3 text-xs text-muted-foreground">
              {t('sidebar.loading')}
            </p>
          ) : bots.length === 0 ? (
            <div className="flex flex-col items-center px-3 py-6 text-center">
              <div className="mb-2.5 flex h-9 w-9 items-center justify-center rounded-lg bg-[var(--surface-control)] text-muted-foreground">
                <Bot className="h-4 w-4" aria-hidden="true" />
              </div>
              <p className="text-xs font-medium text-foreground">
                {t('sidebar.emptyTitle')}
              </p>
              <p className="mt-1 text-2xs leading-relaxed text-muted-foreground">
                {t('sidebar.emptyHint')}
              </p>
              <Button
                type="button"
                variant="primary"
                size="xs"
                className="mt-3"
                onClick={() => setCreateBotOpen(true)}
              >
                <Plus className="h-3 w-3" aria-hidden="true" />
                {t('sidebar.createFirst')}
              </Button>
            </div>
          ) : (
            <div className="space-y-0.5">
              {bots.map((bot) => {
                const selected =
                  activeTarget?.type === 'bot' && activeTarget.id === bot.id;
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
                    data-testid={`dock-bot-row-${bot.id}`}
                    aria-current={selected ? 'true' : undefined}
                    onClick={() => openBot(bot)}
                    className={cn(
                      'flex w-full items-center justify-between gap-2 rounded-md px-2 py-1.5 text-left transition-colors duration-[120ms] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)]',
                      selected
                        ? 'bg-[var(--surface-control)] text-foreground'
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
                        <div className="truncate text-xs font-medium leading-snug">
                          {bot.name}
                        </div>
                        <div className="truncate font-mono text-2xs leading-tight text-muted-foreground">
                          @{bot.slug}
                        </div>
                      </div>
                    </div>

                    <div className="flex shrink-0 items-center gap-1">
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
                          <Cpu className="h-2.5 w-2.5" aria-hidden="true" />
                          {counts.runningWorkers}
                        </span>
                      )}

                      {counts.needsYouItems > 0 && (
                        <span
                          title={t('sidebar.needsAttentionBadge', {
                            count: counts.needsYouItems,
                          })}
                          aria-label={t('sidebar.needsAttentionBadge', {
                            count: counts.needsYouItems,
                          })}
                          className="inline-flex h-4 items-center gap-0.5 rounded-full bg-[hsl(var(--warning)/0.18)] px-1.5 text-2xs font-medium text-[var(--status-warning-text)]"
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
              })}
            </div>
          )}
        </section>

        <section
          aria-label={t('groups.title')}
          className="mt-3 border-t border-[var(--border-subtle)] pt-3"
        >
          <div className="mb-1 flex items-center justify-between gap-2 px-1.5">
            <div className="flex min-w-0 items-center gap-1.5 text-2xs font-medium text-muted-foreground">
              <Users className="h-3 w-3 shrink-0" aria-hidden="true" />
              <span className="truncate">{t('groups.title')}</span>
              {groups.length > 0 && (
                <span className="rounded-full bg-[var(--surface-control)] px-1.5 py-0.5 text-2xs">
                  {groups.length}
                </span>
              )}
            </div>
            <Button
              type="button"
              variant="ghost"
              size="icon"
              className="h-5 w-5 text-muted-foreground hover:text-foreground"
              aria-label={t('groups.newGroup')}
              title={t('groups.newGroup')}
              onClick={() => setCreateGroupOpen(true)}
            >
              <Plus className="h-3 w-3" aria-hidden="true" />
            </Button>
          </div>

          {loadingGroups ? (
            <p className="px-2 py-2 text-2xs text-muted-foreground">
              {t('groups.loading')}
            </p>
          ) : groups.length === 0 ? (
            <p className="px-2 py-2 text-2xs text-muted-foreground">
              {t('groups.emptyTitle')}
            </p>
          ) : (
            <div className="space-y-0.5">
              {groups.map((group) => {
                const selected =
                  activeTarget?.type === 'group' &&
                  activeTarget.id === group.id;
                return (
                  <button
                    key={group.id}
                    type="button"
                    data-testid={`dock-group-row-${group.id}`}
                    aria-current={selected ? 'true' : undefined}
                    onClick={() => openGroup(group)}
                    className={cn(
                      'flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left transition-colors duration-[120ms] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)]',
                      selected
                        ? 'bg-[var(--surface-control)] text-foreground'
                        : 'text-foreground hover:bg-[var(--surface-control-hover)]'
                    )}
                  >
                    <Users
                      className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
                      aria-hidden="true"
                    />
                    <div className="min-w-0 flex-1">
                      <div className="truncate text-xs font-medium leading-snug">
                        {group.name}
                      </div>
                      <div className="truncate font-mono text-2xs leading-tight text-muted-foreground">
                        @{group.slug}
                      </div>
                    </div>
                  </button>
                );
              })}
            </div>
          )}
        </section>
      </div>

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
