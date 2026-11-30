import { describe, expect, it } from 'vitest';

import type { SidebarItem } from './spaceModel';
import {
  botRunsInFromOrigin,
  childSpaceSessions,
  findSidebarIdentityItem,
  identityDetailsThreadId,
  parseSpaceSession,
  parseSpaceSessions,
  spaceSessionRecord,
} from './spaceSessions';

describe('spaceSessions', () => {
  it('parses sidebar session payloads and hides the primary from nested lists', () => {
    const sessions = parseSpaceSessions([
      {
        thread_id: 'direct:m1',
        space_id: 'direct:m1',
        conversation_id: 'c1',
        name: '主会话',
        kind: 'dm',
        is_primary: true,
      },
      {
        thread_id: 'direct:m1/s2',
        conversation_id: 'c2',
        name: '竞品对比',
        kind: 'dm',
        agent_id: 'grok',
        status: 'inprogress',
        updated_at: '2026-11-27T00:00:00Z',
      },
    ]);
    expect(sessions).toHaveLength(2);
    expect(childSpaceSessions(sessions).map((s) => s.threadId)).toEqual([
      'direct:m1/s2',
    ]);
    expect(parseSpaceSession({ name: 'missing thread' })).toBeNull();
  });

  it('maps extra sessions to conversation titles without a Bot collaboration badge', () => {
    const record = spaceSessionRecord(
      {
        threadId: 'direct:m1/s2',
        spaceId: 'direct:m1/s2',
        conversationId: 'c2',
        name: '竞品对比',
        kind: 'dm',
        agentId: 'grok',
        status: 'inprogress',
        updatedAt: '2026-11-27T00:00:00Z',
        createdAt: '2026-11-26T00:00:00Z',
      },
      'ws-1'
    );
    expect(record.id).toBe('c2');
    expect(record.name).toBe('竞品对比');
    expect(record.collaboration).toBeNull();
    expect(record.agentId).toBe('grok');
    expect(record.isRunning).toBe(true);
  });

  it('resolves extra Bot and Group sessions to the family-root sidebar item', () => {
    const items: SidebarItem[] = [
      {
        kind: 'dm',
        thread_id: 'direct:m1',
        space_id: 'direct:m1',
        name: '小A',
        sessions: [
          {
            thread_id: 'direct:m1',
            conversation_id: 'c1',
            name: '主会话',
            kind: 'dm',
            is_primary: true,
          },
          {
            thread_id: 'direct:m1/s2',
            space_id: 'direct:m1/s2',
            conversation_id: 'c2',
            name: '竞品对比',
            kind: 'dm',
          },
        ],
      },
      {
        kind: 'group',
        thread_id: 'group-root',
        space_id: 'group-root',
        name: '设计',
        sessions: [
          {
            thread_id: 'group-extra',
            space_id: 'group-extra',
            conversation_id: 'g2',
            name: '设计 · 评审',
            kind: 'group',
          },
        ],
      },
    ];
    expect(findSidebarIdentityItem(items, 'direct:m1/s2')?.thread_id).toBe(
      'direct:m1'
    );
    expect(identityDetailsThreadId(items, 'direct:m1/s2')).toBe('direct:m1');
    expect(findSidebarIdentityItem(items, 'group-extra')?.space_id).toBe(
      'group-root'
    );
    expect(identityDetailsThreadId(items, 'group-extra')).toBe('group-root');
  });

  it('defaults Pulse runs-in to a new session, and binds extra origin chats', () => {
    expect(botRunsInFromOrigin(null)).toEqual({
      conversationScope: 'new_session',
    });
    expect(botRunsInFromOrigin('direct:m1')).toEqual({
      conversationScope: 'new_session',
    });
    expect(botRunsInFromOrigin('direct:m1/s2')).toEqual({
      conversationScope: 'bound_thread',
      threadId: 'direct:m1/s2',
    });
  });
});
