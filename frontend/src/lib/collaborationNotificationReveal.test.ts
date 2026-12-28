import { beforeEach, describe, expect, it, vi } from 'vitest';

import {
  clearCollaborationReveal,
  requestCollaborationReveal,
  resetCollaborationRevealForTest,
  subscribeCollaborationReveal,
} from './collaborationNotificationReveal';

describe('collaborationNotificationReveal', () => {
  beforeEach(() => {
    resetCollaborationRevealForTest();
  });

  it('replays a queued reveal target to a late subscriber until cleared', () => {
    requestCollaborationReveal({
      targetKind: 'bot',
      botId: 'bot-ops',
      name: 'Release Ops',
    });

    const first = vi.fn();
    const unsubFirst = subscribeCollaborationReveal(first);
    expect(first).toHaveBeenCalledWith({
      targetKind: 'bot',
      botId: 'bot-ops',
      name: 'Release Ops',
    });
    unsubFirst();

    clearCollaborationReveal();

    const second = vi.fn();
    const unsubSecond = subscribeCollaborationReveal(second);
    expect(second).not.toHaveBeenCalled();
    unsubSecond();
  });

  it('notifies active subscribers immediately for group targets', () => {
    const listener = vi.fn();
    const unsub = subscribeCollaborationReveal(listener);

    requestCollaborationReveal({
      targetKind: 'group',
      groupId: 'grp-alpha',
      botId: 'bot-ops',
      name: 'Alpha Squad',
    });

    expect(listener).toHaveBeenCalledWith({
      targetKind: 'group',
      groupId: 'grp-alpha',
      botId: 'bot-ops',
      name: 'Alpha Squad',
    });
    unsub();
  });
});
