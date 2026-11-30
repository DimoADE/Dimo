import { useMemo, useState } from 'react';
import { Crown, Plus, Shield, Trash2, UserCog } from 'lucide-react';
import type {
  BotRecord,
  GroupGovernanceMode,
  GroupMemberRole,
} from 'shared/types';

import { Button } from '@/components/ui/button';
import { EmptyState } from '@/components/ui/empty-state';
import { Label } from '@/components/ui/label';

import {
  GOVERNANCE_MODE_OPTIONS,
  MEMBER_ROLE_OPTIONS,
  useDeleteGlobalGroup,
  useUpdateGlobalGroup,
  type GroupMemberAssignment,
  type GroupSpaceV2Detail,
} from './useGlobalGroups';

function roleIcon(role: GroupMemberRole) {
  switch (role) {
    case 'supervisor':
      return <Shield className="h-3.5 w-3.5 text-muted-foreground" />;
    case 'lead':
      return <Crown className="h-3.5 w-3.5 text-[var(--status-warning-text)]" />;
    case 'member':
      return <UserCog className="h-3.5 w-3.5 text-muted-foreground" />;
  }
}

export interface GroupMembersGovernancePanelProps {
  detail: GroupSpaceV2Detail;
  availableBots: BotRecord[];
  onDeleted?: (groupId: string) => void;
}

export function GroupMembersGovernancePanel({
  detail,
  availableBots,
  onDeleted,
}: GroupMembersGovernancePanelProps) {
  const updateGroup = useUpdateGlobalGroup();
  const deleteGroup = useDeleteGlobalGroup();

  const [newBotId, setNewBotId] = useState('');
  const [newRole, setNewRole] = useState<GroupMemberRole>('member');
  const [confirmDelete, setConfirmDelete] = useState(false);

  const botsById = useMemo(() => {
    const map = new Map<string, BotRecord>();
    for (const bot of availableBots) {
      map.set(bot.id, bot);
    }
    return map;
  }, [availableBots]);

  const unassignedBots = useMemo(
    () =>
      availableBots.filter(
        (bot) => !detail.memberships.some((m) => m.botId === bot.id)
      ),
    [availableBots, detail.memberships]
  );

  const toAssignments = (): GroupMemberAssignment[] =>
    detail.memberships.map((m) => ({ botId: m.botId, role: m.role }));

  const handleGovernanceChange = (nextMode: GroupGovernanceMode) => {
    updateGroup.mutate({
      groupId: detail.group.id,
      governanceMode: nextMode,
    });
  };

  const handleRoleChange = (botId: string, nextRole: GroupMemberRole) => {
    const nextMembers = toAssignments().map((m) =>
      m.botId === botId ? { ...m, role: nextRole } : m
    );
    updateGroup.mutate({
      groupId: detail.group.id,
      members: nextMembers,
    });
  };

  const handleRemoveMember = (botId: string) => {
    const nextMembers = toAssignments().filter((m) => m.botId !== botId);
    updateGroup.mutate({
      groupId: detail.group.id,
      members: nextMembers,
    });
  };

  const handleAddMember = () => {
    const candidateId = newBotId || unassignedBots[0]?.id;
    if (!candidateId) return;
    const nextMembers = [
      ...toAssignments(),
      { botId: candidateId, role: newRole },
    ];
    updateGroup.mutate({
      groupId: detail.group.id,
      members: nextMembers,
    });
    setNewBotId('');
    setNewRole('member');
  };

  const handleDeleteGroup = async () => {
    await deleteGroup.mutateAsync({
      groupId: detail.group.id,
      deleteHomeDir: false,
    });
    setConfirmDelete(false);
    onDeleted?.(detail.group.id);
  };

  const activeModeMeta = GOVERNANCE_MODE_OPTIONS.find(
    (opt) => opt.value === detail.group.governanceMode
  );

  return (
    <section
      aria-label="Members and Governance"
      className="settings-surface flex flex-col gap-4 rounded-lg p-4"
    >
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0 flex-1 space-y-1.5">
          <Label
            htmlFor="group-governance-mode"
            className="text-xs font-semibold text-foreground"
          >
            Governance Mode
          </Label>
          <select
            id="group-governance-mode"
            disabled={updateGroup.isPending}
            className="raised-control h-8 w-full max-w-xs rounded-md px-2.5 text-sm text-foreground"
            value={detail.group.governanceMode}
            onChange={(e) =>
              handleGovernanceChange(e.target.value as GroupGovernanceMode)
            }
          >
            {GOVERNANCE_MODE_OPTIONS.map((opt) => (
              <option key={opt.value} value={opt.value}>
                {opt.label}
              </option>
            ))}
          </select>
          {activeModeMeta && (
            <p className="text-xs text-muted-foreground">
              {activeModeMeta.description}
            </p>
          )}
        </div>

        <div className="flex items-center gap-1.5">
          {confirmDelete ? (
            <>
              <Button
                variant="secondary"
                size="xs"
                onClick={() => setConfirmDelete(false)}
              >
                Cancel
              </Button>
              <Button
                variant="destructive"
                size="xs"
                disabled={deleteGroup.isPending}
                onClick={() => void handleDeleteGroup()}
              >
                Confirm Delete
              </Button>
            </>
          ) : (
            <Button
              variant="ghost"
              size="xs"
              onClick={() => setConfirmDelete(true)}
            >
              <Trash2 className="h-3.5 w-3.5 text-[var(--status-danger-text)]" />
              Delete Group
            </Button>
          )}
        </div>
      </div>

      <div className="flex flex-col gap-2">
        <h3 className="text-xs font-semibold text-foreground">
          Member Bots ({detail.memberships.length})
        </h3>

        {detail.memberships.length === 0 ? (
          <EmptyState
            size="compact"
            title="No member Bots assigned"
            description="Add global Bots below to collaborate inside this Group Space."
          />
        ) : (
          <div className="flex flex-col gap-1.5">
            {detail.memberships.map((membership) => {
              const bot = botsById.get(membership.botId);
              const displayName = bot?.name ?? membership.botId;
              return (
                <div
                  key={membership.id}
                  className="flex flex-wrap items-center justify-between gap-2 rounded-md px-2.5 py-2 transition-colors hover:bg-[var(--surface-control-hover)]"
                >
                  <div className="flex min-w-0 items-center gap-2">
                    {roleIcon(membership.role)}
                    <div className="min-w-0">
                      <div className="truncate text-sm font-medium text-foreground">
                        {displayName}
                      </div>
                      <div className="truncate font-mono text-2xs text-muted-foreground">
                        {bot ? `@${bot.slug}` : membership.botId}
                      </div>
                    </div>
                  </div>

                  <div className="flex items-center gap-1.5">
                    <select
                      aria-label={`Role for ${displayName}`}
                      disabled={updateGroup.isPending}
                      className="raised-control h-7 rounded-md px-2 text-xs text-foreground"
                      value={membership.role}
                      onChange={(e) =>
                        handleRoleChange(
                          membership.botId,
                          e.target.value as GroupMemberRole
                        )
                      }
                    >
                      {MEMBER_ROLE_OPTIONS.map((opt) => (
                        <option key={opt.value} value={opt.value}>
                          {opt.label}
                        </option>
                      ))}
                    </select>
                    <Button
                      variant="ghost"
                      size="icon"
                      aria-label={`Remove ${displayName} from group`}
                      disabled={updateGroup.isPending}
                      onClick={() => handleRemoveMember(membership.botId)}
                    >
                      <Trash2 className="h-3.5 w-3.5 text-[var(--status-danger-text)]" />
                    </Button>
                  </div>
                </div>
              );
            })}
          </div>
        )}

        {unassignedBots.length > 0 && (
          <div className="mt-1 flex flex-wrap items-center gap-2">
            <select
              aria-label="Add member Bot"
              className="raised-control h-8 min-w-[140px] flex-1 rounded-md px-2.5 text-sm text-foreground"
              value={newBotId || unassignedBots[0]?.id || ''}
              onChange={(e) => setNewBotId(e.target.value)}
            >
              {unassignedBots.map((bot) => (
                <option key={bot.id} value={bot.id}>
                  {bot.name}
                </option>
              ))}
            </select>
            <select
              aria-label="New member role"
              className="raised-control h-8 w-28 rounded-md px-2.5 text-sm text-foreground"
              value={newRole}
              onChange={(e) => setNewRole(e.target.value as GroupMemberRole)}
            >
              {MEMBER_ROLE_OPTIONS.map((opt) => (
                <option key={opt.value} value={opt.value}>
                  {opt.label}
                </option>
              ))}
            </select>
            <Button
              variant="secondary"
              size="sm"
              disabled={updateGroup.isPending}
              onClick={handleAddMember}
            >
              <Plus className="h-3.5 w-3.5" />
              Add Member
            </Button>
          </div>
        )}
      </div>
    </section>
  );
}
