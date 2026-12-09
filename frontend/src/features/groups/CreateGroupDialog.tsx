import { useEffect, useMemo, useState, type FormEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { X } from 'lucide-react';
import type { BotRecord } from 'shared/types';
import { useWorkspaceStageCreationHost } from '@/components/layout/workspaceStageCreationHost';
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
import {
  MemberBotAvatar,
  getBotNameColor,
} from '@/features/collaboration/MemberBotAvatar';
import '@/features/collaboration/collaboration.css';
import {
  SPACE_TAG_PRESETS,
  getBotAvatar,
  saveGroupTag,
  useBotAvatarVersion,
  useSupervisorBotId,
} from '@/features/bots/api/botAvatarStore';
import { DISMISS_COLLABORATION_CREATE_OVERLAY_EVENT } from '@/lib/requestCreateSession';
import { cn } from '@/lib/utils';
import {
  useCreateGlobalGroup,
  type GroupMemberAssignment,
  type GroupSpaceV2Detail,
} from './useGlobalGroups';

export interface CreateGroupDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  availableBots: BotRecord[];
  onCreated?: (detail: GroupSpaceV2Detail) => void;
  portalContainer?: HTMLElement | null;
}

export function CreateGroupDialog({
  open,
  onOpenChange,
  availableBots,
  onCreated,
  portalContainer,
}: CreateGroupDialogProps) {
  const { t } = useTranslation('bots');
  const createGroup = useCreateGlobalGroup();
  const stageCreationHost = useWorkspaceStageCreationHost();
  const resolvedPortalContainer =
    portalContainer !== undefined ? portalContainer : stageCreationHost;
  useBotAvatarVersion();
  const supervisorBotId = useSupervisorBotId();

  const [name, setName] = useState('');
  const [tagColorId, setTagColorId] = useState('');
  const [selectedBotIds, setSelectedBotIds] = useState<string[]>([]);
  const [designatedLeadBotId, setDesignatedLeadBotId] = useState<string | null>(
    null
  );
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    setName('');
    setTagColorId('');
    setSelectedBotIds([]);
    setDesignatedLeadBotId(null);
    setError(null);
  }, [open]);

  useEffect(() => {
    if (!open || !resolvedPortalContainer || typeof window === 'undefined') {
      return;
    }
    const handleDismiss = () => onOpenChange(false);
    window.addEventListener(
      DISMISS_COLLABORATION_CREATE_OVERLAY_EVENT,
      handleDismiss
    );
    return () =>
      window.removeEventListener(
        DISMISS_COLLABORATION_CREATE_OVERLAY_EVENT,
        handleDismiss
      );
  }, [onOpenChange, open, resolvedPortalContainer]);

  const activeAvailableBots = useMemo(
    () => availableBots.filter((bot) => bot.status !== 'archived'),
    [availableBots]
  );

  useEffect(() => {
    const validIds = new Set(activeAvailableBots.map((bot) => bot.id));
    setSelectedBotIds((prev) => {
      const next = prev.filter((id) => validIds.has(id));
      return next.length === prev.length ? prev : next;
    });
    setDesignatedLeadBotId((prev) =>
      prev && !validIds.has(prev) ? null : prev
    );
  }, [activeAvailableBots]);

  const unassignedBots = activeAvailableBots.filter(
    (bot) => !selectedBotIds.includes(bot.id)
  );

  const primaryRoleLabel = t('groups.members.role.lead');

  const effectiveLeadBotId =
    designatedLeadBotId && selectedBotIds.includes(designatedLeadBotId)
      ? designatedLeadBotId
      : supervisorBotId && selectedBotIds.includes(supervisorBotId)
        ? supervisorBotId
        : (selectedBotIds[0] ?? null);

  const handleAddBot = (botId: string) => {
    if (selectedBotIds.includes(botId)) return;
    setSelectedBotIds((prev) => [...prev, botId]);
  };

  const handleRemoveMember = (botId: string) => {
    setSelectedBotIds((prev) => prev.filter((id) => id !== botId));
    setDesignatedLeadBotId((prev) => (prev === botId ? null : prev));
  };

  const handleSubmit = async (event?: FormEvent) => {
    event?.preventDefault();
    const trimmedName = name.trim();
    if (!trimmedName) {
      setError(t('groups.createDialog.errorRequired'));
      return;
    }
    if (selectedBotIds.length === 0) {
      setError(
        t('groups.createDialog.errorMembersRequired', {
          defaultValue: 'Select at least one member bot to create a group.',
        })
      );
      return;
    }
    setError(null);

    const members: GroupMemberAssignment[] = selectedBotIds.map((botId) => ({
      botId,
      role: botId === effectiveLeadBotId ? 'lead' : 'member',
    }));

    try {
      const detail = await createGroup.mutateAsync({
        name: trimmedName,
        slug: null,
        governanceMode: 'lead_coordinated',
        charterMarkdown: null,
        tagHue: tagColorId || null,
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

  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      portalContainer={resolvedPortalContainer}
      className="max-w-[440px]"
    >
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
              <div className="space-y-1">
                <div
                  className="collaboration-member-chips"
                  data-testid="collaboration-space-members-list"
                >
                  {selectedBotIds.map((botId) => {
                    const bot = activeAvailableBots.find((b) => b.id === botId);
                    const displayName = bot?.name ?? botId;
                    const avatar = getBotAvatar(botId, displayName);
                    const nameColor = getBotNameColor(avatar);
                    const isLead = botId === effectiveLeadBotId;
                    const canPromote = selectedBotIds.length > 1 && !isLead;

                    return (
                      <span
                        key={botId}
                        className="collaboration-member-chip"
                        data-testid={`create-group-member-chip-${botId}`}
                        data-is-lead={isLead ? 'true' : 'false'}
                      >
                        {canPromote ? (
                          <button
                            type="button"
                            className="inline-flex items-center gap-1.5 rounded-sm bg-transparent p-0 text-inherit hover:underline focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-[var(--focus-ring)]"
                            aria-label={t('groups.createDialog.setAsLeadAria', {
                              name: displayName,
                              role: primaryRoleLabel,
                              defaultValue: 'Set {{name}} as {{role}}',
                            })}
                            title={t('groups.createDialog.setAsLeadAria', {
                              name: displayName,
                              role: primaryRoleLabel,
                              defaultValue: 'Set {{name}} as {{role}}',
                            })}
                            onClick={() => setDesignatedLeadBotId(botId)}
                          >
                            <MemberBotAvatar
                              config={avatar}
                              animated={false}
                              className="h-3.5 w-3.5 shrink-0"
                            />
                            <span
                              style={
                                nameColor ? { color: nameColor } : undefined
                              }
                            >
                              {displayName}
                            </span>
                          </button>
                        ) : (
                          <span className="inline-flex items-center gap-1.5">
                            <MemberBotAvatar
                              config={avatar}
                              animated={false}
                              className="h-3.5 w-3.5 shrink-0"
                            />
                            <span
                              style={
                                nameColor ? { color: nameColor } : undefined
                              }
                            >
                              {displayName}
                            </span>
                          </span>
                        )}
                        {isLead ? (
                          <span
                            className="inline-flex items-center rounded-full bg-[hsl(var(--primary))] px-1.5 py-0.5 text-[10px] font-medium leading-none text-[hsl(var(--primary-foreground))]"
                            data-testid={`create-group-lead-badge-${botId}`}
                          >
                            {primaryRoleLabel}
                          </span>
                        ) : null}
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
                {selectedBotIds.length > 1 ? (
                  <p
                    className="text-[11px] leading-snug text-muted-foreground"
                    data-testid="create-group-lead-hint"
                  >
                    {t('groups.createDialog.leadHint', {
                      role: primaryRoleLabel,
                      defaultValue:
                        'Click another member chip to assign as {{role}}.',
                    })}
                  </p>
                ) : null}
              </div>
            ) : (
              <p
                className="text-[11px] leading-snug text-muted-foreground"
                data-testid="create-group-members-hint"
              >
                {activeAvailableBots.length === 0
                  ? t('groups.createDialog.noBotsHelper', {
                      defaultValue:
                        'A group requires at least one active member bot. Create a bot first to enable group creation.',
                    })
                  : t('groups.createDialog.membersRequiredHint', {
                      defaultValue:
                        'Select at least one member bot below to create this group.',
                    })}
              </p>
            )}

            <div
              className="collaboration-create-member-list"
              data-testid="collaboration-create-bot-list"
            >
              {unassignedBots.length === 0 ? (
                <p className="collaboration-picker-empty">
                  {activeAvailableBots.length === 0
                    ? t('groups.createDialog.noAvailableBots')
                    : t('groups.members.noAvailableBots')}
                </p>
              ) : (
                unassignedBots.map((bot) => {
                  const avatar = getBotAvatar(bot.id, bot.name);
                  const nameColor = getBotNameColor(avatar);
                  return (
                    <button
                      key={bot.id}
                      type="button"
                      className="collaboration-create-bot-row"
                      aria-label={bot.name}
                      onClick={() => handleAddBot(bot.id)}
                    >
                      <MemberBotAvatar
                        config={avatar}
                        animated={false}
                        className="h-7 w-7 shrink-0"
                      />
                      <span
                        className="collaboration-create-bot-name"
                        style={nameColor ? { color: nameColor } : undefined}
                      >
                        {bot.name}
                      </span>
                    </button>
                  );
                })
              )}
            </div>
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
              disabled={
                !name.trim() ||
                selectedBotIds.length === 0 ||
                createGroup.isPending
              }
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
