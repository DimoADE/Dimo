import type {
  Dispatch,
  MouseEvent as ReactMouseEvent,
  MutableRefObject,
  PointerEvent as ReactPointerEvent,
  ReactNode,
  SetStateAction,
} from 'react';
import type { TFunction } from 'i18next';
import { Bot, Check, Pencil, Tag, X } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Checkbox } from '@/components/ui/checkbox';
import { Input } from '@/components/ui/input';
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from '@/components/ui/popover';
import { toast } from '@/components/ui/toast';
import { workspaceSessionStatusTone } from '@/components/workspace-session-list/workspaceSessionListModel';
import i18n from '@/i18n';
import { cn } from '@/lib/utils';
import {
  memberPreviewPanelId,
  previewMemberKey,
} from '../CollaborationPreviewDockview';
import { chatEntryThreadId, type ContactChromeState } from '../contactChrome';
import { GroupAvatar } from '../GroupAvatar';
import {
  MemberBotAvatar,
  MemberBotAvatarPicker,
  type MemberBotAvatarConfig,
} from '../MemberBotAvatar';
import { bubbleText, messagePreviewText } from '../SpaceMessageBody';
import {
  COPY,
  SPACE_TAG_PRESETS,
  VIRTUAL_DEFAULT_SPACE_ID,
  agentRoster,
  contactLastMessagePreview,
  directThreadIdFor,
  displayName,
  isCollabDmBootstrapPrompt,
  isMemberWorking,
  surfaceErrorCopy,
  type ChatListEntry,
  type SpaceMember,
  type SpaceTagConfig,
} from '../spaceModel';
import type { DraggingMemberState } from './spaceRuntimeHelpers';
import {
  CONTACT_AVATAR_PX,
  EMPTY_MEMBERS,
  EMPTY_MESSAGES,
  type ConversationOption,
  type SidebarDragPayload,
  type SidebarDropTarget,
  type Space,
  type SpaceMessage,
} from './types';

export interface SpaceGroupAndSupervisorRendererContext {
  t: TFunction;
  selectedId: string;
  activeDirectThreadId: string | null;
  selectedMemberKey: string;
  activePreviewTabId: string;
  hasActiveOverlay: boolean;
  contactChrome: ContactChromeState;
  supervisorEntry: Extract<ChatListEntry, { type: 'direct' }> | null;
  isSupervisorDropTarget: boolean;
  setIsSupervisorDropTarget: Dispatch<SetStateAction<boolean>>;
  sidebarDropTarget: SidebarDropTarget;
  draggingMember: DraggingMemberState;
  setDraggingMember: Dispatch<SetStateAction<DraggingMemberState>>;
  setPointerDragCursor: Dispatch<
    SetStateAction<{ x: number; y: number } | null>
  >;
  dropTargetSpaceId: string;
  setDropTargetSpaceId: Dispatch<SetStateAction<string>>;
  assignSupervisor: (memberRef: string | null) => Promise<void>;
  conversationById: Map<string, ConversationOption>;
  membersBySpace: Record<string, SpaceMember[]>;
  unassignedMembers: SpaceMember[];
  messages: SpaceMessage[];
  messagesBySpace: Record<string, SpaceMessage[]>;
  spaceTags: Record<string, SpaceTagConfig>;
  isDeleteMode: boolean;
  selectedDeleteSpaceIds: Set<string>;
  handleToggleSpaceDelete: (
    spaceId: string,
    rawSpaceMembers: SpaceMember[]
  ) => void;
  renameOpen: boolean;
  renameSpaceId: string;
  renameConversationId: string;
  renameNickname: string;
  renameAvatar: MemberBotAvatarConfig;
  renameError: string;
  setRenameOpen: Dispatch<SetStateAction<boolean>>;
  setRenameNickname: Dispatch<SetStateAction<string>>;
  setRenameAvatar: Dispatch<SetStateAction<MemberBotAvatarConfig>>;
  setRenameOperationId: Dispatch<SetStateAction<string>>;
  setRenameError: Dispatch<SetStateAction<string>>;
  renameMember: () => Promise<void>;
  renameSpaceOpen: boolean;
  renameSpaceTargetId: string;
  renameSpaceName: string;
  renameSpaceError: string;
  setRenameSpaceOpen: Dispatch<SetStateAction<boolean>>;
  setRenameSpaceTargetId: Dispatch<SetStateAction<string>>;
  setRenameSpaceName: Dispatch<SetStateAction<string>>;
  setRenameSpaceError: Dispatch<SetStateAction<string>>;
  renameSpace: () => Promise<void>;
  startSidebarPointerDrag: (
    event: ReactPointerEvent<HTMLElement>,
    payload: SidebarDragPayload
  ) => void;
  directThreadIdForMember: (member: SpaceMember) => string | undefined;
  suppressNextMemberClickRef: MutableRefObject<boolean>;
  openPrivateChat: (
    spaceId: string,
    member: SpaceMember,
    threadId?: string
  ) => void;
  openRowContactMenu: (
    event: ReactMouseEvent,
    entry: ChatListEntry,
    options?: { isSupervisor?: boolean }
  ) => void;
  isSpaceMember: (
    spaceId: string,
    conversationId: string,
    memberId?: string,
    nickname?: string
  ) => boolean;
  addMemberToSpace: (
    fromSpaceId: string,
    toSpaceId: string,
    conversationId: string,
    nickname: string,
    memberId?: string
  ) => Promise<void>;
  selectSpace: (spaceId: string, nextExpanded?: boolean) => void;
  closeAllOverlays: () => void;
  setSelectedId: (value: string | ((current: string) => string)) => void;
  setThreadVisible: (value: boolean) => void;
  setExpanded: (
    value:
      | Record<string, boolean>
      | ((current: Record<string, boolean>) => Record<string, boolean>)
  ) => void;
  updateSpaceTag: (spaceId: string, next: SpaceTagConfig | null) => void;
  getMemberAvatar: (
    conversationId: string | undefined,
    name: string
  ) => MemberBotAvatarConfig;
  renderChatMeta: (entry: ChatListEntry) => ReactNode;
  renderDirectChatRow: (
    entry: Extract<ChatListEntry, { type: 'direct' }>
  ) => ReactNode;
  nestedSessionList: (entry: ChatListEntry) => ReactNode;
}

export function createSpaceGroupAndSupervisorRenderers(
  ctx: SpaceGroupAndSupervisorRendererContext
) {
  const {
    t,
    selectedId,
    activeDirectThreadId,
    selectedMemberKey,
    activePreviewTabId,
    hasActiveOverlay,
    contactChrome,
    supervisorEntry,
    isSupervisorDropTarget,
    setIsSupervisorDropTarget,
    sidebarDropTarget,
    draggingMember,
    setDraggingMember,
    setPointerDragCursor,
    dropTargetSpaceId,
    setDropTargetSpaceId,
    assignSupervisor,
    conversationById,
    membersBySpace,
    unassignedMembers,
    messages,
    messagesBySpace,
    spaceTags,
    isDeleteMode,
    selectedDeleteSpaceIds,
    handleToggleSpaceDelete,
    renameOpen,
    renameSpaceId,
    renameConversationId,
    renameNickname,
    renameAvatar,
    renameError,
    setRenameOpen,
    setRenameNickname,
    setRenameAvatar,
    setRenameOperationId,
    setRenameError,
    renameMember,
    renameSpaceOpen,
    renameSpaceTargetId,
    renameSpaceName,
    renameSpaceError,
    setRenameSpaceOpen,
    setRenameSpaceTargetId,
    setRenameSpaceName,
    setRenameSpaceError,
    renameSpace,
    startSidebarPointerDrag,
    directThreadIdForMember,
    suppressNextMemberClickRef,
    openPrivateChat,
    openRowContactMenu,
    isSpaceMember,
    addMemberToSpace,
    selectSpace,
    closeAllOverlays,
    setSelectedId,
    setThreadVisible,
    setExpanded,
    updateSpaceTag,
    getMemberAvatar,
    renderChatMeta,
    renderDirectChatRow,
    nestedSessionList,
  } = ctx;

  const renderSupervisorSlot = () => {
    const isDropTarget =
      isSupervisorDropTarget || sidebarDropTarget?.kind === 'supervisor';
    const handleSupervisorDragOver = (event: React.DragEvent) => {
      event.preventDefault();
      event.stopPropagation();
      if (event.dataTransfer) {
        event.dataTransfer.dropEffect = 'move';
      }
      if (!isSupervisorDropTarget) {
        setIsSupervisorDropTarget(true);
      }
    };
    const handleSupervisorDragLeave = (
      event: React.DragEvent<HTMLDivElement>
    ) => {
      if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
        setIsSupervisorDropTarget(false);
      }
    };
    const handleSupervisorDrop = (event: React.DragEvent) => {
      event.preventDefault();
      event.stopPropagation();
      setIsSupervisorDropTarget(false);
      let payload = draggingMember;
      const raw =
        event.dataTransfer?.getData('application/x-dimo-space-member') ||
        event.dataTransfer?.getData('text/plain');
      if (raw) {
        try {
          payload = JSON.parse(raw) as {
            fromSpaceId: string;
            conversationId: string;
            nickname: string;
            memberId?: string;
          };
        } catch {
          // Use state fallback
        }
      }
      setDraggingMember(null);
      setPointerDragCursor(null);
      if (payload) {
        void assignSupervisor(
          payload.memberId || payload.conversationId || payload.nickname
        );
      }
    };

    if (!supervisorEntry) {
      return (
        <div
          className={cn(
            'collaboration-supervisor-slot is-empty',
            isDropTarget && 'is-drop-target'
          )}
          data-supervisor-slot="true"
          data-supervisor-empty="true"
          data-testid="collaboration-supervisor-slot"
          data-drop-state={isDropTarget ? 'target' : undefined}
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
            {t(
              'collaborationSpace.supervisorEmptyHint',
              '拖动助手到此设为主管'
            )}
          </span>
        </div>
      );
    }

    const { member, spaceId, threadId } = supervisorEntry;
    const conversationId = member.conversation_id ?? '';
    const memberKey = previewMemberKey(spaceId, member);
    const tabId = conversationId ? memberPreviewPanelId(conversationId) : '';
    const memberDirectId = directThreadIdFor(member, threadId);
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
    const isRunning = Boolean(conv?.turn_in_flight);
    const tone = workspaceSessionStatusTone({
      status: conv?.status ?? 'todo',
      isRunning,
    });
    const isEditingMemberName =
      renameOpen &&
      renameSpaceId === spaceId &&
      renameConversationId === conversationId &&
      Boolean(conversationId);

    return (
      <div
        className={cn(
          'collaboration-supervisor-slot',
          active && 'is-selected',
          isDropTarget && 'is-drop-target'
        )}
        data-supervisor-slot="true"
        data-supervisor-empty="false"
        data-testid="collaboration-supervisor-slot"
        data-drop-state={isDropTarget ? 'target' : undefined}
        onContextMenu={(event) =>
          openRowContactMenu(event, supervisorEntry, { isSupervisor: true })
        }
        onDragOver={handleSupervisorDragOver}
        onDragLeave={handleSupervisorDragLeave}
        onDrop={handleSupervisorDrop}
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
                  gaze="up-right"
                  sessionActive={Boolean(
                    isRunning || conv?.status === 'inprogress'
                  )}
                  className="collaboration-supervisor-rename-avatar"
                  data-testid={`collaboration-member-bot-avatar-${conversationId || name}`}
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
            {renameError ? (
              <p className="collaboration-error px-2 text-xs">{renameError}</p>
            ) : null}
          </div>
        ) : (
          <button
            type="button"
            className={cn(
              'collaboration-supervisor-card',
              !isDeleteMode && 'is-draggable'
            )}
            aria-label={name}
            data-testid="collaboration-supervisor-button"
            onPointerDown={(event) => {
              if (isDeleteMode || event.button !== 0) return;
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
            onClick={(event) => {
              if (suppressNextMemberClickRef.current) {
                suppressNextMemberClickRef.current = false;
                event.preventDefault();
                event.stopPropagation();
                return;
              }
              openPrivateChat(spaceId, member, threadId);
            }}
          >
            <span
              className="collaboration-supervisor-avatar-wrap workspace-session-icon"
              aria-hidden="true"
            >
              <MemberBotAvatar
                config={getMemberAvatar(conversationId, name)}
                gaze="up-right"
                sessionActive={Boolean(
                  isRunning || conv?.status === 'inprogress'
                )}
                className="collaboration-supervisor-avatar"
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
              {supervisorEntry.unreadCount ? (
                <span
                  className="collaboration-supervisor-unread collaboration-chat-unread"
                  data-testid={`collaboration-chat-meta-${supervisorEntry.key}`}
                >
                  {supervisorEntry.unreadCount}
                </span>
              ) : null}
            </span>
            <span className="collaboration-supervisor-name">{name}</span>
          </button>
        )}
        {nestedSessionList(supervisorEntry)}
      </div>
    );
  };

  const renderSpaceGroup = (
    space: Space,
    options: {
      isUnassigned?: boolean;
      isVirtualDefault?: boolean;
      entry?: Extract<ChatListEntry, { type: 'group' }>;
    } = {}
  ) => {
    const { isUnassigned = false, isVirtualDefault = false, entry } = options;
    // Flat chat list: group rows never expand into a member list.
    const open = false;
    // Requirement 1: User ('你') is an invisible member and never appears in the member list
    const loadedSpaceMembers = membersBySpace[space.space_id];
    const rawSpaceMembers = agentRoster(
      isUnassigned
        ? unassignedMembers
        : loadedSpaceMembers && loadedSpaceMembers.length > 0
          ? loadedSpaceMembers
          : entry?.members.length
            ? entry.members
            : EMPTY_MEMBERS
    );
    const groupActivityMembers = isUnassigned
      ? rawSpaceMembers
      : [...rawSpaceMembers, ...(entry?.members ?? [])];
    const isGroupActive = groupActivityMembers.some((member) => {
      const convId = String(member.conversation_id ?? '').trim();
      return convId ? isMemberWorking(conversationById.get(convId)) : false;
    });
    const visibleAgentCount = entry?.memberCount ?? rawSpaceMembers.length;
    const spaceLog =
      space.space_id === selectedId
        ? messages
        : (messagesBySpace[space.space_id] ?? EMPTY_MESSAGES);
    let groupLastFallback = '';
    for (let index = spaceLog.length - 1; index >= 0; index -= 1) {
      const text = bubbleText(spaceLog[index]?.envelope ?? {});
      if (text.trim() && !isCollabDmBootstrapPrompt(text)) {
        groupLastFallback = messagePreviewText(text);
        break;
      }
    }
    const groupLastMessage = contactLastMessagePreview(
      entry,
      groupLastFallback
    );
    const spaceMemberAvatars = rawSpaceMembers.map((member) =>
      getMemberAvatar(member.conversation_id ?? undefined, displayName(member))
    );
    const tagConfig =
      spaceTags[space.space_id] ??
      (entry?.tagColor ? { colorId: entry.tagColor } : undefined);
    const tagPreset = tagConfig
      ? SPACE_TAG_PRESETS.find((preset) => preset.id === tagConfig.colorId)
      : undefined;
    const isDropBlocked =
      sidebarDropTarget?.kind === 'blocked' &&
      sidebarDropTarget.spaceId === space.space_id;
    const isDropTarget =
      !isDropBlocked &&
      (dropTargetSpaceId === space.space_id ||
        (sidebarDropTarget?.kind === 'space' &&
          sidebarDropTarget.spaceId === space.space_id));
    const draggedIsMember = Boolean(
      draggingMember &&
        isSpaceMember(
          space.space_id,
          draggingMember.conversationId,
          draggingMember.memberId,
          draggingMember.nickname
        )
    );
    const isSpaceCheckedForDelete =
      !isUnassigned &&
      !isVirtualDefault &&
      selectedDeleteSpaceIds.has(space.space_id);
    const isEditingSpaceName =
      renameSpaceOpen && renameSpaceTargetId === space.space_id;
    const hasSpaceHoverActions =
      !isDeleteMode && !isUnassigned && !isEditingSpaceName;

    return (
      <div
        key={space.space_id}
        data-space-id={space.space_id}
        data-testid={`collaboration-space-group-${space.space_id}`}
        className={cn(
          'collaboration-space',
          isDropTarget && 'is-drop-target',
          isDropBlocked && 'is-drop-blocked'
        )}
        data-drop-state={
          isDropBlocked ? 'blocked' : isDropTarget ? 'target' : undefined
        }
        onDragOver={(event) => {
          // Already a member: leave the drop disallowed (no highlight).
          if (draggedIsMember) return;
          event.preventDefault();
          if (event.dataTransfer) {
            event.dataTransfer.dropEffect = 'move';
          }
          if (dropTargetSpaceId !== space.space_id) {
            setDropTargetSpaceId(space.space_id);
          }
        }}
        onDragLeave={(event) => {
          if (
            !event.currentTarget.contains(event.relatedTarget as Node | null)
          ) {
            setDropTargetSpaceId((current) =>
              current === space.space_id ? '' : current
            );
          }
        }}
        onDrop={(event) => {
          event.preventDefault();
          setDropTargetSpaceId('');
          let payload = draggingMember;
          const raw =
            event.dataTransfer?.getData('application/x-dimo-space-member') ||
            event.dataTransfer?.getData('text/plain');
          if (raw) {
            try {
              payload = JSON.parse(raw) as {
                fromSpaceId: string;
                conversationId: string;
                nickname: string;
                memberId?: string;
              };
            } catch {
              // Use state fallback
            }
          }
          setDraggingMember(null);
          setPointerDragCursor(null);
          if (payload && payload.fromSpaceId !== space.space_id) {
            if (
              isSpaceMember(
                space.space_id,
                payload.conversationId,
                payload.memberId,
                payload.nickname
              )
            ) {
              toast.info(
                t('collaborationSpace.memberAlreadyInGroup', {
                  name: payload.nickname,
                  defaultValue: '{{name}} 已在该群中',
                })
              );
              return;
            }
            void addMemberToSpace(
              payload.fromSpaceId,
              space.space_id,
              payload.conversationId,
              payload.nickname,
              payload.memberId
            );
          }
        }}
      >
        <div className="collaboration-space-row-outer">
          {isDeleteMode && !isUnassigned && !isVirtualDefault ? (
            <Checkbox
              className="collaboration-delete-checkbox"
              aria-label={i18n.t('panels:ui.collabPage.selectSpaceName', {
                name: space.name,
              })}
              checked={isSpaceCheckedForDelete}
              onCheckedChange={() =>
                handleToggleSpaceDelete(space.space_id, rawSpaceMembers)
              }
            />
          ) : null}
          <div
            className={cn(
              'workspace-session-row collaboration-space-row flex-1 min-w-0',
              !isDeleteMode &&
                !isUnassigned &&
                !isVirtualDefault &&
                !isEditingSpaceName &&
                'is-draggable',
              !isUnassigned && space.space_id === selectedId && 'is-selected'
            )}
            onPointerDown={(event) => {
              if (
                isDeleteMode ||
                isUnassigned ||
                isVirtualDefault ||
                isEditingSpaceName ||
                event.button !== 0
              ) {
                return;
              }
              if (event.currentTarget.closest('.collaboration-contact-row')) {
                return;
              }
              const targetEl = event.target as HTMLElement | null;
              if (
                targetEl?.closest(
                  '.collaboration-space-hover-actions, input, [role="checkbox"], form'
                )
              ) {
                return;
              }
              startSidebarPointerDrag(event, {
                kind: 'thread',
                threadId: entry?.threadId || space.space_id,
                spaceId: space.space_id,
                name: space.name,
              });
            }}
          >
            {isEditingSpaceName ? (
              <form
                className="workspace-session-row-main collaboration-space-header-main is-editing flex items-center gap-1.5"
                onSubmit={(event) => {
                  event.preventDefault();
                  void renameSpace().catch((cause: unknown) =>
                    setRenameSpaceError(surfaceErrorCopy(cause))
                  );
                }}
              >
                <GroupAvatar
                  avatars={spaceMemberAvatars}
                  tagHue={tagPreset?.hue}
                  sessionActive={isGroupActive}
                  size={CONTACT_AVATAR_PX}
                />
                <Input
                  aria-label={i18n.t('panels:ui.collabPage.spaceNameInput')}
                  value={renameSpaceName}
                  onChange={(event) => setRenameSpaceName(event.target.value)}
                  onKeyDown={(event) => {
                    if (event.key === 'Escape') {
                      event.preventDefault();
                      event.stopPropagation();
                      setRenameSpaceOpen(false);
                      setRenameSpaceError('');
                    }
                  }}
                  placeholder={t('collaborationSpace.spaceName', '空间名称')}
                  className="workspace-session-title-input h-6 min-w-0 flex-1 px-1.5 text-[12px]"
                  autoFocus
                />
                <Button
                  type="button"
                  variant="icon"
                  size="icon"
                  className="collaboration-expand h-6 w-6 shrink-0"
                  aria-label={i18n.t('panels:ui.collabPage.cancelSpaceRename')}
                  onClick={() => {
                    setRenameSpaceOpen(false);
                    setRenameSpaceError('');
                  }}
                >
                  <X className="h-3.5 w-3.5" aria-hidden="true" />
                </Button>
                <Button
                  type="submit"
                  variant="icon"
                  size="icon"
                  className="collaboration-expand h-6 w-6 shrink-0"
                  aria-label={i18n.t('panels:ui.collabPage.confirmSpaceRename')}
                  disabled={!renameSpaceName.trim()}
                >
                  <Check className="h-3.5 w-3.5" aria-hidden="true" />
                </Button>
              </form>
            ) : (
              <>
                <button
                  type="button"
                  className="workspace-session-row-main collaboration-space-header-main collaboration-contact-row-main"
                  aria-label={space.name}
                  onClick={(event) => {
                    if (suppressNextMemberClickRef.current) {
                      suppressNextMemberClickRef.current = false;
                      event.preventDefault();
                      event.stopPropagation();
                      return;
                    }
                    if (!isUnassigned && !isVirtualDefault) {
                      const nextOpen =
                        space.space_id === selectedId && !hasActiveOverlay
                          ? !open
                          : true;
                      selectSpace(space.space_id, nextOpen);
                    } else if (isVirtualDefault) {
                      const nextOpen =
                        selectedId === VIRTUAL_DEFAULT_SPACE_ID &&
                        !hasActiveOverlay
                          ? !open
                          : true;
                      closeAllOverlays();
                      setSelectedId(VIRTUAL_DEFAULT_SPACE_ID);
                      setThreadVisible(true);
                      setExpanded((current) => ({
                        ...current,
                        [space.space_id]: nextOpen,
                      }));
                    } else {
                      setExpanded((current) => ({
                        ...current,
                        [space.space_id]: !open,
                      }));
                    }
                  }}
                >
                  <GroupAvatar
                    avatars={spaceMemberAvatars}
                    tagHue={tagPreset?.hue}
                    sessionActive={isGroupActive}
                    size={CONTACT_AVATAR_PX}
                  />
                  <span className="collaboration-contact-name-line">
                    <span className="workspace-session-title is-cjk">
                      {space.name}
                    </span>
                    <span
                      className="collaboration-contact-count workspace-session-group-count"
                      aria-label={`${visibleAgentCount}`}
                    >
                      ({visibleAgentCount})
                    </span>
                    {entry ? renderChatMeta(entry) : null}
                  </span>
                  {groupLastMessage ? (
                    <span
                      className="collaboration-member-last-message"
                      data-testid={`collaboration-contact-last-message-${entry?.key ?? space.space_id}`}
                    >
                      {groupLastMessage}
                    </span>
                  ) : null}
                </button>
                {hasSpaceHoverActions ? (
                  <div className="collaboration-space-hover-actions">
                    <Popover>
                      <PopoverTrigger asChild>
                        <Button
                          type="button"
                          variant="icon"
                          size="icon"
                          className="collaboration-expand"
                          aria-label={i18n.t('panels:ui.collabPage.tagFor', {
                            name: space.name,
                          })}
                        >
                          <Tag className="h-3.5 w-3.5" aria-hidden="true" />
                        </Button>
                      </PopoverTrigger>
                      <PopoverContent align="end" className="w-52 p-2.5">
                        <div className="flex flex-col gap-2">
                          <div className="flex items-center justify-between gap-2">
                            <span className="text-xs font-bold text-[var(--text-strong)]">
                              {COPY.spaceTagLabel}
                            </span>
                            <button
                              type="button"
                              className="cursor-pointer text-xs text-[var(--text-muted)] transition-colors hover:text-[var(--text-strong)]"
                              onClick={() =>
                                updateSpaceTag(space.space_id, null)
                              }
                            >
                              {COPY.spaceTagClear}
                            </button>
                          </div>
                          <div className="flex flex-wrap gap-1.5">
                            {SPACE_TAG_PRESETS.map((preset) => {
                              const selectedTag =
                                tagConfig?.colorId === preset.id;
                              return (
                                <button
                                  key={preset.id}
                                  type="button"
                                  className={cn(
                                    'collaboration-tag-swatch',
                                    selectedTag && 'is-selected'
                                  )}
                                  onClick={() =>
                                    updateSpaceTag(
                                      space.space_id,
                                      selectedTag
                                        ? null
                                        : {
                                            colorId: preset.id,
                                            label: tagConfig?.label,
                                          }
                                    )
                                  }
                                >
                                  <span
                                    className="collaboration-space-tag-dot"
                                    style={{
                                      backgroundColor: `hsl(${preset.hue})`,
                                    }}
                                  />
                                  <span>{preset.label}</span>
                                </button>
                              );
                            })}
                          </div>
                        </div>
                      </PopoverContent>
                    </Popover>
                    <Button
                      type="button"
                      variant="icon"
                      size="icon"
                      className="collaboration-expand collaboration-edit-name-btn"
                      aria-label={i18n.t('panels:ui.collabPage.renameName', {
                        name: space.name,
                      })}
                      onClick={(event) => {
                        event.stopPropagation();
                        setRenameSpaceTargetId(space.space_id);
                        setRenameSpaceName(space.name);
                        setRenameSpaceError('');
                        setRenameSpaceOpen(true);
                      }}
                    >
                      <Pencil className="h-3.5 w-3.5" aria-hidden="true" />
                    </Button>
                  </div>
                ) : null}
              </>
            )}
          </div>
        </div>
        {isEditingSpaceName && renameSpaceError ? (
          <p className="collaboration-error px-2 text-xs">{renameSpaceError}</p>
        ) : null}
      </div>
    );
  };

  const renderChatEntry = (entry: ChatListEntry) =>
    entry.type === 'group'
      ? renderSpaceGroup(
          { space_id: entry.spaceId, name: entry.name },
          { entry }
        )
      : renderDirectChatRow(entry);

  // Grouped mode: rows can be dragged between sections and right-clicked.
  const renderSectionEntry = (entry: ChatListEntry) => (
    <div
      key={entry.key}
      className="collaboration-contact-row"
      data-testid={`collaboration-contact-row-${entry.key}`}
      data-pinned={
        contactChrome.pinned.includes(chatEntryThreadId(entry) ?? '')
          ? 'true'
          : undefined
      }
      onPointerDown={(event) => {
        // DM rows drag through their member row (member payload); group
        // chats drag as a thread onto contact-group sections or the canvas.
        const groupThreadId =
          entry.type === 'group' ? entry.threadId || entry.spaceId : '';
        if (entry.type !== 'group' || !groupThreadId || event.button !== 0)
          return;
        if (isDeleteMode) return;
        const targetEl = event.target as HTMLElement | null;
        if (
          targetEl?.closest(
            '.collaboration-space-hover-actions, input, [role="checkbox"], form'
          )
        )
          return;
        startSidebarPointerDrag(event, {
          kind: 'thread',
          threadId: groupThreadId,
          spaceId: entry.spaceId,
          name: entry.name,
        });
      }}
      onClickCapture={(event) => {
        if (entry.type === 'group' && suppressNextMemberClickRef.current) {
          suppressNextMemberClickRef.current = false;
          event.preventDefault();
          event.stopPropagation();
        }
      }}
      onContextMenu={(event) => openRowContactMenu(event, entry)}
    >
      {renderChatEntry(entry)}
      {nestedSessionList(entry)}
    </div>
  );

  return {
    renderSupervisorSlot,
    renderSpaceGroup,
    renderChatEntry,
    renderSectionEntry,
  };
}
