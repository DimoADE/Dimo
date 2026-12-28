import { memo, useCallback, useMemo, type MouseEvent } from 'react';
import { ArrowUpRight, Forward } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import type { ConversationDelegationView, MessageTurn } from 'shared/types';
import { AgentIcon, getAgentName } from '@/components/agents/AgentIcon';
import {
  MessageTurnView,
  type MessageTurnPhase,
} from '@/components/NormalizedConversation/MessageTurnView';
import type { TimelineQuestion } from '@/components/NormalizedConversation/TurnActivity';
import type { WorkspaceWithSession } from '@/types/attempt';
import {
  MemberBotAvatar,
  type MemberBotAvatarConfig,
} from '@/features/collaboration/MemberBotAvatar';
import {
  showsClusterAvatar,
  showsClusterName,
  type MemberMessageCluster,
} from '@/features/collaboration/messageCluster';
import {
  SpaceMessageBody,
  type MessageDeliveryTickStatus,
} from '@/features/collaboration/SpaceMessageBody';
import type { SpaceReaction } from '@/features/collaboration/spaceReactions';
import {
  formatForwardedTargetsLabel,
  type ForwardedTargetRecord,
} from './forwardedMessage';

const DIMO_CONVERSATION_URI_RE =
  /(dimo:\/\/conversation\/([a-zA-Z0-9_-]+)(?:\?env=([a-zA-Z0-9_-]+))?)/g;

export interface ParsedMessageSegment {
  type: 'text' | 'worker_uri';
  value: string;
  conversationId?: string;
  targetEnvironmentId?: string | null;
}

const EMPTY_WORKER_URI_SEGMENTS: ReadonlyArray<
  ParsedMessageSegment & { conversationId: string }
> = [];

export function parseDimoConversationLinks(
  text: string
): ParsedMessageSegment[] {
  const segments: ParsedMessageSegment[] = [];
  let cursor = 0;
  for (const match of text.matchAll(DIMO_CONVERSATION_URI_RE)) {
    const start = match.index ?? 0;
    if (start > cursor) {
      segments.push({ type: 'text', value: text.slice(cursor, start) });
    }
    segments.push({
      type: 'worker_uri',
      value: match[1],
      conversationId: match[2],
      targetEnvironmentId: match[3] ?? null,
    });
    cursor = start + match[0].length;
  }
  if (cursor < text.length) {
    segments.push({ type: 'text', value: text.slice(cursor) });
  }
  return segments;
}

export interface BotChatMessageRowProps {
  id: string;
  fromYou: boolean;
  content: string;
  cluster: MemberMessageCluster | null;
  authorName: string;
  avatar: MemberBotAvatarConfig;
  agentId?: string | null;
  modelLabel?: string | null;
  workspaceId?: string | null;
  workspacePath?: string | null;
  streaming?: boolean;
  /** Override avatar animation (defaults to `streaming`, keeping historical rows static). */
  avatarAnimated?: boolean;
  /** Whether to render assistant avatar, display name, and model meta (false in 1-on-1 Bot DM). */
  showIdentity?: boolean;
  deliveryStatus?: MessageDeliveryTickStatus;
  reactions?: readonly SpaceReaction[] | null;
  forwardedTo?: readonly ForwardedTargetRecord[] | null;
  onBubbleContextMenu?: (
    event: MouseEvent<HTMLElement>,
    messageId: string,
    content: string
  ) => void;
  onOpenWorkerTimeline?: (
    conversationId: string,
    targetEnvironmentId: string | null
  ) => void;
  /** Present when Bot tool call display mode is `'full'` and full MessageTurn data is available. */
  turn?: MessageTurn | null;
  turnPhase?: MessageTurnPhase;
  fullTurnAttempt?: WorkspaceWithSession | null;
  delegations?: ConversationDelegationView[];
  questions?: TimelineQuestion[];
  onOpenChild?: (childConversationId: string) => void;
}

export const BotChatMessageRow = memo(function BotChatMessageRow({
  id,
  fromYou,
  content,
  cluster,
  authorName,
  avatar,
  agentId,
  modelLabel,
  workspaceId,
  workspacePath,
  streaming = false,
  avatarAnimated,
  showIdentity = true,
  deliveryStatus = null,
  reactions = null,
  forwardedTo = null,
  onBubbleContextMenu,
  onOpenWorkerTimeline,
  turn = null,
  turnPhase,
  fullTurnAttempt = null,
  delegations,
  questions,
  onOpenChild,
}: BotChatMessageRowProps) {
  const { t } = useTranslation('bots');
  const forwardedLabel = useMemo(
    () =>
      forwardedTo && forwardedTo.length > 0
        ? formatForwardedTargetsLabel(forwardedTo, t)
        : '',
    [forwardedTo, t]
  );
  const workerUriSegments = useMemo(() => {
    if (fromYou) return EMPTY_WORKER_URI_SEGMENTS;
    const filtered = parseDimoConversationLinks(content).filter(
      (seg): seg is ParsedMessageSegment & { conversationId: string } =>
        seg.type === 'worker_uri' && Boolean(seg.conversationId)
    );
    return filtered.length > 0 ? filtered : EMPTY_WORKER_URI_SEGMENTS;
  }, [content, fromYou]);

  const handleContextMenu = useCallback(
    (event: MouseEvent<HTMLElement>) => {
      onBubbleContextMenu?.(event, id, content);
    },
    [content, id, onBubbleContextMenu]
  );

  if (fromYou) {
    return (
      <article
        className="collaboration-message"
        data-testid={`bot-chat-msg-${id}`}
        data-message-id={id}
        data-message-context-menu={onBubbleContextMenu ? 'true' : undefined}
        onContextMenu={onBubbleContextMenu ? handleContextMenu : undefined}
      >
        <SpaceMessageBody
          fromYou
          text={content}
          workspaceId={workspaceId ?? undefined}
          workspacePath={workspacePath ?? undefined}
          deliveryStatus={deliveryStatus ?? 'delivered'}
          deliveryTickTestId={`bot-chat-ticks-${id}`}
          reactions={reactions}
          streaming={streaming}
        />
        {forwardedLabel ? (
          <div
            data-testid={`message-forwarded-to-badge-${id}`}
            className="mt-1 flex items-center justify-end gap-1 px-1 text-[11px] text-muted-foreground"
          >
            <Forward className="h-3 w-3 shrink-0" aria-hidden="true" />
            <span>{forwardedLabel}</span>
          </div>
        ) : null}
      </article>
    );
  }

  const showName = showIdentity && showsClusterName(cluster);
  const showAvatar = showIdentity && showsClusterAvatar(cluster);
  const shouldAnimateAvatar = avatarAnimated ?? streaming;
  const resolvedModelText =
    modelLabel || (agentId ? getAgentName(agentId) : '');

  const renderFullTurn = Boolean(!fromYou && turn && fullTurnAttempt);

  return (
    <article
      className={
        renderFullTurn
          ? 'collaboration-message collaboration-message--full-turn'
          : 'collaboration-message'
      }
      data-cluster={cluster ?? undefined}
      data-testid={`bot-chat-msg-${id}`}
      data-message-id={id}
    >
      <div className="collaboration-message-row">
        {showIdentity ? (
          <div className="collaboration-message-avatar-slot">
            {showAvatar ? (
              <span className="collaboration-message-avatar">
                <MemberBotAvatar
                  config={avatar}
                  animated={shouldAnimateAvatar}
                  sessionActive={shouldAnimateAvatar && streaming}
                  className="h-10 w-10"
                  data-testid={`bot-chat-avatar-${id}`}
                />
              </span>
            ) : null}
          </div>
        ) : null}

        <div
          className="collaboration-message-main"
          data-message-context-menu={onBubbleContextMenu ? 'true' : undefined}
          onContextMenu={onBubbleContextMenu ? handleContextMenu : undefined}
        >
          {showName ? (
            <div className="collaboration-message-header">
              <p
                className="collaboration-message-name"
                style={{ color: avatar.color }}
              >
                {authorName}
              </p>
              {agentId || resolvedModelText ? (
                <span className="collaboration-message-agent-meta">
                  {agentId ? (
                    <AgentIcon
                      agent={agentId}
                      className="collaboration-message-agent-icon h-3.5 w-3.5 shrink-0"
                    />
                  ) : null}
                  {resolvedModelText ? (
                    <span className="collaboration-message-model-label">
                      {resolvedModelText}
                    </span>
                  ) : null}
                </span>
              ) : null}
            </div>
          ) : null}

          {renderFullTurn && turn && fullTurnAttempt ? (
            <MessageTurnView
              turn={turn}
              phase={turnPhase ?? (streaming ? 'streaming' : 'persisted')}
              attempt={fullTurnAttempt}
              task={null}
              workspacePath={workspacePath}
              collapseProcess={false}
              delegations={delegations}
              questions={questions}
              onOpenChild={onOpenChild}
            />
          ) : (
            <SpaceMessageBody
              fromYou={false}
              text={content}
              workspaceId={workspaceId ?? undefined}
              workspacePath={workspacePath ?? undefined}
              reactions={reactions}
              streaming={streaming}
            />
          )}

          {forwardedLabel ? (
            <div
              data-testid={`message-forwarded-to-badge-${id}`}
              className="mt-1 inline-flex items-center gap-1 px-1 text-[11px] text-muted-foreground"
            >
              <Forward className="h-3 w-3 shrink-0" aria-hidden="true" />
              <span>{forwardedLabel}</span>
            </div>
          ) : null}

          {workerUriSegments.length > 0 ? (
            <div className="mt-1.5 flex flex-wrap items-center gap-1.5 px-4">
              {workerUriSegments.map((segment, index) => (
                <button
                  key={`${id}-uri-${index}`}
                  type="button"
                  onClick={() =>
                    onOpenWorkerTimeline?.(
                      segment.conversationId,
                      segment.targetEnvironmentId ?? null
                    )
                  }
                  className="raised-control inline-flex h-6 items-center gap-1 rounded-sm px-1.5 font-mono text-xs text-foreground"
                >
                  <span>{segment.value}</span>
                  <ArrowUpRight
                    className="h-3 w-3 text-muted-foreground"
                    aria-hidden="true"
                  />
                </button>
              ))}
            </div>
          ) : null}
        </div>
      </div>
    </article>
  );
});
