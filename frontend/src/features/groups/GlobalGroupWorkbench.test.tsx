import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { HotkeysProvider } from 'react-hotkeys-hook';
import type {
  BotItemRecord,
  BotRecord,
  GroupGovernanceMode,
  GroupMembershipV2Record,
  GroupSpaceV2Record,
} from 'shared/types';
import { describe, expect, it, vi } from 'vitest';

import {
  BackendTransportProvider,
  type BackendTransport,
} from '@/lib/transport';

import { GlobalGroupWorkbench } from './GlobalGroupWorkbench';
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
  initialItems: BotItemRecord[]
) {
  let details = [...initialDetails];
  const items = [...initialItems];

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
        default:
          throw new Error(`Unexpected command: ${command}`);
      }
    }
  );

  const transport: BackendTransport = {
    environment: 'desktop',
    call,
  };

  return { transport, call };
}

function renderWorkbench(transport: BackendTransport) {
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
          <GlobalGroupWorkbench />
        </QueryClientProvider>
      </BackendTransportProvider>
    </HotkeysProvider>
  );
}

describe('GlobalGroupWorkbench', () => {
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

  it('edits global GroupSpace governance mode & member roles and renders projected shared BotItems', async () => {
    const user = userEvent.setup();
    const { transport, call } = createGroupsTransport(seedDetails, seedItems);

    renderWorkbench(transport);

    expect(
      await screen.findByRole('heading', { name: 'Release Squad' })
    ).toBeInTheDocument();
    expect(
      await screen.findByText('Cut v2.4 release candidate')
    ).toBeInTheDocument();
    expect(
      screen.getByText('Approve production signing key')
    ).toBeInTheDocument();
    expect(
      screen.getByText(/External release trigger requires owner confirmation/i)
    ).toBeInTheDocument();

    // Update governance mode from LeadBot (lead_coordinated) to DirectMention (peer_round_robin)
    await user.selectOptions(
      screen.getByLabelText('Governance Mode'),
      'peer_round_robin'
    );

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith('group_v2.update', {
        groupId: 'grp-release',
        governanceMode: 'peer_round_robin',
      });
    });

    // Promote Beta Reviewer from Member to Lead
    await user.selectOptions(
      screen.getByLabelText('Role for Beta Reviewer'),
      'lead'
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

    // Filter shared Group Items by member Bot
    const sharedPanel = screen.getByRole('region', {
      name: 'Shared Group Items',
    });
    await user.selectOptions(
      within(sharedPanel).getByLabelText('Filter items by member Bot'),
      'bot-beta'
    );

    expect(
      within(sharedPanel).queryByText('Cut v2.4 release candidate')
    ).not.toBeInTheDocument();
    expect(
      within(sharedPanel).getByText('Approve production signing key')
    ).toBeInTheDocument();
  });

  it('creates a new global GroupSpace with initial member Bot and governance mode', async () => {
    const user = userEvent.setup();
    const { transport, call } = createGroupsTransport(seedDetails, seedItems);

    renderWorkbench(transport);

    await user.click(
      await screen.findByRole('button', { name: 'New Group Space' })
    );

    const dialog = await screen.findByRole('dialog');
    await user.type(
      within(dialog).getByLabelText('Group Name'),
      'Incident Response'
    );
    await user.selectOptions(
      within(dialog).getByLabelText('Governance Mode'),
      'peer_round_robin'
    );
    await user.click(within(dialog).getByRole('button', { name: 'Add' }));
    await user.click(
      within(dialog).getByRole('button', { name: 'Create Group' })
    );

    await waitFor(() => {
      expect(call).toHaveBeenCalledWith(
        'group_v2.create',
        expect.objectContaining({
          name: 'Incident Response',
          governanceMode: 'peer_round_robin',
          members: [{ botId: 'bot-alpha', role: 'lead' }],
        })
      );
    });

    expect(
      await screen.findByRole('heading', { name: 'Incident Response' })
    ).toBeInTheDocument();
  });
});
