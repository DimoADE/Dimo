import { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
  SegmentedControl,
  SegmentedControlItem,
} from '@astryxdesign/core/SegmentedControl';
import { Check, Play, Plus } from 'lucide-react';
import type { BotRecord, GroupMemberRole } from 'shared/types';
import { useCanvasPanelHeaderSlot } from '@/components/kanban/canvas/CanvasPanelHeaderSlotContext';
import { Button } from '@/components/ui/button';
import { EmptyState } from '@/components/ui/empty-state';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from '@/components/ui/popover';
import {
  SPACE_TAG_PRESETS,
  getBotAvatar,
  getGroupTagConfig,
  saveGroupTag,
  useBotAvatarVersion,
} from '@/features/bots/api/botAvatarStore';
import { BotConnectorsTab } from '@/features/bots/connectors';
import {
  MemberBotAvatar,
  getBotNameColor,
} from '@/features/collaboration/MemberBotAvatar';
import '@/features/collaboration/collaboration.css';
import { cn } from '@/lib/utils';
import {
  useUpdateGlobalGroup,
  type GroupMemberAssignment,
  type GroupSpaceV2Detail,
} from './useGlobalGroups';

type GroupCustomizeSubTab = 'basic' | 'channels';

export interface GroupCustomizePanelProps {
  detail: GroupSpaceV2Detail;
  availableBots: BotRecord[];
}

export function GroupCustomizePanel({
  detail,
  availableBots,
}: GroupCustomizePanelProps) {
  const { t } = useTranslation('bots');
  const inCanvasHeader = useCanvasPanelHeaderSlot() !== null;
  const avatarVersion = useBotAvatarVersion();
  const updateGroup = useUpdateGlobalGroup();

  const primaryLeaderRole: GroupMemberRole =
    detail.group.governanceMode === 'supervisor_led' ? 'supervisor' : 'lead';

  const currentLeaderId = useMemo(() => {
    const exact = detail.memberships.find((m) => m.role === primaryLeaderRole);
    if (exact) return exact.botId;
    const fallback = detail.memberships.find(
      (m) => m.role === 'lead' || m.role === 'supervisor'
    );
    return fallback?.botId ?? '';
  }, [detail.memberships, primaryLeaderRole]);

  const [subTab, setSubTab] = useState<GroupCustomizeSubTab>('basic');
  const [name, setName] = useState(detail.group.name);
  const [tagColorId, setTagColorId] = useState<string>(
    () =>
      detail.group.tagHue ?? getGroupTagConfig(detail.group.id)?.colorId ?? ''
  );
  const [addMemberOpen, setAddMemberOpen] = useState(false);
  const [savedNotice, setSavedNotice] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [memberError, setMemberError] = useState<string | null>(null);

  useEffect(() => {
    setSubTab('basic');
    setAddMemberOpen(false);
    setMemberError(null);
  }, [detail.group.id]);

  useEffect(() => {
    setName(detail.group.name);
    setTagColorId(
      detail.group.tagHue ?? getGroupTagConfig(detail.group.id)?.colorId ?? ''
    );
    setSavedNotice(false);
    setSaveError(null);
  }, [detail.group.id, detail.group.name, detail.group.tagHue]);

  const botsById = useMemo(
    () => new Map(availableBots.map((bot) => [bot.id, bot])),
    [availableBots]
  );

  const sortedMemberships = useMemo(
    () =>
      [...detail.memberships].sort((left, right) => {
        const leftIsLeader = left.botId === currentLeaderId ? 0 : 1;
        const rightIsLeader = right.botId === currentLeaderId ? 0 : 1;
        if (leftIsLeader !== rightIsLeader) {
          return leftIsLeader - rightIsLeader;
        }
        const leftName = botsById.get(left.botId)?.name ?? left.botId;
        const rightName = botsById.get(right.botId)?.name ?? right.botId;
        return leftName.localeCompare(rightName);
      }),
    [botsById, currentLeaderId, detail.memberships]
  );

  const unassignedBots = useMemo(
    () =>
      availableBots.filter(
        (bot) =>
          bot.status !== 'archived' &&
          !detail.memberships.some((m) => m.botId === bot.id)
      ),
    [availableBots, detail.memberships]
  );

  const buildMemberAssignmentsWithLeader = (
    memberships: readonly { botId: string; role: GroupMemberRole }[],
    nextLeaderId: string
  ): GroupMemberAssignment[] =>
    memberships.map((m) => ({
      botId: m.botId,
      role:
        nextLeaderId && m.botId === nextLeaderId ? primaryLeaderRole : 'member',
    }));

  const handleActivateGroup = async () => {
    setSaveError(null);
    setSavedNotice(false);
    try {
      await updateGroup.mutateAsync({
        groupId: detail.group.id,
        status: 'active',
      });
      setSavedNotice(true);
    } catch (error) {
      setSaveError(
        error instanceof Error ? error.message : t('groups.members.saveError')
      );
    }
  };

  const saveProfile = async () => {
    const trimmed = name.trim();
    if (!trimmed) {
      setSaveError(t('groups.createDialog.errorRequired'));
      return;
    }

    setSaveError(null);
    setSavedNotice(false);
    const currentTagId =
      detail.group.tagHue ?? getGroupTagConfig(detail.group.id)?.colorId ?? '';
    const nextTagId = tagColorId || '';

    try {
      if (trimmed !== detail.group.name || nextTagId !== currentTagId) {
        await updateGroup.mutateAsync({
          groupId: detail.group.id,
          ...(trimmed !== detail.group.name ? { name: trimmed } : {}),
          ...(nextTagId !== currentTagId ? { tagHue: nextTagId || null } : {}),
        });
      }
      saveGroupTag(detail.group.id, tagColorId || null);
      setSavedNotice(true);
    } catch (error) {
      setSaveError(
        error instanceof Error ? error.message : t('groups.members.saveError')
      );
    }
  };

  const handleSaveProfile = (event: React.FormEvent) => {
    event.preventDefault();
    void saveProfile();
  };

  const runMemberUpdate = async (members: GroupMemberAssignment[]) => {
    setMemberError(null);
    try {
      await updateGroup.mutateAsync({
        groupId: detail.group.id,
        members,
      });
    } catch (error) {
      setMemberError(
        error instanceof Error ? error.message : t('groups.members.saveError')
      );
    }
  };

  const handleAddMember = (botId: string) => {
    if (!botId || detail.memberships.some((m) => m.botId === botId)) return;
    const role: GroupMemberRole =
      detail.memberships.length === 0 ? primaryLeaderRole : 'member';
    const nextMembers: GroupMemberAssignment[] = [
      ...detail.memberships.map((m) => ({ botId: m.botId, role: m.role })),
      { botId, role },
    ];
    setAddMemberOpen(false);
    void runMemberUpdate(nextMembers);
  };

  const handleSetLeader = (botId: string) => {
    if (!botId || botId === currentLeaderId) return;
    const nextMembers = buildMemberAssignmentsWithLeader(
      detail.memberships,
      botId
    );
    void runMemberUpdate(nextMembers);
  };

  const handleRemoveMember = (botId: string) => {
    const nextMembers: GroupMemberAssignment[] = detail.memberships
      .filter((m) => m.botId !== botId)
      .map((m) => ({ botId: m.botId, role: m.role }));
    void runMemberUpdate(nextMembers);
  };

  return (
    <div
      className={cn(
        'h-full overflow-y-auto px-4 pb-8',
        inCanvasHeader ? 'pt-4' : 'pt-16'
      )}
      data-testid="group-customize-panel"
    >
      <div
        className={cn(
          'mx-auto flex w-full flex-col gap-4',
          subTab === 'channels' ? 'max-w-4xl' : 'max-w-2xl'
        )}
      >
        <div
          className="flex flex-wrap items-center justify-between gap-2"
          data-testid="group-customize-header"
        >
          <div className="flex items-center gap-2.5">
            <h2 className="text-base font-semibold text-foreground">
              {t('capsule.customize')}
            </h2>
            {savedNotice && subTab === 'basic' ? (
              <span className="inline-flex items-center gap-1 text-xs font-medium text-[var(--status-success-text)]">
                <Check className="h-3.5 w-3.5" aria-hidden="true" />
                {t('capsule.customizeSaved')}
              </span>
            ) : null}
          </div>

          <div className="flex items-center gap-2">
            <SegmentedControl
              value={subTab}
              label={t('groups.customize.tabsAria')}
              size="sm"
              layout="hug"
              onChange={(value: string) =>
                setSubTab(value === 'channels' ? 'channels' : 'basic')
              }
            >
              <SegmentedControlItem
                value="basic"
                label={t('capsule.customizeBasicInfo')}
              />
              <SegmentedControlItem
                value="channels"
                label={t('groups.customize.channelsTab')}
              />
            </SegmentedControl>
            {subTab === 'basic' ? (
              <Button
                type="button"
                variant="primary"
                size="sm"
                data-testid="group-customize-save-button"
                disabled={updateGroup.isPending || !name.trim()}
                onClick={() => void saveProfile()}
              >
                {updateGroup.isPending ? t('common.saving') : t('common.save')}
              </Button>
            ) : null}
          </div>
        </div>

        {detail.group.status !== 'active' ? (
          <div
            role="status"
            data-testid="group-customize-status-banner"
            className={cn(
              'flex flex-wrap items-center justify-between gap-3 rounded-lg border px-3.5 py-2.5 text-xs',
              detail.group.status === 'paused'
                ? 'border-[hsl(var(--warning)/0.35)] bg-[hsl(var(--warning)/0.1)] text-[var(--status-warning-text)]'
                : 'border-[var(--border-subtle)] bg-[var(--surface-control)] text-muted-foreground'
            )}
          >
            <span className="min-w-0 flex-1 font-medium">
              {detail.group.status === 'paused'
                ? t('capsule.groupStatusBannerPaused')
                : t('capsule.groupStatusBannerArchived')}
            </span>
            <Button
              type="button"
              variant="secondary"
              size="xs"
              disabled={updateGroup.isPending}
              data-testid="group-customize-status-activate"
              onClick={() => void handleActivateGroup()}
            >
              <Play className="h-3.5 w-3.5" aria-hidden="true" />
              {t('capsule.groupStatusBannerActivate')}
            </Button>
          </div>
        ) : null}

        {subTab === 'basic' ? (
          <form
            onSubmit={handleSaveProfile}
            className="settings-surface flex flex-col gap-4 rounded-lg p-4"
            data-testid="group-customize-profile-form"
          >
            <div className="space-y-1.5">
              <Label htmlFor="customize-group-name">
                {t('groups.createDialog.nameLabel')}
              </Label>
              <Input
                id="customize-group-name"
                value={name}
                onChange={(event) => {
                  setName(event.target.value);
                  setSavedNotice(false);
                }}
                placeholder={t('groups.createDialog.namePlaceholder')}
                className="h-8 px-2.5 text-[13px]"
              />
            </div>

            <div className="space-y-1.5">
              <Label>{t('capsule.customizeGroupTag')}</Label>
              <div className="flex flex-wrap gap-1.5">
                <button
                  type="button"
                  className={cn(
                    'collaboration-tag-swatch',
                    !tagColorId && 'is-selected'
                  )}
                  onClick={() => {
                    setTagColorId('');
                    setSavedNotice(false);
                  }}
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
                      onClick={() => {
                        setTagColorId((current) =>
                          current === preset.id ? '' : preset.id
                        );
                        setSavedNotice(false);
                      }}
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

            <div
              className="space-y-2"
              data-testid="group-customize-members-section"
            >
              <Label>
                {t('groups.members.titleWithCount', {
                  count: detail.memberships.length,
                })}
              </Label>

              {memberError ? (
                <p
                  role="alert"
                  className="text-xs text-[var(--status-danger-text)]"
                >
                  {memberError}
                </p>
              ) : null}

              {sortedMemberships.length === 0 ? (
                <EmptyState
                  size="compact"
                  title={t('groups.members.empty')}
                  description={t('groups.members.emptyHint')}
                />
              ) : (
                <div className="flex flex-col gap-0.5">
                  {sortedMemberships.map((membership) => {
                    const bot = botsById.get(membership.botId);
                    const displayName = bot?.name ?? membership.botId;
                    const avatar = getBotAvatar(
                      membership.botId,
                      displayName,
                      avatarVersion
                    );
                    const nameColor = getBotNameColor(avatar);
                    const isLeader = membership.botId === currentLeaderId;

                    return (
                      <div
                        key={membership.id}
                        data-testid={`group-member-row-${membership.botId}`}
                        data-leader={isLeader ? 'true' : 'false'}
                        className="group flex items-center justify-between gap-2 rounded-md px-2 py-1.5 transition-colors hover:bg-[var(--surface-control-hover)] focus-within:bg-[var(--surface-control-hover)]"
                      >
                        <div className="flex min-w-0 items-center gap-2.5">
                          <MemberBotAvatar
                            config={avatar}
                            lead={isLeader}
                            animated={false}
                            className="h-7 w-7 shrink-0"
                          />
                          <span
                            className="min-w-0 truncate text-sm font-medium text-foreground"
                            style={nameColor ? { color: nameColor } : undefined}
                          >
                            {displayName}
                          </span>
                        </div>

                        <div className="flex shrink-0 items-center gap-1 opacity-0 transition-opacity group-hover:opacity-100 group-focus-within:opacity-100">
                          {!isLeader ? (
                            <Button
                              type="button"
                              variant="ghost"
                              size="xs"
                              data-testid={`group-member-set-leader-${membership.botId}`}
                              disabled={updateGroup.isPending}
                              onClick={() => handleSetLeader(membership.botId)}
                            >
                              {t('groups.members.setAsLeader')}
                            </Button>
                          ) : null}
                          <Button
                            type="button"
                            variant="ghost"
                            size="xs"
                            className="text-[var(--status-danger-text)] hover:text-[var(--status-danger-text)]"
                            data-testid={`group-member-remove-${membership.botId}`}
                            disabled={updateGroup.isPending}
                            onClick={() =>
                              handleRemoveMember(membership.botId)
                            }
                          >
                            {t('groups.members.removeFromGroup')}
                          </Button>
                        </div>
                      </div>
                    );
                  })}
                </div>
              )}

              <div className="flex justify-center pt-1">
                <Popover open={addMemberOpen} onOpenChange={setAddMemberOpen}>
                  <PopoverTrigger asChild>
                    <Button
                      type="button"
                      variant="secondary"
                      size="sm"
                      className="min-w-[8.5rem] rounded-full"
                      data-testid="group-members-add-btn"
                      disabled={
                        updateGroup.isPending || unassignedBots.length === 0
                      }
                      title={
                        unassignedBots.length === 0
                          ? t('groups.members.noAvailableBots')
                          : undefined
                      }
                    >
                      <Plus className="h-3.5 w-3.5" aria-hidden="true" />
                      {t('groups.members.addMember')}
                    </Button>
                  </PopoverTrigger>
                  <PopoverContent
                    align="center"
                    sideOffset={6}
                    className="w-60 p-1.5"
                    data-testid="group-members-add-popover"
                  >
                    <div
                      role="listbox"
                      aria-label={t('groups.members.addBotAria')}
                      className="flex max-h-60 flex-col gap-0.5 overflow-y-auto"
                    >
                      {unassignedBots.map((bot) => {
                        const botAvatar = getBotAvatar(
                          bot.id,
                          bot.name,
                          avatarVersion
                        );
                        const botNameColor = getBotNameColor(botAvatar);
                        return (
                          <button
                            key={bot.id}
                            type="button"
                            role="option"
                            aria-selected={false}
                            data-testid={`group-members-add-option-${bot.id}`}
                            disabled={updateGroup.isPending}
                            onClick={() => handleAddMember(bot.id)}
                            className="flex w-full items-center gap-2.5 rounded-md px-2.5 py-1.5 text-left text-sm text-foreground transition-colors hover:bg-[var(--surface-control-hover)] focus-visible:bg-[var(--surface-control-hover)] focus-visible:outline-none disabled:opacity-50"
                          >
                            <MemberBotAvatar
                              config={botAvatar}
                              animated={false}
                              className="h-6 w-6 shrink-0"
                            />
                            <span
                              className="min-w-0 flex-1 truncate"
                              style={
                                botNameColor
                                  ? { color: botNameColor }
                                  : undefined
                              }
                            >
                              {bot.name}
                            </span>
                          </button>
                        );
                      })}
                    </div>
                  </PopoverContent>
                </Popover>
              </div>
            </div>

            {saveError ? (
              <p
                role="alert"
                className="text-xs text-[var(--status-danger-text)]"
              >
                {saveError}
              </p>
            ) : null}
          </form>
        ) : (
          <section
            className="flex flex-col gap-2"
            data-testid="group-customize-channels-section"
          >
            <BotConnectorsTab
              botId={detail.group.id}
              botName={detail.group.name}
              ownerKind="group"
              showMcpSection={false}
            />
          </section>
        )}
      </div>
    </div>
  );
}
