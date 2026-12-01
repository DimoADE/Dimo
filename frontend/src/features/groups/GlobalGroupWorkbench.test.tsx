import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { HotkeysProvider } from 'react-hotkeys-hook';
import type {
  BotItemRecord,
  BotRecord,
  GroupGovernanceMode,
  GroupMembershipV2Record,
  GroupSpaceV2Record,
} from 'shared/types';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import i18n from '@/i18n';
import {
  BackendTransportProvider,
  type BackendTransport,
} from '@/lib/transport';

import {
  GlobalGroupWorkbench,
  type GlobalGroupWorkbenchProps,
} from './GlobalGroupWorkbench';
import type { GroupMemberAssignment, GroupSpaceV2Detail } from './useGlobalGroups';

const MOCK_BOTS: BotRecord[] = [
  {
    id: 'bot-alpha',
    slug: 'alpha-lead',
    name: 'Alpha Coordinator',
    homePath: '~/.dimo/bots/alpha-lead',
    defaultAgentId: 'claude-code',
    defaultModel: 'claude-sonnet-4-5',
    status: 'active',
    createdAt: '2026-11-30T00:00:00Z',
    updatedAt: '2026-11-30T00:00:00Z',
  },
  {
    id: 'bot-beta',
    slug: 'beta-reviewer',
    name: 'Beta Reviewer',
    homePath: '~/.dimo/bots/beta-reviewer',
    defaultAgentId: 'codex',
    defaultModel: null,
    status: 'active',
    createdAt: '2026-11-30T00:00:00Z',
    updatedAt: '2026-11-30T00:00:00Z',
  },
];

function createGroupsTransport(
  initialDetails: GroupSpaceV2Detail[],
  initialItems: BotItemRecord[],
  initialMessages: Record<
    string,
    Array<{
      id: string;
      groupId: string;
      senderName: string | null;
      content: string;
      routedBotIds: string[];
      dispatchedTurns: Array<{
        botId: string;
        conversationId: string;
        turnId: string;
      }>;
      createdAt: string;
    }>
  > = {}
) {
  let details = [...initialDetails];
  const items = [...initialItems];
  const charterByGroup: Record<string, string> = {
    'grp-release': '# Release Squad Charter\n\nAlways verify checksums.',
  };
  const chatByGroup: Record<
    string,
    Array<{
      id: string;
      groupId: string;
      senderName: string | null;
      content: string;
      routedBotIds: string[];
      dispatchedTurns: Array<{
        botId: string;
        conversationId: string;
        turnId: string;
      }>;
      createdAt: string;
    }>
  > = { ...initialMessages };
  let messageSeq = 0;

  const call = vi.fn(
    async (command: string, args: Record<string, unknown> = {}) => {
      switch (command) {
        case 'bot_v2.list':
          return MOCK_BOTS;
        case 'group_v2.list':
          return details.map((d) => d.group);
        case 'group_v2.get': {
          const found = details.find((d) => d.group.id === args.groupId);
          if (!found) throw new Error('Group not found');
          return found;
        }
        case 'group_v2.create': {
          const id = `grp-${details.length + 1}`;
          const name = String(args.name);
          const slug =
            (args.slug as string | null) ??
            name.toLowerCase().replace(/\s+/g, '-');
          const group: GroupSpaceV2Record = {
            id,
            slug,
            name,
            homePath: `~/.dimo/groups/${slug}`,
            governanceMode: args.governanceMode as GroupGovernanceMode,
            tagHue: (args.tagHue as string | null | undefined) ?? null,
            status: 'active',
            createdAt: '2026-11-30T00:00:00Z',
            updatedAt: '2026-11-30T00:00:00Z',
          };
          const memberInputs = (args.members as GroupMemberAssignment[]) ?? [];
          const memberships: GroupMembershipV2Record[] = memberInputs.map(
            (m, idx) => ({
              id: `mem-${id}-${idx}`,
              groupId: id,
              botId: m.botId,
              role: m.role,
              createdAt: '2026-11-30T00:00:00Z',
              updatedAt: '2026-11-30T00:00:00Z',
            })
          );
          const created: GroupSpaceV2Detail = { group, memberships };
          details = [...details, created];
          return created;
        }
        case 'group_v2.update': {
          const id = String(args.groupId);
          const current = details.find((d) => d.group.id === id);
          if (!current) throw new Error('Group not found');
          const updatedGroup: GroupSpaceV2Record = {
            ...current.group,
            name: (args.name as string | undefined) ?? current.group.name,
            governanceMode:
              (args.governanceMode as GroupGovernanceMode | undefined) ??
              current.group.governanceMode,
            tagHue:
              args.tagHue !== undefined
                ? (args.tagHue as string | null)
                : current.group.tagHue,
          };
          const updatedMemberships: GroupMembershipV2Record[] = Array.isArray(
            args.members
          )
            ? (args.members as GroupMemberAssignment[]).map((m, idx) => ({
                id: `mem-${id}-${idx}`,
                groupId: id,
                botId: m.botId,
                role: m.role,
                createdAt: '2026-11-30T00:00:00Z',
                updatedAt: '2026-11-30T00:00:00Z',
              }))
            : current.memberships;
          const updated: GroupSpaceV2Detail = {
            group: updatedGroup,
            memberships: updatedMemberships,
          };
          details = details.map((d) => (d.group.id === id ? updated : d));
          return updated;
        }
        case 'group_v2.delete': {
          details = details.filter((d) => d.group.id !== args.groupId);
          return true;
        }
        case 'group_v2.items_list': {
          return items.filter(
            (item) =>
              item.groupId === args.groupId &&
              (!args.status || item.status === args.status)
          );
        }
        case 'group_v2.charter_read': {
          const id = String(args.groupId ?? '');
          return {
            content: charterByGroup[id] ?? '',
            path: `~/.dimo/groups/${id}/GROUP.md`,
          };
        }
        case 'group_v2.charter_write': {
          const id = String(args.groupId ?? '');
          const content = String(args.content ?? '');
          charterByGroup[id] = content;
          return {
            content,
            path: `~/.dimo/groups/${id}/GROUP.md`,
          };
        }
        case 'bot_v2.connector_accounts_list':
        case 'bot_v2.connector_bindings_list':
          return [];
        case 'group_v2.chat_list': {
          const id = String(args.groupId ?? '');
          return chatByGroup[id] ?? [];
        }
        case 'group_v2.chat_send': {
          const id = String(args.groupId ?? '');
          const content = String(args.content ?? '');
          messageSeq += 1;
          const messageId = `gmsg-${messageSeq}`;
          const createdAt = '2026-12-01T00:05:00Z';
          const dispatchedTurns = [
            {
              botId: 'bot-beta',
              conversationId: 'conv-beta-1',
              turnId: 'turn-group-9',
            },
          ];
          chatByGroup[id] = [
            ...(chatByGroup[id] ?? []),
            {
              id: messageId,
              groupId: id,
              senderName: null,
              content,
              routedBotIds: ['bot-beta'],
              dispatchedTurns,
              createdAt,
            },
          ];
          return {
            groupId: id,
            messageId,
            createdAt,
            routedBotIds: ['bot-beta'],
            dispatchedTurns,
          };
        }
        case 'conversation_detail': {
          if (args.conversationId === 'conv-beta-1') {
            return {
              timeline: {
                rows: [
                  {
                    row: {
                      kind: 'message_turn',
                      phase: 'completed',
                      turn: {
                        id: 'turn-group-9:user',
                        role: 'user',
                        timestamp: '2026-12-01T00:05:00Z',
                        blocks: [{ type: 'text', text: 'check hashes' }],
                      },
                    },
                  },
                  {
                    row: {
                      kind: 'message_turn',
                      phase: 'completed',
                      turn: {
                        id: 'turn-group-9:assistant',
                        role: 'assistant',
                        timestamp: '2026-12-01T00:05:02Z',
                        blocks: [
                          {
                            type: 'text',
                            text: 'All SHA-256 signing hashes verified clean.',
                          },
                        ],
                      },
                    },
                  },
                ],
              },
            };
          }
          return { timeline: { rows: [] } };
        }
        default:
          throw new Error(`Unexpected command: ${command}`);
      }
    }
  );

  const transport: BackendTransport = {
    environment: 'desktop',
    call,
    listen: vi.fn(async () => () => {}),
  };

  return { transport, call };
}

function renderWorkbench(
  transport: BackendTransport,
  props: GlobalGroupWorkbenchProps = {}
) {
  const queryClient = new QueryClient({
    defaultOptions: {
      queries: { retry: false },
      mutations: { retry: false },
    },
  });
  return render(
    <HotkeysProvider initiallyActiveScopes={['dialog', 'kanban', 'projects']}>
      <BackendTransportProvider transport={transport}>
        <QueryClientProvider client={queryClient}>
          <GlobalGroupWorkbench {...props} />
        </QueryClientProvider>
      </BackendTransportProvider>
    </HotkeysProvider>
  );
}

describe('GlobalGroupWorkbench', () => {
  beforeEach(async () => {
    await i18n.changeLanguage('en');
  });

  const seedDetails: GroupSpaceV2Detail[] = [
    {
      group: {
        id: 'grp-release',
        slug: 'release-squad',
        name: 'Release Squad',
        homePath: '~/.dimo/groups/release-squad',
        governanceMode: 'lead_coordinated',
        status: 'active',
        createdAt: '2026-11-30T00:00:00Z',
        updatedAt: '2026-11-30T00:00:00Z',
      },
      memberships: [
        {
          id: 'mem-1',
          groupId: 'grp-release',
          botId: 'bot-alpha',
          role: 'lead',
          createdAt: '2026-11-30T00:00:00Z',
          updatedAt: '2026-11-30T00:00:00Z',
        },
        {
          id: 'mem-2',
          groupId: 'grp-release',
          botId: 'bot-beta',
          role: 'member',
          createdAt: '2026-11-30T00:00:00Z',
          updatedAt: '2026-11-30T00:00:00Z',
        },
      ],
    },
  ];

  const seedItems: BotItemRecord[] = [
    {
      id: 'item-1',
      botId: 'bot-alpha',
      groupId: 'grp-release',
      parentItemId: null,
      title: 'Cut v2.4 release candidate',
      summary: 'Coordinate changelog and binary checksums across hosts.',
      status: 'working',
      priority: 'high',
      sourceKind: 'group',
      sourceRef: null,
      needsYouReason: null,
      needsYouPayload: null,
      waitingUntil: null,
      waitingEventTopic: null,
      version: 2,
      createdAt: '2026-11-30T01:00:00Z',
      updatedAt: '2026-11-30T02:00:00Z',
    },
    {
      id: 'item-2',
      botId: 'bot-beta',
      groupId: 'grp-release',
      parentItemId: null,
      title: 'Approve production signing key',
      summary: 'Awaiting owner approval before publishing signed artifacts.',
      status: 'needs_you',
      priority: 'urgent',
      sourceKind: 'im',
      sourceRef: null,
      needsYouReason: 'External release trigger requires owner confirmation.',
      needsYouPayload: null,
      waitingUntil: null,
      waitingEventTopic: null,
      version: 1,
      createdAt: '2026-11-30T01:30:00Z',
      updatedAt: '2026-11-30T02:10:00Z',
    },
  ];

  it('edits group governance mode & member roles and renders projected shared items via glass capsule', async () => {
    const user = userEvent.setup();
    const { transport, call } = createGroupsTransport(seedDetails, seedItems);

    renderWorkbench(transport);

    const trigger = await screen.findByTestId('group-glass-capsule-trigger');
    expect(trigger).toHaveAttribute('aria-label', 'Open Release Squad menu');
    const groupTitle = screen.getByTestId('group-glass-capsule-title');
    expect(groupTitle).toHaveTextContent('Release Squad');
    expect(
      groupTitle.style.getPropertyValue('--bot-capsule-accent')
    ).not.toBe('');

    // Open Tasks tab to inspect and filter shared items
    await user.click(trigger);
    await user.click(screen.getByTestId('group-glass-capsule-tab-tasks'));

    expect(
      await screen.findByText('Cut v2.4 release candidate')
    ).toBeInTheDocument();
    expect(
      screen.getByText('Approve production signing key')
    ).toBeInTheDocument();
    expect(
      screen.getByText(/External release trigger requires owner confirmation/i)
    ).toBeInTheDocument();

    // Filter shared items by member bot
    const sharedPanel = screen.getByRole('region', {
      name: 'Shared group items',
    });
    await user.selectOptions(
      within(sharedPanel).getByLabelText('Filter items by member bot'),
      'bot-beta'
    );

    expect(
      within(sharedPanel).queryByText('Cut v2.4 release candidate')
    ).not.toBeInTheDocument();
    expect(
      within(sharedPanel).getByText('Approve production signing key')
    ).toBeInTheDocument();

    // Switch to Customize tab to update governance mode, member roles & view connectors
    await user.click(screen.getByTestId('group-glass-capsule-tab-customize'));
    expect(
      await screen.findByTestId('group-customize-connectors-section')
    ).toBeInTheDocument();

    // Update governance mode from lead_coordinated to peer_round_robin via BotOptionSelect
    await user.click(screen.getByRole('combobox', { name: 'Governance mode' }));
    await user.click(
      await screen.findByRole('menuitem', {
        name: /Direct Mention \(Peer Round-Robin\)/i,
      })
    );

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('group_v2.update', {
        groupId: 'grp-release',
        governanceMode: 'peer_round_robin',
      });
    });

    // Promote Beta Reviewer from Member to Lead via BotOptionSelect
    await user.click(
      screen.getByRole('combobox', { name: 'Role for Beta Reviewer' })
    );
    await user.click(
      await screen.findByRole('menuitem', { name: /^Lead$/i })
    );

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('group_v2.update', {
        groupId: 'grp-release',
        members: [
          { botId: 'bot-alpha', role: 'lead' },
          { botId: 'bot-beta', role: 'lead' },
        ],
      });
    });
  });

  it('creates a new group with initial member Bot', async () => {
    const user = userEvent.setup();
    const { transport, call } = createGroupsTransport(seedDetails, seedItems);

    renderWorkbench(transport);

    await user.click(
      await screen.findByRole('button', { name: 'New Group' })
    );

    const dialog = await screen.findByRole('dialog');
    await user.type(
      within(dialog).getByLabelText('Group name'),
      'Incident Response'
    );
    expect(
      within(dialog).queryByTestId('create-group-advanced-toggle')
    ).toBeNull();
    await user.click(
      within(dialog).getByRole('button', { name: /Alpha Coordinator/i })
    );
    await user.click(
      within(dialog).getByRole('button', { name: 'Create group' })
    );

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'group_v2.create',
        expect.objectContaining({
          name: 'Incident Response',
          slug: null,
          governanceMode: 'lead_coordinated',
          members: [{ botId: 'bot-alpha', role: 'lead' }],
        })
      );
    });

    await waitFor(() => {
      expect(
        screen.getByTestId('group-glass-capsule-trigger')
      ).toHaveAttribute('aria-label', 'Open Incident Response menu');
    });
  });

  it('sends group chat messages with @mention chips by default and edits GROUP.md charter in Files', async () => {
    const user = userEvent.setup();
    const onNavigateToBot = vi.fn();
    const { transport, call } = createGroupsTransport(seedDetails, seedItems);

    renderWorkbench(transport, { onNavigateToBot });

    // 1. Group Chat is active by default — send message via @mention chip
    await user.click(
      await screen.findByRole('button', { name: 'beta-reviewer' })
    );
    const surface = screen.getByTestId('session-composer-editor');
    const editor = surface.querySelector(
      '[contenteditable="true"]'
    ) as HTMLDivElement;
    await user.click(editor);
    await user.type(editor, 'please check signing hashes');
    await user.click(screen.getByRole('button', { name: 'Send' }));

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('group_v2.chat_send', {
        groupId: 'grp-release',
        content: '@beta-reviewer please check signing hashes',
        senderName: null,
      });
    });

    const openBotBtn = await screen.findByRole('button', {
      name: /Open Beta Reviewer/i,
    });
    await user.click(openBotBtn);
    expect(onNavigateToBot).toHaveBeenCalledWith('bot-beta');

    // 2. Verify user bubble renders double-check delivery tick
    expect(
      document.querySelector('.collaboration-message-ticks[data-status="claimed"]')
    ).not.toBeNull();

    // 3. Open glass capsule -> Files tab, read and write GROUP.md
    await user.click(screen.getByTestId('group-glass-capsule-trigger'));
    await user.click(screen.getByTestId('group-glass-capsule-tab-files'));

    const charterBox = await screen.findByDisplayValue(
      /# Release Squad Charter/
    );
    await user.type(charterBox, '\n- Require two sign-offs.');
    await user.click(screen.getByRole('button', { name: 'Save charter' }));

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('group_v2.charter_write', {
        groupId: 'grp-release',
        content:
          '# Release Squad Charter\n\nAlways verify checksums.\n- Require two sign-offs.',
      });
    });

    // 4. Return to chat via capsule trigger and verify previously sent message survived tab switch
    await user.click(screen.getByTestId('group-glass-capsule-trigger'));
    expect(
      screen.getByText(/please check signing hashes/i)
    ).toBeInTheDocument();
  });

  it('renders compact dock switcher and updates capsule labels cleanly on zh-CN switch', async () => {
    const user = userEvent.setup();
    const { transport } = createGroupsTransport(seedDetails, seedItems);

    renderWorkbench(transport, { compact: true });

    expect(
      await screen.findByLabelText('Active group')
    ).toBeInTheDocument();

    await user.click(await screen.findByTestId('group-glass-capsule-trigger'));
    expect(
      screen.getByRole('tab', { name: /^Tasks/i })
    ).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: 'Files' })).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: 'Details' })).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: 'Customize' })).toBeInTheDocument();

    await act(async () => {
      await i18n.changeLanguage('zh-CN');
    });

    expect(
      await screen.findByRole('tab', { name: /^任务/ })
    ).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: '文件' })).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: '详情' })).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: '自定义' })).toBeInTheDocument();
  });

  it('switches to Event Routing & Pulse subtab in Tasks and renders aggregated token overview in Details', async () => {
    const user = userEvent.setup();
    const { transport } = createGroupsTransport(seedDetails, seedItems);

    renderWorkbench(transport);

    await user.click(await screen.findByTestId('group-glass-capsule-trigger'));
    await user.click(screen.getByTestId('group-glass-capsule-tab-tasks'));
    await user.click(
      await screen.findByRole('radio', { name: /Event Routing & Pulse/i })
    );

    expect(
      await screen.findByTestId('group-pulse-panel-section')
    ).toBeInTheDocument();

    await user.click(screen.getByTestId('group-glass-capsule-tab-details'));
    expect(
      await screen.findByTestId('group-details-token-overview')
    ).toBeInTheDocument();

    const alphaCard = screen.getByTestId('group-details-member-bot-alpha');
    expect(alphaCard).toHaveAttribute('data-collapsed', 'false');
    await user.click(
      within(alphaCard).getByRole('button', { name: 'Alpha Coordinator' })
    );
    expect(alphaCard).toHaveAttribute('data-collapsed', 'true');
  });

  it('hydrates persisted group chat messages and renders live member reply turns', async () => {
    const { transport, call } = createGroupsTransport(seedDetails, seedItems, {
      'grp-release': [
        {
          id: 'gmsg-persisted-1',
          groupId: 'grp-release',
          senderName: null,
          content: '@beta-reviewer check hashes',
          routedBotIds: ['bot-beta'],
          dispatchedTurns: [
            {
              botId: 'bot-beta',
              conversationId: 'conv-beta-1',
              turnId: 'turn-group-9',
            },
          ],
          createdAt: '2026-12-01T00:05:00Z',
        },
      ],
    });

    renderWorkbench(transport);

    expect(await screen.findByText(/check hashes/i)).toBeInTheDocument();

    const replyCard = await screen.findByTestId(
      'group-member-reply-bot-beta-turn-group-9'
    );
    expect(
      await within(replyCard).findByText(
        'All SHA-256 signing hashes verified clean.'
      )
    ).toBeInTheDocument();
    expect(await screen.findByText(/1\/1 replied/i)).toBeInTheDocument();

    expect(call).toHaveBeenCalledWith('group_v2.chat_list', {
      groupId: 'grp-release',
      limit: 100,
    });
  });
});
