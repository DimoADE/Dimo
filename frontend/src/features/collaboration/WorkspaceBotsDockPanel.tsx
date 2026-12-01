import {
  useCallback,
  useEffect,
  useMemo,
  useState,
  type DragEvent,
  type MouseEvent,
} from 'react';
import { useTranslation } from 'react-i18next';
import {
  AlertTriangle,
  Bot,
  Check,
  Clock,
  Cpu,
  Eye,
  EyeOff,
  Filter,
  MessageSquare,
  Pin,
  PinOff,
  Plus,
  Search,
  Star,
  Tag,
  Trash2,
  Type,
  UserMinus,
  X,
} from 'lucide-react';
import type { BotRecord, GroupSpaceV2Record } from 'shared/types';
import { getAgentName } from '@/components/agents/AgentIcon';
import { useOptionalUserSystem } from '@/components/ConfigProvider';
import { ProductContextMenu } from '@/components/context-menu/ProductContextMenu';
import type { ProductContextMenuItem } from '@/components/context-menu/contextMenuTypes';
import {
  SESSION_LIST_ACTION_BUTTON_CLASS,
  SESSION_LIST_ACTION_ICON_CLASS,
} from '@/components/kanban/session-hub/utils';
import { ShellNavPanelDragHandle } from '@/components/layout/ShellNavPanelDragHandle';
import { Button } from '@/components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { Input } from '@/components/ui/input';
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from '@/components/ui/popover';
import {
  PRODUCT_MENU_CONTENT_CLASS,
  PRODUCT_MENU_ITEM_CLASS,
} from '@/components/ui/product-menu-classes';
import { SessionListDeleteControl } from '@/components/workspace-session-list/SessionListDeleteControl';
import { useOptionalPanelActionsContext } from '@/contexts/PanelActionsContext';
import {
  useBotHostEvents,
  useBotsBadgeCounts,
  useBotsQuery,
  useCreateBotMutation,
  useDeleteBotMutation,
} from '@/features/bots/api';
import {
  deriveFallbackGroupAvatars,
  deriveMemberBotAvatar,
  getBotAvatar,
  getGroupTagHue,
  getSupervisorBotId,
  isDefaultMasterBootstrapped,
  markDefaultMasterBootstrapped,
  saveBotAvatar,
  setSupervisorBotId,
  useBotAvatarVersion,
  useSupervisorBotId,
} from '@/features/bots/api/botAvatarStore';
import { translateGroupGovernanceShort } from '@/features/bots/api/botFormatters';
import { DeleteBotDialog } from '@/features/bots/shell/BotLifecycleDialogs';
import { CreateBotDialog } from '@/features/bots/shell/CreateBotDialog';
import {
  cycleTypeFilter,
  readContactChrome,
  toggleHiddenThread,
  togglePinnedThread,
  writeContactChrome,
  type ContactChromeState,
  type ContactListSort,
  type ContactTypeFilter,
} from '@/features/collaboration/contactChrome';
import { GroupAvatar } from '@/features/collaboration/GroupAvatar';
import {
  DEFAULT_MASTER_BOT_AVATAR,
  MemberBotAvatar,
} from '@/features/collaboration/MemberBotAvatar';
import {
  DEFAULT_MASTER_BOT_NAME,
  DEFAULT_MASTER_BOT_PERSONA_PROMPT,
} from '@/features/collaboration/spaceModel';
import { CONTACT_AVATAR_PX } from '@/features/collaboration/space/types';
import '@/features/collaboration/collaboration.css';
import { CreateGroupDialog } from '@/features/groups/CreateGroupDialog';
import {
  useDeleteGlobalGroup,
  useGlobalGroups,
} from '@/features/groups/useGlobalGroups';
import { canonicalSessionAgentId } from '@/lib/sessionQueryCache';
import { cn } from '@/lib/utils';
import { PANEL_IDS } from '@/stores/useLayoutStore';

const DOCK_CHROME_SCOPE = 'global-bot-v2';
const BOT_DRAG_MIME = 'application/x-dimo-bot-id';
let masterBootstrapInFlight: Promise<void> | null = null;

type ActiveDockTarget =
  | { type: 'bot'; id: string }
  | { type: 'group'; id: string }
  | null;

type DockListEntry =
  | {
      kind: 'group';
      key: string;
      id: string;
      name: string;
      slug: string;
      updatedAt: string;
      group: GroupSpaceV2Record;
    }
  | {
      kind: 'bot';
      key: string;
      id: string;
      name: string;
      slug: string;
      updatedAt: string;
      bot: BotRecord;
    };

function botStatusTone(
  status: BotRecord['status'],
  runningWorkers: number
): 'inprogress' | 'done' | 'todo' {
  if (runningWorkers > 0) return 'inprogress';
  if (status === 'active') return 'done';
  return 'todo';
}

function parseTimestamp(value: string | null | undefined): number {
  const parsed = Date.parse(value ?? '');
  return Number.isFinite(parsed) ? parsed : 0;
}

function compareEntriesByName(
  left: DockListEntry,
  right: DockListEntry
): number {
  return left.name.localeCompare(right.name, 'zh-CN');
}

function sortEntries(
  entries: DockListEntry[],
  sort: ContactListSort
): DockListEntry[] {
  if (sort === 'name') {
    return [...entries].sort(compareEntriesByName);
  }
  if (sort === 'activity') {
    return [...entries].sort((left, right) => {
      const delta =
        parseTimestamp(right.updatedAt) - parseTimestamp(left.updatedAt);
      return delta !== 0 ? delta : compareEntriesByName(left, right);
    });
  }
  return entries;
}

export default function WorkspaceBotsDockPanel() {
  const { t } = useTranslation('bots');
  const panelActions = useOptionalPanelActionsContext();
  const avatarVersion = useBotAvatarVersion();
  const storedSupervisorId = useSupervisorBotId();

  const {
    data: bots = [],
    isLoading: loadingBots,
    isSuccess: isBotsSuccess,
  } = useBotsQuery();
  const { data: groups = [], isLoading: loadingGroups } = useGlobalGroups();
  const { mutateAsync: createBotAsync } = useCreateBotMutation();
  const deleteBotMutation = useDeleteBotMutation();
  const deleteGroupMutation = useDeleteGlobalGroup();
  const userSystem = useOptionalUserSystem();

  const botIds = useMemo(() => bots.map((bot) => bot.id), [bots]);
  const countsByBotId = useBotsBadgeCounts(botIds);
  useBotHostEvents();

  const [activeTarget, setActiveTarget] = useState<ActiveDockTarget>(null);
  const [createBotOpen, setCreateBotOpen] = useState(false);
  const [createGroupOpen, setCreateGroupOpen] = useState(false);
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState('');
  const [listSort, setListSort] = useState<ContactListSort>('activity');
  const [typeFilter, setTypeFilter] = useState<ContactTypeFilter>('group');
  const [chrome, setChrome] = useState<ContactChromeState>(() =>
    readContactChrome(DOCK_CHROME_SCOPE)
  );
  const [isDeleteMode, setIsDeleteMode] = useState(false);
  const [selectedDeleteBotIds, setSelectedDeleteBotIds] = useState<Set<string>>(
    () => new Set()
  );
  const [selectedDeleteGroupIds, setSelectedDeleteGroupIds] = useState<
    Set<string>
  >(() => new Set());
  const [isDeletingBatch, setIsDeletingBatch] = useState(false);
  const [isSupervisorDropTarget, setIsSupervisorDropTarget] = useState(false);
  const [contextMenu, setContextMenu] = useState<{
    x: number;
    y: number;
    items: ProductContextMenuItem[];
  } | null>(null);
  const [deleteBotTarget, setDeleteBotTarget] = useState<BotRecord | null>(
    null
  );
  const [deleteGroupTarget, setDeleteGroupTarget] =
    useState<GroupSpaceV2Record | null>(null);

  const supervisorBot = useMemo(
    () =>
      storedSupervisorId
        ? (bots.find((bot) => bot.id === storedSupervisorId) ?? null)
        : null,
    [bots, storedSupervisorId]
  );

  // Clear stale supervisor ID if the bot was removed externally
  useEffect(() => {
    if (!loadingBots && storedSupervisorId && !supervisorBot && bots.length > 0) {
      setSupervisorBotId(null);
    }
  }, [bots.length, loadingBots, storedSupervisorId, supervisorBot]);

  // Auto-seed V1's default Master Supervisor Bot once per installation
  useEffect(() => {
    if (
      loadingBots ||
      !isBotsSuccess ||
      isDefaultMasterBootstrapped() ||
      masterBootstrapInFlight
    ) {
      return;
    }

    const existingMaster = bots.find(
      (bot) =>
        bot.slug.toLowerCase() === 'master' ||
        bot.name.trim().toLowerCase() === DEFAULT_MASTER_BOT_NAME.toLowerCase()
    );
    if (existingMaster) {
      markDefaultMasterBootstrapped();
      saveBotAvatar(existingMaster.id, DEFAULT_MASTER_BOT_AVATAR);
      if (!getSupervisorBotId()) {
        setSupervisorBotId(existingMaster.id);
      }
      return;
    }

    const rawExecutor = userSystem?.config?.executor_profile?.executor ?? '';
    const defaultAgentId =
      (rawExecutor ? canonicalSessionAgentId(rawExecutor) : '') || null;

    masterBootstrapInFlight = (async () => {
      try {
        const created = await createBotAsync({
          name: DEFAULT_MASTER_BOT_NAME,
          slug: 'master',
          defaultAgentId,
          defaultModel: null,
          soulMarkdown: DEFAULT_MASTER_BOT_PERSONA_PROMPT,
          memoryMarkdown: null,
        });
        if (created?.id) {
          markDefaultMasterBootstrapped();
          saveBotAvatar(created.id, DEFAULT_MASTER_BOT_AVATAR);
          if (!getSupervisorBotId()) {
            setSupervisorBotId(created.id);
          }
        }
      } catch {
        // Leave unbootstrapped so the next mount can retry once backend is ready
      } finally {
        masterBootstrapInFlight = null;
      }
    })();
  }, [
    bots,
    createBotAsync,
    isBotsSuccess,
    loadingBots,
    userSystem?.config?.executor_profile?.executor,
  ]);

  const updateChrome = useCallback(
    (updater: (prev: ContactChromeState) => ContactChromeState) => {
      setChrome((prev) => {
        const next = updater(prev);
        writeContactChrome(DOCK_CHROME_SCOPE, next);
        return next;
      });
    },
    []
  );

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

  const normalizedQuery = searchQuery.trim().toLowerCase();

  const { visibleEntries, hiddenEntries } = useMemo(() => {
    const all: DockListEntry[] = [
      ...groups.map((group) => ({
        kind: 'group' as const,
        key: `group:${group.id}`,
        id: group.id,
        name: group.name,
        slug: group.slug,
        updatedAt: group.updatedAt,
        group,
      })),
      ...bots
        .filter((bot) => bot.id !== supervisorBot?.id)
        .map((bot) => ({
          kind: 'bot' as const,
          key: `bot:${bot.id}`,
          id: bot.id,
          name: bot.name,
          slug: bot.slug,
          updatedAt: bot.updatedAt,
          bot,
        })),
    ];

    const matched = all.filter((entry) => {
      if (normalizedQuery) {
        const matchesQuery =
          entry.name.toLowerCase().includes(normalizedQuery) ||
          entry.slug.toLowerCase().includes(normalizedQuery);
        if (!matchesQuery) return false;
      }
      if (listSort === 'type') {
        const expectedKind = typeFilter === 'group' ? 'group' : 'bot';
        if (entry.kind !== expectedKind) return false;
      }
      return true;
    });

    const hiddenSet = new Set(chrome.hidden);
    const byKey = new Map(matched.map((entry) => [entry.key, entry]));
    const pinned: DockListEntry[] = [];
    const pinnedSet = new Set<string>();
    for (const key of chrome.pinned) {
      if (hiddenSet.has(key)) continue;
      const entry = byKey.get(key);
      if (entry) {
        pinned.push(entry);
        pinnedSet.add(key);
      }
    }

    const hidden: DockListEntry[] = [];
    const unpinned: DockListEntry[] = [];
    for (const entry of matched) {
      if (hiddenSet.has(entry.key)) {
        hidden.push(entry);
      } else if (!pinnedSet.has(entry.key)) {
        unpinned.push(entry);
      }
    }

    return {
      visibleEntries: [...pinned, ...sortEntries(unpinned, listSort)],
      hiddenEntries: sortEntries(hidden, 'name'),
    };
  }, [
    bots,
    chrome.hidden,
    chrome.pinned,
    groups,
    listSort,
    normalizedQuery,
    supervisorBot?.id,
    typeFilter,
  ]);

  const hasActiveFilter = listSort !== 'activity';
  const selectedDeleteCount =
    selectedDeleteBotIds.size + selectedDeleteGroupIds.size;

  const handleToggleDeleteMode = () => {
    setIsDeleteMode((prev) => {
      if (prev) {
        setSelectedDeleteBotIds(new Set());
        setSelectedDeleteGroupIds(new Set());
      } else {
        setSearchOpen(false);
        setSearchQuery('');
      }
      return !prev;
    });
  };

  const toggleSelectBotForDelete = (botId: string) => {
    setSelectedDeleteBotIds((prev) => {
      const next = new Set(prev);
      if (next.has(botId)) next.delete(botId);
      else next.add(botId);
      return next;
    });
  };

  const toggleSelectGroupForDelete = (groupId: string) => {
    setSelectedDeleteGroupIds((prev) => {
      const next = new Set(prev);
      if (next.has(groupId)) next.delete(groupId);
      else next.add(groupId);
      return next;
    });
  };

  const handleConfirmBatchDelete = async () => {
    if (selectedDeleteCount === 0 || isDeletingBatch) return;
    setIsDeletingBatch(true);
    try {
      const botDeletes = [...selectedDeleteBotIds].map(async (botId) => {
        await deleteBotMutation.mutateAsync({ botId, deleteHomeDir: false });
        if (storedSupervisorId === botId) {
          setSupervisorBotId(null);
        }
      });
      const groupDeletes = [...selectedDeleteGroupIds].map((groupId) =>
        deleteGroupMutation.mutateAsync({ groupId, deleteHomeDir: false })
      );
      await Promise.allSettled([...botDeletes, ...groupDeletes]);
      setSelectedDeleteBotIds(new Set());
      setSelectedDeleteGroupIds(new Set());
      setIsDeleteMode(false);
    } finally {
      setIsDeletingBatch(false);
    }
  };

  const handleSupervisorDragOver = (event: DragEvent<HTMLDivElement>) => {
    event.preventDefault();
    event.stopPropagation();
    if (event.dataTransfer) {
      event.dataTransfer.dropEffect = 'move';
    }
    if (!isSupervisorDropTarget) {
      setIsSupervisorDropTarget(true);
    }
  };

  const handleSupervisorDragLeave = (event: DragEvent<HTMLDivElement>) => {
    if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
      setIsSupervisorDropTarget(false);
    }
  };

  const handleSupervisorDrop = (event: DragEvent<HTMLDivElement>) => {
    event.preventDefault();
    event.stopPropagation();
    setIsSupervisorDropTarget(false);
    const droppedBotId =
      event.dataTransfer?.getData(BOT_DRAG_MIME) ||
      event.dataTransfer?.getData('text/plain');
    if (droppedBotId && bots.some((bot) => bot.id === droppedBotId)) {
      setSupervisorBotId(droppedBotId);
    }
  };

  const openEntryContextMenu = (
    event: MouseEvent,
    entry: DockListEntry
  ) => {
    event.preventDefault();
    event.stopPropagation();
    const isPinned = chrome.pinned.includes(entry.key);
    const isHidden = chrome.hidden.includes(entry.key);

    const items: ProductContextMenuItem[] = [
      {
        id: 'pin',
        label: isPinned ? t('sidebar.unpin') : t('sidebar.pin'),
        icon: isPinned ? PinOff : Pin,
        onSelect: () =>
          updateChrome((prev) => togglePinnedThread(prev, entry.key)),
      },
    ];

    if (entry.kind === 'bot') {
      items.push({
        id: 'set-supervisor',
        label: t('sidebar.setAsSupervisor'),
        icon: Star,
        onSelect: () => setSupervisorBotId(entry.id),
      });
    }

    items.push(
      { type: 'separator', id: 'sep-visibility' },
      {
        id: 'hide',
        label: isHidden
          ? t('sidebar.showInSidebar')
          : t('sidebar.hideFromSidebar'),
        icon: isHidden ? Eye : EyeOff,
        onSelect: () =>
          updateChrome((prev) => toggleHiddenThread(prev, entry.key)),
      },
      {
        id: 'delete',
        label: t('common.delete'),
        icon: Trash2,
        danger: true,
        onSelect: () => {
          if (entry.kind === 'bot') {
            setDeleteBotTarget(entry.bot);
          } else {
            setDeleteGroupTarget(entry.group);
          }
        },
      }
    );

    setContextMenu({ x: event.clientX, y: event.clientY, items });
  };

  const openSupervisorContextMenu = (event: MouseEvent, bot: BotRecord) => {
    event.preventDefault();
    event.stopPropagation();
    setContextMenu({
      x: event.clientX,
      y: event.clientY,
      items: [
        {
          id: 'step-down-supervisor',
          label: t('sidebar.stepDownSupervisor'),
          icon: UserMinus,
          onSelect: () => setSupervisorBotId(null),
        },
        { type: 'separator', id: 'sep-sup-delete' },
        {
          id: 'delete-supervisor',
          label: t('common.delete'),
          icon: Trash2,
          danger: true,
          onSelect: () => setDeleteBotTarget(bot),
        },
      ],
    });
  };

  const isEmptyAll =
    !loadingBots && !loadingGroups && bots.length === 0 && groups.length === 0;
  const hasSideToggle =
    typeof panelActions?.toggleWorkspaceSidebarSide === 'function';

  const renderDeleteCheckbox = (checked: boolean) => (
    <span
      className={cn(
        'flex h-4 w-4 shrink-0 items-center justify-center rounded border transition-colors',
        checked
          ? 'border-[hsl(var(--destructive))] bg-[hsl(var(--destructive))] text-[hsl(var(--destructive-foreground))]'
          : 'border-[var(--border-subtle)] bg-[var(--surface-content)]'
      )}
      aria-hidden="true"
    >
      {checked ? <Check className="h-3 w-3" /> : null}
    </span>
  );

  const renderEntryRow = (entry: DockListEntry) => {
    const isPinned = chrome.pinned.includes(entry.key);

    if (entry.kind === 'group') {
      const { group } = entry;
      const selected = isDeleteMode
        ? selectedDeleteGroupIds.has(group.id)
        : activeTarget?.type === 'group' && activeTarget.id === group.id;
      const tagHue = getGroupTagHue(group.id, avatarVersion);
      const modeLabel = translateGroupGovernanceShort(t, group.governanceMode);
      const fallbackAvatars =
        bots.length > 0
          ? bots.slice(0, 3).map((b) => getBotAvatar(b.id, b.name, avatarVersion))
          : deriveFallbackGroupAvatars(group.id, group.name);

      return (
        <div
          key={entry.key}
          className="collaboration-space"
          data-space-id={group.id}
          onContextMenu={(event) => openEntryContextMenu(event, entry)}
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
                aria-current={!isDeleteMode && selected ? 'true' : undefined}
                aria-pressed={isDeleteMode ? selected : undefined}
                aria-label={
                  isDeleteMode
                    ? t('sidebar.selectForDeleteAria', { name: group.name })
                    : group.name
                }
                onClick={() => {
                  if (isDeleteMode) {
                    toggleSelectGroupForDelete(group.id);
                  } else {
                    openGroup(group);
                  }
                }}
                className="workspace-session-row-main collaboration-space-header-main collaboration-contact-row-main"
              >
                {isDeleteMode ? renderDeleteCheckbox(selected) : null}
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
                    {isPinned ? (
                      <Pin
                        className="h-3 w-3 shrink-0 text-muted-foreground"
                        aria-hidden="true"
                      />
                    ) : null}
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
    }

    const { bot } = entry;
    const selected = isDeleteMode
      ? selectedDeleteBotIds.has(bot.id)
      : activeTarget?.type === 'bot' && activeTarget.id === bot.id;
    const counts = countsByBotId[bot.id] ?? {
      runningWorkers: 0,
      needsYouItems: 0,
    };
    const tone = botStatusTone(bot.status, counts.runningWorkers);
    const avatar = getBotAvatar(bot.id, bot.name, avatarVersion);
    const subtitle = bot.defaultModel
      ? bot.defaultModel
      : bot.defaultAgentId
        ? getAgentName(bot.defaultAgentId)
        : `@${bot.slug}`;

    return (
      <div
        key={entry.key}
        className="collaboration-chat-direct"
        data-chat-type="direct"
        draggable={!isDeleteMode}
        onDragStart={(event) => {
          if (isDeleteMode) return;
          event.dataTransfer?.setData(BOT_DRAG_MIME, bot.id);
          event.dataTransfer?.setData('text/plain', bot.id);
          if (event.dataTransfer) {
            event.dataTransfer.effectAllowed = 'move';
          }
        }}
        onDragEnd={() => setIsSupervisorDropTarget(false)}
        onContextMenu={(event) => openEntryContextMenu(event, entry)}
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
              aria-current={!isDeleteMode && selected ? 'true' : undefined}
              aria-pressed={isDeleteMode ? selected : undefined}
              aria-label={
                isDeleteMode
                  ? t('sidebar.selectForDeleteAria', { name: bot.name })
                  : bot.name
              }
              onClick={() => {
                if (isDeleteMode) {
                  toggleSelectBotForDelete(bot.id);
                } else {
                  openBot(bot);
                }
              }}
              className="workspace-session-row-main collaboration-contact-row-main"
            >
              {isDeleteMode ? renderDeleteCheckbox(selected) : null}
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
                  <span className="collaboration-member-name">{bot.name}</span>
                  {isPinned ? (
                    <Pin
                      className="h-3 w-3 shrink-0 text-muted-foreground"
                      aria-hidden="true"
                    />
                  ) : null}
                </span>
                <span className="collaboration-member-subtitle collaboration-member-last-message">
                  {subtitle}
                </span>
              </span>
              {!isDeleteMode &&
                (counts.runningWorkers > 0 || counts.needsYouItems > 0) && (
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
                  </span>
                )}
            </button>
          </div>
        </div>
      </div>
    );
  };

  const renderSupervisorSlot = () => {
    if (isEmptyAll) return null;

    if (!supervisorBot) {
      return (
        <div
          className={cn(
            'collaboration-supervisor-slot is-empty',
            isSupervisorDropTarget && 'is-drop-target'
          )}
          data-supervisor-slot="true"
          data-supervisor-empty="true"
          data-testid="collaboration-supervisor-slot"
          data-drop-state={isSupervisorDropTarget ? 'target' : undefined}
          onDragOver={handleSupervisorDragOver}
          onDragLeave={handleSupervisorDragLeave}
          onDrop={handleSupervisorDrop}
        >
          <span
            className="collaboration-supervisor-empty-avatar"
            aria-hidden="true"
          >
            <Bot className="h-5 w-5" />
          </span>
          <span className="collaboration-supervisor-empty-label">
            {t('sidebar.supervisorEmptyHint')}
          </span>
        </div>
      );
    }

    const supCounts = countsByBotId[supervisorBot.id] ?? {
      runningWorkers: 0,
      needsYouItems: 0,
    };
    const supTone = botStatusTone(
      supervisorBot.status,
      supCounts.runningWorkers
    );
    const supSelected = isDeleteMode
      ? selectedDeleteBotIds.has(supervisorBot.id)
      : activeTarget?.type === 'bot' && activeTarget.id === supervisorBot.id;
    const supAvatar = getBotAvatar(
      supervisorBot.id,
      supervisorBot.name,
      avatarVersion
    );

    return (
      <div
        className={cn(
          'collaboration-supervisor-slot',
          supSelected && 'is-selected',
          isSupervisorDropTarget && 'is-drop-target'
        )}
        data-supervisor-slot="true"
        data-testid="collaboration-supervisor-slot"
        data-drop-state={isSupervisorDropTarget ? 'target' : undefined}
        onDragOver={handleSupervisorDragOver}
        onDragLeave={handleSupervisorDragLeave}
        onDrop={handleSupervisorDrop}
        onContextMenu={(event) =>
          openSupervisorContextMenu(event, supervisorBot)
        }
      >
        <button
          type="button"
          className="collaboration-supervisor-card"
          aria-label={supervisorBot.name}
          aria-current={!isDeleteMode && supSelected ? 'true' : undefined}
          aria-pressed={isDeleteMode ? supSelected : undefined}
          data-testid="collaboration-supervisor-button"
          onClick={() => {
            if (isDeleteMode) {
              toggleSelectBotForDelete(supervisorBot.id);
            } else {
              openBot(supervisorBot);
            }
          }}
        >
          <span
            className="collaboration-supervisor-avatar-wrap workspace-session-icon"
            aria-hidden="true"
          >
            <MemberBotAvatar
              config={supAvatar}
              gaze="up-right"
              sessionActive={supCounts.runningWorkers > 0}
              className="collaboration-supervisor-avatar"
              data-testid={`dock-bot-avatar-${supervisorBot.id}`}
            />
            <span
              className={cn(
                'workspace-session-status',
                `workspace-session-status--${supTone}`
              )}
              data-status={supTone}
            />
            {supCounts.needsYouItems > 0 ? (
              <span className="collaboration-supervisor-unread collaboration-chat-unread">
                {supCounts.needsYouItems}
              </span>
            ) : null}
          </span>
          <span className="collaboration-supervisor-name">
            {supervisorBot.name}
          </span>
        </button>
      </div>
    );
  };

  return (
    <div
      className="collaboration-bots-dock flex h-full min-h-0 w-full flex-col overflow-hidden"
      data-testid="workspace-bots-dock-panel"
    >
      <aside className="collaboration-pane" aria-label={t('sidebar.title')}>
        <div className="collaboration-pane-body session-hub-list-body collaboration-pane-list-container">
          <div className="collaboration-top-toolbar flex w-full min-w-0 shrink-0 flex-nowrap items-center justify-between gap-2 overflow-hidden px-1 py-0.5">
            {isDeleteMode ? (
              <SessionListDeleteControl
                selectedCount={selectedDeleteCount}
                isDeleting={isDeletingBatch}
                selectLabel={t('sidebar.selectToDelete')}
                selectedCountLabel={t('sidebar.selectedDeleteCount', {
                  count: selectedDeleteCount,
                })}
                deleteLabel={t('sidebar.confirmBatchDelete')}
                deletingLabel={t('common.deleting')}
                cancelLabel={t('common.cancel')}
                onDelete={() => {
                  void handleConfirmBatchDelete();
                }}
                onCancel={handleToggleDeleteMode}
              />
            ) : searchOpen ? (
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
                    <DropdownMenuItem
                      onSelect={() => setCreateGroupOpen(true)}
                    >
                      <MessageSquare
                        className="size-3.5 shrink-0"
                        aria-hidden="true"
                      />
                      <span>{t('groups.newGroup')}</span>
                    </DropdownMenuItem>
                    <DropdownMenuItem onSelect={() => setCreateBotOpen(true)}>
                      <Bot className="size-3.5 shrink-0" aria-hidden="true" />
                      <span>{t('sidebar.newBot')}</span>
                    </DropdownMenuItem>
                  </DropdownMenuContent>
                </DropdownMenu>

                <Popover>
                  <PopoverTrigger asChild>
                    <Button
                      type="button"
                      size="icon"
                      variant="ghost"
                      data-testid="collaboration-filter-button"
                      className={cn(
                        SESSION_LIST_ACTION_BUTTON_CLASS,
                        hasActiveFilter && 'text-foreground'
                      )}
                      aria-label={t('sidebar.filterLabel')}
                    >
                      <Filter className={SESSION_LIST_ACTION_ICON_CLASS} />
                    </Button>
                  </PopoverTrigger>
                  <PopoverContent
                    align="end"
                    className={cn(PRODUCT_MENU_CONTENT_CLASS, 'w-44')}
                  >
                    {(
                      [
                        {
                          id: 'name' as const,
                          label: t('sidebar.filterByName'),
                          icon: Type,
                          active: listSort === 'name',
                          onSelect: () => {
                            setListSort('name');
                            setTypeFilter('group');
                          },
                        },
                        {
                          id: 'type' as const,
                          label: `${t('sidebar.filterByType')} · ${
                            typeFilter === 'group'
                              ? t('sidebar.filterTypeGroup')
                              : t('sidebar.filterTypeAssistant')
                          }`,
                          icon: Tag,
                          active: listSort === 'type',
                          onSelect: () => {
                            const next = cycleTypeFilter(listSort, typeFilter);
                            setListSort(next.sort);
                            setTypeFilter(next.typeFilter);
                          },
                        },
                        {
                          id: 'activity' as const,
                          label: t('sidebar.filterByActiveTime'),
                          icon: Clock,
                          active: listSort === 'activity',
                          onSelect: () => {
                            setListSort('activity');
                            setTypeFilter('group');
                          },
                        },
                      ] as const
                    ).map((option) => {
                      const OptionIcon = option.icon;
                      return (
                        <button
                          key={option.id}
                          type="button"
                          role="menuitem"
                          data-testid={`collaboration-filter-${option.id}`}
                          className={cn(
                            PRODUCT_MENU_ITEM_CLASS,
                            'w-full px-2.5 py-1.5'
                          )}
                          onClick={option.onSelect}
                        >
                          <OptionIcon
                            className="size-3.5 shrink-0"
                            aria-hidden="true"
                          />
                          <span className="min-w-0 flex-1 text-left">
                            {option.label}
                          </span>
                          {option.active ? (
                            <Check
                              className="size-3.5 shrink-0"
                              aria-hidden="true"
                            />
                          ) : null}
                        </button>
                      );
                    })}
                  </PopoverContent>
                </Popover>

                <Button
                  type="button"
                  size="icon"
                  variant="ghost"
                  data-testid="collaboration-batch-delete-button"
                  className={SESSION_LIST_ACTION_BUTTON_CLASS}
                  aria-label={t('sidebar.batchDeleteLabel')}
                  onClick={handleToggleDeleteMode}
                >
                  <Trash2 className={SESSION_LIST_ACTION_ICON_CLASS} />
                </Button>

                {hasSideToggle ? (
                  <ShellNavPanelDragHandle panelId={PANEL_IDS.BOTS} />
                ) : null}
              </div>
            )}
          </div>

          {renderSupervisorSlot()}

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
                {visibleEntries.map(renderEntryRow)}
                {hiddenEntries.length > 0 ? (
                  <section
                    className="collaboration-contact-section"
                    data-testid="collaboration-contact-section-hidden"
                  >
                    <div className="collaboration-contact-section-header">
                      <span className="collaboration-contact-section-name">
                        {t('sidebar.hiddenSection')}
                      </span>
                      <span className="collaboration-contact-section-count">
                        {hiddenEntries.length}
                      </span>
                    </div>
                    <div className="collaboration-contact-section-body">
                      {hiddenEntries.map(renderEntryRow)}
                    </div>
                  </section>
                ) : null}
              </>
            )}

            {contextMenu ? (
              <ProductContextMenu
                x={contextMenu.x}
                y={contextMenu.y}
                items={contextMenu.items}
                onClose={() => setContextMenu(null)}
                ariaLabel={t('sidebar.contactMenu')}
              />
            ) : null}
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

      {deleteBotTarget ? (
        <DeleteBotDialog
          bot={deleteBotTarget}
          open={Boolean(deleteBotTarget)}
          onOpenChange={(nextOpen) => {
            if (!nextOpen) setDeleteBotTarget(null);
          }}
          onDeleted={(deletedId) => {
            if (storedSupervisorId === deletedId) {
              setSupervisorBotId(null);
            }
            if (
              activeTarget?.type === 'bot' &&
              activeTarget.id === deletedId
            ) {
              setActiveTarget(null);
            }
            setDeleteBotTarget(null);
          }}
        />
      ) : null}

      <Dialog
        open={Boolean(deleteGroupTarget)}
        onOpenChange={(nextOpen) => {
          if (!nextOpen) setDeleteGroupTarget(null);
        }}
        className="max-w-[400px]"
      >
        <DialogHeader>
          <DialogTitle className="text-[14px] font-semibold">
            {deleteGroupTarget
              ? t('groups.members.confirmDeleteTitle', {
                  name: deleteGroupTarget.name,
                })
              : t('groups.members.deleteGroup')}
          </DialogTitle>
          <DialogDescription>
            {t('groups.members.confirmDeleteBody')}
          </DialogDescription>
        </DialogHeader>
        <DialogContent>
          <DialogFooter>
            <Button
              type="button"
              variant="secondary"
              size="sm"
              onClick={() => setDeleteGroupTarget(null)}
            >
              {t('common.cancel')}
            </Button>
            <Button
              type="button"
              variant="destructive"
              size="sm"
              disabled={deleteGroupMutation.isPending}
              onClick={() => {
                if (!deleteGroupTarget) return;
                const targetId = deleteGroupTarget.id;
                void deleteGroupMutation
                  .mutateAsync({ groupId: targetId, deleteHomeDir: false })
                  .then(() => {
                    if (
                      activeTarget?.type === 'group' &&
                      activeTarget.id === targetId
                    ) {
                      setActiveTarget(null);
                    }
                    setDeleteGroupTarget(null);
                  });
              }}
            >
              {deleteGroupMutation.isPending
                ? t('groups.members.deleting')
                : t('groups.members.confirmDeleteAction')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
