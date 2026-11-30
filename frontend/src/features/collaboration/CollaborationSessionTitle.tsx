import { useMemo } from 'react';

import { cn } from '@/lib/utils';

import { GroupAvatar } from './GroupAvatar';
import {
  MemberBotAvatar,
  readMemberBotAvatars,
  resolveMemberBotAvatar,
  type MemberBotAvatarConfig,
} from './MemberBotAvatar';
import {
  COLLABORATION_SESSION_USER_LABEL,
  type KanbanSessionCollaboration,
} from './sessionCollaboration';
import { readSpaceTags, SPACE_TAG_PRESETS } from './spaceModel';

export function isGroupCollaborationSession(
  collaboration: KanbanSessionCollaboration | null | undefined
): collaboration is KanbanSessionCollaboration {
  return collaboration?.threadKind === 'group';
}

export function resolveCollaborationSessionChrome(
  collaboration: KanbanSessionCollaboration,
  conversationId: string
): {
  isGroup: boolean;
  botAvatar: MemberBotAvatarConfig;
  groupAvatars: MemberBotAvatarConfig[];
  tagHue: string | undefined;
} {
  const isGroup = isGroupCollaborationSession(collaboration);
  const stored = readMemberBotAvatars();
  const tagColorId = isGroup
    ? readSpaceTags()[collaboration.threadId]?.colorId
    : undefined;
  return {
    isGroup,
    botAvatar: resolveMemberBotAvatar({
      conversationId,
      nickname: collaboration.memberName,
      identityMemberId: collaboration.memberId,
      stored,
    }),
    groupAvatars: isGroup
      ? collaboration.threadMembers.map((member) =>
          resolveMemberBotAvatar({
            conversationId: member.conversationId,
            nickname: member.name,
            identityMemberId: member.memberId,
            stored,
          })
        )
      : [],
    tagHue: tagColorId
      ? SPACE_TAG_PRESETS.find((preset) => preset.id === tagColorId)?.hue
      : undefined,
  };
}

/** Compact group avatar used as session-list / card chrome. */
export function CollaborationGroupAvatar({
  conversationId,
  collaboration,
  size = 16,
  className,
}: {
  conversationId: string;
  collaboration: KanbanSessionCollaboration;
  size?: number;
  className?: string;
}) {
  const { groupAvatars, tagHue } = useMemo(
    () => resolveCollaborationSessionChrome(collaboration, conversationId),
    [collaboration, conversationId]
  );
  if (groupAvatars.length === 0) return null;
  return (
    <GroupAvatar
      avatars={groupAvatars}
      tagHue={tagHue}
      size={size}
      className={cn('shrink-0', className)}
    />
  );
}

/**
 * Bot session title: `User → Bot` for a direct chat, `Group → Bot` for a
 * group seat. The group avatar lives on the session chrome (row icon / card);
 * the title keeps the group name, arrow, and Bot avatar.
 */
export function CollaborationSessionTitle({
  conversationId,
  collaboration,
  className,
}: {
  conversationId: string;
  collaboration: KanbanSessionCollaboration;
  className?: string;
}) {
  const { isGroup, botAvatar } = useMemo(
    () => resolveCollaborationSessionChrome(collaboration, conversationId),
    [collaboration, conversationId]
  );

  return (
    <span
      data-testid="collaboration-session-title"
      className={cn('flex min-w-0 items-center gap-1', className)}
    >
      {isGroup ? (
        <span className="min-w-0 truncate">{collaboration.threadName}</span>
      ) : (
        <span className="shrink-0 text-primary">
          {COLLABORATION_SESSION_USER_LABEL}
        </span>
      )}
      <span className="shrink-0 text-muted-foreground">→</span>
      <MemberBotAvatar
        config={botAvatar}
        animated={false}
        className="h-3.5 w-3.5 shrink-0"
      />
      <span className="min-w-0 truncate">{collaboration.memberName}</span>
    </span>
  );
}
