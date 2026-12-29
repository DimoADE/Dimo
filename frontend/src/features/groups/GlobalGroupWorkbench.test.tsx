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
  BotWorkerRunRecord,
  GroupGovernanceMode,
  GroupMembershipV2Record,
  GroupSpaceV2Record,
} from 'shared/types';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import i18n from '@/i18n';
import { imagesApi } from '@/lib/api';
import { pulseApi, type PulseDeckSnapshot } from '@/lib/api/pulse';
import {
  BackendTransportProvider,
  type BackendTransport,
} from '@/lib/transport';
import { resetSharedSpaceComposerDrafts } from '@/features/collaboration/spaceComposerDrafts';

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

vi.mock('@/components/previews/MarkdownRichTextEditor', () => ({
  default: ({
    markdown,
    label,
    workspacePath,
    isReadOnly,
    onMarkdownChange,
    onSave,
  }: {
    markdown: string;
    label: string;
    workspacePath: string | null;
    isReadOnly?: boolean;
    onMarkdownChange: (markdown: string) => void;
    onSave: () => void;
  }) => (
    <div
      data-testid="astryx-rich-text-editor"
      data-value={markdown}
      data-workspace-path={workspacePath ?? ''}
      data-readonly={isReadOnly ? 'true' : 'false'}
    >
      <div>{markdown}</div>
      <textarea
        aria-label={label}
        readOnly={isReadOnly}
        value={markdown}
        onChange={(event) => {
          if (!isReadOnly) onMarkdownChange(event.target.value);
        }}
        onKeyDown={(event) => {
          if (!isReadOnly && event.ctrlKey && event.key === 's') onSave();
        }}
      />
    </div>
  ),
}));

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
  > = {},
  initialWorkersByItemId: Record<string, BotWorkerRunRecord[]> = {}
) {
  let details = [...initialDetails];
  const items = [...initialItems];
  const workersByItemId: Record<string, BotWorkerRunRecord[]> = {
    ...initialWorkersByItemId,
  };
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

  const sessionsByGroup: Record<
    string,
    Array<{
      conversationId: string;
      name: string | null;
      createdAt: string;
      updatedAt: string;
      isActive: boolean;
      isPrimary: boolean;
    }>
  > = {};
  let sessionSeq = 0;

  const ensureGroupSessions = (groupId: string) => {
    if (!sessionsByGroup[groupId]) {
      sessionsByGroup[groupId] = [
        {
          conversationId: `gsess-${groupId}-primary`,
          name: null,
          createdAt: '2026-12-01T00:00:00Z',
          updatedAt: '2026-12-01T00:00:00Z',
          isActive: true,
          isPrimary: true,
        },
      ];
    }
    return sessionsByGroup[groupId];
  };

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
            status:
              (args.status as BotStatus | undefined) ?? current.group.status,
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
        case 'group_v2.interactive_cards_list': {
          return {
            groupId: String(args.groupId ?? ''),
            offers: [],
            googleSetupSnapshots: [],
            needsYouItems: items.filter(
              (item) =>
                item.groupId === args.groupId && item.status === 'needs_you'
            ),
          };
        }
        case 'bot_v2.items_list': {
          const matching = items.filter(
            (item) =>
              item.botId === args.botId &&
              (!args.groupId || item.groupId === args.groupId) &&
              (!args.status || item.status === args.status)
          );
          const subset: Record<string, BotWorkerRunRecord[]> = {};
          for (const item of matching) {
            subset[item.id] = workersByItemId[item.id] ?? [];
          }
          return { items: matching, workersByItemId: subset };
        }
        case 'bot_v2.workspace_topology': {
          return {
            hosts: [
              {
                environmentId: 'env-local',
                label: 'Local',
                isLocal: true,
              },
            ],
            projects: [
              {
                projectId: 'proj-dimo',
                name: 'Dimo',
                environmentId: 'env-local',
              },
            ],
          };
        }
        case 'bot_v2.worker_cancel': {
          const workerRunId = String(args.workerRunId ?? '');
          for (const itemId of Object.keys(workersByItemId)) {
            const list = workersByItemId[itemId];
            const found = list.find((w) => w.id === workerRunId);
            if (found) {
              const updated: BotWorkerRunRecord = {
                ...found,
                status: 'cancelled',
                updatedAt: '2026-12-01T00:20:00Z',
              };
              workersByItemId[itemId] = list.map((w) =>
                w.id === workerRunId ? updated : w
              );
              return updated;
            }
          }
          throw new Error('Worker not found');
        }
        case 'bot_v2.item_update': {
          const req =
            (args.request as Record<string, unknown> | undefined) ?? args;
          const itemId = String(req.itemId ?? '');
          const idx = items.findIndex((item) => item.id === itemId);
          if (idx === -1) throw new Error('Item not found');
          const next = {
            ...items[idx],
            status:
              (req.status as BotItemRecord['status'] | undefined) ??
              items[idx].status,
          };
          items[idx] = next;
          return next;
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
        case 'group_v2.chat_list_sessions': {
          const id = String(args.groupId ?? '');
          return ensureGroupSessions(id);
        }
        case 'group_v2.chat_new_session': {
          const id = String(args.groupId ?? '');
          sessionSeq += 1;
          const sessionId = `gsess-${id}-extra-${sessionSeq}`;
          const prev = ensureGroupSessions(id);
          sessionsByGroup[id] = [
            {
              conversationId: sessionId,
              name: `Session ${sessionSeq}`,
              createdAt: '2026-12-01T01:00:00Z',
              updatedAt: '2026-12-01T01:00:00Z',
              isActive: true,
              isPrimary: false,
            },
            ...prev.map((s) => ({ ...s, isActive: false })),
          ];
          return { groupId: id, sessionId };
        }
        case 'group_v2.chat_switch_session': {
          const id = String(args.groupId ?? '');
          const sessionId = String(args.sessionId ?? '');
          const prev = ensureGroupSessions(id);
          sessionsByGroup[id] = prev.map((s) => ({
            ...s,
            isActive: s.conversationId === sessionId,
          }));
          return { groupId: id, sessionId };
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
    resetSharedSpaceComposerDrafts();
    window.localStorage.clear();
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

  it('renders task owners in shared items and edits group name, tag, leader & messaging channels without MCP connectors', async () => {
    const user = userEvent.setup();
    const { transport, call } = createGroupsTransport(seedDetails, seedItems);

    renderWorkbench(transport);

    const trigger = await screen.findByTestId('group-glass-capsule-trigger');
    expect(trigger).toHaveAttribute('aria-label', 'Open Release Squad menu');
    const groupTitle = screen.getByTestId('group-glass-capsule-title');
    expect(groupTitle).toHaveTextContent('Release Squad');
    expect(groupTitle.style.getPropertyValue('--bot-capsule-accent')).not.toBe(
      ''
    );

    // Open Tasks tab: defaults to Automations (matching Bot), switch to Worker subtab.
    // Worker tab strictly displays dispatched BotWorkerRun sessions (excluding bare BotItems & NeedsYou).
    await user.click(trigger);
    await user.click(screen.getByTestId('group-glass-capsule-tab-tasks'));

    expect(
      await screen.findByTestId('group-automations-list')
    ).toBeInTheDocument();
    await user.click(await screen.findByRole('radio', { name: /Worker/i }));

    const sharedPanel = await screen.findByTestId('group-shared-items-panel');
    expect(
      within(sharedPanel).queryByTestId('group-shared-item-item-1')
    ).toBeNull();
    expect(
      within(sharedPanel).queryByTestId('worker-needs-you-item-2')
    ).toBeNull();
    expect(
      within(sharedPanel).getByText('No worker sessions')
    ).toBeInTheDocument();

    // Switch to Customize tab: single unified Basic Info container with Name, Tag & Members (no standalone Leader, no New Bot, no MCP connectors)
    await user.click(screen.getByTestId('group-glass-capsule-tab-customize'));
    const profileForm = await screen.findByTestId(
      'group-customize-profile-form'
    );
    const membersSection = within(profileForm).getByTestId(
      'group-customize-members-section'
    );
    expect(membersSection).toBeInTheDocument();
    expect(
      screen.queryByRole('combobox', { name: 'Governance mode' })
    ).toBeNull();
    expect(screen.queryByRole('combobox', { name: 'Leader' })).toBeNull();
    expect(
      screen.queryByRole('button', { name: /New Bot|新建助手/i })
    ).toBeNull();
    expect(screen.queryByTestId('bot-connectors-mcp-section')).toBeNull();

    // Leader is first with yellow star on avatar and NO text "Leader" badge
    const getMemberRowIds = () =>
      Array.from(
        membersSection.querySelectorAll<HTMLElement>(
          '[data-testid^="group-member-row-"]'
        )
      ).map((el) => el.getAttribute('data-testid'));

    expect(getMemberRowIds()).toEqual([
      'group-member-row-bot-alpha',
      'group-member-row-bot-beta',
    ]);
    const initialLeaderRow = within(membersSection).getByTestId(
      'group-member-row-bot-alpha'
    );
    expect(initialLeaderRow).toHaveAttribute('data-leader', 'true');
    expect(
      within(initialLeaderRow).getByTestId('collaboration-bot-avatar-lead-star')
    ).toBeInTheDocument();
    expect(
      within(initialLeaderRow).queryByText(/^Leader$|^负责人$/)
    ).toBeNull();
    expect(
      within(initialLeaderRow).queryByTestId(
        'group-member-set-leader-bot-alpha'
      )
    ).toBeNull();

    // Promote Beta via hover action "Set as leader": Beta gets yellow star and moves to index 0
    await user.click(
      within(membersSection).getByTestId('group-member-set-leader-bot-beta')
    );
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('group_v2.update', {
        groupId: 'grp-release',
        members: [
          { botId: 'bot-alpha', role: 'member' },
          { botId: 'bot-beta', role: 'lead' },
        ],
      });
    });
    await waitFor(() => {
      expect(getMemberRowIds()).toEqual([
        'group-member-row-bot-beta',
        'group-member-row-bot-alpha',
      ]);
    });
    const promotedLeaderRow = within(membersSection).getByTestId(
      'group-member-row-bot-beta'
    );
    expect(promotedLeaderRow).toHaveAttribute('data-leader', 'true');
    expect(
      within(promotedLeaderRow).getByTestId(
        'collaboration-bot-avatar-lead-star'
      )
    ).toBeInTheDocument();
    expect(
      within(
        within(membersSection).getByTestId('group-member-row-bot-alpha')
      ).queryByTestId('collaboration-bot-avatar-lead-star')
    ).toBeNull();

    // Remove Alpha from group: updates group membership only, never calls bot_v2.delete
    await user.click(
      within(membersSection).getByTestId('group-member-remove-bot-alpha')
    );
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('group_v2.update', {
        groupId: 'grp-release',
        members: [{ botId: 'bot-beta', role: 'lead' }],
      });
    });
    expect(call).not.toHaveBeenCalledWith('bot_v2.delete', expect.anything());
    await waitFor(() => {
      expect(getMemberRowIds()).toEqual(['group-member-row-bot-beta']);
    });

    // Click single "+ Add member" button -> opens popover with unassigned bot and NO "New Bot" item
    await user.click(
      within(membersSection).getByTestId('group-members-add-btn')
    );
    const addPopover = await screen.findByTestId('group-members-add-popover');
    expect(
      within(addPopover).queryByText(/New Bot|Create|创建助手|新建助手/i)
    ).toBeNull();
    await user.click(
      within(addPopover).getByTestId('group-members-add-option-bot-alpha')
    );
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('group_v2.update', {
        groupId: 'grp-release',
        members: [
          { botId: 'bot-beta', role: 'lead' },
          { botId: 'bot-alpha', role: 'member' },
        ],
      });
    });

    // Update name & Tag via Save button in the top-right header (not inside the form bottom)
    const customizeHeader = screen.getByTestId('group-customize-header');
    const groupSaveButton = screen.getByTestId('group-customize-save-button');
    expect(customizeHeader.contains(groupSaveButton)).toBe(true);
    expect(profileForm.contains(groupSaveButton)).toBe(false);

    const nameInput = within(profileForm).getByLabelText('Group name');
    await user.clear(nameInput);
    await user.type(nameInput, 'Release Squad Prime');
    await user.click(within(profileForm).getByRole('button', { name: 'Blue' }));
    await user.click(groupSaveButton);

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('group_v2.update', {
        groupId: 'grp-release',
        name: 'Release Squad Prime',
        tagHue: 'blue',
      });
    });

    // Switch to Messaging Channels subtab: IM channels rendered, MCP connectors & Save button omitted
    await user.click(screen.getByRole('radio', { name: 'Messaging Channels' }));
    expect(
      await screen.findByTestId('group-customize-channels-section')
    ).toBeInTheDocument();
    expect(
      await screen.findByTestId('bot-connectors-channels-section')
    ).toBeInTheDocument();
    expect(screen.queryByTestId('bot-connectors-mcp-section')).toBeNull();
    expect(screen.queryByTestId('group-customize-save-button')).toBeNull();
  });

  it('creates a new group with initial member Bot', async () => {
    const user = userEvent.setup();
    const { transport, call } = createGroupsTransport(seedDetails, seedItems);

    renderWorkbench(transport);

    await user.click(await screen.findByRole('button', { name: 'New Group' }));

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
      expect(screen.getByTestId('group-glass-capsule-trigger')).toHaveAttribute(
        'aria-label',
        'Open Incident Response menu'
      );
    });
  });

  it('renders flat empty canvas without composer member chips, sends @mention messages, and edits GROUP.md in Files', async () => {
    const user = userEvent.setup();
    const onNavigateToBot = vi.fn();
    const { transport, call } = createGroupsTransport(seedDetails, seedItems);

    renderWorkbench(transport, { onNavigateToBot });

    // 1. Group Chat empty state renders directly on canvas (no independent bordered card)
    const welcomeRoot = await screen.findByTestId('group-chat-welcome-card');
    expect(welcomeRoot).not.toHaveClass('settings-surface');
    expect(welcomeRoot).not.toHaveClass('border');

    // Bottom member chips are removed from composer; only @ mention trigger remains
    expect(screen.queryByTestId('group-mention-chip-bot-alpha')).toBeNull();
    expect(screen.queryByTestId('group-mention-chip-bot-beta')).toBeNull();

    const surface = screen.getByTestId('session-composer-editor');
    const editor = surface.querySelector(
      '[contenteditable="true"]'
    ) as HTMLDivElement;
    await user.click(editor);
    await user.type(editor, '@Beta Reviewer please check signing hashes');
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
      document.querySelector(
        '.collaboration-message-ticks[data-status="claimed"]'
      )
    ).not.toBeNull();

    // 3. Open glass capsule -> Files tab, read and write GROUP.md via aligned HomeFileEditor
    await user.click(screen.getByTestId('group-glass-capsule-trigger'));
    await user.click(screen.getByTestId('group-glass-capsule-tab-files'));

    const charterBox = await screen.findByDisplayValue(
      /# Release Squad Charter/
    );
    await user.type(charterBox, '\n- Require two sign-offs.');
    fireEvent.keyDown(charterBox, { key: 's', ctrlKey: true });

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

    expect(await screen.findByLabelText('Active group')).toBeInTheDocument();

    await user.click(await screen.findByTestId('group-glass-capsule-trigger'));
    expect(screen.getByRole('tab', { name: /^Tasks/i })).toBeInTheDocument();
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

  it('aligns Tasks subtabs with Bot, creates and edits group automation with responsible bot, and renders aggregated token overview in Details', async () => {
    const user = userEvent.setup();
    const { transport } = createGroupsTransport(seedDetails, seedItems);
    let storedRules: PulseDeckSnapshot['rules'] = [];
    const deckSpy = vi
      .spyOn(pulseApi, 'deckSnapshot')
      .mockImplementation(async () => ({
        engineActive: true,
        activeTicketCount: 0,
        pendingUserInteractionCount: 0,
        sources: [],
        rules: [...storedRules],
        recentEvents: [],
        recentDeliveries: [],
        observedCandidates: [],
        pendingInteractions: [],
        outbox: [],
        subscriptions: [],
        auditEntries: [],
      }));
    const saveSpy = vi
      .spyOn(pulseApi, 'saveRule')
      .mockImplementation(async (input) => {
        const saved = {
          id: input.id ?? 'rule-group-sched-1',
          spec: input.spec,
          enabled: input.enabled ?? true,
          draftOnly: input.draftOnly ?? false,
          mandateOrigin: input.mandateOrigin ?? 'explicit_human',
          webhookRouteId: input.webhookRouteId ?? null,
          revision: 1,
          matchedCount: 0,
          observedCount: 0,
          createdAt: '2026-12-01T00:00:00Z',
          updatedAt: '2026-12-01T00:00:00Z',
        };
        storedRules = [saved, ...storedRules.filter((r) => r.id !== saved.id)];
        return saved;
      });
    const deleteSpy = vi
      .spyOn(pulseApi, 'deleteRule')
      .mockImplementation(async (ruleId) => {
        storedRules = storedRules.filter((r) => r.id !== ruleId);
      });

    try {
      renderWorkbench(transport);

      await user.click(
        await screen.findByTestId('group-glass-capsule-trigger')
      );
      await user.click(screen.getByTestId('group-glass-capsule-tab-tasks'));

      // Tasks header matches Bot: Automations (default) + Worker (count)
      expect(
        await screen.findByRole('radio', { name: 'Automations' })
      ).toHaveAttribute('aria-checked', 'true');
      expect(
        screen.getByRole('radio', { name: 'Worker (2)' })
      ).toBeInTheDocument();
      expect(
        await screen.findByTestId('group-automations-list')
      ).toBeInTheDocument();

      // Create a scheduled automation and assign Beta Reviewer as responsible bot
      await user.click(screen.getByTestId('automation-create-schedule-btn'));
      const form = await screen.findByTestId('automation-quick-create-form');
      await user.type(
        within(form).getByLabelText('Task title'),
        'Daily release checklist'
      );
      await user.type(
        within(form).getByLabelText('Instructions'),
        'Verify release branches and checksums'
      );
      await user.click(
        within(form).getByRole('combobox', { name: 'Responsible bot' })
      );
      await user.click(
        await screen.findByRole('option', { name: 'Beta Reviewer' })
      );
      await user.click(within(form).getByRole('button', { name: 'Save' }));

      await waitFor(() => {
        expect(saveSpy).toHaveBeenCalledWith(
          expect.objectContaining({
            enabled: true,
            spec: expect.objectContaining({
              name: 'Daily release checklist',
              evalMode: 'auto',
              targets: [
                expect.objectContaining({
                  kind: 'group',
                  spaceId: 'grp-release',
                  dispatchMode: {
                    type: 'specific_seat',
                    memberId: 'bot-beta',
                  },
                }),
              ],
            }),
          })
        );
      });

      // Owner chip renders Beta Reviewer; clicking it opens inline editor to reassign to Alpha Coordinator
      const ownerBtn = await screen.findByTestId(
        'automation-owner-rule-group-sched-1'
      );
      expect(ownerBtn).toHaveTextContent('Beta Reviewer');
      await user.click(ownerBtn);

      const editor = await screen.findByTestId(
        'automation-trigger-editor-rule-group-sched-1'
      );
      await user.click(
        within(editor).getByRole('combobox', { name: 'Responsible bot' })
      );
      await user.click(
        await screen.findByRole('option', { name: 'Alpha Coordinator' })
      );
      await user.click(within(editor).getByRole('button', { name: 'Save' }));

      await waitFor(() => {
        expect(saveSpy).toHaveBeenLastCalledWith(
          expect.objectContaining({
            id: 'rule-group-sched-1',
            spec: expect.objectContaining({
              targets: [
                expect.objectContaining({
                  kind: 'group',
                  spaceId: 'grp-release',
                  dispatchMode: {
                    type: 'specific_seat',
                    memberId: 'bot-alpha',
                  },
                }),
              ],
            }),
          })
        );
      });
      expect(
        await screen.findByTestId('automation-owner-rule-group-sched-1')
      ).toHaveTextContent('Alpha Coordinator');

      // Delete the automation rule cleanly
      await user.click(
        screen.getByTestId('automation-delete-rule-group-sched-1')
      );
      await waitFor(() => {
        expect(deleteSpy).toHaveBeenCalledWith('rule-group-sched-1');
      });

      // Details tab continues to render aggregated token overview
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
    } finally {
      deckSpy.mockRestore();
      saveSpy.mockRestore();
      deleteSpy.mockRestore();
    }
  });

  it('displays dispatcher bot on Group Worker rows and supports Bot-aligned worker actions', async () => {
    const user = userEvent.setup();
    const workersByItemId: Record<string, BotWorkerRunRecord[]> = {
      'item-1': [
        {
          id: 'worker-grp-1',
          itemId: 'item-1',
          botId: 'bot-beta',
          delegationRunId: null,
          conversationId: 'conv-worker-grp-1',
          roleLabel: 'Release verifier',
          agentId: 'codex',
          modelId: 'gpt-5',
          targetEnvironmentId: 'env-local',
          targetProjectId: 'proj-dimo',
          worktreeStrategy: 'new_worktree',
          worktreePath: '/repo/.worktrees/release-v24',
          gitBranch: 'release/v2.4',
          status: 'running',
          progressPhase: 'Running release smoke tests',
          resultSummary: null,
          errorMessage: null,
          handedOverAt: null,
          createdAt: '2026-12-01T00:05:00Z',
          updatedAt: '2026-12-01T00:10:00Z',
          finishedAt: null,
        },
      ],
    };
    const { transport, call } = createGroupsTransport(
      seedDetails,
      seedItems,
      {},
      workersByItemId
    );

    renderWorkbench(transport);

    await user.click(await screen.findByTestId('group-glass-capsule-trigger'));
    await user.click(screen.getByTestId('group-glass-capsule-tab-tasks'));
    await user.click(
      await screen.findByRole('radio', { name: /Worker \(2\)/i })
    );

    const workerRow = await screen.findByTestId(
      'worker-session-row-worker-grp-1'
    );
    expect(
      within(workerRow).getByTestId('worker-dispatcher-worker-grp-1')
    ).toHaveTextContent('Dispatched by Beta Reviewer');
    expect(
      within(workerRow).getByTestId('worker-worktree-worker-grp-1')
    ).toHaveTextContent('release/v2.4');

    // Verify zh-CN localization of dispatcher label
    await act(async () => {
      await i18n.changeLanguage('zh-CN');
    });
    expect(
      within(workerRow).getByTestId('worker-dispatcher-worker-grp-1')
    ).toHaveTextContent('派遣人：Beta Reviewer');

    // Cancel worker through Bot-aligned action button
    await act(async () => {
      await i18n.changeLanguage('en');
    });
    await user.click(within(workerRow).getByRole('button', { name: 'Cancel' }));
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.worker_cancel', {
        workerRunId: 'worker-grp-1',
        reason: null,
      });
    });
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
    expect(replyCard).toHaveClass('collaboration-message');
    expect(
      await within(replyCard).findByText(
        'All SHA-256 signing hashes verified clean.'
      )
    ).toBeInTheDocument();
    expect(screen.queryByText(/1\/1 replied/i)).not.toBeInTheDocument();
    expect(screen.queryByText(/Routed to/i)).not.toBeInTheDocument();

    expect(call).toHaveBeenCalledWith('group_v2.chat_list', {
      groupId: 'grp-release',
      limit: 100,
    });
  });

  it('opens a member context menu on right-clicking a Bot avatar in group chat to @mention or open its main chat', async () => {
    const user = userEvent.setup();
    const onNavigateToBot = vi.fn();
    const { transport } = createGroupsTransport(seedDetails, seedItems, {
      'grp-release': [
        {
          id: 'gmsg-avatar-1',
          groupId: 'grp-release',
          senderName: null,
          content: '@Beta Reviewer check hashes',
          routedBotIds: ['bot-beta'],
          dispatchedTurns: [
            {
              botId: 'bot-beta',
              conversationId: 'conv-group-beta',
              turnId: 'turn-avatar-1',
            },
          ],
          createdAt: '2026-12-03T10:00:00Z',
        },
      ],
    });

    renderWorkbench(transport, { onNavigateToBot });

    const avatar = await screen.findByTestId(
      'group-member-avatar-bot-beta-turn-avatar-1'
    );
    expect(avatar).toHaveAttribute('data-message-context-menu', 'true');

    // 1. Right-click avatar -> @mention item displays Bot avatar + colored name (no duplicate @)
    fireEvent.contextMenu(avatar, { clientX: 80, clientY: 120 });
    const mentionItem = await screen.findByTestId(
      'group-avatar-menu-mention-bot-beta'
    );
    expect(mentionItem).toHaveTextContent('Beta Reviewer');
    expect(mentionItem.textContent).not.toContain('@');
    expect(screen.getByText('Open main chat')).toBeInTheDocument();
    await user.click(mentionItem);

    const composer = screen.getByTestId('group-chat-composer');
    const editor = composer.querySelector(
      '[contenteditable="true"]'
    ) as HTMLDivElement;
    expect(editor).not.toBeNull();
    await waitFor(() => {
      expect(editor.textContent).toContain('Beta Reviewer');
    });

    // 2. Right-click avatar again -> Open main chat navigates to the member Bot
    fireEvent.contextMenu(avatar, { clientX: 80, clientY: 120 });
    await user.click(await screen.findByText('Open main chat'));
    expect(onNavigateToBot).toHaveBeenCalledWith('bot-beta');
  });

  it('forwards shared item selection and stops thinking on group turn_error', async () => {
    const user = userEvent.setup();
    const onSelectItem = vi.fn();
    const { transport } = createGroupsTransport(
      seedDetails,
      seedItems,
      {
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
      },
      {
        'item-1': [
          {
            id: 'worker-err-1',
            itemId: 'item-1',
            botId: 'bot-alpha',
            delegationRunId: null,
            conversationId: 'conv-worker-err-1',
            roleLabel: 'Release worker',
            targetEnvironmentId: 'env-local',
            targetProjectId: 'proj-dimo',
            worktreePath: '/repo/wt-err',
            gitBranch: 'feat/release',
            worktreeStrategy: 'new_worktree',
            agentId: 'codex',
            modelId: null,
            status: 'running',
            progressPhase: 'Running checks',
            resultSummary: null,
            errorMessage: null,
            handedOverAt: null,
            createdAt: '2026-12-01T00:05:00Z',
            updatedAt: '2026-12-01T00:06:00Z',
            finishedAt: null,
          },
        ],
      }
    );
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
    await user.click(await screen.findByRole('radio', { name: /Worker/i }));
    const workerRow = await screen.findByTestId(
      'worker-session-row-worker-err-1'
    );
    expect(workerRow).toHaveTextContent('Cut v2.4 release candidate');
    expect(onSelectItem).not.toHaveBeenCalled();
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

    // Governance mode and charter fields are intentionally omitted from CreateGroupDialog
    expect(
      within(dialog).queryByRole('combobox', { name: 'Governance mode' })
    ).not.toBeInTheDocument();
    expect(within(dialog).queryByLabelText(/Charter/i)).not.toBeInTheDocument();
    expect(within(dialog).getByText('Initial members (0)')).toBeInTheDocument();

    // Bot list renders bot names with their avatar color
    const alphaRow = within(dialog).getByRole('button', {
      name: 'Alpha Coordinator',
    });
    const alphaNameEl = within(alphaRow).getByText('Alpha Coordinator');
    expect(alphaNameEl.style.color).not.toBe('');

    // Select both bots -> first selected gets Lead badge, clicking second promotes it
    await user.click(alphaRow);
    expect(submitBtn).toBeEnabled();
    expect(within(dialog).getByText('Initial members (1)')).toBeInTheDocument();
    expect(
      within(dialog).getByTestId('create-group-lead-badge-bot-alpha')
    ).toHaveTextContent('Lead');

    await user.click(
      within(dialog).getByRole('button', { name: 'Beta Reviewer' })
    );
    await user.click(
      within(dialog).getByRole('button', {
        name: /Set Beta Reviewer as Lead/i,
      })
    );
    expect(
      within(dialog).getByTestId('create-group-lead-badge-bot-beta')
    ).toHaveTextContent('Lead');
    expect(
      within(dialog).queryByTestId('create-group-lead-badge-bot-alpha')
    ).toBeNull();

    await user.click(submitBtn);
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'group_v2.create',
        expect.objectContaining({
          name: 'Ops Team',
          governanceMode: 'lead_coordinated',
          charterMarkdown: null,
          members: [
            { botId: 'bot-alpha', role: 'member' },
            { botId: 'bot-beta', role: 'lead' },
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
    fireEvent.keyDown(memoryEditor, { key: 's', ctrlKey: true });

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
          if (
            cid === 'conv-beta-concurrent-2' ||
            cid === 'conv-beta-concurrent-3'
          ) {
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
                        blocks: [
                          { type: 'text', text: `Beta quick ack #${num}` },
                        ],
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

  it('omits bottom member chips while preserving @ suggestions with readable @name and @slug fallback on duplicate names', async () => {
    const user = userEvent.setup();
    const { transport, call } = createGroupsTransport(seedDetails, seedItems);

    const { unmount } = renderWorkbench(transport);

    await screen.findByTestId('group-chat-composer');
    expect(screen.queryByTestId('group-mention-chip-bot-alpha')).toBeNull();
    expect(screen.queryByTestId('group-mention-chip-bot-beta')).toBeNull();

    // Typing @ opens readable name suggestions in the composer popover
    const surface = screen.getByTestId('session-composer-editor');
    const editor = surface.querySelector(
      '[contenteditable="true"]'
    ) as HTMLDivElement;
    await user.click(editor);
    await user.type(editor, '@Beta');

    await waitFor(() => {
      expect(
        screen.getAllByText('Beta Reviewer').length
      ).toBeGreaterThanOrEqual(2);
    });

    unmount();
    resetSharedSpaceComposerDrafts();
    window.localStorage.clear();

    // Duplicate member display names fall back to unique @slug tokens in @ autocomplete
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

    await screen.findByTestId('group-chat-composer');
    expect(screen.queryByTestId('group-mention-chip-bot-qa-1')).toBeNull();
    expect(screen.queryByTestId('group-mention-chip-bot-qa-2')).toBeNull();

    const dupSurface = screen.getByTestId('session-composer-editor');
    const dupEditor = dupSurface.querySelector(
      '[contenteditable="true"]'
    ) as HTMLDivElement;
    await user.click(dupEditor);
    await user.type(dupEditor, '@qa-east');

    const qaEastSuggestion = await screen.findByText('qa-east');
    await user.click(qaEastSuggestion);
    await user.click(screen.getByRole('button', { name: 'Send' }));

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('group_v2.chat_send', {
        groupId: 'grp-release',
        content: '@qa-east',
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

    // 1. Archived group: banner visible, send + member retry disabled, Resume reactivates
    const archived = makeStatusTransport('archived');
    const { unmount } = renderWorkbench(archived.transport);

    const archivedBanner = await screen.findByTestId(
      'group-chat-status-banner'
    );
    expect(archivedBanner).toHaveTextContent('This group is archived');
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

  it('creates and switches group chat sessions from top-right session controls and renders readonly host + copyable directory footer without permission control', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const writeTextMock = vi.fn(async () => undefined);
    Object.defineProperty(navigator, 'clipboard', {
      value: { writeText: writeTextMock },
      configurable: true,
    });

    const { transport, call } = createGroupsTransport(seedDetails, seedItems);

    renderWorkbench(transport);

    const newSessionBtn = await screen.findByTestId(
      'group-chat-new-session-btn'
    );
    // Top-right New Chat button is icon-only
    expect(newSessionBtn.textContent?.trim()).toBe('');
    expect(newSessionBtn).toHaveAttribute('aria-label');
    expect(newSessionBtn).toHaveAttribute('title');

    // Context footer shows read-only Host + click-to-copy directory name, and NO session permission
    const contextFooter = screen.getByTestId('group-chat-context-footer');
    const hostEl = within(contextFooter).getByTestId('composer-footer-host');
    expect(hostEl.tagName).toBe('SPAN');
    expect(hostEl).toHaveTextContent(/local host/i);

    const dirBtn = within(contextFooter).getByTestId(
      'composer-footer-directory'
    );
    expect(dirBtn).toHaveTextContent('Release Squad');
    await user.click(dirBtn);
    expect(writeTextMock).toHaveBeenCalledWith('~/.dimo/groups/release-squad');

    expect(
      within(contextFooter).queryByTestId('composer-footer-permission')
    ).toBeNull();

    await user.click(newSessionBtn);

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('group_v2.chat_new_session', {
        groupId: 'grp-release',
      });
    });

    const switcherBtn = screen.getByTestId('group-chat-session-switcher-btn');
    await user.click(switcherBtn);

    const popover = await screen.findByTestId(
      'group-chat-session-switcher-popover'
    );
    const historyList = within(popover).getByTestId(
      'group-chat-session-history-list'
    );
    expect(historyList).toHaveClass('bot-chat-session-history-list');

    const primaryOption = within(popover).getByTestId(
      'group-chat-session-option-gsess-grp-release-primary'
    );
    expect(primaryOption.parentElement).toHaveClass('workspace-session-row');
    expect(primaryOption).toHaveClass('workspace-session-row-main');
    await user.click(primaryOption);

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('group_v2.chat_switch_session', {
        groupId: 'grp-release',
        sessionId: 'gsess-grp-release-primary',
      });
    });
  });

  it('renders session history in GroupDetailsPanel, creates a new session, and jumps back to chat on switch', async () => {
    await i18n.changeLanguage('en');
    const user = userEvent.setup();
    const { transport, call } = createGroupsTransport(seedDetails, seedItems);

    renderWorkbench(transport);

    await user.click(await screen.findByTestId('group-glass-capsule-trigger'));
    await user.click(screen.getByTestId('group-glass-capsule-tab-details'));

    const sessionsSection = await screen.findByTestId(
      'group-sessions-history-section'
    );
    expect(
      within(sessionsSection).getByTestId(
        'group-session-row-gsess-grp-release-primary'
      )
    ).toBeInTheDocument();

    await user.click(
      within(sessionsSection).getByTestId('group-new-session-btn')
    );

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('group_v2.chat_new_session', {
        groupId: 'grp-release',
      });
    });

    // Creating a new session from Details jumps back to the Group chat view
    expect(
      await screen.findByTestId('group-chat-composer')
    ).toBeInTheDocument();

    // Return to Details and switch back to primary session
    await user.click(screen.getByTestId('group-glass-capsule-trigger'));
    await user.click(screen.getByTestId('group-glass-capsule-tab-details'));
    await user.click(
      await screen.findByTestId('group-session-row-gsess-grp-release-primary')
    );

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('group_v2.chat_switch_session', {
        groupId: 'grp-release',
        sessionId: 'gsess-grp-release-primary',
      });
    });
    expect(
      await screen.findByTestId('group-chat-composer')
    ).toBeInTheDocument();
  });

  it('renders inline connector offer, NeedsYou card with bot attribution, and hides synthetic user bubbles for internal events in Group Chat', async () => {
    const user = userEvent.setup();
    const { transport: baseTransport, call: baseCall } = createGroupsTransport(
      seedDetails,
      seedItems,
      {
        'grp-release': [
          {
            id: 'msg-internal-wake',
            groupId: 'grp-release',
            senderName: '__dimo_internal_event__',
            content: '',
            routedBotIds: ['bot-beta'],
            dispatchedTurns: [
              {
                botId: 'bot-beta',
                conversationId: 'conv-beta-grp',
                turnId: 'turn-internal-1',
              },
            ],
            createdAt: '2026-12-08T10:00:00Z',
            isInternalEvent: true,
          } as never,
        ],
      }
    );

    const call = vi.fn(
      async (command: string, args: Record<string, unknown> = {}) => {
        if (command === 'group_v2.interactive_cards_list') {
          return {
            groupId: 'grp-release',
            offers: [
              {
                offerId: 'offer-google-grp',
                botId: 'bot-alpha',
                connectorKind: 'mcp_server',
                name: 'Google',
                summary: 'Connect Gmail for the release group',
                suggestedConfig: {
                  guidedWizard: true,
                  stageZero: true,
                  provider: 'google',
                },
                createdAt: '2026-12-08T10:01:00Z',
                provider: 'google',
                suggestedBindingId: 'google',
                suggestedAccountId: null,
                suggestedAllowedTools: ['*'],
                inheritableByWorkers: false,
                origin: {
                  kind: 'group_chat',
                  botId: 'bot-alpha',
                  groupId: 'grp-release',
                },
              },
            ],
            googleSetupSnapshots: [],
            needsYouItems: [seedItems[1]],
          };
        }
        if (command === 'bot_v2.google_setup_start') {
          return {
            botId: 'bot-alpha',
            run: null,
            blocker: null,
            hasHostClient: false,
            hostClientProjectId: null,
            hostConnectedEmail: null,
            botConnectedEmail: null,
            botConnectedServices: [],
            redirectUri: 'http://127.0.0.1:43123/oauth/callback',
          };
        }
        if (command === 'bot_v2.item_resolve_needs_you') {
          return { ...seedItems[1], status: 'working', version: 4 };
        }
        return baseCall(command, args);
      }
    );

    const transport: BackendTransport = {
      ...baseTransport,
      call,
    };

    renderWorkbench(transport);

    // Inline offer card & NeedsYou card render directly in group chat with member Bot attribution
    const cardsRoot = await screen.findByTestId(
      'group-inline-interactive-cards'
    );
    const offerWrapper = within(cardsRoot).getByTestId(
      'group-inline-offer-offer-google-grp'
    );
    expect(
      within(offerWrapper).getByTestId('group-card-attribution-bot-alpha')
    ).toHaveTextContent('Alpha Coordinator');

    const needsYouWrapper = within(cardsRoot).getByTestId(
      'group-inline-needs-you-item-2'
    );
    expect(
      within(needsYouWrapper).getByTestId('group-card-attribution-bot-beta')
    ).toHaveTextContent('Beta Reviewer');

    // Internal event message renders WITHOUT a user bubble, placeholder, or delivery receipts
    expect(screen.queryByTestId('group-chat-msg-msg-internal-wake')).toBeNull();
    expect(
      screen.queryByTestId('group-chat-msg-placeholder-msg-internal-wake')
    ).toBeNull();
    expect(
      screen.queryByTestId('group-chat-ticks-msg-internal-wake')
    ).toBeNull();

    // Clicking Connect Google preserves GroupChat origin
    await user.click(
      within(offerWrapper).getByTestId('connector-service-offer-connect-google')
    );
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'bot_v2.google_setup_start',
        expect.objectContaining({
          botId: 'bot-alpha',
          offerId: 'offer-google-grp',
          origin: expect.objectContaining({
            kind: 'group_chat',
            groupId: 'grp-release',
          }),
        })
      );
    });

    // Approving NeedsYou inside group chat resolves in place
    await user.click(
      within(needsYouWrapper).getByRole('button', { name: /^Approve$/i })
    );
    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('bot_v2.item_resolve_needs_you', {
        request: expect.objectContaining({
          itemId: 'item-2',
          decision: 'approve',
        }),
      });
    });
  });

  it('renders group member replying spinner and label inline on a single row inside the bubble', async () => {
    const initialMessages = {
      'grp-release': [
        {
          id: 'msg-pending-1',
          groupId: 'grp-release',
          senderName: null,
          content: '你们好',
          routedBotIds: ['bot-alpha'],
          dispatchedTurns: [
            {
              botId: 'bot-alpha',
              conversationId: 'conv-alpha-pending',
              turnId: 'turn-alpha-pending',
            },
          ],
          createdAt: '2026-12-09T14:40:00Z',
        },
      ],
    };
    const { transport: baseTransport } = createGroupsTransport(
      seedDetails,
      [],
      initialMessages
    );
    const transport: BackendTransport = {
      ...baseTransport,
      call: vi.fn(async (command: string, args?: Record<string, unknown>) => {
        if (command === 'conversation_detail') {
          return {
            summary: {
              id: 'conv-alpha-pending',
              status: 'running',
            },
            timeline: {
              rows: [
                {
                  row: {
                    kind: 'message_turn',
                    phase: 'streaming',
                    turn: {
                      id: 'turn-alpha-pending',
                      role: 'assistant',
                      timestamp: '2026-12-09T14:40:01Z',
                      blocks: [],
                    },
                  },
                },
              ],
            },
          };
        }
        return baseTransport.call(command, args);
      }),
    };

    renderWorkbench(transport, { initialGroupId: 'grp-release' });

    const replyRow = await screen.findByTestId(
      'group-member-reply-bot-alpha-turn-alpha-pending'
    );
    const statusRow = await within(replyRow).findByTestId(
      'group-member-reply-status-bot-alpha-turn-alpha-pending'
    );
    expect(statusRow.className).toContain('inline-flex');
    expect(statusRow.className).toContain('items-center');
    expect(statusRow.parentElement?.className).toContain(
      'collaboration-member-bubble'
    );
    expect(statusRow.parentElement?.className).not.toContain('inline-flex');
    expect(statusRow.querySelector('svg')).not.toBeNull();
  });

  it('shows a localized error state with retry when group detail fails to load', async () => {
    const user = userEvent.setup();
    const { transport: baseTransport } = createGroupsTransport(seedDetails, []);
    let shouldFail = true;
    const transport: BackendTransport = {
      ...baseTransport,
      call: vi.fn(async (command: string, args?: Record<string, unknown>) => {
        if (command === 'group_v2.get' && shouldFail) {
          throw new Error('Backend group detail unavailable');
        }
        return baseTransport.call(command, args);
      }),
    };

    renderWorkbench(transport, { initialGroupId: 'grp-release' });

    const errorPanel = await screen.findByTestId('group-detail-error');
    expect(errorPanel).toHaveTextContent('Failed to load groups');
    expect(errorPanel).toHaveTextContent('Backend group detail unavailable');
    expect(
      screen.queryByText('Loading group details…')
    ).not.toBeInTheDocument();

    shouldFail = false;
    await user.click(screen.getByTestId('group-detail-retry'));

    expect(
      await screen.findByTestId('group-glass-capsule-title')
    ).toHaveTextContent('Release Squad');
  });

  it('renders migrated legacy group replies from fallbackContent immediately without conversation_detail RPCs or waiting spinners', async () => {
    const { transport: baseTransport } = createGroupsTransport(seedDetails, []);
    let conversationDetailCalls = 0;

    const transport: BackendTransport = {
      ...baseTransport,
      call: vi.fn(async (command: string, args?: Record<string, unknown>) => {
        if (command === 'group_v2.chat_list') {
          return [
            {
              id: 'legacy-group-msg:grp-release:0000000001',
              groupId: 'grp-release',
              senderName: '__dimo_internal_event__',
              content: '',
              routedBotIds: ['bot-alpha'],
              dispatchedTurns: [
                {
                  botId: 'bot-alpha',
                  conversationId: '',
                  turnId: 'legacy-msg:m1',
                  fallbackContent: 'Legacy proactive greeting',
                  fallbackSenderName: 'Alpha',
                },
              ],
              createdAt: '2026-11-28T09:05:00.000Z',
              isInternalEvent: true,
            },
            {
              id: 'legacy-group-msg:grp-release:0000000002',
              groupId: 'grp-release',
              senderName: 'You',
              content: 'Legacy release kickoff prompt',
              routedBotIds: ['bot-alpha', 'legacy-member:old-analyst'],
              dispatchedTurns: [
                {
                  botId: 'bot-alpha',
                  conversationId: 'conv-legacy-alpha',
                  turnId: 'legacy-msg:m2',
                  fallbackContent: 'Alpha legacy reply text',
                  fallbackSenderName: 'Alpha',
                },
                {
                  botId: 'legacy-member:old-analyst',
                  conversationId: '',
                  turnId: 'legacy-msg:m3',
                  fallbackContent: 'Archived analyst summary',
                  fallbackSenderName: 'Old Analyst',
                },
              ],
              createdAt: '2026-11-28T10:00:00.000Z',
              isInternalEvent: false,
            },
          ];
        }
        if (command === 'conversation_detail') {
          conversationDetailCalls += 1;
          return null;
        }
        return baseTransport.call(command, args);
      }),
    };

    renderWorkbench(transport, { initialGroupId: 'grp-release' });

    const proactiveReply = await screen.findByTestId(
      'group-member-reply-bot-alpha-legacy-msg:m1'
    );
    expect(proactiveReply).toHaveAttribute('data-reply-phase', 'completed');
    expect(proactiveReply).toHaveTextContent('Legacy proactive greeting');

    const userBubble = await screen.findByTestId(
      'group-chat-msg-legacy-group-msg:grp-release:0000000002'
    );
    expect(userBubble).toHaveTextContent('Legacy release kickoff prompt');

    const alphaReply = await screen.findByTestId(
      'group-member-reply-bot-alpha-legacy-msg:m2'
    );
    expect(alphaReply).toHaveAttribute('data-reply-phase', 'completed');
    expect(alphaReply).toHaveTextContent('Alpha legacy reply text');
    expect(
      within(alphaReply).queryByTestId(
        'group-member-reply-status-bot-alpha-legacy-msg:m2'
      )
    ).toBeNull();

    const archivedReply = await screen.findByTestId(
      'group-member-reply-legacy-member:old-analyst-legacy-msg:m3'
    );
    expect(archivedReply).toHaveAttribute('data-reply-phase', 'completed');
    expect(archivedReply).toHaveTextContent('Old Analyst');
    expect(archivedReply).toHaveTextContent('Archived analyst summary');
    expect(within(archivedReply).queryByRole('button')).toBeNull();

    expect(conversationDetailCalls).toBe(0);
  });
});
