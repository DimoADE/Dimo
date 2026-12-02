import { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Crown, Plus, Shield, Trash2, UserCog, UserPlus } from 'lucide-react';
import type {
  BotRecord,
  GroupGovernanceMode,
  GroupMemberRole,
} from 'shared/types';
import { Button } from '@/components/ui/button';
import { EmptyState } from '@/components/ui/empty-state';
import { Label } from '@/components/ui/label';
import {
  getBotAvatar,
  useBotAvatarVersion,
} from '@/features/bots/api/botAvatarStore';
import {
  BotOptionSelect,
  type BotSelectOption,
} from '@/features/bots/shell/BotOptionSelect';
import { CreateBotDialog } from '@/features/bots/shell/CreateBotDialog';
import { MemberBotAvatar } from '@/features/collaboration/MemberBotAvatar';
import {
  GOVERNANCE_MODE_OPTIONS,
  MEMBER_ROLE_OPTIONS,
  useDeleteGlobalGroup,
  useUpdateGlobalGroup,
  type GroupMemberAssignment,
  type GroupSpaceV2Detail,
} from './useGlobalGroups';

function roleIcon(role: GroupMemberRole) {
  if (role === 'supervisor')
    return <Shield className="h-3.5 w-3.5 text-muted-foreground" />;
  if (role === 'lead')
    return <Crown className="h-3.5 w-3.5 text-[var(--status-warning-text)]" />;
  return <UserCog className="h-3.5 w-3.5 text-muted-foreground" />;
}

const ROLE_SORT_ORDER: Record<GroupMemberRole, number> = {
  lead: 0,
  supervisor: 1,
  member: 2,
};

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
  const { t } = useTranslation('bots');
  const avatarVersion = useBotAvatarVersion();
  const updateGroup = useUpdateGlobalGroup();
  const deleteGroup = useDeleteGlobalGroup();

  const [newBotId, setNewBotId] = useState('');
  const [newRole, setNewRole] = useState<GroupMemberRole>('member');
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [deleteHomeDir, setDeleteHomeDir] = useState(false);
  const [createBotOpen, setCreateBotOpen] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);

  useEffect(() => {
    setConfirmDelete(false);
    setDeleteHomeDir(false);
    setNewBotId('');
    setNewRole('member');
    setActionError(null);
  }, [detail.group.id]);

  const botsById = useMemo(
    () => new Map(availableBots.map((bot) => [bot.id, bot])),
    [availableBots]
  );

  const sortedMemberships = useMemo(
    () =>
      [...detail.memberships].sort((left, right) => {
        const orderDelta =
          (ROLE_SORT_ORDER[left.role] ?? 9) -
          (ROLE_SORT_ORDER[right.role] ?? 9);
        if (orderDelta !== 0) return orderDelta;
        const leftName = botsById.get(left.botId)?.name ?? left.botId;
        const rightName = botsById.get(right.botId)?.name ?? right.botId;
        return leftName.localeCompare(rightName);
      }),
    [botsById, detail.memberships]
  );

  const unassignedBots = useMemo(
    () =>
      availableBots.filter(
        (bot) => !detail.memberships.some((m) => m.botId === bot.id)
      ),
    [availableBots, detail.memberships]
  );

  const governanceOptions = useMemo<BotSelectOption<GroupGovernanceMode>[]>(
    () =>
      GOVERNANCE_MODE_OPTIONS.map((opt) => ({
        value: opt.value,
        label: t(opt.labelKey as never),
      })),
    [t]
  );

  const roleOptions = useMemo<BotSelectOption<GroupMemberRole>[]>(
    () =>
      MEMBER_ROLE_OPTIONS.map((opt) => ({
        value: opt.value,
        label: t(opt.labelKey as never),
        icon: roleIcon(opt.value),
      })),
    [t]
  );

  const unassignedBotOptions = useMemo<BotSelectOption[]>(
    () =>
      unassignedBots.map((bot) => ({
        value: bot.id,
        label: bot.name,
        icon: (
          <MemberBotAvatar
            config={getBotAvatar(bot.id, bot.name, avatarVersion)}
            animated={false}
            className="h-4 w-4"
          />
        ),
      })),
    [avatarVersion, unassignedBots]
  );

  const toAssignments = (): GroupMemberAssignment[] =>
    detail.memberships.map((m) => ({ botId: m.botId, role: m.role }));

  const runUpdate = async (
    payload: Parameters<typeof updateGroup.mutateAsync>[0]
  ) => {
    setActionError(null);
    try {
      await updateGroup.mutateAsync(payload);
    } catch (err) {
      setActionError(
        err instanceof Error ? err.message : t('groups.members.saveError')
      );
    }
  };

  const handleGovernanceChange = (nextMode: GroupGovernanceMode) =>
    void runUpdate({ groupId: detail.group.id, governanceMode: nextMode });

  const handleRoleChange = (botId: string, nextRole: GroupMemberRole) =>
    void runUpdate({
      groupId: detail.group.id,
      members: toAssignments().map((m) =>
        m.botId === botId ? { ...m, role: nextRole } : m
      ),
    });

  const handleRemoveMember = (botId: string) =>
    void runUpdate({
      groupId: detail.group.id,
      members: toAssignments().filter((m) => m.botId !== botId),
    });

  const handleAddMember = () => {
    const candidateId = newBotId || unassignedBots[0]?.id;
    if (!candidateId) return;
    void runUpdate({
      groupId: detail.group.id,
      members: [...toAssignments(), { botId: candidateId, role: newRole }],
    });
    setNewBotId('');
    setNewRole('member');
  };

  const handleBotCreated = (created: BotRecord) => {
    if (detail.memberships.some((m) => m.botId === created.id)) return;
    void runUpdate({
      groupId: detail.group.id,
      members: [...toAssignments(), { botId: created.id, role: 'member' }],
    });
  };

  const handleDeleteGroup = async () => {
    setActionError(null);
    try {
      await deleteGroup.mutateAsync({
        groupId: detail.group.id,
        deleteHomeDir,
      });
      setConfirmDelete(false);
      onDeleted?.(detail.group.id);
    } catch (err) {
      setActionError(
        err instanceof Error ? err.message : t('groups.members.deleteError')
      );
    }
  };

  const activeModeMeta = GOVERNANCE_MODE_OPTIONS.find(
    (opt) => opt.value === detail.group.governanceMode
  );

  return (
    <section
      aria-label={t('groups.members.sectionAria')}
      className="settings-surface flex flex-col gap-4 rounded-lg p-4"
    >
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0 flex-1 space-y-1.5">
          <Label
            htmlFor="group-governance-mode"
            className="text-xs font-semibold text-foreground"
          >
            {t('groups.governance.modeLabel')}
          </Label>
          <div className="max-w-xs">
            <BotOptionSelect
              id="group-governance-mode"
              ariaLabel={t('groups.governance.modeLabel')}
              disabled={updateGroup.isPending}
              value={detail.group.governanceMode}
              options={governanceOptions}
              onChange={handleGovernanceChange}
            />
          </div>
          {activeModeMeta && (
            <p className="text-xs text-muted-foreground">
              {t(activeModeMeta.descriptionKey as never)}
            </p>
          )}
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {confirmDelete ? (
            <>
              <label className="inline-flex cursor-pointer items-center gap-1.5 text-xs text-muted-foreground">
                <input
                  type="checkbox"
                  checked={deleteHomeDir}
                  onChange={(e) => setDeleteHomeDir(e.target.checked)}
                />
                <span>
                  {t('groups.members.deleteHomeDir', {
                    defaultValue: 'Delete home folder',
                  })}
                </span>
              </label>
              <Button
                variant="secondary"
                size="xs"
                onClick={() => {
                  setConfirmDelete(false);
                  setDeleteHomeDir(false);
                }}
              >
                {t('common.cancel')}
              </Button>
              <Button
                variant="destructive"
                size="xs"
                disabled={deleteGroup.isPending}
                onClick={() => void handleDeleteGroup()}
              >
                {deleteGroup.isPending
                  ? t('groups.members.deleting')
                  : t('groups.members.confirmDeleteShort')}
              </Button>
            </>
          ) : (
            <Button
              variant="ghost"
              size="xs"
              onClick={() => setConfirmDelete(true)}
            >
              <Trash2 className="h-3.5 w-3.5 text-[var(--status-danger-text)]" />
              {t('groups.members.deleteGroup')}
            </Button>
          )}
        </div>
      </div>

      {actionError && (
        <p role="alert" className="text-xs text-[var(--status-danger-text)]">
          {actionError}
        </p>
      )}

      <div className="flex flex-col gap-2">
        <div className="flex items-center justify-between gap-2">
          <h3 className="text-xs font-semibold text-foreground">
            {t('groups.members.titleWithCount', {
              count: detail.memberships.length,
            })}
          </h3>
          <Button
            type="button"
            variant="ghost"
            size="xs"
            onClick={() => setCreateBotOpen(true)}
          >
            <UserPlus className="h-3.5 w-3.5" aria-hidden="true" />
            {t('groups.members.newBot')}
          </Button>
        </div>

        {sortedMemberships.length === 0 ? (
          <EmptyState
            size="compact"
            title={t('groups.members.empty')}
            description={t('groups.members.emptyHint')}
          />
        ) : (
          <div className="flex flex-col gap-1.5">
            {sortedMemberships.map((membership) => {
              const bot = botsById.get(membership.botId);
              const displayName = bot?.name ?? membership.botId;
              const avatar = getBotAvatar(
                membership.botId,
                displayName,
                avatarVersion
              );
              return (
                <div
                  key={membership.id}
                  className="flex flex-wrap items-center justify-between gap-2 rounded-md px-2.5 py-2 transition-colors hover:bg-[var(--surface-control-hover)]"
                >
                  <div className="flex min-w-0 items-center gap-2.5">
                    <MemberBotAvatar
                      config={avatar}
                      lead={membership.role === 'lead'}
                      animated={false}
                      className="h-8 w-8 shrink-0"
                    />
                    <div className="min-w-0">
                      <div className="flex items-center gap-1.5">
                        <span className="truncate text-sm font-medium text-foreground">
                          {displayName}
                        </span>
                        {roleIcon(membership.role)}
                      </div>
                      <div className="truncate font-mono text-2xs text-muted-foreground">
                        {bot ? `@${bot.slug}` : membership.botId}
                      </div>
                    </div>
                  </div>

                  <div className="flex items-center gap-1.5">
                    <div className="w-32">
                      <BotOptionSelect
                        ariaLabel={t('groups.members.roleForAria', {
                          name: displayName,
                        })}
                        size="compact"
                        disabled={updateGroup.isPending}
                        value={membership.role}
                        options={roleOptions}
                        onChange={(next) =>
                          handleRoleChange(membership.botId, next)
                        }
                      />
                    </div>
                    <Button
                      variant="ghost"
                      size="icon"
                      aria-label={t('groups.members.removeAria', {
                        name: displayName,
                      })}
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
            <div className="min-w-[160px] flex-1">
              <BotOptionSelect
                ariaLabel={t('groups.members.addBotAria')}
                value={newBotId || unassignedBots[0]?.id || ''}
                options={unassignedBotOptions}
                onChange={setNewBotId}
              />
            </div>
            <div className="w-32">
              <BotOptionSelect
                ariaLabel={t('groups.members.newRoleAria')}
                value={newRole}
                options={roleOptions}
                onChange={setNewRole}
              />
            </div>
            <Button
              variant="secondary"
              size="sm"
              disabled={updateGroup.isPending}
              onClick={handleAddMember}
            >
              <Plus className="h-3.5 w-3.5" />
              {t('groups.members.addMember')}
            </Button>
          </div>
        )}
      </div>

      <CreateBotDialog
        open={createBotOpen}
        onOpenChange={setCreateBotOpen}
        onCreated={handleBotCreated}
      />
    </section>
  );
}
