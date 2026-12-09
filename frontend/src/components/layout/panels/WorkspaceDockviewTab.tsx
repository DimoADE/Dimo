import React from 'react';
import { useTranslation } from 'react-i18next';
import { resolveBuiltinPanelTitle } from '@/lib/builtinPanelTitles';
import { type IDockviewPanelHeaderProps } from 'dockview-react';
import {
  Bot,
  ClipboardList,
  Columns3,
  File,
  FileDiff,
  FolderOpen,
  FolderTree,
  GitBranch,
  GitMerge,
  House,
  Image as ImageIcon,
  LayoutGrid,
  List,
  MessageSquare,
  MessagesSquare,
  NotebookPen,
  Puzzle,
  ScrollText,
  Search,
  SquareTerminal,
  X,
  type LucideIcon,
} from 'lucide-react';
import { panelRegistry } from '@dimoai/plugin-sdk';
import { contributionIconComponent } from '@/components/plugins/contributionIcon';
import FileIcon from '@/components/FileIcon';
import { cn } from '@/lib/utils';
import {
  extractSessionIdFromPanelId,
  ensureSessionTabSlot,
  useWorkspaceOpenSessionIds,
} from '@/lib/workspaceSessionTabSlots';
import { isEditorTerminalPanelId } from '@/lib/workspaceTerminalTabs';
import { PANEL_IDS, type PanelId } from '@/stores/useLayoutStore';
import { isSessionPanelId } from '@/utils/dockviewGroupPolicy';
import {
  confirmCloseWorkspacePanel,
  useIsWorkspacePanelDirty,
} from '@/components/panels/previewPanelDirty';
import { QueryClientContext } from '@tanstack/react-query';
import { useAppContextMenu } from '@/components/context-menu';
import {
  useWorkspaceEditorTabMenu,
  type WorkspaceTabContextMenuKind,
} from '@/components/layout/panels/workspaceTabContextMenu';
import { requestPreviewTabRefresh } from '@/utils/previewTabRefresh';
import { markReviewSessionViewed } from '@/lib/sessionQueryCache';
import {
  deriveFallbackGroupAvatars,
  getBotAvatar,
  useBotAvatar,
  useBotAvatarVersion,
  useGroupTagHue,
} from '@/features/bots/api/botAvatarStore';
import { GroupAvatar } from '@/features/collaboration/GroupAvatar';
import { MemberBotAvatar } from '@/features/collaboration/MemberBotAvatar';
import { parseCollaborationPanelId } from '@/features/collaboration/collaborationPanelId';
import type { GroupSpaceV2Detail } from '@/features/groups/useGlobalGroups';
import type { BotRecord } from 'shared/types';

const PLUGIN_PANEL_COMPONENT = 'plugin-panel';

export type WorkspaceDockviewTabProps = IDockviewPanelHeaderProps &
  React.HTMLAttributes<HTMLDivElement> & {
    hideClose?: boolean;
    closeActionOverride?: () => void;
  };

export interface WorkspaceTabParams {
  faviconUrl?: string | null;
  filePath?: string | null;
  imagePreviewId?: string | null;
  mode?: 'editor' | 'diff';
  icon?: string | null;
  sessionId?: string | null;
  workspaceId?: string | null;
  agentId?: string | null;
  tabId?: string | null;
  shell?: string | null;
  cwd?: string | null;
  targetType?: 'bot' | 'direct' | 'group' | null;
  botId?: string | null;
  spaceId?: string | null;
}

const PANEL_TAB_ICONS: Partial<Record<string, [LucideIcon, string]>> = {
  [PANEL_IDS.AI_CHAT]: [MessageSquare, 'chat'],
  [PANEL_IDS.COLLABORATION_SPACE]: [MessagesSquare, 'collaboration-space'],
  [PANEL_IDS.DIFFS]: [FileDiff, 'diff'],
  [PANEL_IDS.FILE_TREE]: [FolderTree, 'file-tree'],
  [PANEL_IDS.EXTERNAL_DIRECTORY]: [FolderOpen, 'external-directory'],
  [PANEL_IDS.GIT]: [GitBranch, 'git'],
  [PANEL_IDS.MERGE]: [GitMerge, 'merge'],
  [PANEL_IDS.KANBAN]: [Columns3, 'kanban'],
  [PANEL_IDS.LOGS]: [ScrollText, 'logs'],
  [PANEL_IDS.NOTES]: [NotebookPen, 'note'],
  [PANEL_IDS.SESSION_DETAILS]: [ClipboardList, 'session-details'],
  [PANEL_IDS.PROCESSES]: [List, 'processes'],
  [PANEL_IDS.SEARCH]: [Search, 'search'],
  [PANEL_IDS.SESSION_LIST]: [MessagesSquare, 'session-list'],
  [PANEL_IDS.TERMINAL]: [SquareTerminal, 'terminal'],
  [PANEL_IDS.WELCOME]: [House, 'welcome'],
  'space-collection': [LayoutGrid, 'space-collection'],
  'member-session': [Bot, 'member-session'],
};

function SessionTabMarkerBadge({
  marker,
}: {
  marker: { bar: string; hue?: string };
}) {
  return (
    <span
      className={cn(
        'workspace-tab-icon workspace-session-tab-marker h-2 w-2 shrink-0 rounded-full',
        marker.bar
      )}
      data-tab-icon="session-marker"
      data-testid="workspace-session-tab-marker"
      style={marker.hue ? { backgroundColor: `hsl(${marker.hue})` } : undefined}
      aria-hidden="true"
    />
  );
}

function BoundSessionTabMarker({ sessionId }: { sessionId: string }) {
  useWorkspaceOpenSessionIds();
  return <SessionTabMarkerBadge marker={ensureSessionTabSlot(sessionId)} />;
}

function BotTabAvatarIcon({
  botId,
  botName,
  className,
}: {
  botId: string;
  botName?: string | null;
  className?: string;
}) {
  const avatar = useBotAvatar(botId, botName || botId);
  return (
    <span
      className={cn(
        'workspace-tab-icon inline-flex h-4 w-4 shrink-0 items-center justify-center',
        className
      )}
      data-tab-icon="bot-avatar"
      data-testid="workspace-tab-icon"
    >
      <MemberBotAvatar config={avatar} animated={false} className="h-4 w-4" />
    </span>
  );
}

function GroupTabAvatarIcon({
  groupId,
  groupName,
  className,
}: {
  groupId: string;
  groupName?: string | null;
  className?: string;
}) {
  const avatarVersion = useBotAvatarVersion();
  const tagHue = useGroupTagHue(groupId);
  const queryClient = React.useContext(QueryClientContext);

  const avatars = React.useMemo(() => {
    void avatarVersion;
    const detail = queryClient?.getQueryData<GroupSpaceV2Detail>([
      'group_v2',
      'detail',
      groupId,
    ]);
    if (detail && detail.memberships.length > 0) {
      const bots =
        queryClient?.getQueryData<BotRecord[]>(['bot_v2', 'bots']) ??
        queryClient?.getQueryData<BotRecord[]>(['bot_v2', 'list', 'all']) ??
        queryClient?.getQueryData<BotRecord[]>([
          'bot_v2',
          'list',
          'for-groups',
        ]) ??
        [];
      const botsById = new Map(bots.map((bot) => [bot.id, bot]));
      return detail.memberships.slice(0, 4).map((membership) => {
        const memberBot = botsById.get(membership.botId);
        return getBotAvatar(
          membership.botId,
          memberBot?.name ?? membership.botId,
          avatarVersion
        );
      });
    }
    return deriveFallbackGroupAvatars(groupId, groupName || groupId);
  }, [avatarVersion, groupId, groupName, queryClient]);

  return (
    <span
      className={cn(
        'workspace-tab-icon inline-flex h-4 w-4 shrink-0 items-center justify-center',
        className
      )}
      data-tab-icon="group-avatar"
      data-testid="workspace-tab-icon"
    >
      <GroupAvatar avatars={avatars} tagHue={tagHue} size={16} />
    </span>
  );
}

export function WorkspaceTabIcon({
  component,
  panelId,
  params,
  title,
  isBoundSessionTab,
  sessionId,
  sessionMarker,
  className,
}: {
  component: string;
  panelId?: string | null;
  params: WorkspaceTabParams;
  title?: string | null;
  isBoundSessionTab?: boolean;
  sessionId?: string | null;
  sessionMarker?: { bar: string; hue?: string } | null;
  className?: string;
}) {
  const faviconUrl = params.faviconUrl?.trim() || null;
  const [failedFaviconUrl, setFailedFaviconUrl] = React.useState<string | null>(
    null
  );
  React.useEffect(() => {
    setFailedFaviconUrl(null);
  }, [faviconUrl]);
  const usableFavicon =
    component === PLUGIN_PANEL_COMPONENT &&
    faviconUrl !== null &&
    failedFaviconUrl !== faviconUrl;

  if (usableFavicon) {
    return (
      <span
        className={cn(
          'workspace-tab-icon inline-flex h-4 w-4 shrink-0 items-center justify-center overflow-hidden',
          className
        )}
        data-tab-icon="browser-favicon"
        data-testid="workspace-tab-icon"
      >
        <img
          alt=""
          className="h-full w-full rounded-sm object-contain"
          data-testid="workspace-tab-favicon"
          draggable={false}
          referrerPolicy="no-referrer"
          src={faviconUrl}
          onError={() => setFailedFaviconUrl(faviconUrl)}
        />
      </span>
    );
  }

  if (component === PANEL_IDS.COLLABORATION_SPACE) {
    const parsedTarget = parseCollaborationPanelId(panelId);
    const resolvedGroupId =
      typeof params.spaceId === 'string' && params.spaceId.trim().length > 0
        ? params.spaceId
        : parsedTarget?.targetType === 'group'
          ? parsedTarget.groupId
          : null;
    const resolvedBotId =
      typeof params.botId === 'string' && params.botId.trim().length > 0
        ? params.botId
        : parsedTarget?.targetType === 'bot'
          ? parsedTarget.botId
          : null;
    const isGroupTarget =
      params.targetType === 'group' ||
      (params.targetType !== 'bot' &&
        resolvedBotId === null &&
        parsedTarget?.targetType === 'group');

    if (isGroupTarget && resolvedGroupId) {
      return (
        <GroupTabAvatarIcon
          groupId={resolvedGroupId}
          groupName={title}
          className={className}
        />
      );
    }
    if (!isGroupTarget && resolvedBotId) {
      return (
        <BotTabAvatarIcon
          botId={resolvedBotId}
          botName={title}
          className={className}
        />
      );
    }
  }

  if (isBoundSessionTab) {
    if (sessionMarker) {
      return <SessionTabMarkerBadge marker={sessionMarker} />;
    }
    if (sessionId) {
      return <BoundSessionTabMarker sessionId={sessionId} />;
    }
  }

  if (
    (component === PANEL_IDS.PREVIEW || component === 'file-preview') &&
    params.filePath
  ) {
    if (params.mode === 'diff') {
      return (
        <FileDiff
          aria-hidden="true"
          className={cn('workspace-tab-icon h-4 w-4 shrink-0', className)}
          data-tab-icon="diff"
          data-testid="workspace-tab-icon"
        />
      );
    }
    return (
      <span
        className={cn(
          'workspace-tab-icon inline-flex h-4 w-4 shrink-0 items-center justify-center overflow-hidden',
          className
        )}
        data-tab-icon="file"
        data-testid="workspace-tab-icon"
      >
        <FileIcon filePath={params.filePath} />
      </span>
    );
  }

  if (component === PANEL_IDS.PREVIEW && params.imagePreviewId) {
    return (
      <ImageIcon
        aria-hidden="true"
        className={cn('workspace-tab-icon h-4 w-4 shrink-0', className)}
        data-tab-icon="image"
        data-testid="workspace-tab-icon"
      />
    );
  }

  if (
    component === PLUGIN_PANEL_COMPONENT ||
    (!PANEL_TAB_ICONS[component as PanelId] && panelRegistry.has(component))
  ) {
    const registeredIcon = panelRegistry.get(component)?.icon;
    const PluginIcon = contributionIconComponent(
      params.icon ?? registeredIcon,
      Puzzle
    );
    return (
      <PluginIcon
        aria-hidden="true"
        className={cn('workspace-tab-icon h-4 w-4 shrink-0', className)}
        data-tab-icon="plugin"
        data-testid="workspace-tab-icon"
      />
    );
  }

  const [Icon, iconKind] =
    PANEL_TAB_ICONS[component as PanelId] ?? ([File, 'file'] as const);

  return (
    <Icon
      aria-hidden="true"
      className={cn('workspace-tab-icon h-4 w-4 shrink-0', className)}
      data-tab-icon={iconKind}
      data-testid="workspace-tab-icon"
    />
  );
}

export function WorkspaceDockviewTab({
  api,
  containerApi: _containerApi,
  params,
  tabLocation: _tabLocation,
  hideClose,
  closeActionOverride,
  onClick,
  onPointerDown,
  onPointerUp,
  onPointerLeave,
  ...rest
}: WorkspaceDockviewTabProps) {
  const { t } = useTranslation(['common', 'panels']);
  const { openSurfaceMenu } = useAppContextMenu();
  const [storedTitle, setTitle] = React.useState(api.title ?? '');
  // Builtin tab titles are persisted in the layout; resolve them per render so
  // a language switch also relabels tabs restored from an earlier session.
  const title = resolveBuiltinPanelTitle(api.id, storedTitle, t);
  const [tabParams, setTabParams] = React.useState<WorkspaceTabParams>(
    params ?? {}
  );
  const isMiddleMouseButton = React.useRef(false);
  const pointerDownPosRef = React.useRef<{ x: number; y: number } | null>(null);
  const isPreviewDirty = useIsWorkspacePanelDirty(api.id, api.component);

  React.useEffect(() => {
    const disposable = api.onDidTitleChange((event) => {
      setTitle(event.title ?? '');
    });

    if (storedTitle !== (api.title ?? '')) {
      setTitle(api.title ?? '');
    }

    return () => disposable.dispose();
  }, [api, storedTitle]);

  React.useEffect(() => {
    const disposable = api.onDidParametersChange((nextParams) => {
      setTabParams((prev) => {
        const incoming = (nextParams ?? {}) as WorkspaceTabParams;
        const merged: Record<string, unknown> = { ...prev, ...incoming };
        for (const [key, value] of Object.entries(incoming)) {
          if (value === undefined) {
            delete merged[key];
          }
        }
        return merged as WorkspaceTabParams;
      });
    });
    return () => disposable.dispose();
  }, [api]);

  const sessionId =
    tabParams.sessionId?.trim() || extractSessionIdFromPanelId(api.id);
  const isSpaceTab =
    api.component === PANEL_IDS.COLLABORATION_SPACE ||
    api.component === 'member-session';
  const isTerminalTab =
    api.component === PANEL_IDS.TERMINAL || isEditorTerminalPanelId(api.id);
  const isSessionTab =
    !isSpaceTab &&
    !isTerminalTab &&
    (Boolean(sessionId) ||
      isSessionPanelId(api.id) ||
      api.component === PANEL_IDS.AI_CHAT);
  const tabKind: WorkspaceTabContextMenuKind = isSpaceTab
    ? 'space'
    : isTerminalTab
      ? 'terminal'
      : isSessionTab
        ? 'session'
        : 'default';
  const isBoundSessionTab = Boolean(sessionId);

  const effectiveHideClose = Boolean(hideClose);

  const queryClient = React.useContext(QueryClientContext);
  const refreshTab = React.useCallback(() => {
    if (!confirmCloseWorkspacePanel(api.id, api.component)) {
      return;
    }
    requestPreviewTabRefresh({
      panelId: api.id,
      filePath: tabParams?.filePath ?? null,
      queryClient,
    });
  }, [api.component, api.id, queryClient, tabParams?.filePath]);

  const closeTab = React.useCallback(() => {
    if (!confirmCloseWorkspacePanel(api.id, api.component)) {
      return;
    }
    if (closeActionOverride) {
      closeActionOverride();
    } else {
      api.close();
    }
  }, [api, closeActionOverride]);
  const onClose = React.useCallback(
    (event: React.PointerEvent | React.MouseEvent) => {
      event.preventDefault();
      event.stopPropagation();
      closeTab();
    },
    [closeTab]
  );
  const editorTabMenu = useWorkspaceEditorTabMenu(api, closeTab, refreshTab, {
    tabKind,
    sessionId,
    workspaceId: tabParams.workspaceId ?? null,
    isSessionTab,
    terminalTabId: tabParams.tabId ?? null,
    terminalShell: tabParams.shell ?? null,
    terminalCwd: tabParams.cwd ?? null,
  });

  return (
    <div
      {...rest}
      data-testid="dockview-dv-default-tab"
      data-panel-id={api.id}
      data-session-tab={isSessionTab ? 'true' : undefined}
      title={title}
      aria-label={title}
      className={cn(
        'dv-default-tab workspace-tab-surface',
        isSessionTab && 'workspace-session-tab'
      )}
      onClick={(event) => {
        onClick?.(event);
        const pointerDownPos = pointerDownPosRef.current;
        pointerDownPosRef.current = null;
        if (
          event.defaultPrevented ||
          event.button !== 0 ||
          !isSessionTab ||
          !sessionId ||
          !queryClient
        ) {
          return;
        }
        if (
          event.target instanceof Element &&
          event.target.closest('.dv-default-tab-action')
        ) {
          return;
        }
        if (pointerDownPos) {
          const deltaX = event.clientX - pointerDownPos.x;
          const deltaY = event.clientY - pointerDownPos.y;
          if (Math.hypot(deltaX, deltaY) >= 4) {
            return;
          }
        }
        void markReviewSessionViewed(queryClient, sessionId, {
          workspaceId: tabParams.workspaceId ?? null,
          onlyIfCached: true,
        });
      }}
      onContextMenu={(event) => {
        if (editorTabMenu) {
          editorTabMenu.open(event.nativeEvent);
          return;
        }
        const group = api.group;
        const panels = group?.panels ?? [];
        const index = panels.findIndex((panel) => panel.id === api.id);
        const closeSiblingPanel = (panel: (typeof panels)[number]) => {
          if (!confirmCloseWorkspacePanel(panel.id, panel.api.component)) {
            return;
          }
          panel.api.close();
        };
        openSurfaceMenu(event, [
          {
            id: 'refresh',
            label: t('panels:tabCreation.refresh', '刷新'),
            onSelect: refreshTab,
          },
          {
            id: 'close',
            label: t('contextMenu.closeTab'),
            disabled: effectiveHideClose,
            onSelect: () => onClose(event),
          },
          {
            id: 'close-others',
            label: t('contextMenu.closeOtherTabs'),
            disabled: effectiveHideClose || panels.length <= 1,
            onSelect: () => {
              panels
                .filter((panel) => panel.id !== api.id)
                .forEach(closeSiblingPanel);
            },
          },
          {
            id: 'close-right',
            label: t('contextMenu.closeTabsToRight'),
            disabled:
              effectiveHideClose || index < 0 || index >= panels.length - 1,
            onSelect: () => {
              panels.slice(index + 1).forEach(closeSiblingPanel);
            },
          },
        ]);
      }}
      onPointerDown={(event) => {
        isMiddleMouseButton.current = event.button === 1;
        pointerDownPosRef.current =
          event.button === 0 ? { x: event.clientX, y: event.clientY } : null;
        onPointerDown?.(event);
      }}
      onPointerUp={(event) => {
        if (
          isMiddleMouseButton.current &&
          event.button === 1 &&
          !effectiveHideClose
        ) {
          isMiddleMouseButton.current = false;
          onClose(event);
        }
        onPointerUp?.(event);
      }}
      onPointerLeave={(event) => {
        isMiddleMouseButton.current = false;
        pointerDownPosRef.current = null;
        onPointerLeave?.(event);
      }}
    >
      <WorkspaceTabIcon
        component={api.component}
        panelId={api.id}
        params={tabParams}
        title={title}
        isBoundSessionTab={isBoundSessionTab}
        sessionId={sessionId}
      />
      <span className="dv-default-tab-content">{title}</span>
      {isPreviewDirty && (
        <span
          data-testid="workspace-tab-dirty-indicator"
          aria-hidden="true"
          className="h-1.5 w-1.5 shrink-0 rounded-full bg-[hsl(var(--warning))]"
        />
      )}
      {!effectiveHideClose && (
        <div
          className="dv-default-tab-action rounded-full"
          onPointerDown={(event) => event.preventDefault()}
          onClick={onClose}
          aria-label={t('panels:shellA11y.closeTab', {
            title,
            defaultValue: `Close ${title}`,
          })}
          role="button"
        >
          <X className="h-3 w-3" />
        </div>
      )}
    </div>
  );
}
