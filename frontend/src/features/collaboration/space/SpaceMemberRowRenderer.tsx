import type {
  CSSProperties,
  Dispatch,
  MutableRefObject,
  PointerEvent as ReactPointerEvent,
  SetStateAction,
} from 'react';
import type { TFunction } from 'i18next';
import { Bot, Check, Loader2, Pencil, X } from 'lucide-react';
import type { ExecutorProfileId } from 'shared/types';

import { AgentIcon, getAgentName } from '@/components/agents/AgentIcon';
import { Button } from '@/components/ui/button';
import { Checkbox } from '@/components/ui/checkbox';
import { Input } from '@/components/ui/input';
import {
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
} from '@/components/ui/tooltip';
import {
  formatCompactSessionAge,
  workspaceSessionStatusTone,
} from '@/components/workspace-session-list/workspaceSessionListModel';
import type { useOptionalProject } from '@/contexts/ProjectContext';
import i18n from '@/i18n';
import { cn } from '@/lib/utils';
import {
  memberPreviewPanelId,
  previewMemberKey,
} from '../CollaborationPreviewDockview';
import {
  MemberBotAvatar,
  MemberBotAvatarPicker,
  type MemberBotAvatarConfig,
} from '../MemberBotAvatar';
import {
  COPY,
  contactLastMessagePreview,
  directThreadIdFor,
  displayName,
  memberSelectionKey as deleteMemberKey,
  surfaceErrorCopy,
  type ChatListEntry,
  type SpaceMember,
} from '../spaceModel';
import { SpaceSessionList } from '../SpaceSessionList';
import type { SpaceSession } from '../spaceSessions';
import type { DraggingMemberState } from './spaceRuntimeHelpers';
import {
  CONTACT_AVATAR_PX,
  type ConversationOption,
  type DraftSpaceMemberMeta,
  type SidebarDragPayload,
} from './types';

export interface SpaceMemberRowRendererContext {
  t: TFunction;
  workspace: string;
  selectedId: string;
  activeDirectThreadId: string | null;
  selectedMemberKey: string;
  activePreviewTabId: string;
  conversationById: Map<string, ConversationOption>;
  draftMemberMetaByConvId: Record<string, DraftSpaceMemberMeta>;
  defaultWorkspaceName: string;
  projectContext: ReturnType<typeof useOptionalProject>;
  renameOpen: boolean;
  renameSpaceId: string;
  renameConversationId: string;
  renameNickname: string;
  renameAvatar: MemberBotAvatarConfig;
  renameError: string;
  setRenameOpen: Dispatch<SetStateAction<boolean>>;
  setRenameSpaceId: Dispatch<SetStateAction<string>>;
  setRenameConversationId: Dispatch<SetStateAction<string>>;
  setRenameNickname: Dispatch<SetStateAction<string>>;
  setRenameAvatar: Dispatch<SetStateAction<MemberBotAvatarConfig>>;
  setRenameOperationId: Dispatch<SetStateAction<string>>;
  setRenameError: Dispatch<SetStateAction<string>>;
  renameMember: () => Promise<void>;
  isDeleteMode: boolean;
  selectedDeleteMemberKeys: Set<string>;
  handleToggleMemberDelete: (spaceId: string, conversationId: string) => void;
  getMemberLastMessageInSpace: (spaceId: string, member: SpaceMember) => string;
  draggingMember: DraggingMemberState;
  setDraggingMember: Dispatch<SetStateAction<DraggingMemberState>>;
  setPointerDragCursor: Dispatch<
    SetStateAction<{ x: number; y: number } | null>
  >;
  setDropTargetSpaceId: Dispatch<SetStateAction<string>>;
  setIsSupervisorDropTarget: Dispatch<SetStateAction<boolean>>;
  startSidebarPointerDrag: (
    event: ReactPointerEvent<HTMLElement>,
    payload: SidebarDragPayload
  ) => void;
  directThreadIdForMember: (member: SpaceMember) => string | undefined;
  memberHoverCursorPos: { x: number; y: number } | null;
  setMemberHoverCursorPos: Dispatch<
    SetStateAction<{ x: number; y: number } | null>
  >;
  suppressNextMemberClickRef: MutableRefObject<boolean>;
  openPrivateChat: (
    spaceId: string,
    member: SpaceMember,
    threadId?: string
  ) => void;
  openSpaceSession: (entry: ChatListEntry, session: SpaceSession) => void;
  getMemberAvatar: (
    conversationId: string | undefined,
    name: string
  ) => MemberBotAvatarConfig;
}

export function createSpaceMemberRowRenderers(
  ctx: SpaceMemberRowRendererContext
) {
  const {
    t,
    workspace,
    selectedId,
    activeDirectThreadId,
    selectedMemberKey,
    activePreviewTabId,
    conversationById,
    draftMemberMetaByConvId,
    defaultWorkspaceName,
    projectContext,
    renameOpen,
    renameSpaceId,
    renameConversationId,
    renameNickname,
    renameAvatar,
    renameError,
    setRenameOpen,
    setRenameSpaceId,
    setRenameConversationId,
    setRenameNickname,
    setRenameAvatar,
    setRenameOperationId,
    setRenameError,
    renameMember,
    isDeleteMode,
    selectedDeleteMemberKeys,
    handleToggleMemberDelete,
    getMemberLastMessageInSpace,
    draggingMember,
    setDraggingMember,
    setPointerDragCursor,
    setDropTargetSpaceId,
    setIsSupervisorDropTarget,
    startSidebarPointerDrag,
    directThreadIdForMember,
    memberHoverCursorPos,
    setMemberHoverCursorPos,
    suppressNextMemberClickRef,
    openPrivateChat,
    openSpaceSession,
    getMemberAvatar,
  } = ctx;

  // Unread badge only; last-message text lives under the name.
  const renderChatMeta = (entry: ChatListEntry) =>
    entry.unreadCount ? (
      <span
        className="collaboration-chat-meta"
        data-testid={`collaboration-chat-meta-${entry.key}`}
      >
        <span className="collaboration-chat-unread">{entry.unreadCount}</span>
      </span>
    ) : null;

  const nestedSessionList = (entry: ChatListEntry) => {
    const sessions = entry.sessions ?? [];
    if (sessions.length === 0 || !workspace) return null;
    return (
      <SpaceSessionList
        sessions={sessions}
        workspaceId={workspace}
        className="collaboration-space-nested-sessions"
        selectedThreadId={activeDirectThreadId || selectedId}
        onOpen={(session) => openSpaceSession(entry, session)}
      />
    );
  };

  const renderMemberRow = (
    spaceId: string,
    member: SpaceMember,
    onOpen?: () => void,
    /** Sidebar chat entry: its preview/unread render inside the row. */
    chatEntry?: ChatListEntry
  ) => {
    const conversationId = member.conversation_id ?? '';
    const memberKey = previewMemberKey(spaceId, member);
    const tabId = conversationId ? memberPreviewPanelId(conversationId) : '';
    const memberDirectId = directThreadIdFor(member, chatEntry?.threadId);
    const directSelected =
      Boolean(activeDirectThreadId) &&
      Boolean(memberDirectId) &&
      activeDirectThreadId === memberDirectId;
    const active =
      selectedMemberKey === memberKey ||
      directSelected ||
      (tabId !== '' && activePreviewTabId === tabId);
    const name = displayName(member);
    const conv = conversationId
      ? conversationById.get(conversationId)
      : undefined;
    const resolvedAgentId =
      conv?.agent_id || draftMemberMetaByConvId[conversationId]?.agentId;
    const agentDisplayName = resolvedAgentId
      ? getAgentName(resolvedAgentId as ExecutorProfileId['executor'])
      : 'Agent';
    const isRunning = Boolean(conv?.turn_in_flight);
    const tone = workspaceSessionStatusTone({
      status: conv?.status ?? 'todo',
      isRunning,
    });
    const compactAge = conv?.updated_at
      ? formatCompactSessionAge(conv.updated_at)
      : i18n.t('panels:ui.collabPage.justNow');
    const rawWorkspaceLabel = (
      conv?.workspace_name ||
      defaultWorkspaceName ||
      ''
    ).trim();
    const isNonGitProject = projectContext?.project?.is_git === false;
    const workspaceDisplayLabel =
      isNonGitProject ||
      !rawWorkspaceLabel ||
      rawWorkspaceLabel.toLowerCase() === 'global'
        ? '-'
        : rawWorkspaceLabel;
    const teamDisplayLabel = conv?.team_name?.trim() || '-';
    const isEditingMemberName =
      renameOpen &&
      renameSpaceId === spaceId &&
      renameConversationId === conversationId &&
      Boolean(conversationId);
    const canDrag =
      !isDeleteMode &&
      !isEditingMemberName &&
      member.kind === 'agent' &&
      Boolean(conversationId || member.member_id || memberDirectId);
    const isMemberCheckedForDelete =
      Boolean(conversationId) &&
      selectedDeleteMemberKeys.has(deleteMemberKey(spaceId, conversationId));
    const lastMessageText = contactLastMessagePreview(
      chatEntry,
      getMemberLastMessageInSpace(spaceId, member)
    );

    return (
      <div
        key={member.member_id ?? member.nickname ?? conversationId}
        className="collaboration-member-row-outer"
      >
        {isDeleteMode && member.kind === 'agent' && conversationId ? (
          <Checkbox
            className="collaboration-delete-checkbox"
            aria-label={i18n.t('panels:ui.collabPage.selectBotName', {
              name: name,
            })}
            checked={isMemberCheckedForDelete}
            onCheckedChange={() =>
              handleToggleMemberDelete(spaceId, conversationId)
            }
          />
        ) : null}
        <div
          className={cn(
            'workspace-session-row collaboration-member-row flex-1 min-w-0',
            canDrag && 'is-draggable',
            active && 'is-selected',
            draggingMember?.conversationId === conversationId &&
              draggingMember?.fromSpaceId === spaceId &&
              'is-dragging'
          )}
          onPointerDown={(event) => {
            if (!canDrag || event.button !== 0) return;
            const targetEl = event.target as HTMLElement | null;
            if (
              targetEl?.closest(
                '.collaboration-member-hover-actions, input, [role="checkbox"]'
              )
            ) {
              return;
            }
            startSidebarPointerDrag(event, {
              kind: 'member',
              fromSpaceId: spaceId,
              conversationId,
              nickname: String(member.nickname ?? name),
              memberId:
                member.identity_member_id ?? member.member_id ?? undefined,
              threadId: memberDirectId ?? directThreadIdForMember(member),
            });
          }}
          onDragStart={(event) => {
            if (!canDrag) return;
            const payload = {
              fromSpaceId: spaceId,
              conversationId,
              nickname: String(member.nickname ?? name),
              memberId:
                member.identity_member_id ?? member.member_id ?? undefined,
            };
            setDraggingMember(payload);
            const serialized = JSON.stringify(payload);
            event.dataTransfer?.setData(
              'application/x-dimo-space-member',
              serialized
            );
            event.dataTransfer?.setData('text/plain', serialized);
            if (event.dataTransfer) {
              event.dataTransfer.effectAllowed = 'move';
            }
          }}
          onDragEnd={() => {
            setDraggingMember(null);
            setPointerDragCursor(null);
            setDropTargetSpaceId('');
            setIsSupervisorDropTarget(false);
          }}
        >
          {isEditingMemberName ? (
            <div className="flex w-full flex-col gap-1.5 py-1">
              <form
                className="workspace-session-row-main is-editing flex items-center gap-1.5"
                onSubmit={(event) => {
                  event.preventDefault();
                  void renameMember().catch((cause: unknown) =>
                    setRenameError(surfaceErrorCopy(cause))
                  );
                }}
              >
                <span
                  className="workspace-session-icon shrink-0"
                  style={{
                    width: CONTACT_AVATAR_PX,
                    height: CONTACT_AVATAR_PX,
                  }}
                  aria-hidden="true"
                >
                  <MemberBotAvatar
                    config={renameAvatar}
                    sessionActive={Boolean(
                      isRunning || conv?.status === 'inprogress'
                    )}
                    data-testid={`collaboration-member-bot-avatar-${conversationId || name}`}
                  />
                  <span
                    className={cn(
                      'workspace-session-status',
                      `workspace-session-status--${tone}`
                    )}
                    data-status={tone}
                    title={t('conversation:children.status.' + tone, {
                      defaultValue: tone,
                    })}
                  />
                </span>
                <Input
                  aria-label={t('collaborationSpace.nickname', '昵称')}
                  value={renameNickname}
                  onChange={(event) => {
                    setRenameNickname(event.target.value);
                    setRenameOperationId(crypto.randomUUID());
                  }}
                  onKeyDown={(event) => {
                    if (event.key === 'Escape') {
                      event.preventDefault();
                      event.stopPropagation();
                      setRenameOpen(false);
                      setRenameError('');
                    }
                  }}
                  placeholder={t('collaborationSpace.nickname', '昵称')}
                  className="workspace-session-title-input h-6 min-w-0 flex-1 px-1.5 text-[12px]"
                  autoFocus
                />
                <Button
                  type="button"
                  variant="icon"
                  size="icon"
                  className="collaboration-expand h-6 w-6 shrink-0"
                  aria-label={i18n.t('panels:ui.collabPage.cancelNicknameEdit')}
                  onClick={() => {
                    setRenameOpen(false);
                    setRenameError('');
                  }}
                >
                  <X className="h-3.5 w-3.5" aria-hidden="true" />
                </Button>
                <Button
                  type="submit"
                  variant="icon"
                  size="icon"
                  className="collaboration-expand h-6 w-6 shrink-0"
                  aria-label={t(
                    'collaborationSpace.renameMember',
                    COPY.renameMember
                  )}
                  disabled={!renameNickname.trim()}
                >
                  <Check className="h-3.5 w-3.5" aria-hidden="true" />
                </Button>
              </form>
              <div className="px-2 pb-1">
                <MemberBotAvatarPicker
                  value={renameAvatar}
                  onChange={setRenameAvatar}
                  compact
                />
              </div>
            </div>
          ) : (
            <>
              <TooltipProvider delayDuration={280}>
                <Tooltip>
                  <TooltipTrigger asChild>
                    <button
                      type="button"
                      className="workspace-session-row-main collaboration-contact-row-main"
                      aria-label={name}
                      onMouseEnter={(event) => {
                        if (event.clientX > 0 || event.clientY > 0) {
                          const nextX = event.clientX;
                          const nextY = event.clientY;
                          setMemberHoverCursorPos((prev) =>
                            prev && prev.x === nextX && prev.y === nextY
                              ? prev
                              : { x: nextX, y: nextY }
                          );
                        }
                      }}
                      onMouseMove={(event) => {
                        if (event.clientX > 0 || event.clientY > 0) {
                          const nextX = event.clientX;
                          const nextY = event.clientY;
                          setMemberHoverCursorPos((prev) =>
                            prev && prev.x === nextX && prev.y === nextY
                              ? prev
                              : { x: nextX, y: nextY }
                          );
                        }
                      }}
                      onClick={(event) => {
                        if (suppressNextMemberClickRef.current) {
                          suppressNextMemberClickRef.current = false;
                          event.preventDefault();
                          event.stopPropagation();
                          return;
                        }
                        if (
                          isDeleteMode &&
                          member.kind === 'agent' &&
                          conversationId
                        ) {
                          handleToggleMemberDelete(spaceId, conversationId);
                          return;
                        }
                        if (onOpen) {
                          onOpen();
                          return;
                        }
                        openPrivateChat(spaceId, member);
                      }}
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
                          config={getMemberAvatar(conversationId, name)}
                          sessionActive={Boolean(
                            isRunning || conv?.status === 'inprogress'
                          )}
                          data-testid={`collaboration-member-bot-avatar-${conversationId || name}`}
                        />
                        <span
                          className={cn(
                            'workspace-session-status',
                            `workspace-session-status--${tone}`
                          )}
                          data-status={tone}
                          title={t('conversation:children.status.' + tone, {
                            defaultValue: tone,
                          })}
                        />
                      </span>
                      <span className="collaboration-member-title-group">
                        <span className="collaboration-contact-name-line">
                          <span className="collaboration-member-name">
                            {name}
                          </span>
                          {chatEntry ? renderChatMeta(chatEntry) : null}
                        </span>
                        {lastMessageText ? (
                          <span
                            className="collaboration-member-subtitle collaboration-member-last-message"
                            data-testid={`collaboration-member-last-message-${conversationId || name}`}
                          >
                            {lastMessageText}
                          </span>
                        ) : null}
                      </span>
                      <span
                        className={cn(
                          'workspace-session-meta-idle gap-1.5',
                          !isDeleteMode &&
                            member.kind === 'agent' &&
                            Boolean(conversationId) &&
                            'collaboration-member-meta--hide-on-hover'
                        )}
                      >
                        {isRunning ? (
                          <Loader2
                            className="h-3.5 w-3.5 shrink-0 animate-spin text-[hsl(var(--warning))]"
                            aria-hidden="true"
                          />
                        ) : null}
                        {compactAge ? (
                          <span className="workspace-session-age">
                            {compactAge}
                          </span>
                        ) : null}
                        <span
                          className="inline-flex shrink-0 items-center"
                          data-testid={`collaboration-member-row-agent-icon-${conversationId || name}`}
                        >
                          {resolvedAgentId ? (
                            <AgentIcon
                              agent={
                                resolvedAgentId as ExecutorProfileId['executor']
                              }
                              className="h-3.5 w-3.5 shrink-0"
                            />
                          ) : (
                            <Bot
                              className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
                              aria-hidden="true"
                            />
                          )}
                        </span>
                      </span>
                    </button>
                  </TooltipTrigger>
                  {!draggingMember ? (
                    <TooltipContent
                      side="right"
                      align="start"
                      sideOffset={8}
                      data-cursor-positioned={
                        memberHoverCursorPos ? 'true' : 'false'
                      }
                      style={
                        memberHoverCursorPos
                          ? ({
                              '--member-hover-x': `${memberHoverCursorPos.x + 12}px`,
                              '--member-hover-y': `${memberHoverCursorPos.y + 12}px`,
                              position: 'fixed',
                              left: `${memberHoverCursorPos.x + 12}px`,
                              top: `${memberHoverCursorPos.y + 12}px`,
                            } as CSSProperties)
                          : undefined
                      }
                      className="session-card-hover-info collaboration-member-hover-info"
                      onClick={(event) => event.stopPropagation()}
                      onPointerDown={(event) => event.stopPropagation()}
                    >
                      <div
                        className="session-card-hover-body"
                        data-testid={`collaboration-member-hover-info-${conversationId || name}`}
                      >
                        <div className="session-card-hover-name">{name}</div>
                        <div className="session-card-hover-agent">
                          {resolvedAgentId ? (
                            <AgentIcon
                              agent={
                                resolvedAgentId as ExecutorProfileId['executor']
                              }
                              className="h-3.5 w-3.5"
                            />
                          ) : (
                            <Bot className="h-3.5 w-3.5 text-muted-foreground" />
                          )}
                          <span>{agentDisplayName}</span>
                        </div>
                        <div className="session-card-hover-meta">
                          <div className="session-card-hover-field">
                            <div className="session-card-hover-label">
                              {i18n.t('panels:ui.collabPage.workspace')}
                            </div>
                            <div
                              className={cn(
                                'session-card-hover-value',
                                workspaceDisplayLabel === '-' && 'is-empty'
                              )}
                              data-testid={`collaboration-member-hover-workspace-${conversationId || name}`}
                            >
                              {workspaceDisplayLabel}
                            </div>
                          </div>
                          <div className="session-card-hover-field">
                            <div className="session-card-hover-label">
                              {i18n.t('panels:ui.collabPage.team')}
                            </div>
                            <div
                              className={cn(
                                'session-card-hover-value',
                                teamDisplayLabel === '-' && 'is-empty'
                              )}
                              data-testid={`collaboration-member-hover-team-${conversationId || name}`}
                            >
                              {teamDisplayLabel}
                            </div>
                          </div>
                        </div>
                      </div>
                    </TooltipContent>
                  ) : null}
                </Tooltip>
              </TooltipProvider>
              {!isDeleteMode && member.kind === 'agent' && conversationId ? (
                <div className="collaboration-member-hover-actions">
                  <Button
                    type="button"
                    variant="icon"
                    size="icon"
                    className="collaboration-expand collaboration-edit-name-btn"
                    aria-label={t('collaborationSpace.renameMemberAria', {
                      name,
                      defaultValue: `${COPY.renameMember} ${name}`,
                    })}
                    onClick={() => {
                      setRenameSpaceId(spaceId);
                      setRenameConversationId(conversationId);
                      setRenameNickname(String(member.nickname ?? name));
                      setRenameAvatar(getMemberAvatar(conversationId, name));
                      setRenameOperationId(crypto.randomUUID());
                      setRenameError('');
                      setRenameOpen(true);
                    }}
                  >
                    <Pencil className="h-3.5 w-3.5" aria-hidden="true" />
                  </Button>
                </div>
              ) : null}
            </>
          )}
          {isEditingMemberName && renameError ? (
            <p className="collaboration-error px-2 text-xs">{renameError}</p>
          ) : null}
        </div>
      </div>
    );
  };

  // Private chat: one agent member, rendered with that member's row (avatar,
  // name, last message); clicking opens the member's 1:1 chat.
  const renderDirectChatRow = (
    entry: Extract<ChatListEntry, { type: 'direct' }>
  ) => (
    <div
      key={entry.key}
      className="collaboration-chat-direct"
      data-testid={`collaboration-direct-chat-${entry.key}`}
      data-chat-type="direct"
    >
      {renderMemberRow(
        entry.spaceId,
        entry.member,
        () => openPrivateChat(entry.spaceId, entry.member, entry.threadId),
        entry
      )}
    </div>
  );

  return {
    renderChatMeta,
    nestedSessionList,
    renderMemberRow,
    renderDirectChatRow,
  };
}
