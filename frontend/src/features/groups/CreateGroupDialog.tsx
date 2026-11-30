import { useEffect, useState, type FormEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { ChevronDown, ChevronRight, X } from 'lucide-react';
import type {
  BotRecord,
  GroupGovernanceMode,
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
  useSupervisorBotId,
} from '@/features/bots/api/botAvatarStore';
import { cn } from '@/lib/utils';
import {
  GOVERNANCE_MODE_OPTIONS,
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
  const supervisorBotId = useSupervisorBotId();

  const [name, setName] = useState('');
  const [tagColorId, setTagColorId] = useState('');
  const [governanceMode, setGovernanceMode] =
    useState<GroupGovernanceMode>('lead_coordinated');
  const [charterMarkdown, setCharterMarkdown] = useState('');
  const [selectedBotIds, setSelectedBotIds] = useState<string[]>([]);
  const [showAdvanced, setShowAdvanced] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    setName('');
    setTagColorId('');
    setGovernanceMode('lead_coordinated');
    setCharterMarkdown('');
    setSelectedBotIds([]);
    setShowAdvanced(false);
    setError(null);
  }, [open]);

  const unassignedBots = availableBots.filter(
    (bot) => !selectedBotIds.includes(bot.id)
  );

  const handleAddBot = (botId: string) => {
    if (selectedBotIds.includes(botId)) return;
    setSelectedBotIds((prev) => [...prev, botId]);
  };

  const handleRemoveMember = (botId: string) => {
    setSelectedBotIds((prev) => prev.filter((id) => id !== botId));
  };

  const handleSubmit = async (event?: FormEvent) => {
    event?.preventDefault();
    const trimmedName = name.trim();
    if (!trimmedName) {
      setError(t('groups.createDialog.errorRequired'));
      return;
    }
    setError(null);

    // Match V1 behavior: if Supervisor Bot is in the group, it leads; otherwise the first selected member leads.
    const leadBotId =
      supervisorBotId && selectedBotIds.includes(supervisorBotId)
        ? supervisorBotId
        : (selectedBotIds[0] ?? null);
    const members: GroupMemberAssignment[] = selectedBotIds.map((botId) => ({
      botId,
      role: botId === leadBotId ? 'lead' : 'member',
    }));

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
            <Label>
              {t('groups.createDialog.initialMembers', {
                count: selectedBotIds.length,
              })}
            </Label>

            {selectedBotIds.length > 0 ? (
              <div
                className="collaboration-member-chips"
                data-testid="collaboration-space-members-list"
              >
                {selectedBotIds.map((botId) => {
                  const bot = availableBots.find((b) => b.id === botId);
                  const displayName = bot?.name ?? botId;
                  return (
                    <span
                      key={botId}
                      className="collaboration-member-chip"
                      data-testid={`create-group-member-chip-${botId}`}
                    >
                      <MemberBotAvatar
                        config={getBotAvatar(botId, displayName)}
                        animated={false}
                        className="h-3.5 w-3.5 shrink-0"
                      />
                      <span>{displayName}</span>
                      <button
                        type="button"
                        className="collaboration-member-chip-remove"
                        aria-label={t('groups.createDialog.removeAria', {
                          name: displayName,
                        })}
                        onClick={() => handleRemoveMember(botId)}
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

          <div>
            <button
              type="button"
              data-testid="create-group-advanced-toggle"
              className="inline-flex items-center gap-1 text-xs text-muted-foreground transition-colors hover:text-foreground"
              aria-expanded={showAdvanced}
              onClick={() => setShowAdvanced((prev) => !prev)}
            >
              {showAdvanced ? (
                <ChevronDown className="h-3.5 w-3.5" aria-hidden="true" />
              ) : (
                <ChevronRight className="h-3.5 w-3.5" aria-hidden="true" />
              )}
              <span>{t('groups.createDialog.advancedOptions')}</span>
            </button>

            {showAdvanced ? (
              <div className="mt-2.5 flex flex-col gap-3">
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
              </div>
            ) : null}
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
