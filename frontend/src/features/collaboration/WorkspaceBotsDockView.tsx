import { useCallback, useEffect, useRef, useState } from 'react';
import { InlineMarkdownPreview } from './InlineMarkdownPreview';
import { WorkspaceBotsDockSupervisorSlot } from './WorkspaceBotsDockSupervisorSlot';
import {
  AlertTriangle,
  Bot,
  Check,
  ChevronDown,
  ChevronRight,
  Clock,
  Cpu,
  Filter,
  FolderPlus,
  MessageSquare,
  Pencil,
  Pin,
  Plus,
  Search,
  Tag,
  Trash2,
  Type,
  X,
} from 'lucide-react';
import type { BotChatSessionSummary } from 'shared/types';
import { AgentIcon } from '@/components/agents/AgentIcon';
import { ProductContextMenu } from '@/components/context-menu/ProductContextMenu';
import {
  SESSION_LIST_ACTION_BUTTON_CLASS,
  SESSION_LIST_ACTION_ICON_CLASS,
} from '@/components/kanban/session-hub/utils';
import { ShellNavPanelDragHandle } from '@/components/layout/ShellNavPanelDragHandle';
import { Button } from '@/components/ui/button';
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
import {
  SPACE_TAG_PRESETS,
  deriveMemberBotAvatar,
  getBotAvatar,
  getGroupTagConfig,
  getGroupTagHue,
  getUnreadCount,
  saveGroupTag,
  setSupervisorBotId,
} from '@/features/bots/api/botAvatarStore';
import { translateGroupGovernanceShort } from '@/features/bots/api/botFormatters';
import {
  botStatusTone,
  groupStatusTone,
  sessionStatusTone,
} from '@/features/bots/lib/botUiUtils';
import { DeleteBotDialog } from '@/features/bots/shell/BotLifecycleDialogs';
import { CreateBotDialog } from '@/features/bots/shell/CreateBotDialog';
import { CollaborationGlobalSearchModal } from '@/features/collaboration/CollaborationGlobalSearchModal';
import { CollaborationStatusDot } from '@/features/collaboration/CollaborationStatusDot';
import {
  CONTACT_DRAG_TYPE,
  ContactGroupNameInput,
  ContactGroupSections,
} from '@/features/collaboration/ContactGroupSections';
import { cycleTypeFilter } from '@/features/collaboration/contactChrome';
import { CONTACT_ROW_MENU_COPY } from '@/features/collaboration/contactRowMenu';
import { GroupAvatar } from '@/features/collaboration/GroupAvatar';
import {
  MemberBotAvatar,
  MemberBotAvatarPicker,
  getBotNameColor,
} from '@/features/collaboration/MemberBotAvatar';
import { CONTACT_AVATAR_PX } from '@/features/collaboration/space/types';
import '@/features/collaboration/collaboration.css';
import { CreateGroupDialog } from '@/features/groups/CreateGroupDialog';
import { cn } from '@/lib/utils';
import { PANEL_IDS } from '@/stores/useLayoutStore';

import {
  BOT_DRAG_MIME,
  formatCompactAge,
  partitionChatSessions,
  type DockListEntry,
  type InlineRenameState,
} from './workspaceBotsDockHelpers';
import { WorkspaceBotsDockDialogs } from './WorkspaceBotsDockDialogs';

export function WorkspaceBotsDockView(props: any) {
  const {
    activeTarget,
    batchDeleteConfirmGroups,
    beginRenameGroup,
    bot,
    botSessionsById,
    bots,
    chrome,
    collapsedContactSections,
    collapsedSessionLists,
    commitInlineRename,
    contactGroups,
    contactSections,
    contextMenu,
    countsByBotId,
    createBotOpen,
    createGroupOpen,
    creatingContactGroup,
    deleteBotTarget,
    deleteGroupMutation,
    deleteGroupTarget,
    executeBatchDelete,
    globalSearchResults,
    group,
    groupDetailsById,
    groupDropTargetId,
    groupSessionsById,
    groups,
    handleConfirmBatchDelete,
    handleCreateContactGroup,
    handleDeleteChildSession,
    handleGroupDropBot,
    handleInlineRenameKeyDown,
    handleMoveEntryToContactGroup,
    handleRenameContactGroup,
    handleSelectBotChildSession,
    handleSelectBotPrimary,
    handleSelectGroupChildSession,
    handleSelectGroupPrimary,
    handleStartCreateContactGroup,
    handleSupervisorDragLeave,
    handleSupervisorDragOver,
    handleSupervisorDrop,
    handleToggleContactSection,
    handleToggleDeleteMode,
    hasActiveFilter,
    hiddenEntries,
    inlineRename,
    isDeleteMode,
    isDeletingBatch,
    isSupervisorDropTarget,
    listSort,
    loadingBots,
    loadingGroups,
    openBot,
    openChildSessionContextMenu,
    openContactSectionContextMenu,
    openCreateBot,
    openCreateGroup,
    openEntryContextMenu,
    openGroup,
    openSupervisorContextMenu,
    panelActions,
    renamingContactGroupId,
    resolveGroupMemberAvatars,
    searchOpen,
    searchQuery,
    selectedDeleteBotIds,
    selectedDeleteCount,
    selectedDeleteGroupIds,
    setActiveTarget,
    setBatchDeleteConfirmGroups,
    setContextMenu,
    setCreateBotOpen,
    setCreateGroupOpen,
    setCreatingContactGroup,
    setDeleteBotTarget,
    setDeleteGroupTarget,
    setGroupDropTargetId,
    setInlineRename,
    setIsSupervisorDropTarget,
    setListSort,
    setRenamingContactGroupId,
    setSearchOpen,
    setSearchQuery,
    setTypeFilter,
    storeVersion,
    storedSupervisorId,
    supervisorBot,
    t,
    toggleSelectBotForDelete,
    toggleSelectGroupForDelete,
    toggleSessionList,
    typeFilter,
    updateGroupMutation,
    workerConvIdsByBotId,
  } = props;

  const dockRootRef = useRef<HTMLDivElement | null>(null);
  const createMenuTriggerRef = useRef<HTMLButtonElement | null>(null);

  const resolveInwardMenuAlign = useCallback((): 'start' | 'end' => {
    const measuredPanels = panelActions?.measureShellNavPanels?.();
    const ownPanelSide = measuredPanels?.find(
      (item: { panelId: string; side: 'left' | 'right' }) =>
        item.panelId === PANEL_IDS.BOTS
    )?.side;
    if (ownPanelSide === 'left') return 'start';
    if (ownPanelSide === 'right') return 'end';

    const anchorEl = createMenuTriggerRef.current ?? dockRootRef.current;
    if (anchorEl && typeof window !== 'undefined' && window.innerWidth > 0) {
      const rect = anchorEl.getBoundingClientRect();
      if (rect.width > 0) {
        const centerX = rect.left + rect.width / 2;
        return centerX > window.innerWidth / 2 ? 'end' : 'start';
      }
    }

    const sidebarSide = panelActions?.getWorkspaceSidebarSide?.() ?? 'left';
    return sidebarSide === 'right' ? 'end' : 'start';
  }, [panelActions]);

  const [inwardMenuAlign, setInwardMenuAlign] = useState<'start' | 'end'>(() =>
    resolveInwardMenuAlign()
  );

  useEffect(() => {
    setInwardMenuAlign(resolveInwardMenuAlign());
  }, [resolveInwardMenuAlign]);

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
          setInlineRename((prev: any) =>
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
            setInlineRename((prev: any) =>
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

  const renderNestedSessionList = (params: {
    entityKind: 'bot' | 'group';
    entityId: string;
    entityName: string;
    defaultAgentId?: string | null;
    sessions: readonly BotChatSessionSummary[];
    selectedSessionId: string | null;
    onSelect: (sessionId: string) => void;
    className?: string;
  }) => {
    if (isDeleteMode || params.sessions.length === 0) return null;
    return (
      <div
        className={cn('collaboration-space-nested-sessions', params.className)}
        data-testid={`dock-nested-sessions-${params.entityKind}-${params.entityId}`}
      >
        <ul
          className="flex flex-col"
          aria-label={t('sidebar.sessionsListAria', { name: params.entityName })}
        >
          {params.sessions.map((session) => {
            const isSelected =
              params.selectedSessionId === session.conversationId;
            const sessionTitle =
              session.name?.trim() || t('capsule.detailsSessionFallbackName');
            const sessionAge = formatCompactAge(
              session.updatedAt || session.createdAt,
              t
            );
            const resolvedAgentId =
              params.entityKind === 'bot'
                ? session.agentId?.trim() || params.defaultAgentId?.trim() || null
                : null;
            const sessionTone = sessionStatusTone(session.status);
            const sessionStatusTitle = t(
              `sidebar.sessionStatus.${sessionTone}`
            );
            return (
              <li
                key={session.conversationId}
                onContextMenu={(event) =>
                  openChildSessionContextMenu(event, params, session)
                }
              >
                <div
                  className={cn(
                    'workspace-session-row group/session relative flex-1 min-w-0',
                    isSelected && 'is-selected'
                  )}
                >
                  <button
                    type="button"
                    data-testid={`dock-${params.entityKind}-session-${params.entityId}-${session.conversationId}`}
                    aria-current={isSelected ? 'true' : undefined}
                    onClick={() => params.onSelect(session.conversationId)}
                    className="workspace-session-row-main flex w-full min-w-0 items-center gap-1.5 rounded-md px-2 py-1 text-left text-xs text-muted-foreground transition-colors hover:text-foreground"
                  >
                    <span
                      className="collaboration-nested-session-icon"
                      title={sessionStatusTitle}
                    >
                      {resolvedAgentId ? (
                        <AgentIcon
                          agent={resolvedAgentId}
                          className="h-3.5 w-3.5 shrink-0 opacity-80"
                        />
                      ) : (
                        <MessageSquare
                          className="h-3 w-3 shrink-0 opacity-60"
                          aria-hidden="true"
                        />
                      )}
                      <CollaborationStatusDot
                        tone={sessionTone}
                        title={sessionStatusTitle}
                        data-testid={`dock-${params.entityKind}-session-status-${params.entityId}-${session.conversationId}`}
                      />
                    </span>
                    <span className="workspace-session-title min-w-0 flex-1 truncate text-xs">
                      {sessionTitle}
                    </span>
                    {sessionAge ? (
                      <span className="workspace-session-age shrink-0 text-2xs text-muted-foreground transition-opacity group-hover/session:opacity-0 group-focus-within/session:opacity-0">
                        {sessionAge}
                      </span>
                    ) : null}
                  </button>
                  <button
                    type="button"
                    data-testid={`dock-${params.entityKind}-session-delete-${params.entityId}-${session.conversationId}`}
                    aria-label={t('sidebar.deleteSession')}
                    title={t('sidebar.deleteSession')}
                    onClick={(event) => {
                      event.stopPropagation();
                      void handleDeleteChildSession(
                        params.entityKind,
                        params.entityId,
                        session.conversationId
                      );
                    }}
                    className="absolute right-1.5 top-1/2 flex h-5 w-5 -translate-y-1/2 items-center justify-center rounded text-muted-foreground opacity-0 transition-opacity hover:bg-[hsl(var(--destructive)/0.12)] hover:text-[hsl(var(--destructive))] focus-visible:opacity-100 focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-[var(--focus-ring)] group-hover/session:opacity-100"
                  >
                    <Trash2 className="h-3 w-3" aria-hidden="true" />
                  </button>
                </div>
              </li>
            );
          })}
        </ul>
      </div>
    );
  };

  const renderEntryRow = (entry: DockListEntry) => {
    const isPinned = chrome.pinned.includes(entry.key);
    const unreadCount = getUnreadCount(entry.key, storeVersion);
    const compactAge = formatCompactAge(entry.updatedAt, t);

    if (entry.kind === 'group') {
      const { group } = entry;
      const isRenaming =
        inlineRename?.kind === 'group' && inlineRename.id === group.id;

      const { primarySession, childSessions } = partitionChatSessions(
        groupSessionsById[group.id]
      );
      const hasChildSessions = childSessions.length > 0;
      const isSessionsCollapsed = collapsedSessionLists.has(entry.key);
      const selected = isDeleteMode
        ? selectedDeleteGroupIds.has(group.id)
        : activeTarget?.type === 'group' &&
          activeTarget.id === group.id &&
          !activeTarget.sessionId;
      const activeChildSessionId =
        !isDeleteMode &&
        activeTarget?.type === 'group' &&
        activeTarget.id === group.id
          ? (activeTarget.sessionId ?? null)
          : null;
      const tagConfig = getGroupTagConfig(group.id);
      const tagHue = getGroupTagHue(group.id, storeVersion);
      const modeLabel = translateGroupGovernanceShort(t, group.governanceMode);
      const memberAvatars = resolveGroupMemberAvatars(group);
      const memberCount = groupDetailsById[group.id]?.memberships.length;
      const isDropTarget = groupDropTargetId === group.id;
      const groupTone = groupStatusTone(
        group.status,
        groupSessionsById[group.id]
      );
      const groupStatusTitle = t(`sidebar.sessionStatus.${groupTone}`);
      const groupAvatarNode = (
        <span
          className="workspace-session-icon"
          style={{
            width: CONTACT_AVATAR_PX,
            height: CONTACT_AVATAR_PX,
          }}
          title={groupStatusTitle}
        >
          <GroupAvatar
            avatars={memberAvatars}
            tagHue={tagHue}
            size={CONTACT_AVATAR_PX}
          />
          <CollaborationStatusDot
            tone={groupTone}
            title={groupStatusTitle}
            data-testid={`dock-group-status-${group.id}`}
          />
        </span>
      );
      const groupLastMessagePreview = group.lastMessagePreview?.trim() ?? '';
      const groupSubtitleNode = (
        <span
          className="collaboration-member-subtitle collaboration-member-last-message"
          data-testid={`dock-group-last-message-${group.id}`}
        >
          {groupLastMessagePreview ? (
            <InlineMarkdownPreview text={groupLastMessagePreview} />
          ) : (
            modeLabel
          )}
        </span>
      );

      return (
        <div
          key={entry.key}
          className={cn(
            'collaboration-space',
            isDropTarget && 'ring-1 ring-[hsl(var(--primary))] rounded-md'
          )}
          data-space-id={group.id}
          draggable={!isDeleteMode && !isRenaming}
          onDragStart={(event) => {
            if (isDeleteMode || isRenaming) return;
            event.dataTransfer?.setData(CONTACT_DRAG_TYPE, entry.key);
            if (event.dataTransfer) {
              event.dataTransfer.effectAllowed = 'move';
            }
          }}
          onDragOver={(event) => {
            if (isDeleteMode) return;
            if (!event.dataTransfer?.types.includes(BOT_DRAG_MIME)) return;
            event.preventDefault();
            event.stopPropagation();
            if (event.dataTransfer) {
              event.dataTransfer.dropEffect = 'copy';
            }
            if (groupDropTargetId !== group.id) {
              setGroupDropTargetId(group.id);
            }
          }}
          onDragLeave={(event) => {
            if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
              setGroupDropTargetId((prev: any) => (prev === group.id ? null : prev));
            }
          }}
          onDrop={(event) => {
            if (!event.dataTransfer?.types.includes(BOT_DRAG_MIME)) return;
            void handleGroupDropBot(event, group);
          }}
          onContextMenu={(event) => openEntryContextMenu(event, entry)}
        >
          <div className="collaboration-space-row-outer">
            <div
              className={cn(
                'workspace-session-row collaboration-space-row relative flex-1 min-w-0',
                selected && 'is-selected',
                isRenaming && 'is-renaming'
              )}
            >
              {isRenaming ? (
                <div
                  data-testid={`dock-group-row-${group.id}`}
                  className="workspace-session-row-main is-editing collaboration-space-header-main collaboration-contact-row-main"
                >
                  {groupAvatarNode}
                  <span className="collaboration-member-title-group">
                    <span className="collaboration-contact-name-line is-renaming">
                      <input
                        type="text"
                        value={inlineRename.name}
                        onChange={(event) =>
                          setInlineRename((prev: any) =>
                            prev ? { ...prev, name: event.target.value } : null
                          )
                        }
                        onKeyDown={handleInlineRenameKeyDown}
                        onFocus={(event) => event.currentTarget.select()}
                        onClick={(event) => event.stopPropagation()}
                        autoFocus
                        aria-label={t('sidebar.renameInputAria')}
                        data-testid={`dock-group-rename-input-${group.id}`}
                        className="collaboration-inline-rename-input"
                      />
                      <span className="collaboration-inline-rename-actions">
                        <Button
                          type="button"
                          size="icon"
                          variant="ghost"
                          className="collaboration-inline-rename-action collaboration-edit-name-btn"
                          data-testid={`dock-group-rename-cancel-${group.id}`}
                          aria-label={t('common.cancel')}
                          title={t('common.cancel')}
                          onClick={(event) => {
                            event.stopPropagation();
                            setInlineRename(null);
                          }}
                        >
                          <X className="h-3.5 w-3.5" aria-hidden="true" />
                        </Button>
                        <Button
                          type="button"
                          size="icon"
                          variant="ghost"
                          className="collaboration-inline-rename-action collaboration-inline-rename-action--confirm collaboration-edit-name-btn"
                          data-testid={`dock-group-rename-confirm-${group.id}`}
                          aria-label={t('common.save')}
                          title={t('common.save')}
                          disabled={!inlineRename.name.trim()}
                          onClick={(event) => {
                            event.stopPropagation();
                            void commitInlineRename();
                          }}
                        >
                          <Check className="h-3.5 w-3.5" aria-hidden="true" />
                        </Button>
                      </span>
                    </span>
                    {groupSubtitleNode}
                  </span>
                </div>
              ) : (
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
                      handleSelectGroupPrimary(group, primarySession);
                    }
                  }}
                  className="workspace-session-row-main collaboration-space-header-main collaboration-contact-row-main"
                >
                  {isDeleteMode ? renderDeleteCheckbox(selected) : null}
                  {groupAvatarNode}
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
                      {hasChildSessions ? (
                        <span
                          className="collaboration-session-count-badge"
                          data-testid={`dock-collapsed-count-group-${group.id}`}
                        >
                          {childSessions.length}
                        </span>
                      ) : null}
                      {isPinned ? (
                        <Pin
                          className="h-3 w-3 shrink-0 text-muted-foreground"
                          aria-hidden="true"
                        />
                      ) : null}
                    </span>
                    {groupSubtitleNode}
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
              )}

              {!isDeleteMode && !isRenaming ? (
                <div className="collaboration-space-hover-actions">
                  {hasChildSessions ? (
                    <Button
                      type="button"
                      size="icon"
                      variant="ghost"
                      className="collaboration-expand collaboration-edit-name-btn"
                      data-testid={`dock-toggle-sessions-group-${group.id}`}
                      aria-expanded={!isSessionsCollapsed}
                      aria-label={t('sidebar.toggleSessionsAria', {
                        name: group.name,
                      })}
                      onClick={(event) => {
                        event.stopPropagation();
                        toggleSessionList(entry.key);
                        if (event.detail > 0) {
                          event.currentTarget.blur();
                        }
                      }}
                    >
                      {isSessionsCollapsed ? (
                        <ChevronRight className="h-3.5 w-3.5" aria-hidden="true" />
                      ) : (
                        <ChevronDown className="h-3.5 w-3.5" aria-hidden="true" />
                      )}
                    </Button>
                  ) : null}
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
          {!isSessionsCollapsed
            ? renderNestedSessionList({
                entityKind: 'group',
                entityId: group.id,
                entityName: group.name,
                sessions: childSessions,
                selectedSessionId: activeChildSessionId,
                onSelect: (sessionId) =>
                  handleSelectGroupChildSession(group, sessionId),
              })
            : null}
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

    const { primarySession, childSessions } = partitionChatSessions(
      botSessionsById[bot.id],
      workerConvIdsByBotId[bot.id]
    );
    const hasChildSessions = childSessions.length > 0;
    const isSessionsCollapsed = collapsedSessionLists.has(entry.key);
    const selected = isDeleteMode
      ? selectedDeleteBotIds.has(bot.id)
      : activeTarget?.type === 'bot' &&
        activeTarget.id === bot.id &&
        !activeTarget.conversationId;
    const activeChildConversationId =
      !isDeleteMode &&
      activeTarget?.type === 'bot' &&
      activeTarget.id === bot.id
        ? (activeTarget.conversationId ?? null)
        : null;
    const counts = countsByBotId[bot.id] ?? {
      runningWorkers: 0,
      needsYouItems: 0,
    };
    const tone = botStatusTone(
      bot.status,
      counts.runningWorkers,
      botSessionsById[bot.id]
    );
    const statusTitle =
      counts.runningWorkers > 0
        ? t('sidebar.runningBadge', { count: counts.runningWorkers })
        : t(`sidebar.sessionStatus.${tone}`);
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
          event.dataTransfer?.setData(CONTACT_DRAG_TYPE, entry.key);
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
                  handleSelectBotPrimary(bot, primarySession);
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
                  sessionActive={tone === 'inprogress'}
                  data-testid={`dock-bot-avatar-${bot.id}`}
                />
                <CollaborationStatusDot
                  tone={tone}
                  title={statusTitle}
                  data-testid={`dock-bot-status-${bot.id}`}
                />
              </span>
              <span className="collaboration-member-title-group">
                <span className="collaboration-contact-name-line">
                  <span
                    className="collaboration-member-name"
                    style={
                      getBotNameColor(avatar)
                        ? { color: getBotNameColor(avatar) }
                        : undefined
                    }
                  >
                    {bot.name}
                  </span>
                  {hasChildSessions ? (
                    <span
                      className="collaboration-session-count-badge"
                      data-testid={`dock-collapsed-count-bot-${bot.id}`}
                    >
                      {childSessions.length}
                    </span>
                  ) : null}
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
                    <InlineMarkdownPreview text={lastMessagePreview} />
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

            {!isDeleteMode && hasChildSessions ? (
              <div className="collaboration-member-hover-actions">
                <Button
                  type="button"
                  size="icon"
                  variant="ghost"
                  className="collaboration-expand collaboration-edit-name-btn"
                  data-testid={`dock-toggle-sessions-bot-${bot.id}`}
                  aria-expanded={!isSessionsCollapsed}
                  aria-label={t('sidebar.toggleSessionsAria', {
                    name: bot.name,
                  })}
                  onClick={(event) => {
                    event.stopPropagation();
                    toggleSessionList(entry.key);
                    if (event.detail > 0) {
                      event.currentTarget.blur();
                    }
                  }}
                >
                  {isSessionsCollapsed ? (
                    <ChevronRight className="h-3.5 w-3.5" aria-hidden="true" />
                  ) : (
                    <ChevronDown className="h-3.5 w-3.5" aria-hidden="true" />
                  )}
                </Button>
              </div>
            ) : null}
          </div>
        </div>
        {!isSessionsCollapsed
          ? renderNestedSessionList({
              entityKind: 'bot',
              entityId: bot.id,
              entityName: bot.name,
              defaultAgentId: bot.defaultAgentId,
              sessions: childSessions,
              selectedSessionId: activeChildConversationId,
              onSelect: (conversationId) =>
                handleSelectBotChildSession(bot, conversationId),
            })
          : null}
      </div>
    );
  };

  const renderSupervisorSlot = () => (
    <WorkspaceBotsDockSupervisorSlot
      isEmptyAll={isEmptyAll}
      supervisorBot={supervisorBot}
      isSupervisorDropTarget={isSupervisorDropTarget}
      handleSupervisorDragOver={handleSupervisorDragOver}
      handleSupervisorDragLeave={handleSupervisorDragLeave}
      handleSupervisorDrop={handleSupervisorDrop}
      t={t}
      inlineRename={inlineRename}
      renderInlineRenameCard={renderInlineRenameCard}
      botSessionsById={botSessionsById}
      workerConvIdsByBotId={workerConvIdsByBotId}
      collapsedSessionLists={collapsedSessionLists}
      countsByBotId={countsByBotId}
      storeVersion={storeVersion}
      activeTarget={activeTarget}
      handleSelectBotPrimary={handleSelectBotPrimary}
      handleSelectBotChildSession={handleSelectBotChildSession}
      openSupervisorContextMenu={openSupervisorContextMenu}
      toggleSessionList={toggleSessionList}
      renderNestedSessionList={renderNestedSessionList}
      isDeleteMode={isDeleteMode}
    />
  );

  return (
    <div
      ref={dockRootRef}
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

                <DropdownMenu
                  onOpenChange={(open) => {
                    if (open) {
                      setInwardMenuAlign(resolveInwardMenuAlign());
                    }
                  }}
                >
                  <DropdownMenuTrigger asChild>
                    <Button
                      ref={createMenuTriggerRef}
                      type="button"
                      size="icon"
                      variant="ghost"
                      data-testid="collaboration-create-menu-button"
                      className={SESSION_LIST_ACTION_BUTTON_CLASS}
                      aria-label={t('sidebar.createMenu')}
                    >
                      <Plus className={SESSION_LIST_ACTION_ICON_CLASS} />
                    </Button>
                  </DropdownMenuTrigger>
                  <DropdownMenuContent
                    align={inwardMenuAlign}
                    data-testid="collaboration-create-menu-content"
                    data-inward-align={inwardMenuAlign}
                    onCloseAutoFocus={(event) => event.preventDefault()}
                  >
                    <DropdownMenuItem onSelect={openCreateGroup}>
                      <MessageSquare
                        className="size-3.5 shrink-0"
                        aria-hidden="true"
                      />
                      <span>{t('groups.newGroup')}</span>
                    </DropdownMenuItem>
                    <DropdownMenuItem onSelect={openCreateBot}>
                      <Bot className="size-3.5 shrink-0" aria-hidden="true" />
                      <span>{t('sidebar.newBot')}</span>
                    </DropdownMenuItem>
                    <DropdownMenuItem
                      data-testid="collaboration-create-folder-item"
                      onSelect={handleStartCreateContactGroup}
                    >
                      <FolderPlus
                        className="size-3.5 shrink-0"
                        aria-hidden="true"
                      />
                      <span>{t('sidebar.newFolder')}</span>
                    </DropdownMenuItem>
                  </DropdownMenuContent>
                </DropdownMenu>

                <Popover
                  onOpenChange={(open) => {
                    if (open) {
                      setInwardMenuAlign(resolveInwardMenuAlign());
                    }
                  }}
                >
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
                    align={inwardMenuAlign}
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

          <div
            className="collaboration-space-list"
            data-overlay-scrollbar="off"
          >
            {loadingBots && loadingGroups ? (
              <p className="px-2 py-3 text-xs text-muted-foreground">
                {t('sidebar.loading')}
              </p>
            ) : isEmptyAll &&
              contactGroups.length === 0 &&
              !creatingContactGroup ? (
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
                  onClick={openCreateBot}
                >
                  <Plus className="h-3 w-3" aria-hidden="true" />
                  {t('sidebar.createFirst')}
                </Button>
              </div>
            ) : (
              <>
                {creatingContactGroup ? (
                  <ContactGroupNameInput
                    placeholder={t('sidebar.folderNamePlaceholder')}
                    testId="collaboration-contact-group-create-input"
                    onSubmit={handleCreateContactGroup}
                    onCancel={() => setCreatingContactGroup(false)}
                  />
                ) : null}
                <ContactGroupSections
                  sections={contactSections}
                  collapsed={collapsedContactSections}
                  renamingId={renamingContactGroupId}
                  renamePlaceholder={t('sidebar.folderNamePlaceholder')}
                  toggleLabel={(name) =>
                    t('sidebar.toggleFolderAria', { name })
                  }
                  onToggle={handleToggleContactSection}
                  onRenameSubmit={handleRenameContactGroup}
                  onRenameCancel={() => setRenamingContactGroupId(null)}
                  onHeaderContextMenu={openContactSectionContextMenu}
                  onDropContact={handleMoveEntryToContactGroup}
                  renderEntry={renderEntryRow}
                />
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
          {globalSearchResults.map((item: any) =>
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
                    <InlineMarkdownPreview text={item.subtitle} />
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
                    <InlineMarkdownPreview text={item.subtitle} />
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
          memberGroups={groups.filter((group: any) =>
            groupDetailsById[group.id]?.memberships.some(
              (member: any) => member.botId === deleteBotTarget.id
            )
          )}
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

      <WorkspaceBotsDockDialogs
        activeTarget={activeTarget}
        batchDeleteConfirmGroups={batchDeleteConfirmGroups}
        bot={bot}
        deleteGroupMutation={deleteGroupMutation}
        deleteGroupTarget={deleteGroupTarget}
        executeBatchDelete={executeBatchDelete}
        group={group}
        groups={groups}
        isDeletingBatch={isDeletingBatch}
        resolveGroupMemberAvatars={resolveGroupMemberAvatars}
        setActiveTarget={setActiveTarget}
        setBatchDeleteConfirmGroups={setBatchDeleteConfirmGroups}
        setDeleteGroupTarget={setDeleteGroupTarget}
        storeVersion={storeVersion}
        t={t}
      />
    </div>
  );
}
