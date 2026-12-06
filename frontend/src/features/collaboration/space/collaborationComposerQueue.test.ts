import { describe, expect, it } from 'vitest';
import type { ConversationInputPayload } from 'shared/types';
import type { QueuedMessage } from '@/components/tasks/follow-up/sessionComposerQueue';
import {
  editedCollaborationPayload,
  queueMoveSortKey,
  readCollaborationSendMode,
  writeCollaborationSendMode,
} from './collaborationComposerQueue';

function message(
  id: string,
  session_id = 'conv-a',
  sortKey = 1024n
): QueuedMessage {
  return {
    id,
    session_id,
    sortKey,
    revision: 7n,
    operationId: id,
    status: 'queued',
    created_at: '',
    updated_at: '',
    executorProfileId: { executor: 'CLAUDE_CODE' },
    data: { message: 'old body', images: [], pluginActions: [] },
  };
}

describe('collaboration composer queue', () => {
  it('edits only the message body while retaining routing, attachments and packed context', () => {
    const payload: ConversationInputPayload = {
      agentId: 'claude_code',
      workspaceId: 'ws',
      text: '[identity]\nold body\n[Group chat "Team" · from Person]\nold body\n\n[later context]\nold body',
      displayText: 'old body',
      images: ['image.png'],
      providerInstanceId: 'provider',
      collaborationOrigin: {
        spaceId: 'group-a',
        threadKind: 'group',
        senderKind: 'person',
        senderNickname: 'Person',
      },
    };
    const edited = editedCollaborationPayload(
      { ...message('i'), payload },
      'new body'
    );
    expect(edited).toEqual({
      ...payload,
      displayText: 'new body',
      text: '[identity]\nold body\n[Group chat "Team" · from Person]\nnew body\n\n[later context]\nold body',
    });
    expect(payload.displayText).toBe('old body');
  });

  it('refuses an unrecognizable packed prompt instead of discarding context', () => {
    const payload: ConversationInputPayload = {
      agentId: 'claude_code',
      workspaceId: 'ws',
      text: 'opaque packed context',
      displayText: 'old body',
    };
    expect(() =>
      editedCollaborationPayload({ ...message('i'), payload }, 'new')
    ).toThrow();
  });

  it('reorders only within the recipient conversation', () => {
    const a = message('a');
    const b = message('b', 'conv-b', 99999n);
    const c = message('c', 'conv-a', 2048n);
    expect(queueMoveSortKey([a, b, c], a, 1)).toBe(3072n);
    expect(queueMoveSortKey([a, b, c], c, -1)).toBe(0n);
    expect(queueMoveSortKey([a, b, c], a, -1)).toBeNull();
  });

  it('defaults safely and persists only valid modes per workspace', () => {
    localStorage.clear();
    expect(readCollaborationSendMode('ws')).toBe('queue');
    writeCollaborationSendMode('ws', 'guide');
    expect(readCollaborationSendMode('ws')).toBe('guide');
    expect(readCollaborationSendMode('other')).toBe('queue');
  });
});
