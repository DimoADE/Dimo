import { useEffect, useState, type FormEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { X } from 'lucide-react';
import type {
  BotRecord,
  GroupGovernanceMode,
  GroupMemberRole,
} from 'shared/types';
import { Button } from '@/components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Textarea } from '@/components/ui/textarea';
import { MemberBotAvatar } from '@/features/collaboration/MemberBotAvatar';
import '@/features/collaboration/collaboration.css';
import {
  SPACE_TAG_PRESETS,
  getBotAvatar,
  saveGroupTag,
  useBotAvatarVersion,
} from '@/features/bots/api/botAvatarStore';
import { cn } from '@/lib/utils';
import {
  GOVERNANCE_MODE_OPTIONS,
  MEMBER_ROLE_OPTIONS,
  useCreateGlobalGroup,
  type GroupMemberAssignment,
  type GroupSpaceV2Detail,
} from './useGlobalGroups';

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
  useBotAvatarVersion();

  const [name, setName] = useState('');
  const [tagColorId, setTagColorId] = useState('');
  const [governanceMode, setGovernanceMode] =
    useState<GroupGovernanceMode>('lead_coordinated');
  const [charterMarkdown, setCharterMarkdown] = useState('');
  const [members, setMembers] = useState<GroupMemberAssignment[]>([]);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    setName('');
    setTagColorId('');
    setGovernanceMode('lead_coordinated');
    setCharterMarkdown('');
    setMembers([]);
    setError(null);
  }, [open]);

  const unassignedBots = availableBots.filter(
    (bot) => !members.some((m) => m.botId === bot.id)
  );

  const handleAddBot = (botId: string) => {
    if (members.some((m) => m.botId === botId)) return;
    const defaultRole: GroupMemberRole =
      members.length === 0 ? 'lead' : 'member';
    setMembers((prev) => [...prev, { botId, role: defaultRole }]);
  };

  const handleUpdateMemberRole = (botId: string, role: GroupMemberRole) => {
    setMembers((prev) =>
      prev.map((m) => (m.botId === botId ? { ...m, role } : m))
    );
  };

  const handleRemoveMember = (botId: string) => {
    setMembers((prev) => prev.filter((m) => m.botId !== botId));
  };

  const handleSubmit = async (event?: FormEvent) => {
    event?.preventDefault();
    const trimmedName = name.trim();
    if (!trimmedName) {
      setError(t('groups.createDialog.errorRequired'));
      return;
    }
    setError(null);

    try {
      const detail = await createGroup.mutateAsync({
        name: trimmedName,
        slug: null,
        governanceMode,
        charterMarkdown: charterMarkdown.trim() || null,
        members,
      });
      if (tagColorId) {
        saveGroupTag(detail.group.id, tagColorId);
      }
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
    <Dialog open={open} onOpenChange={onOpenChange} className="max-w-[440px]">
      <DialogHeader>
        <DialogTitle className="text-[14px] font-semibold">
          {t('groups.createDialog.title')}
        </DialogTitle>
        <DialogDescription>
          {t('groups.createDialog.description')}
        </DialogDescription>
      </DialogHeader>

      <DialogContent>
        <form
          className="flex flex-col gap-3.5"
          onSubmit={(e) => void handleSubmit(e)}
        >
          <div className="space-y-1.5">
            <Label htmlFor="create-group-name">
              {t('groups.createDialog.nameLabel')}
            </Label>
            <Input
              id="create-group-name"
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder={t('groups.createDialog.namePlaceholder')}
              className="h-8 px-2.5 text-[13px]"
              autoFocus
            />
          </div>

          <div className="space-y-1.5">
            <Label>{t('groups.createDialog.tagLabel')}</Label>
            <div className="flex flex-wrap gap-1.5">
              <button
                type="button"
                className={cn(
                  'collaboration-tag-swatch',
                  !tagColorId && 'is-selected'
                )}
                onClick={() => setTagColorId('')}
              >
                <span>{t('groups.createDialog.tagNone')}</span>
              </button>
              {SPACE_TAG_PRESETS.map((preset) => {
                const active = tagColorId === preset.id;
                return (
                  <button
                    key={preset.id}
                    type="button"
                    className={cn(
                      'collaboration-tag-swatch',
                      active && 'is-selected'
                    )}
                    onClick={() =>
                      setTagColorId((current) =>
                        current === preset.id ? '' : preset.id
                      )
                    }
                  >
                    <span
                      className="collaboration-space-tag-dot"
                      style={{ backgroundColor: `hsl(${preset.hue})` }}
                    />
                    <span>{preset.label}</span>
                  </button>
                );
              })}
            </div>
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="create-group-governance">
              {t('groups.createDialog.governanceLabel')}
            </Label>
            <select
              id="create-group-governance"
              className="raised-control flex h-8 w-full rounded-[var(--_field-radius,var(--radius-element,var(--radius)))] border border-[var(--color-border-emphasized,hsl(var(--input)))] bg-[var(--color-background-surface,var(--surface-raised-control))] px-2.5 text-[13px] text-foreground shadow-none transition-[border-color,box-shadow] focus-visible:border-[var(--color-accent,hsl(var(--primary)))] focus-visible:outline-none focus-visible:[box-shadow:inset_0_0_0_2px_var(--color-accent-muted,hsl(var(--primary)/0.22))]"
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
              <p className="text-2xs text-muted-foreground">
                {t(selectedModeMeta.descriptionKey as never)}
              </p>
            )}
          </div>

          <div className="space-y-1.5">
            <Label>
              {t('groups.createDialog.initialMembers', {
                count: members.length,
              })}
            </Label>

            {members.length > 0 ? (
              <div
                className="collaboration-member-chips"
                data-testid="collaboration-space-members-list"
              >
                {members.map((member) => {
                  const bot = availableBots.find((b) => b.id === member.botId);
                  const displayName = bot?.name ?? member.botId;
                  return (
                    <span
                      key={member.botId}
                      className="collaboration-member-chip"
                      data-testid={`create-group-member-chip-${member.botId}`}
                    >
                      <MemberBotAvatar
                        config={getBotAvatar(member.botId, displayName)}
                        animated={false}
                        className="h-3.5 w-3.5 shrink-0"
                      />
                      <span>{displayName}</span>
                      <select
                        aria-label={t('groups.createDialog.roleForAria', {
                          name: displayName,
                        })}
                        value={member.role}
                        onChange={(e) =>
                          handleUpdateMemberRole(
                            member.botId,
                            e.target.value as GroupMemberRole
                          )
                        }
                        className="raised-control h-5 rounded px-1 text-2xs text-foreground focus:outline-none"
                      >
                        {MEMBER_ROLE_OPTIONS.map((opt) => (
                          <option key={opt.value} value={opt.value}>
                            {t(opt.labelKey as never)}
                          </option>
                        ))}
                      </select>
                      <button
                        type="button"
                        className="collaboration-member-chip-remove"
                        aria-label={t('groups.createDialog.removeAria', {
                          name: displayName,
                        })}
                        onClick={() => handleRemoveMember(member.botId)}
                      >
                        <X className="h-3 w-3" aria-hidden="true" />
                      </button>
                    </span>
                  );
                })}
              </div>
            ) : null}

            <div
              className="collaboration-create-member-list"
              data-testid="collaboration-create-bot-list"
            >
              {unassignedBots.length === 0 ? (
                <p className="collaboration-picker-empty">
                  {availableBots.length === 0
                    ? t('groups.createDialog.noAvailableBots')
                    : t('groups.members.noAvailableBots')}
                </p>
              ) : (
                unassignedBots.map((bot) => (
                  <button
                    key={bot.id}
                    type="button"
                    className="collaboration-create-bot-row"
                    aria-label={bot.name}
                    onClick={() => handleAddBot(bot.id)}
                  >
                    <MemberBotAvatar
                      config={getBotAvatar(bot.id, bot.name)}
                      animated={false}
                      className="h-7 w-7 shrink-0"
                    />
                    <span className="collaboration-create-bot-name">
                      {bot.name}
                    </span>
                  </button>
                ))
              )}
            </div>
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="create-group-charter">
              {t('groups.createDialog.charterLabel')}
            </Label>
            <Textarea
              id="create-group-charter"
              value={charterMarkdown}
              onChange={(e) => setCharterMarkdown(e.target.value)}
              placeholder={t('groups.createDialog.charterPlaceholder')}
              className="min-h-[64px] px-2.5 py-1.5 text-[13px]"
            />
          </div>

          {error && (
            <p className="collaboration-error px-0" role="alert">
              {error}
            </p>
          )}

          <DialogFooter className="mt-1">
            <Button
              type="button"
              variant="secondary"
              size="sm"
              onClick={() => onOpenChange(false)}
            >
              {t('common.cancel')}
            </Button>
            <Button
              type="submit"
              variant="primary"
              size="sm"
              data-dialog-primary="true"
              disabled={!name.trim() || createGroup.isPending}
            >
              {createGroup.isPending
                ? t('groups.createDialog.submitting')
                : t('groups.createDialog.submit')}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
