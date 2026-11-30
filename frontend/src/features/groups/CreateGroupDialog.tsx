import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Plus, Trash2 } from 'lucide-react';
import type { BotRecord, GroupGovernanceMode, GroupMemberRole } from 'shared/types';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Textarea } from '@/components/ui/textarea';
import { GOVERNANCE_MODE_OPTIONS, MEMBER_ROLE_OPTIONS, useCreateGlobalGroup, type GroupMemberAssignment, type GroupSpaceV2Detail } from './useGlobalGroups';

export interface CreateGroupDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  availableBots: BotRecord[];
  onCreated?: (detail: GroupSpaceV2Detail) => void;
}

export function CreateGroupDialog({
  open,
  onOpenChange,
  availableBots,
  onCreated,
}: CreateGroupDialogProps) {
  const { t } = useTranslation('bots');
  const createGroup = useCreateGlobalGroup();

  const [name, setName] = useState('');
  const [slug, setSlug] = useState('');
  const [governanceMode, setGovernanceMode] =
    useState<GroupGovernanceMode>('lead_coordinated');
  const [charterMarkdown, setCharterMarkdown] = useState('');
  const [members, setMembers] = useState<GroupMemberAssignment[]>([]);
  const [selectedBotId, setSelectedBotId] = useState('');
  const [selectedRole, setSelectedRole] = useState<GroupMemberRole>('member');
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    setName('');
    setSlug('');
    setGovernanceMode('lead_coordinated');
    setCharterMarkdown('');
    setMembers([]);
    setSelectedBotId(availableBots[0]?.id ?? '');
    setSelectedRole('lead');
    setError(null);
  }, [open, availableBots]);

  const unassignedBots = availableBots.filter(
    (bot) => !members.some((m) => m.botId === bot.id)
  );

  const handleAddMember = () => {
    const candidateId = selectedBotId || unassignedBots[0]?.id;
    if (!candidateId) return;
    if (members.some((m) => m.botId === candidateId)) return;

    const nextMembers = [...members, { botId: candidateId, role: selectedRole }];
    setMembers(nextMembers);
    const remaining = availableBots.filter(
      (bot) => !nextMembers.some((m) => m.botId === bot.id)
    );
    setSelectedBotId(remaining[0]?.id ?? '');
    setSelectedRole('member');
  };

  const handleUpdateMemberRole = (botId: string, role: GroupMemberRole) => {
    setMembers((prev) =>
      prev.map((m) => (m.botId === botId ? { ...m, role } : m))
    );
  };

  const handleRemoveMember = (botId: string) => {
    setMembers((prev) => prev.filter((m) => m.botId !== botId));
  };

  const handleSubmit = async () => {
    const trimmedName = name.trim();
    if (!trimmedName) {
      setError(t('groups.createDialog.errorRequired'));
      return;
    }
    setError(null);

    try {
      const detail = await createGroup.mutateAsync({
        name: trimmedName,
        slug: slug.trim() || null,
        governanceMode,
        charterMarkdown: charterMarkdown.trim() || null,
        members,
      });
      onCreated?.(detail);
      onOpenChange(false);
    } catch (err) {
      setError(
        err instanceof Error
          ? err.message
          : t('groups.createDialog.errorFallback')
      );
    }
  };

  const selectedModeMeta = GOVERNANCE_MODE_OPTIONS.find(
    (opt) => opt.value === governanceMode
  );

  return (
    <Dialog open={open} onOpenChange={onOpenChange} className="max-w-lg">
      <DialogHeader>
        <DialogTitle>{t('groups.createDialog.title')}</DialogTitle>
        <DialogDescription>
          {t('groups.createDialog.description')}
        </DialogDescription>
      </DialogHeader>

      <DialogContent className="gap-3.5">
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
          <div className="flex flex-col gap-1.5">
            <Label htmlFor="create-group-name">
              {t('groups.createDialog.nameLabel')}
            </Label>
            <Input
              id="create-group-name"
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder={t('groups.createDialog.namePlaceholder')}
            />
          </div>
          <div className="flex flex-col gap-1.5">
            <Label htmlFor="create-group-slug">
              {t('groups.createDialog.slugLabel')}
            </Label>
            <Input
              id="create-group-slug"
              className="font-mono"
              value={slug}
              onChange={(e) => setSlug(e.target.value)}
              placeholder={t('groups.createDialog.slugPlaceholder')}
            />
          </div>
        </div>

        <div className="flex flex-col gap-1.5">
          <Label htmlFor="create-group-governance">
            {t('groups.createDialog.governanceLabel')}
          </Label>
          <select
            id="create-group-governance"
            className="flex h-8 w-full rounded-[var(--_field-radius,var(--radius-element,var(--radius)))] border border-[var(--color-border-emphasized,hsl(var(--input)))] bg-[var(--color-background-surface,var(--surface-raised-control))] px-2.5 text-sm text-foreground shadow-none transition-[border-color,box-shadow] focus-visible:border-[var(--color-accent,hsl(var(--primary)))] focus-visible:outline-none focus-visible:[box-shadow:inset_0_0_0_2px_var(--color-accent-muted,hsl(var(--primary)/0.22))]"
            value={governanceMode}
            onChange={(e) =>
              setGovernanceMode(e.target.value as GroupGovernanceMode)
            }
          >
            {GOVERNANCE_MODE_OPTIONS.map((opt) => (
              <option key={opt.value} value={opt.value}>
                {t(opt.labelKey as never)}
              </option>
            ))}
          </select>
          {selectedModeMeta && (
            <p className="text-xs text-muted-foreground">
              {t(selectedModeMeta.descriptionKey as never)}
            </p>
          )}
        </div>

        <div className="flex flex-col gap-2.5 rounded-lg bg-[var(--surface-panel-subtle)] p-3">
          <Label className="text-xs font-semibold text-foreground">
            {t('groups.createDialog.initialMembers', { count: members.length })}
          </Label>

          {unassignedBots.length > 0 && (
            <div className="flex flex-wrap items-center gap-2">
              <select
                aria-label={t('groups.createDialog.selectBotAria')}
                className="flex h-8 min-w-[140px] flex-1 rounded-[var(--_field-radius,var(--radius-element,var(--radius)))] border border-[var(--color-border-emphasized,hsl(var(--input)))] bg-[var(--color-background-surface,var(--surface-raised-control))] px-2.5 text-sm text-foreground focus-visible:border-[var(--color-accent,hsl(var(--primary)))] focus-visible:outline-none"
                value={selectedBotId || unassignedBots[0]?.id || ''}
                onChange={(e) => setSelectedBotId(e.target.value)}
              >
                {unassignedBots.map((bot) => (
                  <option key={bot.id} value={bot.id}>
                    {bot.name}
                  </option>
                ))}
              </select>
              <select
                aria-label={t('groups.createDialog.selectRoleAria')}
                className="flex h-8 w-28 rounded-[var(--_field-radius,var(--radius-element,var(--radius)))] border border-[var(--color-border-emphasized,hsl(var(--input)))] bg-[var(--color-background-surface,var(--surface-raised-control))] px-2.5 text-sm text-foreground focus-visible:border-[var(--color-accent,hsl(var(--primary)))] focus-visible:outline-none"
                value={selectedRole}
                onChange={(e) =>
                  setSelectedRole(e.target.value as GroupMemberRole)
                }
              >
                {MEMBER_ROLE_OPTIONS.map((opt) => (
                  <option key={opt.value} value={opt.value}>
                    {t(opt.labelKey as never)}
                  </option>
                ))}
              </select>
              <Button variant="secondary" size="sm" onClick={handleAddMember}>
                <Plus className="h-3.5 w-3.5" />
                {t('groups.createDialog.add')}
              </Button>
            </div>
          )}

          {members.length > 0 && (
            <div className="flex flex-col gap-1.5">
              {members.map((member) => {
                const bot = availableBots.find((b) => b.id === member.botId);
                const displayName = bot?.name ?? member.botId;
                return (
                  <div
                    key={member.botId}
                    className="flex items-center justify-between gap-2 rounded-md bg-[var(--surface-control)] px-2.5 py-1.5"
                  >
                    <span className="truncate text-xs font-medium text-foreground">
                      {displayName}
                    </span>
                    <div className="flex items-center gap-1.5">
                      <select
                        aria-label={t('groups.createDialog.roleForAria', {
                          name: displayName,
                        })}
                        className="raised-control h-7 rounded-md px-2 text-xs text-foreground"
                        value={member.role}
                        onChange={(e) =>
                          handleUpdateMemberRole(
                            member.botId,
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
                        aria-label={t('groups.createDialog.removeAria', {
                          name: displayName,
                        })}
                        onClick={() => handleRemoveMember(member.botId)}
                      >
                        <Trash2 className="h-3.5 w-3.5 text-[var(--status-danger-text)]" />
                      </Button>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>

        <div className="flex flex-col gap-1.5">
          <Label htmlFor="create-group-charter">
            {t('groups.createDialog.charterLabel')}
          </Label>
          <Textarea
            id="create-group-charter"
            className="min-h-[68px] text-xs"
            value={charterMarkdown}
            onChange={(e) => setCharterMarkdown(e.target.value)}
            placeholder={t('groups.createDialog.charterPlaceholder')}
          />
        </div>

        {error && (
          <p role="alert" className="text-xs text-[var(--status-danger-text)]">
            {error}
          </p>
        )}
      </DialogContent>

      <DialogFooter>
        <Button variant="secondary" onClick={() => onOpenChange(false)}>
          {t('common.cancel')}
        </Button>
        <Button
          variant="primary"
          disabled={createGroup.isPending}
          onClick={() => void handleSubmit()}
        >
          {createGroup.isPending
            ? t('groups.createDialog.submitting')
            : t('groups.createDialog.submit')}
        </Button>
      </DialogFooter>
    </Dialog>
  );
}
