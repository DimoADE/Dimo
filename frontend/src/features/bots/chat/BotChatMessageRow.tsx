import { Fragment } from 'react';
import { ChatMessage, ChatMessageBubble } from '@astryxdesign/core/Chat';
import { ArrowUpRight } from 'lucide-react';
import { AgentIcon, getAgentName } from '@/components/agents/AgentIcon';
import { AstryxMarkdown } from '@/components/NormalizedConversation/AstryxMarkdown';
import { UserMessageMarkdown } from '@/components/NormalizedConversation/UserMessageMarkdown';
import {
  MemberBotAvatar,
  type MemberBotAvatarConfig,
} from '@/features/collaboration/MemberBotAvatar';
import {
  showsClusterAvatar,
  showsClusterName,
  type MemberMessageCluster,
} from '@/features/collaboration/messageCluster';

const DIMO_CONVERSATION_URI_RE =
  /(dimo:\/\/conversation\/([a-zA-Z0-9_-]+)(?:\?env=([a-zA-Z0-9_-]+))?)/g;

export interface ParsedMessageSegment {
  type: 'text' | 'worker_uri';
  value: string;
  conversationId?: string;
  targetEnvironmentId?: string | null;
}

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
  onOpenWorkerTimeline?: (
    conversationId: string,
    targetEnvironmentId: string | null
  ) => void;
}

export function BotChatMessageRow({
  id,
  fromYou,
  content,
  cluster,
  authorName,
  avatar,
  agentId,
  modelLabel,
  streaming = false,
  onOpenWorkerTimeline,
}: BotChatMessageRowProps) {
  if (fromYou) {
    return (
      <article className="collaboration-message" data-testid={`bot-chat-msg-${id}`}>
        <div className="conv-entry-item conv-user-msg flex flex-col items-end gap-1.5">
          <ChatMessage
            sender="user"
            density="compact"
            className="dimo-user-message"
          >
            <div className="collaboration-bubble-outer-row collaboration-bubble-outer-row--user">
              <div className="collaboration-bubble-shell">
                <ChatMessageBubble className="conv-user-bubble">
                  <UserMessageMarkdown value={content} />
                </ChatMessageBubble>
              </div>
            </div>
          </ChatMessage>
        </div>
      </article>
    );
  }

  const showName = showsClusterName(cluster);
  const showAvatar = showsClusterAvatar(cluster);
  const segments = parseDimoConversationLinks(content);
  const hasWorkerUris = segments.some((seg) => seg.type === 'worker_uri');
  const resolvedModelText =
    modelLabel || (agentId ? getAgentName(agentId) : '');

  return (
    <article
      className="collaboration-message"
      data-cluster={cluster ?? undefined}
      data-testid={`bot-chat-msg-${id}`}
    >
      <div className="collaboration-message-row">
        <div className="collaboration-message-avatar-slot">
          {showAvatar ? (
            <span className="collaboration-message-avatar">
              <MemberBotAvatar
                config={avatar}
                animated={streaming}
                sessionActive={streaming}
                className="h-10 w-10"
                data-testid={`bot-chat-avatar-${id}`}
              />
            </span>
          ) : null}
        </div>

        <div className="collaboration-message-main">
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

          <div className="conv-entry-item conv-assistant-msg collaboration-member-msg px-4 py-1.5 text-sm">
            <div className="collaboration-bubble-outer-row collaboration-bubble-outer-row--member">
              <div className="collaboration-bubble-shell">
                <div
                  className="conv-assistant-body collaboration-member-bubble"
                  data-testid="collaboration-member-bubble"
                >
                  {hasWorkerUris ? (
                    <div className="whitespace-pre-wrap break-words leading-relaxed">
                      {segments.map((segment, index) =>
                        segment.type === 'worker_uri' &&
                        segment.conversationId ? (
                          <button
                            key={`${id}-uri-${index}`}
                            type="button"
                            onClick={() =>
                              onOpenWorkerTimeline?.(
                                segment.conversationId!,
                                segment.targetEnvironmentId ?? null
                              )
                            }
                            className="raised-control mx-0.5 inline-flex h-6 items-center gap-1 rounded-sm px-1.5 font-mono text-xs text-foreground align-baseline"
                          >
                            <span>{segment.value}</span>
                            <ArrowUpRight
                              className="h-3 w-3 text-muted-foreground"
                              aria-hidden="true"
                            />
                          </button>
                        ) : (
                          <Fragment key={`${id}-txt-${index}`}>
                            {segment.value}
                          </Fragment>
                        )
                      )}
                    </div>
                  ) : (
                    <AstryxMarkdown value={content} />
                  )}
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>
    </article>
  );
}
