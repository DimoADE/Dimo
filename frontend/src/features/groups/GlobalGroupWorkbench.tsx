import { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Plus, Users } from 'lucide-react';
import {
  SegmentedControl,
  SegmentedControlItem,
} from '@astryxdesign/core/SegmentedControl';
import type { BotItemRecord, BotRecord } from 'shared/types';

import {
  AstryxSelect,
  type AstryxSelectOption,
} from '@/components/ui/astryx-select';
import { Button } from '@/components/ui/button';
import { EmptyState } from '@/components/ui/empty-state';
import { useBotHostEvents } from '@/features/bots/api';
import {
  deriveFallbackGroupAvatars,
  getBotAvatar,
  useBotAvatarVersion,
  useGroupTagHue,
} from '@/features/bots/api/botAvatarStore';
import {
  FloatingGlassCapsule,
  type GlassCapsuleSectionId,
} from '@/features/bots/shell/FloatingGlassCapsule';
import { GroupAvatar } from '@/features/collaboration/GroupAvatar';
import { GroupPulsePanel } from '@/features/collaboration/GroupPulsePanel';
import { DEFAULT_MASTER_BOT_AVATAR } from '@/features/collaboration/MemberBotAvatar';
import type { PulseRosterOption } from '@/features/collaboration/PulseRuleProposalCard';
import '@/features/collaboration/collaboration.css';

import { CreateGroupDialog } from './CreateGroupDialog';
import { GroupCharterPanel } from './GroupCharterPanel';
import { GroupChatPanel } from './GroupChatPanel';
import { GroupCustomizePanel } from './GroupCustomizePanel';
import { GroupDetailsPanel } from './GroupDetailsPanel';
import { GroupSharedItemsPanel } from './GroupSharedItemsPanel';
import { GroupSidebarList } from './GroupSidebarList';
import {
  useAvailableBotsForGroups,
  useGlobalGroupDetail,
  useGlobalGroups,
  useGroupSharedItems,
  type GroupSpaceV2Detail,
} from './useGlobalGroups';

export interface GlobalGroupWorkbenchProps {
  initialGroupId?: string | null;
  availableBots?: BotRecord[];
  onSelectGroupId?: (groupId: string) => void;
  onSelectItem?: (item: BotItemRecord) => void;
  onNavigateToBot?: (botId: string) => void;
  compact?: boolean;
  /** Hides both the left sidebar and compact switcher when hosted alongside an external directory. */
  hideSidebar?: boolean;
}

export function GlobalGroupWorkbench({
  initialGroupId = null,
  availableBots: providedBots,
  onSelectGroupId,
  onSelectItem,
  onNavigateToBot,
  compact = false,
  hideSidebar = false,
}: GlobalGroupWorkbenchProps) {
  const { t } = useTranslation('bots');
  useBotHostEvents();
  const avatarVersion = useBotAvatarVersion();

  const { data: groups = [], isLoading: loadingGroups } = useGlobalGroups();
  const { data: fetchedBots = [] } = useAvailableBotsForGroups(
    providedBots === undefined
  );
  const availableBots = providedBots ?? fetchedBots;

  const [selectedGroupId, setSelectedGroupId] = useState<string | null>(
    initialGroupId
  );
  const [activeSection, setActiveSection] =
    useState<GlassCapsuleSectionId | null>(null);
  const [tasksSubTab, setTasksSubTab] = useState<'items' | 'pulse'>('items');
  const [createOpen, setCreateOpen] = useState(false);

  useEffect(() => {
    if (initialGroupId) {
      setSelectedGroupId(initialGroupId);
    }
  }, [initialGroupId]);

  useEffect(() => {
    if (selectedGroupId && groups.some((g) => g.id === selectedGroupId)) {
      return;
    }
    setSelectedGroupId(groups[0]?.id ?? null);
  }, [groups, selectedGroupId]);

  const handleSelectGroup = (groupId: string) => {
    setSelectedGroupId(groupId);
    setActiveSection(null);
    setTasksSubTab('items');
    onSelectGroupId?.(groupId);
  };

  const { data: groupDetail, isLoading: loadingDetail } =
    useGlobalGroupDetail(selectedGroupId);
  const { data: rawSharedItems } = useGroupSharedItems(selectedGroupId);
  const sharedItems = useMemo(
    () => (Array.isArray(rawSharedItems) ? rawSharedItems : []),
    [rawSharedItems]
  );
  const groupTagHue = useGroupTagHue(selectedGroupId ?? '');

  const groupHeaderAvatars = useMemo(() => {
    void avatarVersion;
    if (!groupDetail) return [];
    const botsById = new Map(availableBots.map((b) => [b.id, b]));
    const resolved = groupDetail.memberships.map((m) => {
      const bot = botsById.get(m.botId);
      return getBotAvatar(m.botId, bot?.name ?? m.botId);
    });
    return resolved.length > 0
      ? resolved
      : deriveFallbackGroupAvatars(
          groupDetail.group.id,
          groupDetail.group.name
        );
  }, [availableBots, avatarVersion, groupDetail]);

  const pulseRoster = useMemo<PulseRosterOption[]>(() => {
    if (!groupDetail) return [];
    const botsById = new Map(availableBots.map((b) => [b.id, b]));
    return groupDetail.memberships.map((m) => ({
      memberId: m.botId,
      nickname: botsById.get(m.botId)?.name ?? m.botId,
      role: m.role,
    }));
  }, [availableBots, groupDetail]);

  const leadBotId = useMemo(() => {
    if (!groupDetail) return null;
    if (groupDetail.group.governanceMode === 'supervisor_led') {
      return (
        groupDetail.memberships.find((m) => m.role === 'supervisor')?.botId ??
        groupDetail.memberships.find((m) => m.role === 'lead')?.botId ??
        groupDetail.memberships[0]?.botId ??
        null
      );
    }
    return (
      groupDetail.memberships.find((m) => m.role === 'lead')?.botId ??
      groupDetail.memberships.find((m) => m.role === 'supervisor')?.botId ??
      groupDetail.memberships[0]?.botId ??
      null
    );
  }, [groupDetail]);

  const groupTitleColor = useMemo(() => {
    if (groupTagHue) {
      return `hsl(${groupTagHue})`;
    }
    const primaryColor = groupHeaderAvatars[0]?.color;
    if (
      primaryColor &&
      primaryColor.toLowerCase() !== DEFAULT_MASTER_BOT_AVATAR.color
    ) {
      return primaryColor;
    }
    return undefined;
  }, [groupHeaderAvatars, groupTagHue]);

  const activeTasksCount = useMemo(
    () =>
      sharedItems.filter(
        (item) =>
          item.status === 'working' ||
          item.status === 'needs_you' ||
          item.status === 'waiting'
      ).length,
    [sharedItems]
  );

  const compactGroupOptions = useMemo<AstryxSelectOption[]>(
    () =>
      groups.map((group) => ({
        value: group.id,
        label: group.name,
      })),
    [groups]
  );

  const handleCreated = (detail: GroupSpaceV2Detail) => {
    setSelectedGroupId(detail.group.id);
    setActiveSection(null);
    setTasksSubTab('items');
    onSelectGroupId?.(detail.group.id);
  };

  const handleDeleted = (deletedId: string) => {
    const next = groups.find((g) => g.id !== deletedId);
    const nextId = next?.id ?? null;
    setSelectedGroupId(nextId);
    setActiveSection(null);
    setTasksSubTab('items');
    onSelectGroupId?.(nextId ?? '');
  };

  return (
    <div
      className={
        hideSidebar
          ? 'flex h-full min-h-0 w-full flex-col overflow-hidden bg-[var(--surface-content)]'
          : compact
            ? 'flex h-full min-h-0 w-full flex-col gap-3 p-3'
            : 'flex h-full min-h-0 w-full gap-4 p-4'
      }
      data-testid="global-group-workbench"
      data-compact={compact ? 'true' : 'false'}
    >
      {!hideSidebar &&
        (compact ? (
          <div className="flex items-center gap-2">
            <AstryxSelect
              size="compact"
              ariaLabel={t('groups.compactSwitcherLabel')}
              className="min-w-0 flex-1"
              value={selectedGroupId ?? ''}
              placeholder={t('groups.noGroups')}
              disabled={groups.length === 0}
              options={compactGroupOptions}
              onChange={(nextId) => {
                if (nextId) handleSelectGroup(nextId);
              }}
            />
            <Button
              variant="secondary"
              size="xs"
              aria-label={t('groups.newGroup')}
              onClick={() => setCreateOpen(true)}
            >
              <Plus className="h-3.5 w-3.5" />
              {t('groups.newGroupShort')}
            </Button>
          </div>
        ) : (
          <GroupSidebarList
            groups={groups}
            availableBots={availableBots}
            selectedGroupId={selectedGroupId}
            isLoading={loadingGroups}
            onSelectGroup={handleSelectGroup}
            onOpenCreate={() => setCreateOpen(true)}
          />
        ))}

      <main className="relative flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-[var(--surface-content)] [container-type:inline-size]">
        {!selectedGroupId ? (
          <div className="flex flex-1 items-center justify-center p-4">
            <EmptyState
              icon={<Users />}
              title={t('groups.selectGroup')}
              description={t('groups.selectGroupHint')}
              action={
                <Button
                  variant="primary"
                  size="sm"
                  onClick={() => setCreateOpen(true)}
                >
                  <Plus className="h-3.5 w-3.5" />
                  {t('groups.newGroup')}
                </Button>
              }
            />
          </div>
        ) : loadingDetail || !groupDetail ? (
          <div className="p-6 text-center text-xs text-muted-foreground">
            {t('groups.loadingDetail')}
          </div>
        ) : (
          <>
            <FloatingGlassCapsule
              title={groupDetail.group.name}
              titleColor={groupTitleColor}
              avatar={
                <GroupAvatar
                  avatars={groupHeaderAvatars}
                  tagHue={groupTagHue}
                  size={28}
                />
              }
              activeSection={activeSection}
              tasksBadgeCount={activeTasksCount}
              onSelectSection={setActiveSection}
              testId="group-glass-capsule"
            />

            <div
              className={
                activeSection === null
                  ? 'flex min-h-0 flex-1 flex-col overflow-hidden'
                  : 'hidden'
              }
              aria-hidden={activeSection !== null || undefined}
            >
              <GroupChatPanel
                groupId={groupDetail.group.id}
                groupName={groupDetail.group.name}
                groupStatus={groupDetail.group.status}
                governanceMode={groupDetail.group.governanceMode}
                memberships={groupDetail.memberships}
                availableBots={availableBots}
                onNavigateToBot={onNavigateToBot}
                onOpenMembers={() => setActiveSection('customize')}
                onOpenCustomize={() => setActiveSection('customize')}
              />
            </div>

            {activeSection === 'tasks' && (
              <div className="h-full overflow-y-auto px-4 pb-8 pt-16">
                <div className="mx-auto flex w-full max-w-2xl flex-col gap-3">
                  <div className="flex shrink-0 items-center justify-between gap-3">
                    <h2 className="text-base font-semibold text-foreground">
                      {t('capsule.tasks')}
                    </h2>
                    <SegmentedControl
                      label={t('groups.tasks.subTabsAria')}
                      size="sm"
                      layout="hug"
                      value={tasksSubTab}
                      onChange={(value: string) => {
                        if (value === 'items' || value === 'pulse') {
                          setTasksSubTab(value);
                        }
                      }}
                    >
                      <SegmentedControlItem
                        value="items"
                        label={t('groups.tasks.sharedItemsTab')}
                      />
                      <SegmentedControlItem
                        value="pulse"
                        label={t('groups.tasks.pulseTab')}
                      />
                    </SegmentedControl>
                  </div>

                  {tasksSubTab === 'items' ? (
                    <GroupSharedItemsPanel
                      groupId={groupDetail.group.id}
                      memberships={groupDetail.memberships}
                      availableBots={availableBots}
                      onSelectItem={onSelectItem}
                    />
                  ) : (
                    <section
                      data-testid="group-pulse-panel-section"
                      className="settings-surface rounded-lg p-4"
                    >
                      <GroupPulsePanel
                        spaceId={groupDetail.group.id}
                        spaceName={groupDetail.group.name}
                        leadMemberId={leadBotId}
                        roster={pulseRoster}
                      />
                    </section>
                  )}
                </div>
              </div>
            )}

            {activeSection === 'files' && (
              <div className="h-full overflow-y-auto px-4 pb-8 pt-16">
                <div className="mx-auto flex w-full max-w-4xl flex-col gap-3">
                  <h2 className="text-base font-semibold text-foreground">
                    {t('capsule.files')}
                  </h2>
                  <GroupCharterPanel groupId={groupDetail.group.id} />
                </div>
              </div>
            )}

            {activeSection === 'details' && (
              <GroupDetailsPanel
                detail={groupDetail}
                availableBots={availableBots}
                sharedItems={sharedItems}
                onNavigateToBot={onNavigateToBot}
              />
            )}

            {activeSection === 'customize' && (
              <GroupCustomizePanel
                detail={groupDetail}
                availableBots={availableBots}
                onDeleted={handleDeleted}
              />
            )}
          </>
        )}
      </main>

      <CreateGroupDialog
        open={createOpen}
        onOpenChange={setCreateOpen}
        availableBots={availableBots}
        onCreated={handleCreated}
      />
    </div>
  );
}
