import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import {
  act,
  fireEvent,
  render,
  renderHook,
  screen,
  waitFor,
  within,
} from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { HotkeysProvider } from 'react-hotkeys-hook';
import type {
  BotItemRecord,
  BotRecord,
  BotStatus,
  GroupGovernanceMode,
  GroupMembershipV2Record,
  GroupSpaceV2Record,
} from 'shared/types';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import i18n from '@/i18n';
import { imagesApi } from '@/lib/api';
import {
  BackendTransportProvider,
  type BackendTransport,
} from '@/lib/transport';

import { CreateGroupDialog } from './CreateGroupDialog';
import {
  GlobalGroupWorkbench,
  type GlobalGroupWorkbenchProps,
} from './GlobalGroupWorkbench';
import { GroupChatPanel } from './GroupChatPanel';
import {
  useSendGroupChat,
  type GroupMemberAssignment,
  type GroupSpaceV2Detail,
} from './useGlobalGroups';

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
            status: (args.status as BotStatus | undefined) ?? current.group.status,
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
    await user.click(
      within(sharedPanel).getByRole('combobox', {
        name: 'Filter items by member bot',
      })
    );
    await user.click(
      await screen.findByRole('option', { name: 'Beta Reviewer' })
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
      await screen.findByRole('option', {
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
      await screen.findByRole('option', { name: /^Lead$/i })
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

    // 1. Group Chat is active by default — send message via readable @name mention chip
    expect(
      screen.queryByRole('button', { name: 'beta-reviewer' })
    ).toBeNull();
    await user.click(
      await screen.findByRole('button', { name: 'Beta Reviewer' })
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
        content: '@Beta Reviewer please check signing hashes',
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
    expect(screen.getByRole('tab', { name: 'Stats' })).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: 'Customize' })).toBeInTheDocument();

    await act(async () => {
      await i18n.changeLanguage('zh-CN');
    });

    expect(
      await screen.findByRole('tab', { name: /^任务/ })
    ).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: '文件' })).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: '统计' })).toBeInTheDocument();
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

  it('forwards shared item selection and stops thinking on group turn_error', async () => {
    const user = userEvent.setup();
    const onSelectItem = vi.fn();
    const { transport } = createGroupsTransport(seedDetails, seedItems, {
      'grp-release': [
        {
          id: 'gmsg-err-1',
          groupId: 'grp-release',
          senderName: null,
          content: '@alpha-lead run check',
          routedBotIds: ['bot-alpha'],
          dispatchedTurns: [
            {
              botId: 'bot-alpha',
              conversationId: 'conv-alpha-err',
              turnId: 'turn-err-1',
            },
          ],
          createdAt: '2026-12-01T00:06:00Z',
        },
      ],
    });
    const wrappedTransport: BackendTransport = {
      ...transport,
      call: (async (command: string, args: Record<string, unknown> = {}) => {
        if (
          command === 'conversation_detail' &&
          args.conversationId === 'conv-alpha-err'
        ) {
          return {
            summary: { id: 'conv-alpha-err', runtime_status: 'idle' },
            timeline: {
              rows: [
                {
                  row: {
                    kind: 'turn_error',
                    error: {
                      turn_id: 'turn-err-1',
                      message: 'Upstream rate limit',
                    },
                  },
                },
              ],
            },
          };
        }
        return transport.call(command as never, args as never);
      }) as BackendTransport['call'],
    };

    renderWorkbench(wrappedTransport, { onSelectItem });

    expect(await screen.findByText(/run check/i)).toBeInTheDocument();
    // turn_error settles the member reply instead of leaving "Thinking..." stuck
    await waitFor(() => {
      expect(screen.queryByText(/Thinking/i)).not.toBeInTheDocument();
    });

    await user.click(await screen.findByTestId('group-glass-capsule-trigger'));
    await user.click(screen.getByTestId('group-glass-capsule-tab-tasks'));
    const itemBtn = await screen.findByRole('button', {
      name: /Cut v2\.4 release candidate/i,
    });
    await user.click(itemBtn);
    expect(onSelectItem).toHaveBeenCalledWith(
      expect.objectContaining({
        id: 'item-1',
        botId: 'bot-alpha',
      })
    );
  });

  it('disables group creation with 0 members, shows governance description, and lets user choose Lead/Supervisor badge', async () => {
    const user = userEvent.setup();
    const { transport, call } = createGroupsTransport(seedDetails, seedItems);
    const queryClient = new QueryClient({
      defaultOptions: {
        queries: { retry: false },
        mutations: { retry: false },
      },
    });

    render(
      <HotkeysProvider initiallyActiveScopes={['dialog']}>
        <BackendTransportProvider transport={transport}>
          <QueryClientProvider client={queryClient}>
            <CreateGroupDialog
              open
              onOpenChange={vi.fn()}
              availableBots={MOCK_BOTS}
            />
          </QueryClientProvider>
        </BackendTransportProvider>
      </HotkeysProvider>
    );

    const dialog = await screen.findByRole('dialog');
    const submitBtn = within(dialog).getByRole('button', {
      name: 'Create group',
    });

    // Even after typing a name, submit stays disabled until >=1 member bot is selected
    await user.type(within(dialog).getByLabelText('Group name'), 'Ops Team');
    expect(submitBtn).toBeDisabled();
    expect(
      within(dialog).getByTestId('create-group-members-hint')
    ).toHaveTextContent(/at least one member bot/i);

    // Governance description renders directly beneath the selector and updates on change
    const governanceDesc = within(dialog).getByTestId(
      'create-group-governance-description'
    );
    expect(governanceDesc).toHaveTextContent(/Lead bot triages/i);

    await user.click(
      within(dialog).getByRole('combobox', { name: 'Governance mode' })
    );
    await user.click(
      await screen.findByRole('option', { name: /Supervisor Led/i })
    );
    expect(governanceDesc).toHaveTextContent(/Supervisor bot reviews plans/i);

    // Select both bots -> first selected gets Supervisor badge, clicking second promotes it
    await user.click(
      within(dialog).getByRole('button', { name: 'Alpha Coordinator' })
    );
    expect(submitBtn).toBeEnabled();
    expect(
      within(dialog).getByTestId('create-group-lead-badge-bot-alpha')
    ).toHaveTextContent('Supervisor');

    await user.click(
      within(dialog).getByRole('button', { name: 'Beta Reviewer' })
    );
    await user.click(
      within(dialog).getByRole('button', {
        name: /Set Beta Reviewer as Supervisor/i,
      })
    );
    expect(
      within(dialog).getByTestId('create-group-lead-badge-bot-beta')
    ).toHaveTextContent('Supervisor');
    expect(
      within(dialog).queryByTestId('create-group-lead-badge-bot-alpha')
    ).toBeNull();

    await user.click(submitBtn);
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'group_v2.create',
        expect.objectContaining({
          name: 'Ops Team',
          governanceMode: 'supervisor_led',
          members: [
            { botId: 'bot-alpha', role: 'member' },
            { botId: 'bot-beta', role: 'supervisor' },
          ],
        })
      );
    });
  });

  it('shows empty-bots helper hint in CreateGroupDialog when no active bots exist', async () => {
    const { transport } = createGroupsTransport(seedDetails, seedItems);
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });

    render(
      <HotkeysProvider initiallyActiveScopes={['dialog']}>
        <BackendTransportProvider transport={transport}>
          <QueryClientProvider client={queryClient}>
            <CreateGroupDialog open onOpenChange={vi.fn()} availableBots={[]} />
          </QueryClientProvider>
        </BackendTransportProvider>
      </HotkeysProvider>
    );

    const dialog = await screen.findByRole('dialog');
    expect(
      within(dialog).getByTestId('create-group-members-hint')
    ).toHaveTextContent(/Create a bot first/i);
    expect(
      within(dialog).getByRole('button', { name: 'Create group' })
    ).toBeDisabled();
  });

  it('replaces composer with actionable empty state when group has 0 members and shows welcome card with starter prompts when members exist', async () => {
    const user = userEvent.setup();
    const onOpenMembers = vi.fn();
    const { transport, call } = createGroupsTransport(seedDetails, seedItems);
    const queryClient = new QueryClient({
      defaultOptions: {
        queries: { retry: false },
        mutations: { retry: false },
      },
    });

    const { rerender } = render(
      <HotkeysProvider initiallyActiveScopes={['dialog']}>
        <BackendTransportProvider transport={transport}>
          <QueryClientProvider client={queryClient}>
            <GroupChatPanel
              groupId="grp-empty"
              groupName="Empty Squad"
              memberships={[]}
              availableBots={MOCK_BOTS}
              governanceMode="lead_coordinated"
              onOpenMembers={onOpenMembers}
            />
          </QueryClientProvider>
        </BackendTransportProvider>
      </HotkeysProvider>
    );

    expect(
      await screen.findByTestId('group-chat-no-members-empty')
    ).toBeInTheDocument();
    expect(screen.queryByTestId('group-chat-composer')).toBeNull();

    await user.click(screen.getByTestId('group-chat-add-members-cta'));
    expect(onOpenMembers).toHaveBeenCalledTimes(1);

    // Rerender with members and no messages -> welcome onboarding card with member strip, Lead badge, governance explanation & clickable starter chips
    rerender(
      <HotkeysProvider initiallyActiveScopes={['dialog']}>
        <BackendTransportProvider transport={transport}>
          <QueryClientProvider client={queryClient}>
            <GroupChatPanel
              groupId="grp-release"
              groupName="Release Squad"
              memberships={seedDetails[0].memberships}
              availableBots={MOCK_BOTS}
              governanceMode="lead_coordinated"
            />
          </QueryClientProvider>
        </BackendTransportProvider>
      </HotkeysProvider>
    );

    const welcomeCard = await screen.findByTestId('group-chat-welcome-card');
    expect(
      within(welcomeCard).getByTestId('group-welcome-governance')
    ).toHaveTextContent(/Lead bot triages/i);
    expect(
      within(welcomeCard).getByTestId('group-welcome-role-badge-bot-alpha')
    ).toHaveTextContent('Lead');
    expect(screen.getByTestId('group-chat-composer')).toBeInTheDocument();

    const firstStarter = within(welcomeCard).getByTestId(
      'group-welcome-starter-0'
    );
    const starterText = firstStarter.textContent ?? '';
    await user.click(firstStarter);

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('group_v2.chat_send', {
        groupId: 'grp-release',
        content: starterText,
        senderName: null,
      });
    });
  });

  it('renders inline turn_error with Retry button and interactive PermissionRequestStack & AgentQuestionCard in GroupMemberTurnReply', async () => {
    const user = userEvent.setup();
    const { transport, call } = createGroupsTransport(seedDetails, seedItems, {
      'grp-release': [
        {
          id: 'gmsg-interact-1',
          groupId: 'grp-release',
          senderName: null,
          content: '@alpha-lead deploy release candidate',
          routedBotIds: ['bot-alpha', 'bot-beta'],
          dispatchedTurns: [
            {
              botId: 'bot-alpha',
              conversationId: 'conv-alpha-err',
              turnId: 'turn-err-1',
            },
            {
              botId: 'bot-beta',
              conversationId: 'conv-beta-interact',
              turnId: 'turn-interact-1',
            },
          ],
          createdAt: '2026-12-01T00:08:00Z',
        },
      ],
    });

    const wrappedCall = vi.fn(
      async (command: string, args: Record<string, unknown> = {}) => {
        if (
          command === 'conversation_detail' &&
          args.conversationId === 'conv-alpha-err'
        ) {
          return {
            summary: { id: 'conv-alpha-err', runtime_status: 'idle' },
            timeline: {
              rows: [
                {
                  row: {
                    kind: 'turn_error',
                    error: {
                      turn_id: 'turn-err-1',
                      error: {
                        message: 'Upstream rate limit exceeded',
                        kind: 'rate_limit',
                      },
                    },
                  },
                },
              ],
            },
          };
        }
        if (
          command === 'conversation_detail' &&
          args.conversationId === 'conv-beta-interact'
        ) {
          return {
            summary: { id: 'conv-beta-interact', runtime_status: 'running' },
            timeline: {
              rows: [
                {
                  row: {
                    kind: 'permission_request',
                    request: {
                      permission_id: 'perm-grp-1',
                      title: 'Run release verification script',
                      status: 'pending',
                      options: [
                        { id: 'allow', label: 'Allow', kind: 'allow_once' },
                        { id: 'deny', label: 'Deny', kind: 'reject_once' },
                      ],
                    },
                  },
                },
                {
                  row: {
                    kind: 'question_request',
                    request: {
                      question_id: 'q-grp-1',
                      prompt: 'Select target release channel',
                      options: ['canary', 'stable'],
                      asked_at: '2026-12-01T00:08:02Z',
                    },
                    response: null,
                  },
                },
              ],
            },
          };
        }
        if (
          command === 'conversation_respond_permission' ||
          command === 'conversation_respond_question'
        ) {
          return undefined;
        }
        return call(command, args);
      }
    );

    const wrappedTransport: BackendTransport = {
      ...transport,
      call: wrappedCall as BackendTransport['call'],
    };

    renderWorkbench(wrappedTransport);

    // 1. Verify inline turn_error alert displays actual error message + Retry button
    const errAlert = await screen.findByTestId(
      'group-member-turn-error-bot-alpha-turn-err-1'
    );
    expect(errAlert).toHaveAttribute('role', 'alert');
    expect(errAlert).toHaveTextContent('Upstream rate limit exceeded');

    await user.click(
      screen.getByTestId('group-member-retry-bot-alpha-turn-err-1')
    );
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('group_v2.chat_send', {
        groupId: 'grp-release',
        content: '@alpha-lead deploy release candidate',
        senderName: null,
      });
    });

    // 2. Verify PermissionRequestStack & AgentQuestionCard mount inside the member reply card
    const interactions = await screen.findByTestId(
      'group-member-interactions-bot-beta-turn-interact-1'
    );
    expect(
      within(interactions).getByRole('heading', {
        name: 'Run release verification script',
      })
    ).toBeInTheDocument();
    expect(
      within(interactions).getByText('Select target release channel')
    ).toBeInTheDocument();

    // Approve permission request -> calls conversation_respond_permission
    await user.click(
      within(interactions).getByRole('button', { name: /Allow/i })
    );
    await waitFor(() => {
      expect(wrappedCall).toHaveBeenCalledWith(
        'conversation_respond_permission',
        expect.objectContaining({
          request: expect.objectContaining({
            conversationId: 'conv-beta-interact',
            permissionId: 'perm-grp-1',
          }),
        })
      );
    });

    // Answer agent question -> calls conversation_respond_question
    await user.click(
      within(interactions).getByRole('radio', { name: /canary/i })
    );
    const submitQuestionBtn = within(interactions)
      .getAllByRole('button')
      .find((btn) =>
        /submit|continue|send|confirm|确认|继续|提交/i.test(
          btn.textContent ?? ''
        )
      );
    expect(submitQuestionBtn).toBeDefined();
    if (submitQuestionBtn) {
      await user.click(submitQuestionBtn);
    }
    await waitFor(() => {
      expect(wrappedCall).toHaveBeenCalledWith(
        'conversation_respond_question',
        expect.objectContaining({
          request: expect.objectContaining({
            conversationId: 'conv-beta-interact',
            questionId: 'q-grp-1',
          }),
        })
      );
    });
  });

  it('forwards images and fileRefs in useSendGroupChat to group_v2.chat_send', async () => {
    const { transport, call } = createGroupsTransport(seedDetails, seedItems);
    const queryClient = new QueryClient({
      defaultOptions: {
        queries: { retry: false },
        mutations: { retry: false },
      },
    });

    const { result } = renderHook(() => useSendGroupChat(), {
      wrapper: ({ children }) => (
        <BackendTransportProvider transport={transport}>
          <QueryClientProvider client={queryClient}>
            {children}
          </QueryClientProvider>
        </BackendTransportProvider>
      ),
    });

    await act(async () => {
      await result.current.mutateAsync({
        groupId: 'grp-release',
        content: 'Inspect screenshot and diff',
        images: ['img-upload-1'],
        fileRefs: [{ path: 'src/app.ts', startLine: 10, endLine: 25 }],
      });
    });

    expect(call).toHaveBeenCalledWith('group_v2.chat_send', {
      groupId: 'grp-release',
      content: 'Inspect screenshot and diff',
      senderName: null,
      images: ['img-upload-1'],
      fileRefs: [{ path: 'src/app.ts', startLine: 10, endLine: 25 }],
    });
  });

  it('browses and edits multiple Group Home files (GROUP.md and MEMORY.md) via group_v2.home_*', async () => {
    const user = userEvent.setup();
    const { transport: baseTransport, call: baseCall } = createGroupsTransport(
      seedDetails,
      seedItems
    );
    const homeFiles: Record<string, { content: string; sha256: string }> = {
      'GROUP.md': {
        content: '# Release Squad Charter\n\nVerify builds.',
        sha256: 'sha-group-1',
      },
      'MEMORY.md': {
        content: '# Shared Group Memory\n\n- Cut releases on Tuesdays.',
        sha256: 'sha-memory-1',
      },
    };

    const call = vi.fn(
      async (command: string, args: Record<string, unknown> = {}) => {
        if (command === 'group_v2.home_list') {
          return [
            {
              relativePath: 'GROUP.md',
              isDir: false,
              sizeBytes: homeFiles['GROUP.md'].content.length,
              modifiedAt: '2026-12-01T00:00:00Z',
              sha256: homeFiles['GROUP.md'].sha256,
            },
            {
              relativePath: 'MEMORY.md',
              isDir: false,
              sizeBytes: homeFiles['MEMORY.md'].content.length,
              modifiedAt: '2026-12-01T00:00:00Z',
              sha256: homeFiles['MEMORY.md'].sha256,
            },
          ];
        }
        if (command === 'group_v2.home_read') {
          const path = String(args.path ?? '');
          const file = homeFiles[path];
          if (!file) throw new Error(`Missing file ${path}`);
          return {
            relativePath: path,
            content: file.content,
            sha256: file.sha256,
            sizeBytes: file.content.length,
          };
        }
        if (command === 'group_v2.home_write') {
          const path = String(args.path ?? '');
          const content = String(args.content ?? '');
          const nextSha = `sha-${path}-updated`;
          homeFiles[path] = { content, sha256: nextSha };
          return {
            relativePath: path,
            content,
            sha256: nextSha,
            sizeBytes: content.length,
          };
        }
        return baseCall(command, args);
      }
    );

    const transport: BackendTransport = {
      ...baseTransport,
      call,
    };

    renderWorkbench(transport);

    await user.click(await screen.findByTestId('group-glass-capsule-trigger'));
    await user.click(screen.getByTestId('group-glass-capsule-tab-files'));

    // GROUP.md is selected by default
    expect(
      await screen.findByDisplayValue(/# Release Squad Charter/)
    ).toBeInTheDocument();

    // Switch to MEMORY.md in the Group Home file tree
    const tree = screen.getByTestId('group-home-file-tree');
    await user.click(within(tree).getByText('MEMORY.md'));

    const memoryEditor = await screen.findByDisplayValue(
      /# Shared Group Memory/
    );
    await user.type(memoryEditor, '\n- Tag signed artifacts.');
    await user.click(screen.getByTestId('group-home-save-btn'));

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('group_v2.home_write', {
        groupId: 'grp-release',
        path: 'MEMORY.md',
        content:
          '# Shared Group Memory\n\n- Cut releases on Tuesdays.\n- Tag signed artifacts.',
        expectedSha256: 'sha-memory-1',
      });
    });
  });

  it('displays accurate group-isolated token statistics from group_v2.usage_summary in GroupDetailsPanel', async () => {
    const user = userEvent.setup();
    const { transport: baseTransport, call: baseCall } = createGroupsTransport(
      seedDetails,
      seedItems
    );

    const call = vi.fn(
      async (command: string, args: Record<string, unknown> = {}) => {
        if (command === 'group_v2.usage_summary') {
          return {
            groupId: 'grp-release',
            totalInputTokens: 9000,
            totalOutputTokens: 3500,
            totalTokens: 12500,
            members: [
              {
                botId: 'bot-alpha',
                conversationId: 'conv-grp-alpha',
                inputTokens: 6000,
                outputTokens: 2000,
                totalTokens: 8000,
                turnCount: 4,
              },
              {
                botId: 'bot-beta',
                conversationId: 'conv-grp-beta',
                inputTokens: 3000,
                outputTokens: 1500,
                totalTokens: 4500,
                turnCount: 2,
              },
            ],
          };
        }
        return baseCall(command, args);
      }
    );

    const transport: BackendTransport = {
      ...baseTransport,
      call,
    };

    renderWorkbench(transport);

    await user.click(await screen.findByTestId('group-glass-capsule-trigger'));
    await user.click(screen.getByTestId('group-glass-capsule-tab-details'));

    const overview = await screen.findByTestId('group-details-token-overview');
    await waitFor(() => {
      expect(
        within(overview).getByTestId('group-details-total-tokens')
      ).toHaveTextContent('12,500');
    });
    expect(
      within(overview).getByTestId('group-details-token-scope')
    ).toHaveTextContent(/group conversations only/i);

    const alphaCard = screen.getByTestId('group-details-member-bot-alpha');
    expect(alphaCard).toHaveTextContent('8,000 tokens');
    expect(alphaCard).toHaveTextContent('6,000');
    expect(alphaCard).toHaveTextContent('2,000');

    const betaCard = screen.getByTestId('group-details-member-bot-beta');
    expect(betaCard).toHaveTextContent('4,500 tokens');

    // Never queries 1-on-1 bot DMs for group token statistics
    expect(call).not.toHaveBeenCalledWith(
      'bot_v2.chat_list_sessions',
      expect.anything()
    );
  });

  it('jumps from 0-member empty state Add member bots CTA straight to Customize', async () => {
    const user = userEvent.setup();
    const emptyMemberDetails: GroupSpaceV2Detail[] = [
      {
        group: {
          ...seedDetails[0].group,
          id: 'grp-empty-members',
          name: 'Fresh Squad',
          slug: 'fresh-squad',
        },
        memberships: [],
      },
    ];
    const { transport } = createGroupsTransport(emptyMemberDetails, []);

    renderWorkbench(transport);

    const addMembersBtn = await screen.findByTestId(
      'group-chat-add-members-cta'
    );
    await user.click(addMembersBtn);

    expect(
      await screen.findByTestId('group-customize-panel')
    ).toBeInTheDocument();
  });

  it('keeps live updates active on message #1 when 3 concurrent group messages are sent and promotes hydrated running turns', async () => {
    const user = userEvent.setup();
    const chatHistory: Array<{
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
    }> = [];
    let sendSeq = 0;
    let alphaCompleted = false;

    const { transport: baseTransport, call: baseCall } = createGroupsTransport(
      seedDetails,
      seedItems
    );

    const call = vi.fn(
      async (command: string, args: Record<string, unknown> = {}) => {
        if (command === 'group_v2.chat_list') {
          return [...chatHistory];
        }
        if (command === 'group_v2.chat_send') {
          sendSeq += 1;
          const isFirst = sendSeq === 1;
          const turn = isFirst
            ? {
                botId: 'bot-alpha',
                conversationId: 'conv-alpha-concurrent-1',
                turnId: 'turn-concurrent-1',
              }
            : {
                botId: 'bot-beta',
                conversationId: `conv-beta-concurrent-${sendSeq}`,
                turnId: `turn-concurrent-${sendSeq}`,
              };
          const record = {
            id: `gmsg-concurrent-${sendSeq}`,
            groupId: String(args.groupId ?? 'grp-release'),
            senderName: null,
            content: String(args.content ?? ''),
            routedBotIds: [turn.botId],
            dispatchedTurns: [turn],
            createdAt: `2026-12-01T00:10:0${sendSeq}Z`,
          };
          chatHistory.push(record);
          return {
            groupId: record.groupId,
            messageId: record.id,
            createdAt: record.createdAt,
            routedBotIds: record.routedBotIds,
            dispatchedTurns: record.dispatchedTurns,
          };
        }
        if (command === 'conversation_detail') {
          const cid = String(args.conversationId ?? '');
          if (cid === 'conv-alpha-concurrent-1') {
            if (!alphaCompleted) {
              return {
                summary: { id: cid, runtime_status: 'running' },
                timeline: {
                  rows: [
                    {
                      row: {
                        kind: 'message_turn',
                        phase: 'streaming',
                        turn: {
                          id: 'turn-concurrent-1:assistant',
                          role: 'assistant',
                          timestamp: '2026-12-01T00:10:01Z',
                          blocks: [
                            { type: 'text', text: 'Scanning artifacts...' },
                          ],
                        },
                      },
                    },
                  ],
                },
              };
            }
            return {
              summary: { id: cid, runtime_status: 'idle' },
              timeline: {
                rows: [
                  {
                    row: {
                      kind: 'message_turn',
                      phase: 'completed',
                      turn: {
                        id: 'turn-concurrent-1:assistant',
                        role: 'assistant',
                        timestamp: '2026-12-01T00:10:09Z',
                        blocks: [
                          {
                            type: 'text',
                            text: 'Alpha completed deep audit.',
                          },
                        ],
                      },
                    },
                  },
                ],
              },
            };
          }
          if (cid === 'conv-beta-concurrent-2' || cid === 'conv-beta-concurrent-3') {
            const num = cid.endsWith('-2') ? '2' : '3';
            return {
              summary: { id: cid, runtime_status: 'idle' },
              timeline: {
                rows: [
                  {
                    row: {
                      kind: 'message_turn',
                      phase: 'completed',
                      turn: {
                        id: `turn-concurrent-${num}:assistant`,
                        role: 'assistant',
                        timestamp: `2026-12-01T00:10:0${num}Z`,
                        blocks: [{ type: 'text', text: `Beta quick ack #${num}` }],
                      },
                    },
                  },
                ],
              },
            };
          }
        }
        return baseCall(command, args);
      }
    );

    const transport: BackendTransport = {
      ...baseTransport,
      call,
    };

    const queryClient = new QueryClient({
      defaultOptions: {
        queries: { retry: false },
        mutations: { retry: false },
      },
    });

    const { unmount } = render(
      <HotkeysProvider initiallyActiveScopes={['dialog', 'kanban', 'projects']}>
        <BackendTransportProvider transport={transport}>
          <QueryClientProvider client={queryClient}>
            <GlobalGroupWorkbench />
          </QueryClientProvider>
        </BackendTransportProvider>
      </HotkeysProvider>
    );

    const sendGroupMessage = async (text: string) => {
      const surface = await screen.findByTestId('session-composer-editor');
      const editor = surface.querySelector(
        '[contenteditable="true"]'
      ) as HTMLDivElement;
      await user.click(editor);
      await user.type(editor, text);
      await user.click(screen.getByRole('button', { name: 'Send' }));
    };

    // Send 3 messages rapidly while message #1 stays streaming/in-flight
    await sendGroupMessage('First deep audit task');
    const firstReply = await screen.findByTestId(
      'group-member-reply-bot-alpha-turn-concurrent-1'
    );
    await waitFor(() => {
      expect(firstReply).toHaveAttribute('data-live-active', 'true');
      expect(firstReply).toHaveAttribute('data-reply-phase', 'replying');
    });

    await sendGroupMessage('Second quick ping');
    expect(
      await screen.findByTestId('group-member-reply-bot-beta-turn-concurrent-2')
    ).toBeInTheDocument();

    await sendGroupMessage('Third quick ping');
    expect(
      await screen.findByTestId('group-member-reply-bot-beta-turn-concurrent-3')
    ).toBeInTheDocument();

    // Even though message #1 is now index 0 of 3 (outside the last-2 isRecent window),
    // its live stream MUST remain active so it never freezes.
    expect(firstReply).toHaveAttribute('data-live-active', 'true');
    expect(firstReply).toHaveAttribute('data-reply-phase', 'replying');

    // Once message #1 completes and refreshes, it renders the final reply and releases live stream
    alphaCompleted = true;
    await act(async () => {
      await queryClient.invalidateQueries({
        queryKey: ['group_v2', 'member_turn_detail', 'conv-alpha-concurrent-1'],
      });
    });

    await waitFor(() => {
      expect(firstReply).toHaveTextContent('Alpha completed deep audit.');
      expect(firstReply).toHaveAttribute('data-reply-phase', 'completed');
      expect(firstReply).toHaveAttribute('data-live-active', 'false');
    });

    unmount();

    // Hydrating 3 persisted messages where message #1 is still running must promote it to live
    alphaCompleted = false;
    const freshClient = new QueryClient({
      defaultOptions: {
        queries: { retry: false },
        mutations: { retry: false },
      },
    });
    render(
      <HotkeysProvider initiallyActiveScopes={['dialog', 'kanban', 'projects']}>
        <BackendTransportProvider transport={transport}>
          <QueryClientProvider client={freshClient}>
            <GlobalGroupWorkbench />
          </QueryClientProvider>
        </BackendTransportProvider>
      </HotkeysProvider>
    );

    const hydratedFirst = await screen.findByTestId(
      'group-member-reply-bot-alpha-turn-concurrent-1'
    );
    await waitFor(() => {
      expect(hydratedFirst).toHaveAttribute('data-live-active', 'true');
    });
  });

  it('displays readable @name in mention chips and @ suggestions, falling back to @slug on duplicate names', async () => {
    const user = userEvent.setup();
    const { transport, call } = createGroupsTransport(seedDetails, seedItems);

    const { unmount } = renderWorkbench(transport);

    const alphaChip = await screen.findByTestId(
      'group-mention-chip-bot-alpha'
    );
    const betaChip = await screen.findByTestId('group-mention-chip-bot-beta');
    expect(alphaChip).toHaveTextContent('Alpha Coordinator');
    expect(betaChip).toHaveTextContent('Beta Reviewer');
    expect(alphaChip).toHaveAttribute('aria-label', 'Alpha Coordinator');
    expect(betaChip).toHaveAttribute('aria-label', 'Beta Reviewer');
    expect(screen.queryByRole('button', { name: 'alpha-lead' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'beta-reviewer' })).toBeNull();

    // Typing @ opens readable name suggestions
    const surface = screen.getByTestId('session-composer-editor');
    const editor = surface.querySelector(
      '[contenteditable="true"]'
    ) as HTMLDivElement;
    await user.click(editor);
    await user.type(editor, '@Beta');

    await waitFor(() => {
      expect(screen.getAllByText('Beta Reviewer').length).toBeGreaterThanOrEqual(
        2
      );
    });

    unmount();

    // Duplicate member display names fall back to unique @slug tokens for unambiguous routing
    const duplicateBots: BotRecord[] = [
      {
        ...MOCK_BOTS[0],
        id: 'bot-qa-1',
        slug: 'qa-east',
        name: 'QA Bot',
      },
      {
        ...MOCK_BOTS[1],
        id: 'bot-qa-2',
        slug: 'qa-west',
        name: 'QA Bot',
      },
    ];
    const duplicateMemberships: GroupMembershipV2Record[] = [
      {
        id: 'mem-qa-1',
        groupId: 'grp-release',
        botId: 'bot-qa-1',
        role: 'lead',
        createdAt: '2026-11-30T00:00:00Z',
        updatedAt: '2026-11-30T00:00:00Z',
      },
      {
        id: 'mem-qa-2',
        groupId: 'grp-release',
        botId: 'bot-qa-2',
        role: 'member',
        createdAt: '2026-11-30T00:00:00Z',
        updatedAt: '2026-11-30T00:00:00Z',
      },
    ];
    const dupQueryClient = new QueryClient({
      defaultOptions: {
        queries: { retry: false },
        mutations: { retry: false },
      },
    });
    render(
      <HotkeysProvider initiallyActiveScopes={['dialog', 'kanban', 'projects']}>
        <BackendTransportProvider transport={transport}>
          <QueryClientProvider client={dupQueryClient}>
            <GroupChatPanel
              groupId="grp-release"
              groupName="Release Squad"
              memberships={duplicateMemberships}
              availableBots={duplicateBots}
            />
          </QueryClientProvider>
        </BackendTransportProvider>
      </HotkeysProvider>
    );

    const qaEastChip = await screen.findByTestId('group-mention-chip-bot-qa-1');
    expect(qaEastChip).toHaveTextContent('QA Bot');
    expect(qaEastChip).toHaveAttribute('title', '@qa-east');
    await user.click(qaEastChip);

    const dupSurface = screen.getByTestId('session-composer-editor');
    const dupEditor = dupSurface.querySelector(
      '[contenteditable="true"]'
    ) as HTMLDivElement;
    await user.click(dupEditor);
    await user.type(dupEditor, 'verify build');
    await user.click(screen.getByRole('button', { name: 'Send' }));

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('group_v2.chat_send', {
        groupId: 'grp-release',
        content: '@qa-east verify build',
        senderName: null,
      });
    });
  });

  it('displays image previews for image-only sends, retries with preserved images without unhandled rejections, and shows placeholder for persisted empty-text messages', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const uploadSpy = vi.spyOn(imagesApi, 'upload').mockResolvedValue({
      id: 'img-grp-1',
      file_path: 'diagram-1.png',
      original_name: 'diagram.png',
      mime_type: 'image/png',
      size_bytes: 256n,
      hash: 'hash-grp-1',
      created_at: '2026-12-01T00:00:00Z',
      updated_at: '2026-12-01T00:00:00Z',
    });
    const originalCreateObjectURL = URL.createObjectURL;
    const originalRevokeObjectURL = URL.revokeObjectURL;
    URL.createObjectURL = vi.fn(() => 'blob:group-diagram-preview');
    URL.revokeObjectURL = vi.fn();

    const unhandledRejections: unknown[] = [];
    const onUnhandledRejection = (reason: unknown) => {
      unhandledRejections.push(reason);
    };
    process.on('unhandledRejection', onUnhandledRejection);

    try {
      const chatHistory: Array<{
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
      }> = [];
      let sendCount = 0;
      let rejectNextSend = false;

      const { transport: baseTransport, call: baseCall } =
        createGroupsTransport(seedDetails, seedItems);
      const call = vi.fn(
        async (command: string, args: Record<string, unknown> = {}) => {
          if (command === 'group_v2.chat_list') {
            return [...chatHistory];
          }
          if (command === 'group_v2.chat_send') {
            if (rejectNextSend) {
              throw new Error('Group gateway unavailable');
            }
            sendCount += 1;
            const record = {
              id: `gmsg-img-${sendCount}`,
              groupId: String(args.groupId ?? 'grp-release'),
              senderName: null,
              content: String(args.content ?? ''),
              routedBotIds: ['bot-beta'],
              dispatchedTurns: [
                {
                  botId: 'bot-beta',
                  conversationId: `conv-beta-img-${sendCount}`,
                  turnId: `turn-img-${sendCount}`,
                },
              ],
              createdAt: `2026-12-01T00:20:0${sendCount}Z`,
            };
            chatHistory.push(record);
            return {
              groupId: record.groupId,
              messageId: record.id,
              createdAt: record.createdAt,
              routedBotIds: record.routedBotIds,
              dispatchedTurns: record.dispatchedTurns,
            };
          }
          if (command === 'conversation_detail') {
            const cid = String(args.conversationId ?? '');
            if (cid === 'conv-beta-img-1' || cid === 'conv-beta-persisted') {
              const turnId =
                cid === 'conv-beta-img-1' ? 'turn-img-1' : 'turn-persisted-1';
              return {
                summary: { id: cid, runtime_status: 'failed' },
                timeline: {
                  rows: [
                    {
                      row: {
                        kind: 'turn_error',
                        error: {
                          turn_id: turnId,
                          error: {
                            message: 'Model rate limited',
                            kind: 'provider',
                          },
                        },
                      },
                    },
                  ],
                },
              };
            }
            if (cid === 'conv-beta-img-2') {
              return {
                summary: { id: cid, runtime_status: 'idle' },
                timeline: {
                  rows: [
                    {
                      row: {
                        kind: 'message_turn',
                        phase: 'completed',
                        turn: {
                          id: 'turn-img-2:assistant',
                          role: 'assistant',
                          timestamp: '2026-12-01T00:20:05Z',
                          blocks: [{ type: 'text', text: 'Diagram reviewed.' }],
                        },
                      },
                    },
                  ],
                },
              };
            }
          }
          return baseCall(command, args);
        }
      );

      const transport: BackendTransport = {
        ...baseTransport,
        call,
      };
      const queryClient = new QueryClient({
        defaultOptions: {
          queries: { retry: false },
          mutations: { retry: false },
        },
      });

      const { container, unmount } = render(
        <HotkeysProvider
          initiallyActiveScopes={['dialog', 'kanban', 'projects']}
        >
          <BackendTransportProvider transport={transport}>
            <QueryClientProvider client={queryClient}>
              <GlobalGroupWorkbench />
            </QueryClientProvider>
          </BackendTransportProvider>
        </HotkeysProvider>
      );

      await screen.findByTestId('group-chat-composer');
      const fileInput = container.querySelector(
        'input[type="file"]'
      ) as HTMLInputElement;
      expect(fileInput).toBeTruthy();

      const imageFile = new File(['png-bytes'], 'diagram.png', {
        type: 'image/png',
      });
      fireEvent.change(fileInput, { target: { files: [imageFile] } });

      await waitFor(() => {
        expect(uploadSpy).toHaveBeenCalledTimes(1);
      });

      await user.click(screen.getByRole('button', { name: /^send$/i }));

      await waitFor(() => {
        expect(call).toHaveBeenCalledWith('group_v2.chat_send', {
          groupId: 'grp-release',
          content: '',
          images: ['.vibe-images/diagram-1.png'],
          senderName: null,
        });
      });

      // Image-only message displays attachment preview chip instead of blank bubble
      const attachmentsEl = await screen.findByTestId(
        'group-chat-msg-attachments-gmsg-img-1'
      );
      expect(attachmentsEl).toHaveTextContent('diagram-1.png');

      // Member turn error renders Retry button, which re-sends preserved image payload
      const retryBtn = await screen.findByTestId(
        'group-member-retry-bot-beta-turn-img-1'
      );
      expect(retryBtn).toBeEnabled();
      await user.click(retryBtn);

      await waitFor(() => {
        const sendCalls = call.mock.calls.filter(
          ([cmd]) => cmd === 'group_v2.chat_send'
        );
        expect(sendCalls).toHaveLength(2);
        expect(sendCalls[1]?.[1]).toEqual({
          groupId: 'grp-release',
          content: '',
          images: ['.vibe-images/diagram-1.png'],
          senderName: null,
        });
      });

      // Rejected retry surfaces inline error and never leaks an unhandled rejection
      rejectNextSend = true;
      await user.click(retryBtn);

      await waitFor(() => {
        expect(
          screen.getByText('Group gateway unavailable')
        ).toBeInTheDocument();
      });
      await act(async () => {
        await Promise.resolve();
      });
      expect(unhandledRejections).toHaveLength(0);

      unmount();

      // Persisted empty-text message after reload renders subtle placeholder and disables retry
      chatHistory.length = 0;
      chatHistory.push({
        id: 'gmsg-persisted-empty',
        groupId: 'grp-release',
        senderName: null,
        content: '',
        routedBotIds: ['bot-beta'],
        dispatchedTurns: [
          {
            botId: 'bot-beta',
            conversationId: 'conv-beta-persisted',
            turnId: 'turn-persisted-1',
          },
        ],
        createdAt: '2026-12-01T00:30:00Z',
      });
      rejectNextSend = false;

      const freshClient = new QueryClient({
        defaultOptions: {
          queries: { retry: false },
          mutations: { retry: false },
        },
      });
      render(
        <HotkeysProvider
          initiallyActiveScopes={['dialog', 'kanban', 'projects']}
        >
          <BackendTransportProvider transport={transport}>
            <QueryClientProvider client={freshClient}>
              <GlobalGroupWorkbench />
            </QueryClientProvider>
          </BackendTransportProvider>
        </HotkeysProvider>
      );

      const placeholder = await screen.findByTestId(
        'group-chat-msg-placeholder-gmsg-persisted-empty'
      );
      expect(placeholder).toHaveTextContent('Image attachment');

      const disabledRetry = await screen.findByTestId(
        'group-member-retry-bot-beta-turn-persisted-1'
      );
      expect(disabledRetry).toBeDisabled();
    } finally {
      process.off('unhandledRejection', onUnhandledRejection);
      uploadSpy.mockRestore();
      URL.createObjectURL = originalCreateObjectURL;
      URL.revokeObjectURL = originalRevokeObjectURL;
    }
  });

  it('shows status banner and disables sending and retrying when group is archived or paused', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();

    const makeStatusTransport = (status: BotStatus) => {
      const detailsWithStatus: GroupSpaceV2Detail[] = [
        {
          ...seedDetails[0],
          group: {
            ...seedDetails[0].group,
            status,
          },
        },
      ];
      const { transport: baseTransport, call: baseCall } =
        createGroupsTransport(detailsWithStatus, seedItems);
      const call = vi.fn(
        async (command: string, args: Record<string, unknown> = {}) => {
          if (command === 'group_v2.chat_list') {
            return [
              {
                id: 'gmsg-status-1',
                groupId: 'grp-release',
                senderName: null,
                content: 'Check deployment readiness',
                routedBotIds: ['bot-beta'],
                dispatchedTurns: [
                  {
                    botId: 'bot-beta',
                    conversationId: 'conv-beta-status-1',
                    turnId: 'turn-status-1',
                  },
                ],
                createdAt: '2026-12-01T00:05:00Z',
              },
            ];
          }
          if (command === 'conversation_detail') {
            return {
              summary: { id: 'conv-beta-status-1', runtime_status: 'failed' },
              timeline: {
                rows: [
                  {
                    row: {
                      kind: 'turn_error',
                      error: {
                        turn_id: 'turn-status-1',
                        error: {
                          message: 'Upstream timeout',
                          kind: 'provider',
                        },
                      },
                    },
                  },
                ],
              },
            };
          }
          return baseCall(command, args);
        }
      );
      return {
        transport: { ...baseTransport, call } as BackendTransport,
        call,
      };
    };

    // 1. Archived group: banner visible, send + mention chips + member retry disabled, Resume reactivates
    const archived = makeStatusTransport('archived');
    const { unmount } = renderWorkbench(archived.transport);

    const archivedBanner = await screen.findByTestId('group-chat-status-banner');
    expect(archivedBanner).toHaveTextContent('This group is archived');
    expect(screen.getByTestId('group-mention-chip-bot-alpha')).toBeDisabled();
    expect(screen.getByRole('button', { name: /^send$/i })).toBeDisabled();

    const archivedRetry = await screen.findByTestId(
      'group-member-retry-bot-beta-turn-status-1'
    );
    expect(archivedRetry).toBeDisabled();

    await user.click(screen.getByTestId('group-chat-resume-btn'));
    await waitFor(() => {
      expect(archived.call).toHaveBeenCalledWith('group_v2.update', {
        groupId: 'grp-release',
        status: 'active',
      });
    });
    await waitFor(() => {
      expect(screen.queryByTestId('group-chat-status-banner')).toBeNull();
    });
    expect(screen.getByTestId('group-mention-chip-bot-alpha')).toBeEnabled();
    expect(
      screen.getByTestId('group-member-retry-bot-beta-turn-status-1')
    ).toBeEnabled();

    unmount();

    // 2. Paused group: paused banner visible, send + member retry disabled
    const paused = makeStatusTransport('paused');
    renderWorkbench(paused.transport);

    const pausedBanner = await screen.findByTestId('group-chat-status-banner');
    expect(pausedBanner).toHaveTextContent('This group is paused');
    expect(screen.getByRole('button', { name: /^send$/i })).toBeDisabled();
    expect(
      await screen.findByTestId('group-member-retry-bot-beta-turn-status-1')
    ).toBeDisabled();
  });
});
