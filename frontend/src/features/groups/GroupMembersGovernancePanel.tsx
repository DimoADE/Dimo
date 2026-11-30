import { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Crown, Plus, Shield, Trash2, UserCog } from 'lucide-react';
import type { BotRecord, GroupGovernanceMode, GroupMemberRole } from 'shared/types';
import { Button } from '@/components/ui/button';
import { EmptyState } from '@/components/ui/empty-state';
import { Label } from '@/components/ui/label';
import { GOVERNANCE_MODE_OPTIONS, MEMBER_ROLE_OPTIONS, useDeleteGlobalGroup, useUpdateGlobalGroup, type GroupMemberAssignment, type GroupSpaceV2Detail } from './useGlobalGroups';

function roleIcon(role: GroupMemberRole) {
  if (role === 'supervisor') return <Shield className="h-3.5 w-3.5 text-muted-foreground" />;
  if (role === 'lead') return <Crown className="h-3.5 w-3.5 text-[var(--status-warning-text)]" />;
  return <UserCog className="h-3.5 w-3.5 text-muted-foreground" />;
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
  const { t } = useTranslation('bots');
  const updateGroup = useUpdateGlobalGroup();
  const deleteGroup = useDeleteGlobalGroup();

  const [newBotId, setNewBotId] = useState('');
  const [newRole, setNewRole] = useState<GroupMemberRole>('member');
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);

  useEffect(() => {
    setConfirmDelete(false);
    setNewBotId('');
    setNewRole('member');
    setActionError(null);
  }, [detail.group.id]);

  const botsById = useMemo(
    () => new Map(availableBots.map((bot) => [bot.id, bot])),
    [availableBots]
  );

  const unassignedBots = useMemo(
    () => availableBots.filter((bot) => !detail.memberships.some((m) => m.botId === bot.id)),
    [availableBots, detail.memberships]
  );

  const toAssignments = (): GroupMemberAssignment[] =>
    detail.memberships.map((m) => ({ botId: m.botId, role: m.role }));

  const runUpdate = async (payload: Parameters<typeof updateGroup.mutateAsync>[0]) => {
    setActionError(null);
    try {
      await updateGroup.mutateAsync(payload);
    } catch (err) {
      setActionError(err instanceof Error ? err.message : t('groups.members.saveError'));
    }
  };

  const handleGovernanceChange = (nextMode: GroupGovernanceMode) =>
    void runUpdate({ groupId: detail.group.id, governanceMode: nextMode });

  const handleRoleChange = (botId: string, nextRole: GroupMemberRole) =>
    void runUpdate({
      groupId: detail.group.id,
      members: toAssignments().map((m) => (m.botId === botId ? { ...m, role: nextRole } : m)),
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

  const handleDeleteGroup = async () => {
    setActionError(null);
    try {
      await deleteGroup.mutateAsync({ groupId: detail.group.id, deleteHomeDir: false });
      setConfirmDelete(false);
      onDeleted?.(detail.group.id);
    } catch (err) {
      setActionError(err instanceof Error ? err.message : t('groups.members.deleteError'));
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
                {t(opt.labelKey as never)}
              </option>
            ))}
          </select>
          {activeModeMeta && (
            <p className="text-xs text-muted-foreground">
              {t(activeModeMeta.descriptionKey as never)}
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
        <h3 className="text-xs font-semibold text-foreground">
          {t('groups.members.titleWithCount', {
            count: detail.memberships.length,
          })}
        </h3>

        {detail.memberships.length === 0 ? (
          <EmptyState
            size="compact"
            title={t('groups.members.empty')}
            description={t('groups.members.emptyHint')}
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
                      aria-label={t('groups.members.roleForAria', {
                        name: displayName,
                      })}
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
                          {t(opt.labelKey as never)}
                        </option>
                      ))}
                    </select>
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
            <select
              aria-label={t('groups.members.addBotAria')}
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
              aria-label={t('groups.members.newRoleAria')}
              className="raised-control h-8 w-28 rounded-md px-2.5 text-sm text-foreground"
              value={newRole}
              onChange={(e) => setNewRole(e.target.value as GroupMemberRole)}
            >
              {MEMBER_ROLE_OPTIONS.map((opt) => (
                <option key={opt.value} value={opt.value}>
                  {t(opt.labelKey as never)}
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
              {t('groups.members.addMember')}
            </Button>
          </div>
        )}
      </div>
    </section>
  );
}
