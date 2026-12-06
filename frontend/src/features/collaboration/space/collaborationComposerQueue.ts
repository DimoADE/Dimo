import type { ConversationInputPayload } from 'shared/types';
import type { QueuedMessage } from '@/components/tasks/follow-up/sessionComposerQueue';
import i18n from '@/i18n';

export type CollaborationSendMode = 'interrupt' | 'guide' | 'queue';

export function isCollaborationSendMode(
  value: unknown
): value is CollaborationSendMode {
  return value === 'interrupt' || value === 'guide' || value === 'queue';
}

function sendModeKey(workspaceId: string) {
  return `dimo.collaboration.sendMode.${workspaceId}`;
}

export function readCollaborationSendMode(
  workspaceId: string
): CollaborationSendMode {
  try {
    const value = window.localStorage.getItem(sendModeKey(workspaceId));
    return isCollaborationSendMode(value) ? value : 'queue';
  } catch {
    return 'queue';
  }
}

export function writeCollaborationSendMode(
  workspaceId: string,
  mode: CollaborationSendMode
) {
  try {
    window.localStorage.setItem(sendModeKey(workspaceId), mode);
  } catch {
    // The selected mode remains usable when storage is unavailable.
  }
}

export function editedCollaborationPayload(
  message: QueuedMessage,
  content: string
): ConversationInputPayload {
  const payload = message.payload;
  if (!payload)
    throw new Error(
      i18n.t('panels:collaborationSpace.sendMode.editUnavailable')
    );
  const previous = payload.displayText ?? message.data.message;
  let text = content;
  if (payload.text !== previous) {
    // A delivery can contain persona, quoted messages and newer group context.
    // Replace only the body immediately following its delivery envelope.
    const headers =
      /\[(?:Group chat(?: "[^\r\n]*")? · from |Message from )[^\r\n]*\]\r?\n/g;
    const starts = Array.from(
      payload.text.matchAll(headers),
      (match) => match.index! + match[0].length
    ).filter(
      (start) => previous.length > 0 && payload.text.startsWith(previous, start)
    );
    if (starts.length !== 1)
      throw new Error(
        i18n.t('panels:collaborationSpace.sendMode.promptChanged')
      );
    const start = starts[0];
    text =
      payload.text.slice(0, start) +
      content +
      payload.text.slice(start + previous.length);
  }
  return { ...payload, text, displayText: content };
}

export function queueMoveSortKey(
  messages: readonly QueuedMessage[],
  message: QueuedMessage,
  direction: -1 | 1
): bigint | null {
  if (message.status !== 'queued') return null;
  const queue = messages
    .filter(
      (candidate) =>
        candidate.session_id === message.session_id &&
        candidate.status === 'queued'
    )
    .sort((a, b) =>
      a.sortKey < b.sortKey ? -1 : a.sortKey > b.sortKey ? 1 : 0
    );
  const index = queue.findIndex((candidate) => candidate.id === message.id);
  if (index < 0) return null;
  const neighbor = queue[index + direction];
  if (!neighbor) return null;
  const outer = queue[index + direction * 2];
  return outer
    ? (neighbor.sortKey + outer.sortKey) / 2n
    : neighbor.sortKey + BigInt(direction) * 1024n;
}
