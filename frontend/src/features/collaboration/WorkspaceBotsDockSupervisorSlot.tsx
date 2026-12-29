import type { ReactNode } from 'react';
import { Bot, ChevronDown, ChevronRight } from 'lucide-react';
import { Button } from '@/components/ui/button';
import {
  getBotAvatar,
  getUnreadCount,
} from '@/features/bots/api/botAvatarStore';
import { botStatusTone } from '@/features/bots/lib/botUiUtils';
import { CollaborationStatusDot } from '@/features/collaboration/CollaborationStatusDot';
import {
  MemberBotAvatar,
  getBotNameColor,
} from '@/features/collaboration/MemberBotAvatar';
import { cn } from '@/lib/utils';
import type { BotChatSessionSummary } from 'shared/types';
import {
  partitionChatSessions,
  type InlineRenameState,
} from './workspaceBotsDockHelpers';
import type { WorkspaceBotsDockViewProps } from './WorkspaceBotsDockPanel';

type WorkspaceBotsDockSupervisorSlotProps = Pick<
  WorkspaceBotsDockViewProps,
  | 'supervisorBot'
  | 'isSupervisorDropTarget'
  | 'handleSupervisorDragOver'
  | 'handleSupervisorDragLeave'
  | 'handleSupervisorDrop'
  | 't'
  | 'inlineRename'
  | 'botSessionsById'
  | 'workerConvIdsByBotId'
  | 'collapsedSessionLists'
  | 'countsByBotId'
  | 'storeVersion'
  | 'activeTarget'
  | 'handleSelectBotPrimary'
  | 'handleSelectBotChildSession'
  | 'openSupervisorContextMenu'
  | 'toggleSessionList'
  | 'isDeleteMode'
> & {
  isEmptyAll: boolean;
  renderInlineRenameCard: (state: InlineRenameState) => ReactNode;
  renderNestedSessionList: (params: {
    entityKind: 'bot' | 'group';
    entityId: string;
    entityName: string;
    defaultAgentId?: string | null;
    sessions: readonly BotChatSessionSummary[];
    selectedSessionId: string | null;
    onSelect: (sessionId: string) => void;
    className?: string;
  }) => ReactNode;
};

export function WorkspaceBotsDockSupervisorSlot(
  props: WorkspaceBotsDockSupervisorSlotProps
) {
  const {
    isEmptyAll,
    supervisorBot,
    isSupervisorDropTarget,
    handleSupervisorDragOver,
    handleSupervisorDragLeave,
    handleSupervisorDrop,
    t,
    inlineRename,
    renderInlineRenameCard,
    botSessionsById,
    workerConvIdsByBotId,
    collapsedSessionLists,
    countsByBotId,
    storeVersion,
    activeTarget,
    handleSelectBotPrimary,
    handleSelectBotChildSession,
    openSupervisorContextMenu,
    toggleSessionList,
    renderNestedSessionList,
    isDeleteMode,
  } = props;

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

  if (inlineRename?.kind === 'bot' && inlineRename.id === supervisorBot.id) {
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

  const supKey = `bot:${supervisorBot.id}`;
  const { primarySession: supPrimarySession, childSessions: supChildSessions } =
    partitionChatSessions(
      botSessionsById[supervisorBot.id],
      workerConvIdsByBotId[supervisorBot.id]
    );
  const hasSupChildSessions = supChildSessions.length > 0;
  const isSupSessionsCollapsed = collapsedSessionLists.has(supKey);
  const supCounts = countsByBotId[supervisorBot.id] ?? {
    runningWorkers: 0,
    needsYouItems: 0,
  };
  const supUnread = getUnreadCount(supKey, storeVersion);
  const supBadgeTotal = supUnread + supCounts.needsYouItems;
  const supTone = botStatusTone(
    supervisorBot.status,
    supCounts.runningWorkers,
    botSessionsById[supervisorBot.id]
  );
  const supStatusTitle =
    supCounts.runningWorkers > 0
      ? t('sidebar.runningBadge', { count: supCounts.runningWorkers })
      : t(`sidebar.sessionStatus.${supTone}`);
  const supSelected =
    !isDeleteMode &&
    activeTarget?.type === 'bot' &&
    activeTarget.id === supervisorBot.id &&
    !activeTarget.conversationId;
  const supActiveChildConversationId =
    !isDeleteMode &&
    activeTarget?.type === 'bot' &&
    activeTarget.id === supervisorBot.id
      ? (activeTarget.conversationId ?? null)
      : null;
  const supAvatar = getBotAvatar(
    supervisorBot.id,
    supervisorBot.name,
    storeVersion
  );

  return (
    <>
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
              handleSelectBotPrimary(supervisorBot, supPrimarySession);
            }
          }}
        >
          <span
            className="collaboration-supervisor-avatar-wrap workspace-session-icon"
            aria-hidden="true"
            title={supStatusTitle}
          >
            <MemberBotAvatar
              config={supAvatar}
              gaze="up-right"
              sessionActive={supTone === 'inprogress'}
              className="collaboration-supervisor-avatar"
              data-testid={`dock-bot-avatar-${supervisorBot.id}`}
            />
            <CollaborationStatusDot
              tone={supTone}
              title={supStatusTitle}
              data-testid={`dock-bot-status-${supervisorBot.id}`}
            />
            {supBadgeTotal > 0 ? (
              <span className="collaboration-supervisor-unread collaboration-chat-unread">
                {supBadgeTotal > 99 ? '99+' : supBadgeTotal}
              </span>
            ) : null}
          </span>
          <span
            className="collaboration-supervisor-name"
            style={
              getBotNameColor(supAvatar)
                ? { color: getBotNameColor(supAvatar) }
                : undefined
            }
          >
            {supervisorBot.name}
          </span>
        </button>
        {!isDeleteMode && hasSupChildSessions ? (
          <div className="absolute right-1 top-1 flex items-center gap-0.5">
            <Button
              type="button"
              size="icon"
              variant="ghost"
              className={cn(
                'collaboration-expand collaboration-edit-name-btn transition-opacity',
                isSupSessionsCollapsed
                  ? 'opacity-100'
                  : 'opacity-0 group-hover:opacity-100 focus-visible:opacity-100'
              )}
              data-testid={`dock-toggle-sessions-bot-${supervisorBot.id}`}
              aria-expanded={!isSupSessionsCollapsed}
              aria-label={t('sidebar.toggleSessionsAria', {
                name: supervisorBot.name,
              })}
              onClick={(event) => {
                event.stopPropagation();
                toggleSessionList(supKey);
                if (event.detail > 0) {
                  event.currentTarget.blur();
                }
              }}
            >
              {isSupSessionsCollapsed ? (
                <ChevronRight className="h-3.5 w-3.5" aria-hidden="true" />
              ) : (
                <ChevronDown className="h-3.5 w-3.5" aria-hidden="true" />
              )}
            </Button>
          </div>
        ) : null}
      </div>
      {!isSupSessionsCollapsed
        ? renderNestedSessionList({
            entityKind: 'bot',
            entityId: supervisorBot.id,
            entityName: supervisorBot.name,
            defaultAgentId: supervisorBot.defaultAgentId,
            sessions: supChildSessions,
            selectedSessionId: supActiveChildConversationId,
            onSelect: (conversationId) =>
              handleSelectBotChildSession(supervisorBot, conversationId),
            className: 'mb-1.5 pl-1 pr-1',
          })
        : null}
    </>
  );
}
