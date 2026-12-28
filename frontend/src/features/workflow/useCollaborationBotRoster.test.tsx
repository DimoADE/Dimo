import { act, renderHook, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { BotRecord, GroupSpaceV2Record } from 'shared/types';

import { BOT_V2_HOST_EVENT_CHANNEL } from '@/features/bots/api/botV2Types';
import {
  resolveStaticBotIdentity,
  useCollaborationBotRoster,
} from './useCollaborationBotRoster';

const transportCallMock = vi.fn();
const backendListenMock = vi.fn();
const listenCollabChangedMock = vi.fn();
const loadSidebarItemsMock = vi.fn();

vi.mock('@/lib/transport', () => ({
  getBackendTransport: () => ({
    call: transportCallMock,
  }),
}));

vi.mock('@/lib/backendTransport', () => ({
  backendListen: (...args: unknown[]) => backendListenMock(...args),
}));

vi.mock('@/features/collaboration/collaborationApi', () => ({
  collaborationCall: vi.fn(),
  listenCollaborationSpaceChanged: (...args: unknown[]) =>
    listenCollabChangedMock(...args),
}));

vi.mock('@/features/collaboration/threadApi', () => ({
  loadSidebarItems: (...args: unknown[]) => loadSidebarItemsMock(...args),
}));

function makeBot(overrides: Partial<BotRecord> = {}): BotRecord {
  return {
    id: '6f3b10aa-1111-4222-8333-444444444444',
    slug: 'feedback-bot',
    name: '微信群日报助手',
    homePath: '/bots/feedback-bot',
    defaultAgentId: 'claude-code',
    defaultModel: null,
    avatarJson: JSON.stringify({
      color: 'indigo',
      shape: 'squircle',
      expression: 'smile',
    }),
    isSupervisor: false,
    status: 'active',
    createdAt: '2026-01-01T00:00:00Z',
    updatedAt: '2026-01-01T00:00:00Z',
    ...overrides,
  };
}

function makeGroup(
  overrides: Partial<GroupSpaceV2Record> = {}
): GroupSpaceV2Record {
  return {
    id: 'group-ops-1',
    slug: 'ops-room',
    name: '运维值班群',
    homePath: '/groups/ops-room',
    governanceMode: 'lead_coordinated',
    status: 'active',
    createdAt: '2026-01-01T00:00:00Z',
    updatedAt: '2026-01-01T00:00:00Z',
    ...overrides,
  };
}

describe('useCollaborationBotRoster', () => {
  const hostEventHandlers = new Map<string, (payload: unknown) => void>();

  beforeEach(() => {
    transportCallMock.mockReset();
    backendListenMock.mockReset();
    listenCollabChangedMock.mockReset();
    loadSidebarItemsMock.mockReset();
    hostEventHandlers.clear();

    listenCollabChangedMock.mockResolvedValue(() => undefined);
    backendListenMock.mockImplementation(
      async (event: string, handler: (payload: unknown) => void) => {
        hostEventHandlers.set(event, handler);
        return () => {
          hostEventHandlers.delete(event);
        };
      }
    );
    loadSidebarItemsMock.mockResolvedValue([]);
  });

  it('resolves Bot v2 names, slugs, avatars, and Group v2 spaces instead of UUID prefixes', async () => {
    const botA = makeBot();
    const botB = makeBot({
      id: 'a8093dbb-2222-4333-8444-555555555555',
      slug: 'gmail-digest',
      name: 'Gmail 午间汇报官',
      avatarJson: null,
    });
    const groupA = makeGroup();

    transportCallMock.mockImplementation(async (command: string) => {
      if (command === 'bot_v2.list') return [botA, botB];
      if (command === 'group_v2.list') return [groupA];
      return [];
    });

    const { result } = renderHook(() =>
      useCollaborationBotRoster('default', 'zh-CN')
    );

    await waitFor(() => {
      expect(result.current.bots).toHaveLength(2);
    });

    const resolvedA = result.current.resolveBotIdentity(botA.id);
    expect(resolvedA.displayName).toBe('微信群日报助手');
    expect(resolvedA.avatar).toEqual({
      color: 'indigo',
      shape: 'squircle',
      expression: 'smile',
    });

    const resolvedB = result.current.resolveBotIdentity(botB.id);
    expect(resolvedB.displayName).toBe('Gmail 午间汇报官');

    // Also resolves by slug
    expect(
      resolveStaticBotIdentity('gmail-digest', result.current.bots).displayName
    ).toBe('Gmail 午间汇报官');

    expect(result.current.resolveSpaceName(groupA.id)).toBe('运维值班群');
  });

  it('reloads when a bot_changed host event fires and updates renamed bots', async () => {
    const botId = 'e8c571cc-3333-4444-8555-666666666666';
    let currentName = '邮件晨报 Bot';
    transportCallMock.mockImplementation(async (command: string) => {
      if (command === 'bot_v2.list') {
        return [makeBot({ id: botId, name: currentName })];
      }
      if (command === 'group_v2.list') return [];
      return [];
    });

    const { result } = renderHook(() =>
      useCollaborationBotRoster('default', 'zh-CN')
    );

    await waitFor(() => {
      expect(result.current.resolveBotIdentity(botId).displayName).toBe(
        '邮件晨报 Bot'
      );
    });

    currentName = '谷歌邮箱晨报专员';
    act(() => {
      hostEventHandlers.get(BOT_V2_HOST_EVENT_CHANNEL)?.({
        kind: 'bot_changed',
        botId,
      });
    });

    await waitFor(() => {
      expect(result.current.resolveBotIdentity(botId).displayName).toBe(
        '谷歌邮箱晨报专员'
      );
    });
  });
});
