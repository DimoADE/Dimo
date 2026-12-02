import { memo, useCallback, useMemo, type MouseEvent } from 'react';
import { ArrowUpRight } from 'lucide-react';
import { AgentIcon, getAgentName } from '@/components/agents/AgentIcon';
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
  streaming?: boolean;
  /** Override avatar animation (defaults to `streaming`, keeping historical rows static). */
  avatarAnimated?: boolean;
  deliveryStatus?: MessageDeliveryTickStatus;
  reactions?: readonly SpaceReaction[] | null;
  avatarAriaLabel?: string;
  onAvatarClick?: () => void;
  onBubbleContextMenu?: (
    event: MouseEvent<HTMLElement>,
    messageId: string,
    content: string
  ) => void;
  onOpenWorkerTimeline?: (
    conversationId: string,
    targetEnvironmentId: string | null
  ) => void;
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
  streaming = false,
  avatarAnimated,
  deliveryStatus = null,
  reactions = null,
  avatarAriaLabel,
  onAvatarClick,
  onBubbleContextMenu,
  onOpenWorkerTimeline,
}: BotChatMessageRowProps) {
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
        onContextMenu={onBubbleContextMenu ? handleContextMenu : undefined}
      >
        <SpaceMessageBody
          fromYou
          text={content}
          deliveryStatus={deliveryStatus ?? 'delivered'}
          deliveryTickTestId={`bot-chat-ticks-${id}`}
          reactions={reactions}
          streaming={streaming}
        />
      </article>
    );
  }

  const showName = showsClusterName(cluster);
  const showAvatar = showsClusterAvatar(cluster);
  const shouldAnimateAvatar = avatarAnimated ?? streaming;
  const resolvedModelText =
    modelLabel || (agentId ? getAgentName(agentId) : '');

  return (
    <article
      className="collaboration-message"
      data-cluster={cluster ?? undefined}
      data-testid={`bot-chat-msg-${id}`}
      data-message-id={id}
    >
      <div className="collaboration-message-row">
        <div className="collaboration-message-avatar-slot">
          {showAvatar ? (
            onAvatarClick ? (
              <button
                type="button"
                className="collaboration-message-avatar"
                aria-label={avatarAriaLabel ?? authorName}
                title={avatarAriaLabel ?? authorName}
                data-testid={`bot-chat-avatar-btn-${id}`}
                onClick={onAvatarClick}
              >
                <MemberBotAvatar
                  config={avatar}
                  animated={shouldAnimateAvatar}
                  sessionActive={shouldAnimateAvatar && streaming}
                  className="h-10 w-10"
                  data-testid={`bot-chat-avatar-${id}`}
                />
              </button>
            ) : (
              <span className="collaboration-message-avatar">
                <MemberBotAvatar
                  config={avatar}
                  animated={shouldAnimateAvatar}
                  sessionActive={shouldAnimateAvatar && streaming}
                  className="h-10 w-10"
                  data-testid={`bot-chat-avatar-${id}`}
                />
              </span>
            )
          ) : null}
        </div>

        <div
          className="collaboration-message-main"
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

          <SpaceMessageBody
            fromYou={false}
            text={content}
            reactions={reactions}
            streaming={streaming}
          />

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
