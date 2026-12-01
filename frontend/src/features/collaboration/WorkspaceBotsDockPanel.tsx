import {
  useCallback,
  useEffect,
  useMemo,
  useState,
  type DragEvent,
  type KeyboardEvent,
  type MouseEvent,
} from 'react';
import { useTranslation } from 'react-i18next';
import {
  AlertTriangle,
  Bell,
  BellOff,
  Bot,
  CalendarClock,
  Check,
  Clock,
  Copy,
  Cpu,
  Eye,
  EyeOff,
  Filter,
  MessageSquare,
  MessageSquarePlus,
  Pencil,
  Pin,
  PinOff,
  Plus,
  Search,
  Star,
  Tag,
  Trash2,
  Type,
  UserMinus,
  Zap,
} from 'lucide-react';
import type { BotRecord, GroupSpaceV2Record } from 'shared/types';
import { AgentIcon, getAgentName } from '@/components/agents/AgentIcon';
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
  useBotV2Api,
  useCreateBotMutation,
  useDeleteBotMutation,
  useNewBotChatSessionMutation,
  useUpdateBotMutation,
} from '@/features/bots/api';
import {
  SPACE_TAG_PRESETS,
  deriveFallbackGroupAvatars,
  deriveMemberBotAvatar,
  getBotAvatar,
  getGroupTagConfig,
  getGroupTagHue,
  getSupervisorBotId,
  getUnreadCount,
  isDefaultMasterBootstrapped,
  markDefaultMasterBootstrapped,
  markThreadRead,
  markThreadUnread,
  saveBotAvatar,
  saveGroupTag,
  serializeBotAvatarJson,
  setSupervisorBotId,
  useBotAvatarVersion,
  useSupervisorBotId,
  type MemberBotAvatarConfig,
} from '@/features/bots/api/botAvatarStore';
import { translateGroupGovernanceShort } from '@/features/bots/api/botFormatters';
import { DeleteBotDialog } from '@/features/bots/shell/BotLifecycleDialogs';
import { CreateBotDialog } from '@/features/bots/shell/CreateBotDialog';
import { CollaborationGlobalSearchModal } from '@/features/collaboration/CollaborationGlobalSearchModal';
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
import { CONTACT_ROW_MENU_COPY } from '@/features/collaboration/contactRowMenu';
import { GroupAvatar } from '@/features/collaboration/GroupAvatar';
import {
  DEFAULT_MASTER_BOT_AVATAR,
  MemberBotAvatar,
  MemberBotAvatarPicker,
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
  useGlobalGroupDetailsMap,
  useGlobalGroups,
  useUpdateGlobalGroup,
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

type InlineRenameState =
  | {
      kind: 'bot';
      id: string;
      name: string;
      avatar: MemberBotAvatarConfig;
    }
  | {
      kind: 'group';
      id: string;
      name: string;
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

function formatCompactAge(iso: string | null | undefined): string {
  const ts = parseTimestamp(iso);
  if (!ts) return '';
  const diffSec = Math.max(0, Math.floor((Date.now() - ts) / 1000));
  if (diffSec < 60) return 'now';
  const diffMin = Math.floor(diffSec / 60);
  if (diffMin < 60) return `${diffMin}m`;
  const diffHour = Math.floor(diffMin / 60);
  if (diffHour < 24) return `${diffHour}h`;
  const diffDay = Math.floor(diffHour / 24);
  if (diffDay < 30) return `${diffDay}d`;
  const diffMonth = Math.floor(diffDay / 30);
  return `${diffMonth}mo`;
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

async function copyTextToClipboard(text: string): Promise<void> {
  if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(text);
      return;
    } catch {
      // Fall through to execCommand fallback
    }
  }
  if (typeof document !== 'undefined') {
    const textarea = document.createElement('textarea');
    textarea.value = text;
    textarea.setAttribute('readonly', '');
    textarea.style.position = 'fixed';
    textarea.style.opacity = '0';
    document.body.appendChild(textarea);
    textarea.select();
    try {
      document.execCommand('copy');
    } catch {
      // Ignore copy failure
    }
    document.body.removeChild(textarea);
  }
}

export default function WorkspaceBotsDockPanel() {
  const { t } = useTranslation('bots');
  const panelActions = useOptionalPanelActionsContext();
  const botApi = useBotV2Api();
  const storeVersion = useBotAvatarVersion();
  const storedSupervisorId = useSupervisorBotId();

  const {
    data: bots = [],
    isLoading: loadingBots,
    isSuccess: isBotsSuccess,
  } = useBotsQuery();
  const { data: groups = [], isLoading: loadingGroups } = useGlobalGroups();
  const { mutateAsync: createBotAsync } = useCreateBotMutation();
  const updateBotMutation = useUpdateBotMutation();
  const { mutate: updateBotMutate } = updateBotMutation;
  const deleteBotMutation = useDeleteBotMutation();
  const { mutateAsync: startNewBotSessionAsync } = useNewBotChatSessionMutation();
  const updateGroupMutation = useUpdateGlobalGroup();
  const deleteGroupMutation = useDeleteGlobalGroup();
  const userSystem = useOptionalUserSystem();

  const botIds = useMemo(() => bots.map((bot) => bot.id), [bots]);
  const groupIds = useMemo(() => groups.map((group) => group.id), [groups]);
  const botById = useMemo(
    () => new Map(bots.map((bot) => [bot.id, bot])),
    [bots]
  );
  const groupDetailsById = useGlobalGroupDetailsMap(groupIds);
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
  const [groupDropTargetId, setGroupDropTargetId] = useState<string | null>(
    null
  );
  const [inlineRename, setInlineRename] = useState<InlineRenameState | null>(
    null
  );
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
        : (bots.find((bot) => bot.isSupervisor === true) ?? null),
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
        if (!existingMaster.isSupervisor) {
          updateBotMutate({
            botId: existingMaster.id,
            request: {
              name: null,
              defaultAgentId: null,
              defaultModel: null,
              isSupervisor: true,
              status: null,
            },
          });
        }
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
          avatarJson: serializeBotAvatarJson(DEFAULT_MASTER_BOT_AVATAR),
          isSupervisor: true,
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
    updateBotMutate,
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
    (
      bot: BotRecord,
      options?: {
        initialSection?: 'tasks' | 'files' | 'details' | 'customize' | null;
        initialTaskCreateKind?: 'event' | 'schedule' | null;
        forceSection?: boolean;
      }
    ) => {
      markThreadRead(`bot:${bot.id}`);
      setActiveTarget({ type: 'bot', id: bot.id });
      const params: Record<string, unknown> = {
        targetType: 'bot',
        botId: bot.id,
        spaceId: null,
        initialSection: options?.initialSection ?? null,
        initialTaskCreateKind: options?.initialTaskCreateKind ?? null,
      };
      if (options?.initialTaskCreateKind) {
        params.createTaskNonce = Date.now();
      }
      if (options?.forceSection || options?.initialSection !== undefined) {
        params.sectionNonce = Date.now();
      }
      panelActions?.openOrFocusPanel(
        PANEL_IDS.COLLABORATION_SPACE,
        bot.name,
        params
      );
    },
    [panelActions]
  );

  const openGroup = useCallback(
    (group: GroupSpaceV2Record) => {
      markThreadRead(`group:${group.id}`);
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

  const handleCopyBotThreadId = useCallback(
    async (bot: BotRecord) => {
      try {
        const ensured = await botApi.ensureBotChat(bot.id);
        await copyTextToClipboard(ensured.conversationId || bot.id);
      } catch {
        await copyTextToClipboard(bot.id);
      }
    },
    [botApi]
  );

  const handleCopyGroupThreadId = useCallback(async (group: GroupSpaceV2Record) => {
    await copyTextToClipboard(group.id);
  }, []);

  const beginRenameBot = useCallback(
    (bot: BotRecord) => {
      setInlineRename({
        kind: 'bot',
        id: bot.id,
        name: bot.name,
        avatar: getBotAvatar(bot.id, bot.name, storeVersion),
      });
    },
    [storeVersion]
  );

  const beginRenameGroup = useCallback((group: GroupSpaceV2Record) => {
    setInlineRename({
      kind: 'group',
      id: group.id,
      name: group.name,
    });
  }, []);

  const commitInlineRename = useCallback(async () => {
    if (!inlineRename) return;
    const trimmed = inlineRename.name.trim();
    if (!trimmed) {
      setInlineRename(null);
      return;
    }
    if (inlineRename.kind === 'bot') {
      const serializedAvatar = serializeBotAvatarJson(inlineRename.avatar);
      saveBotAvatar(inlineRename.id, inlineRename.avatar);
      const existing = botById.get(inlineRename.id);
      if (
        existing &&
        (trimmed !== existing.name || serializedAvatar !== (existing.avatarJson ?? ''))
      ) {
        try {
          await updateBotMutation.mutateAsync({
            botId: inlineRename.id,
            request: {
              name: trimmed !== existing.name ? trimmed : null,
              defaultAgentId: null,
              defaultModel: null,
              avatarJson: serializedAvatar,
              status: null,
            },
          });
        } catch {
          // Keep current state on error
        }
      }
    } else {
      const existing = groups.find((g) => g.id === inlineRename.id);
      if (existing && trimmed !== existing.name) {
        try {
          await updateGroupMutation.mutateAsync({
            groupId: inlineRename.id,
            name: trimmed,
          });
        } catch {
          // Keep current state on error
        }
      }
    }
    setInlineRename(null);
  }, [botById, groups, inlineRename, updateBotMutation, updateGroupMutation]);

  const handleInlineRenameKeyDown = useCallback(
    (event: KeyboardEvent<HTMLInputElement>) => {
      if (event.key === 'Enter') {
        event.preventDefault();
        void commitInlineRename();
      } else if (event.key === 'Escape') {
        event.preventDefault();
        setInlineRename(null);
      }
    },
    [commitInlineRename]
  );

  const resolveGroupMemberAvatars = useCallback(
    (group: GroupSpaceV2Record) => {
      const detail = groupDetailsById[group.id];
      if (detail && detail.memberships.length > 0) {
        return detail.memberships.slice(0, 4).map((membership) => {
          const memberBot = botById.get(membership.botId);
          return getBotAvatar(
            membership.botId,
            memberBot?.name ?? membership.botId,
            storeVersion
          );
        });
      }
      return deriveFallbackGroupAvatars(group.id, group.name);
    },
    [botById, groupDetailsById, storeVersion]
  );

  const { visibleEntries, hiddenEntries } = useMemo(() => {
    const all: DockListEntry[] = [
      ...groups.map((group) => ({
        kind: 'group' as const,
        key: `group:${group.id}`,
        id: group.id,
        name: group.name,
        slug: group.slug,
        updatedAt: group.lastMessageAt ?? group.updatedAt,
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
          updatedAt: bot.lastMessageAt ?? bot.updatedAt,
          bot,
        })),
    ];

    const matched = all.filter((entry) => {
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
    supervisorBot?.id,
    typeFilter,
  ]);

  const globalSearchResults = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    const results: Array<
      | { kind: 'bot'; bot: BotRecord; isSupervisor: boolean; subtitle: string }
      | { kind: 'group'; group: GroupSpaceV2Record; subtitle: string }
    > = [];

    const orderedBots = supervisorBot
      ? [supervisorBot, ...bots.filter((b) => b.id !== supervisorBot.id)]
      : bots;

    for (const bot of orderedBots) {
      const agentLabel = bot.defaultAgentId
        ? getAgentName(bot.defaultAgentId)
        : '';
      const haystack = [
        bot.name,
        bot.slug,
        bot.lastMessagePreview ?? '',
        bot.defaultModel ?? '',
        agentLabel,
      ]
        .join(' ')
        .toLowerCase();
      if (!q || haystack.includes(q)) {
        results.push({
          kind: 'bot',
          bot,
          isSupervisor: bot.id === supervisorBot?.id,
          subtitle:
            bot.lastMessagePreview?.trim() ||
            agentLabel ||
            `@${bot.slug}`,
        });
      }
    }

    for (const group of groups) {
      const detail = groupDetailsById[group.id];
      const memberNames = (detail?.memberships ?? [])
        .map((m) => botById.get(m.botId)?.name ?? m.botId)
        .filter(Boolean);
      const haystack = [
        group.name,
        group.slug,
        group.lastMessagePreview ?? '',
        ...memberNames,
      ]
        .join(' ')
        .toLowerCase();
      if (!q || haystack.includes(q)) {
        results.push({
          kind: 'group',
          group,
          subtitle:
            group.lastMessagePreview?.trim() ||
            (memberNames.length > 0
              ? memberNames.join(' · ')
              : translateGroupGovernanceShort(t, group.governanceMode)),
        });
      }
    }

    return results;
  }, [botById, bots, groupDetailsById, groups, searchQuery, supervisorBot, t]);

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
        setInlineRename(null);
      }
      return !prev;
    });
  };

  const toggleSelectBotForDelete = (botId: string) => {
    if (botId === supervisorBot?.id) return;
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

  const assignSupervisorBot = useCallback(
    (nextBotId: string | null) => {
      const previousSupervisorId = supervisorBot?.id ?? storedSupervisorId;
      setSupervisorBotId(nextBotId);
      if (nextBotId) {
        updateBotMutate({
          botId: nextBotId,
          request: {
            name: null,
            defaultAgentId: null,
            defaultModel: null,
            isSupervisor: true,
            status: null,
          },
        });
      } else if (previousSupervisorId) {
        updateBotMutate({
          botId: previousSupervisorId,
          request: {
            name: null,
            defaultAgentId: null,
            defaultModel: null,
            isSupervisor: false,
            status: null,
          },
        });
      }
    },
    [storedSupervisorId, supervisorBot?.id, updateBotMutate]
  );

  const handleStartNewBotConversation = useCallback(
    async (bot: BotRecord) => {
      try {
        await startNewBotSessionAsync(bot.id);
      } catch (error) {
        console.error(
          `[WorkspaceBotsDockPanel] failed to start new session for bot ${bot.id}:`,
          error
        );
      }
      openBot(bot, { initialSection: null, forceSection: true });
    },
    [openBot, startNewBotSessionAsync]
  );

  const handleSupervisorDrop = (event: DragEvent<HTMLDivElement>) => {
    event.preventDefault();
    event.stopPropagation();
    setIsSupervisorDropTarget(false);
    const droppedBotId =
      event.dataTransfer?.getData(BOT_DRAG_MIME) ||
      event.dataTransfer?.getData('text/plain');
    if (droppedBotId && bots.some((bot) => bot.id === droppedBotId)) {
      assignSupervisorBot(droppedBotId);
    }
  };

  const handleGroupDropBot = async (
    event: DragEvent<HTMLDivElement>,
    group: GroupSpaceV2Record
  ) => {
    event.preventDefault();
    event.stopPropagation();
    setGroupDropTargetId(null);
    const droppedBotId =
      event.dataTransfer?.getData(BOT_DRAG_MIME) ||
      event.dataTransfer?.getData('text/plain');
    if (!droppedBotId || !botById.has(droppedBotId)) return;
    const detail = groupDetailsById[group.id];
    const currentMembers = (detail?.memberships ?? []).map((m) => ({
      botId: m.botId,
      role: m.role,
    }));
    if (currentMembers.some((m) => m.botId === droppedBotId)) {
      return;
    }
    try {
      await updateGroupMutation.mutateAsync({
        groupId: group.id,
        members: [...currentMembers, { botId: droppedBotId, role: 'member' }],
      });
    } catch {
      // Ignore update errors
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
    const isUnread = getUnreadCount(entry.key, storeVersion) > 0;

    const items: ProductContextMenuItem[] = [
      {
        id: 'pin',
        label: isPinned ? CONTACT_ROW_MENU_COPY.unpin : CONTACT_ROW_MENU_COPY.pin,
        icon: isPinned ? PinOff : Pin,
        onSelect: () =>
          updateChrome((prev) => togglePinnedThread(prev, entry.key)),
      },
      {
        id: 'unread',
        label: isUnread
          ? CONTACT_ROW_MENU_COPY.markRead
          : CONTACT_ROW_MENU_COPY.markUnread,
        icon: isUnread ? BellOff : Bell,
        onSelect: () => {
          if (isUnread) {
            markThreadRead(entry.key);
          } else {
            markThreadUnread(entry.key);
          }
        },
      },
      { type: 'separator', id: 'sep-rename' },
      {
        id: 'rename',
        label:
          entry.kind === 'bot'
            ? CONTACT_ROW_MENU_COPY.renameAssistant
            : CONTACT_ROW_MENU_COPY.renameGroup,
        icon: Pencil,
        onSelect: () => {
          if (entry.kind === 'bot') {
            beginRenameBot(entry.bot);
          } else {
            beginRenameGroup(entry.group);
          }
        },
      },
      { type: 'separator', id: 'sep-copy' },
      {
        id: 'copy-id',
        label: CONTACT_ROW_MENU_COPY.copyThreadId,
        icon: Copy,
        onSelect: () => {
          if (entry.kind === 'bot') {
            void handleCopyBotThreadId(entry.bot);
          } else {
            void handleCopyGroupThreadId(entry.group);
          }
        },
      },
    ];

    if (entry.kind === 'bot') {
      items.push(
        { type: 'separator', id: 'sep-conversation' },
        {
          id: 'new-conversation',
          label: t('sidebar.newConversation'),
          icon: MessageSquarePlus,
          onSelect: () => void handleStartNewBotConversation(entry.bot),
        },
        { type: 'separator', id: 'sep-pulse' },
        {
          id: 'create-pulse-trigger',
          label: CONTACT_ROW_MENU_COPY.createPulseTrigger ?? t('sidebar.createEventTask'),
          icon: Zap,
          onSelect: () =>
            openBot(entry.bot, {
              initialSection: 'tasks',
              initialTaskCreateKind: 'event',
            }),
        },
        {
          id: 'schedule-pulse',
          label: CONTACT_ROW_MENU_COPY.schedulePulse ?? t('sidebar.createScheduleTask'),
          icon: CalendarClock,
          onSelect: () =>
            openBot(entry.bot, {
              initialSection: 'tasks',
              initialTaskCreateKind: 'schedule',
            }),
        },
        { type: 'separator', id: 'sep-supervisor' },
        {
          id: 'set-supervisor',
          label: t('sidebar.setAsSupervisor'),
          icon: Star,
          onSelect: () => assignSupervisorBot(entry.id),
        }
      );
    }

    items.push(
      { type: 'separator', id: 'sep-hide' },
      {
        id: 'hide',
        label: isHidden
          ? CONTACT_ROW_MENU_COPY.showInSidebar
          : CONTACT_ROW_MENU_COPY.hideFromSidebar,
        icon: isHidden ? Eye : EyeOff,
        onSelect: () =>
          updateChrome((prev) => toggleHiddenThread(prev, entry.key)),
      },
      {
        id: 'delete',
        label: CONTACT_ROW_MENU_COPY.delete,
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
    const threadKey = `bot:${bot.id}`;
    const isUnread = getUnreadCount(threadKey, storeVersion) > 0;

    setContextMenu({
      x: event.clientX,
      y: event.clientY,
      items: [
        {
          id: 'unread',
          label: isUnread
            ? CONTACT_ROW_MENU_COPY.markRead
            : CONTACT_ROW_MENU_COPY.markUnread,
          icon: isUnread ? BellOff : Bell,
          onSelect: () => {
            if (isUnread) {
              markThreadRead(threadKey);
            } else {
              markThreadUnread(threadKey);
            }
          },
        },
        { type: 'separator', id: 'sep-rename' },
        {
          id: 'rename',
          label: CONTACT_ROW_MENU_COPY.renameAssistant,
          icon: Pencil,
          onSelect: () => beginRenameBot(bot),
        },
        { type: 'separator', id: 'sep-copy' },
        {
          id: 'copy-id',
          label: CONTACT_ROW_MENU_COPY.copyThreadId,
          icon: Copy,
          onSelect: () => void handleCopyBotThreadId(bot),
        },
        { type: 'separator', id: 'sep-conversation' },
        {
          id: 'new-conversation',
          label: t('sidebar.newConversation'),
          icon: MessageSquarePlus,
          onSelect: () => void handleStartNewBotConversation(bot),
        },
        { type: 'separator', id: 'sep-pulse' },
        {
          id: 'create-pulse-trigger',
          label: CONTACT_ROW_MENU_COPY.createPulseTrigger ?? t('sidebar.createEventTask'),
          icon: Zap,
          onSelect: () =>
            openBot(bot, {
              initialSection: 'tasks',
              initialTaskCreateKind: 'event',
            }),
        },
        {
          id: 'schedule-pulse',
          label: CONTACT_ROW_MENU_COPY.schedulePulse ?? t('sidebar.createScheduleTask'),
          icon: CalendarClock,
          onSelect: () =>
            openBot(bot, {
              initialSection: 'tasks',
              initialTaskCreateKind: 'schedule',
            }),
        },
        { type: 'separator', id: 'sep-step-down' },
        {
          id: 'step-down-supervisor',
          label: CONTACT_ROW_MENU_COPY.stepDownSupervisor ?? t('sidebar.stepDownSupervisor'),
          icon: UserMinus,
          onSelect: () => assignSupervisorBot(null),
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

  const renderInlineRenameCard = (state: InlineRenameState) => (
    <div
      className="mx-1 my-1 flex flex-col gap-2 rounded-lg border border-[var(--border-subtle)] bg-[var(--surface-control)] p-2.5 shadow-sm"
      data-testid="collaboration-inline-rename-card"
    >
      <Input
        value={state.name}
        onChange={(event) =>
          setInlineRename((prev) =>
            prev ? { ...prev, name: event.target.value } : null
          )
        }
        onKeyDown={handleInlineRenameKeyDown}
        autoFocus
        aria-label={t('sidebar.renameInputAria')}
        className="h-7 text-xs"
      />
      {state.kind === 'bot' ? (
        <MemberBotAvatarPicker
          compact
          value={state.avatar}
          onChange={(nextAvatar) =>
            setInlineRename((prev) =>
              prev && prev.kind === 'bot' ? { ...prev, avatar: nextAvatar } : prev
            )
          }
        />
      ) : null}
      <div className="flex items-center justify-end gap-1.5">
        <Button
          type="button"
          variant="ghost"
          size="xs"
          onClick={() => setInlineRename(null)}
        >
          {t('common.cancel')}
        </Button>
        <Button
          type="button"
          variant="primary"
          size="xs"
          disabled={!state.name.trim()}
          onClick={() => void commitInlineRename()}
        >
          {t('common.save')}
        </Button>
      </div>
    </div>
  );

  const renderEntryRow = (entry: DockListEntry) => {
    const isPinned = chrome.pinned.includes(entry.key);
    const unreadCount = getUnreadCount(entry.key, storeVersion);
    const compactAge = formatCompactAge(entry.updatedAt);

    if (entry.kind === 'group') {
      const { group } = entry;
      const isRenaming =
        inlineRename?.kind === 'group' && inlineRename.id === group.id;
      if (isRenaming) {
        return (
          <div key={entry.key} className="collaboration-space" data-space-id={group.id}>
            {renderInlineRenameCard(inlineRename)}
          </div>
        );
      }

      const selected = isDeleteMode
        ? selectedDeleteGroupIds.has(group.id)
        : activeTarget?.type === 'group' && activeTarget.id === group.id;
      const tagConfig = getGroupTagConfig(group.id);
      const tagHue = getGroupTagHue(group.id, storeVersion);
      const modeLabel = translateGroupGovernanceShort(t, group.governanceMode);
      const memberAvatars = resolveGroupMemberAvatars(group);
      const memberCount = groupDetailsById[group.id]?.memberships.length;
      const isDropTarget = groupDropTargetId === group.id;

      return (
        <div
          key={entry.key}
          className={cn(
            'collaboration-space',
            isDropTarget && 'ring-1 ring-[hsl(var(--primary))] rounded-md'
          )}
          data-space-id={group.id}
          onDragOver={(event) => {
            if (isDeleteMode) return;
            event.preventDefault();
            if (event.dataTransfer) {
              event.dataTransfer.dropEffect = 'copy';
            }
            if (groupDropTargetId !== group.id) {
              setGroupDropTargetId(group.id);
            }
          }}
          onDragLeave={(event) => {
            if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
              setGroupDropTargetId((prev) => (prev === group.id ? null : prev));
            }
          }}
          onDrop={(event) => void handleGroupDropBot(event, group)}
          onContextMenu={(event) => openEntryContextMenu(event, entry)}
        >
          <div className="collaboration-space-row-outer">
            <div
              className={cn(
                'workspace-session-row collaboration-space-row relative flex-1 min-w-0',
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
                  avatars={memberAvatars}
                  tagHue={tagHue}
                  size={CONTACT_AVATAR_PX}
                />
                <span className="collaboration-member-title-group">
                  <span className="collaboration-contact-name-line">
                    <span className="workspace-session-title">
                      {group.name}
                    </span>
                    {typeof memberCount === 'number' && memberCount > 0 ? (
                      <span className="collaboration-contact-count workspace-session-group-count">
                        ({memberCount})
                      </span>
                    ) : null}
                    {isPinned ? (
                      <Pin
                        className="h-3 w-3 shrink-0 text-muted-foreground"
                        aria-hidden="true"
                      />
                    ) : null}
                  </span>
                  <span
                    className="collaboration-member-subtitle collaboration-member-last-message"
                    data-testid={`dock-group-last-message-${group.id}`}
                  >
                    {group.lastMessagePreview?.trim() || modeLabel}
                  </span>
                </span>
                {!isDeleteMode ? (
                  <span className="workspace-session-meta-idle collaboration-space-meta--hide-on-hover">
                    {compactAge ? (
                      <span className="workspace-session-age text-2xs text-muted-foreground">
                        {compactAge}
                      </span>
                    ) : null}
                    {unreadCount > 0 ? (
                      <span
                        className="collaboration-chat-unread"
                        data-testid={`dock-unread-group-${group.id}`}
                      >
                        {unreadCount > 99 ? '99+' : unreadCount}
                      </span>
                    ) : null}
                  </span>
                ) : null}
              </button>

              {!isDeleteMode ? (
                <div className="collaboration-space-hover-actions">
                  <Popover>
                    <PopoverTrigger asChild>
                      <Button
                        type="button"
                        size="icon"
                        variant="ghost"
                        className="collaboration-expand collaboration-edit-name-btn"
                        aria-label={t('capsule.customizeGroupTag')}
                        onClick={(event) => event.stopPropagation()}
                      >
                        <Tag className="h-3.5 w-3.5" aria-hidden="true" />
                      </Button>
                    </PopoverTrigger>
                    <PopoverContent
                      align="end"
                      className="w-44 p-2"
                      onClick={(event) => event.stopPropagation()}
                    >
                      <div className="flex flex-wrap gap-1.5">
                        {SPACE_TAG_PRESETS.map((preset) => {
                          const isCurrent = tagConfig?.colorId === preset.id;
                          return (
                            <button
                              key={preset.id}
                              type="button"
                              className={cn(
                                'collaboration-tag-swatch',
                                isCurrent && 'is-selected'
                              )}
                              onClick={() => {
                                const nextColorId = isCurrent ? null : preset.id;
                                saveGroupTag(group.id, nextColorId);
                                updateGroupMutation.mutate({
                                  groupId: group.id,
                                  tagHue: nextColorId,
                                });
                              }}
                            >
                              <span
                                className="collaboration-space-tag-dot"
                                style={{ backgroundColor: `hsl(${preset.hue})` }}
                                aria-hidden="true"
                              />
                              <span>{preset.label}</span>
                            </button>
                          );
                        })}
                      </div>
                    </PopoverContent>
                  </Popover>
                  <Button
                    type="button"
                    size="icon"
                    variant="ghost"
                    className="collaboration-expand collaboration-edit-name-btn"
                    aria-label={CONTACT_ROW_MENU_COPY.renameGroup}
                    onClick={(event) => {
                      event.stopPropagation();
                      beginRenameGroup(group);
                    }}
                  >
                    <Pencil className="h-3.5 w-3.5" aria-hidden="true" />
                  </Button>
                </div>
              ) : null}
            </div>
          </div>
        </div>
      );
    }

    const { bot } = entry;
    const isRenaming =
      inlineRename?.kind === 'bot' && inlineRename.id === bot.id;
    if (isRenaming) {
      return (
        <div key={entry.key} className="collaboration-chat-direct" data-chat-type="direct">
          {renderInlineRenameCard(inlineRename)}
        </div>
      );
    }

    const selected = isDeleteMode
      ? selectedDeleteBotIds.has(bot.id)
      : activeTarget?.type === 'bot' && activeTarget.id === bot.id;
    const counts = countsByBotId[bot.id] ?? {
      runningWorkers: 0,
      needsYouItems: 0,
    };
    const tone = botStatusTone(bot.status, counts.runningWorkers);
    const statusTitle =
      counts.runningWorkers > 0
        ? t('sidebar.runningBadge', { count: counts.runningWorkers })
        : bot.status === 'active'
          ? t('botStatus.active')
          : bot.status === 'paused'
            ? t('botStatus.paused')
            : t('botStatus.archived');
    const avatar = getBotAvatar(bot.id, bot.name, storeVersion);
    const lastMessagePreview = bot.lastMessagePreview?.trim() ?? '';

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
            event.dataTransfer.effectAllowed = 'copyMove';
          }
        }}
        onDragEnd={() => {
          setIsSupervisorDropTarget(false);
          setGroupDropTargetId(null);
        }}
        onContextMenu={(event) => openEntryContextMenu(event, entry)}
      >
        <div className="collaboration-member-row-outer">
          <div
            className={cn(
              'workspace-session-row collaboration-member-row relative flex-1 min-w-0',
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
                title={statusTitle}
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
                  title={statusTitle}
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
                {lastMessagePreview ? (
                  <span
                    className="collaboration-member-subtitle collaboration-member-last-message"
                    data-testid={`dock-bot-last-message-${bot.id}`}
                  >
                    {lastMessagePreview}
                  </span>
                ) : null}
              </span>
              {!isDeleteMode ? (
                <span className="workspace-session-meta-idle collaboration-member-meta--hide-on-hover">
                  {bot.defaultAgentId ? (
                    <AgentIcon
                      agent={bot.defaultAgentId}
                      className="h-3 w-3 shrink-0 opacity-70"
                    />
                  ) : null}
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
                  {unreadCount > 0 ? (
                    <span
                      className="collaboration-chat-unread"
                      data-testid={`dock-unread-bot-${bot.id}`}
                    >
                      {unreadCount > 99 ? '99+' : unreadCount}
                    </span>
                  ) : compactAge ? (
                    <span className="workspace-session-age text-2xs text-muted-foreground">
                      {compactAge}
                    </span>
                  ) : null}
                </span>
              ) : null}
            </button>

            {!isDeleteMode ? (
              <div className="collaboration-member-hover-actions">
                <Button
                  type="button"
                  size="icon"
                  variant="ghost"
                  className="collaboration-expand collaboration-edit-name-btn"
                  aria-label={CONTACT_ROW_MENU_COPY.renameAssistant}
                  onClick={(event) => {
                    event.stopPropagation();
                    beginRenameBot(bot);
                  }}
                >
                  <Pencil className="h-3.5 w-3.5" aria-hidden="true" />
                </Button>
              </div>
            ) : null}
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

    if (
      inlineRename?.kind === 'bot' &&
      inlineRename.id === supervisorBot.id
    ) {
      return (
        <div
          className="collaboration-supervisor-slot"
          data-supervisor-slot="true"
          data-testid="collaboration-supervisor-slot"
        >
          {renderInlineRenameCard(inlineRename)}
        </div>
      );
    }

    const supCounts = countsByBotId[supervisorBot.id] ?? {
      runningWorkers: 0,
      needsYouItems: 0,
    };
    const supUnread = getUnreadCount(`bot:${supervisorBot.id}`, storeVersion);
    const supBadgeTotal = supUnread + supCounts.needsYouItems;
    const supTone = botStatusTone(
      supervisorBot.status,
      supCounts.runningWorkers
    );
    const supSelected =
      !isDeleteMode &&
      activeTarget?.type === 'bot' &&
      activeTarget.id === supervisorBot.id;
    const supAvatar = getBotAvatar(
      supervisorBot.id,
      supervisorBot.name,
      storeVersion
    );

    return (
      <div
        className={cn(
          'collaboration-supervisor-slot group relative',
          supSelected && 'is-selected',
          isSupervisorDropTarget && 'is-drop-target',
          isDeleteMode && 'opacity-50'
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
          aria-current={supSelected ? 'true' : undefined}
          disabled={isDeleteMode}
          data-testid="collaboration-supervisor-button"
          onClick={() => {
            if (!isDeleteMode) {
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
            {supBadgeTotal > 0 ? (
              <span className="collaboration-supervisor-unread collaboration-chat-unread">
                {supBadgeTotal > 99 ? '99+' : supBadgeTotal}
              </span>
            ) : null}
          </span>
          <span className="collaboration-supervisor-name">
            {supervisorBot.name}
          </span>
        </button>
        {!isDeleteMode ? (
          <Button
            type="button"
            size="icon"
            variant="ghost"
            className="collaboration-expand collaboration-edit-name-btn absolute right-1 top-1 opacity-0 transition-opacity group-hover:opacity-100 focus-visible:opacity-100"
            aria-label={CONTACT_ROW_MENU_COPY.renameAssistant}
            onClick={(event) => {
              event.stopPropagation();
              beginRenameBot(supervisorBot);
            }}
          >
            <Pencil className="h-3.5 w-3.5" aria-hidden="true" />
          </Button>
        ) : null}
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

      {searchOpen ? (
        <CollaborationGlobalSearchModal
          query={searchQuery}
          onQueryChange={setSearchQuery}
          onClose={() => {
            setSearchOpen(false);
            setSearchQuery('');
          }}
          empty={globalSearchResults.length === 0}
        >
          {globalSearchResults.map((item) =>
            item.kind === 'bot' ? (
              <button
                key={`search-bot-${item.bot.id}`}
                type="button"
                className="collaboration-global-search-item"
                onClick={() => {
                  openBot(item.bot);
                  setSearchOpen(false);
                  setSearchQuery('');
                }}
              >
                <span className="collaboration-global-search-avatar">
                  <MemberBotAvatar
                    config={getBotAvatar(
                      item.bot.id,
                      item.bot.name,
                      storeVersion
                    )}
                    className="h-7 w-7"
                  />
                </span>
                <span className="collaboration-global-search-item-body">
                  <span className="collaboration-global-search-item-title">
                    {item.bot.name}
                    {item.isSupervisor ? ` · ${t('sidebar.supervisorRoleBadge')}` : ''}
                  </span>
                  <span className="text-2xs text-muted-foreground truncate">
                    {item.subtitle}
                  </span>
                </span>
              </button>
            ) : (
              <button
                key={`search-group-${item.group.id}`}
                type="button"
                className="collaboration-global-search-item"
                onClick={() => {
                  openGroup(item.group);
                  setSearchOpen(false);
                  setSearchQuery('');
                }}
              >
                <span className="collaboration-global-search-avatar">
                  <GroupAvatar
                    avatars={resolveGroupMemberAvatars(item.group)}
                    tagHue={getGroupTagHue(item.group.id, storeVersion)}
                    size={28}
                  />
                </span>
                <span className="collaboration-global-search-item-body">
                  <span className="collaboration-global-search-item-title">
                    {item.group.name}
                  </span>
                  <span className="text-2xs text-muted-foreground truncate">
                    {item.subtitle}
                  </span>
                </span>
              </button>
            )
          )}
        </CollaborationGlobalSearchModal>
      ) : null}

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
