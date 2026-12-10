import { useCallback, useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Plus, Users } from 'lucide-react';
import {
  SegmentedControl,
  SegmentedControlItem,
} from '@astryxdesign/core/SegmentedControl';
import type { BotItemRecord, BotRecord } from 'shared/types';

import { useCanvasPanelHeaderSlot } from '@/components/kanban/canvas/CanvasPanelHeaderSlotContext';
import { ConversationErrorBoundary } from '@/components/NormalizedConversation/ConversationErrorBoundary';
import { SurfaceVisibilityProvider } from '@/contexts/SurfaceVisibilityContext';
import {
  AstryxSelect,
  type AstryxSelectOption,
} from '@/components/ui/astryx-select';
import { Button } from '@/components/ui/button';
import { EmptyState } from '@/components/ui/empty-state';
import {
  useBotHostEvents,
  type WorkerHandOverResult,
} from '@/features/bots/api';
import {
  deriveFallbackGroupAvatars,
  getBotAvatar,
  useBotAvatarVersion,
  useGroupTagHue,
} from '@/features/bots/api/botAvatarStore';
import { WorkerTimelineDrawer } from '@/features/bots/items-workers';
import {
  FloatingGlassCapsule,
  type GlassCapsuleSectionId,
} from '@/features/bots/shell/FloatingGlassCapsule';
import { GroupAvatar } from '@/features/collaboration/GroupAvatar';
import { DEFAULT_MASTER_BOT_AVATAR } from '@/features/collaboration/MemberBotAvatar';
import '@/features/collaboration/collaboration.css';

import { CreateGroupDialog } from './CreateGroupDialog';
import { GroupAutomationsTab } from './GroupAutomationsTab';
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
  initialSection?: GlassCapsuleSectionId | null;
  sectionNonce?: number;
  availableBots?: BotRecord[];
  onSelectGroupId?: (groupId: string) => void;
  onSelectItem?: (item: BotItemRecord) => void;
  onNavigateToBot?: (botId: string) => void;
  onOpenWorkspaceConversation?: (
    projectId: string,
    workspaceId: string,
    conversationId: string
  ) => void;
  compact?: boolean;
  /** Hides both the left sidebar and compact switcher when hosted alongside an external directory. */
  hideSidebar?: boolean;
}

function GlobalGroupWorkbenchInner({
  initialGroupId = null,
  initialSection = null,
  sectionNonce,
  availableBots: providedBots,
  onSelectGroupId,
  onNavigateToBot,
  onOpenWorkspaceConversation,
  compact = false,
  hideSidebar = false,
}: GlobalGroupWorkbenchProps) {
  const { t } = useTranslation('bots');
  const inCanvasHeader = useCanvasPanelHeaderSlot() !== null;
  useBotHostEvents();
  const avatarVersion = useBotAvatarVersion();

  const { data: rawGroups, isLoading: loadingGroups } = useGlobalGroups();
  const groups = useMemo(() => rawGroups ?? [], [rawGroups]);
  const { data: fetchedBots = [] } = useAvailableBotsForGroups(
    providedBots === undefined
  );
  const availableBots = providedBots ?? fetchedBots;

  const [selectedGroupId, setSelectedGroupId] = useState<string | null>(
    initialGroupId
  );
  const [activeSection, setActiveSection] =
    useState<GlassCapsuleSectionId | null>(initialSection);
  const [tasksSubTab, setTasksSubTab] = useState<'automations' | 'items'>(
    'automations'
  );
  const [createOpen, setCreateOpen] = useState(false);
  const [timelineTarget, setTimelineTarget] = useState<{
    conversationId: string;
    targetEnvironmentId: string | null;
    targetProjectId?: string | null;
  } | null>(null);

  useEffect(() => {
    if (initialGroupId) {
      setSelectedGroupId(initialGroupId);
    }
  }, [initialGroupId]);

  useEffect(() => {
    if (sectionNonce !== undefined) {
      setActiveSection(initialSection ?? null);
    }
  }, [initialSection, sectionNonce]);

  useEffect(() => {
    if (rawGroups === undefined) {
      return;
    }
    if (selectedGroupId && groups.some((g) => g.id === selectedGroupId)) {
      return;
    }
    if (initialGroupId && groups.some((g) => g.id === initialGroupId)) {
      setSelectedGroupId(initialGroupId);
      return;
    }
    if (hideSidebar && initialGroupId) {
      setSelectedGroupId(null);
      return;
    }
    setSelectedGroupId(groups[0]?.id ?? null);
  }, [groups, hideSidebar, initialGroupId, rawGroups, selectedGroupId]);

  const handleSelectGroup = (groupId: string) => {
    setSelectedGroupId(groupId);
    setActiveSection(null);
    setTasksSubTab('automations');
    onSelectGroupId?.(groupId);
  };

  const handleOpenWorkerTimeline = useCallback(
    (
      conversationId: string,
      targetEnvironmentId: string | null,
      targetProjectId?: string | null
    ) => {
      setTimelineTarget({
        conversationId,
        targetEnvironmentId,
        targetProjectId: targetProjectId ?? null,
      });
    },
    []
  );

  const handleWorkerHandedOver = useCallback(
    (result: WorkerHandOverResult) => {
      setTimelineTarget({
        conversationId: result.promotedConversationId,
        targetEnvironmentId: result.worker.targetEnvironmentId,
        targetProjectId: result.worker.targetProjectId,
      });
    },
    []
  );

  const {
    data: groupDetail,
    isLoading: loadingDetail,
    isFetching: fetchingDetail,
    isError: detailIsError,
    error: detailError,
    refetch: refetchDetail,
  } = useGlobalGroupDetail(selectedGroupId);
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
    setTasksSubTab('automations');
    onSelectGroupId?.(detail.group.id);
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
        ) : loadingDetail ? (
          <div className="p-6 text-center text-xs text-muted-foreground">
            {t('groups.loadingDetail')}
          </div>
        ) : detailIsError || !groupDetail ? (
          <div
            role="alert"
            data-testid="group-detail-error"
            className="flex flex-1 flex-col items-center justify-center gap-3 p-6 text-center"
          >
            <p className="text-sm font-medium text-foreground">
              {t('groups.loadError')}
            </p>
            {detailError instanceof Error && detailError.message ? (
              <p className="max-w-md break-words text-xs text-muted-foreground">
                {detailError.message}
              </p>
            ) : null}
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={fetchingDetail}
              data-testid="group-detail-retry"
              onClick={() => void refetchDetail()}
            >
              {t('common.retry')}
            </Button>
          </div>
        ) : (
          <ConversationErrorBoundary resetKey={selectedGroupId}>
            <FloatingGlassCapsule
              title={groupDetail.group.name}
              titleColor={groupTitleColor}
              avatar={
                <GroupAvatar
                  avatars={groupHeaderAvatars}
                  tagHue={groupTagHue}
                  size={inCanvasHeader ? 22 : 28}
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
              <SurfaceVisibilityProvider visible={activeSection === null}>
                <GroupChatPanel
                  groupId={groupDetail.group.id}
                  groupName={groupDetail.group.name}
                  groupHomePath={groupDetail.group.homePath}
                  groupStatus={groupDetail.group.status}
                  governanceMode={groupDetail.group.governanceMode}
                  memberships={groupDetail.memberships}
                  availableBots={availableBots}
                  onNavigateToBot={onNavigateToBot}
                  onOpenMembers={() => setActiveSection('customize')}
                  onOpenCustomize={() => setActiveSection('customize')}
                />
              </SurfaceVisibilityProvider>
            </div>

            {activeSection === 'tasks' && (
              <div
                className={`relative h-full overflow-y-auto px-4 pb-8 ${inCanvasHeader ? 'pt-4' : 'pt-16'}`}
              >
                <div className="mx-auto flex min-h-full w-full max-w-2xl flex-col gap-3">
                  <div
                    data-testid="group-tasks-header"
                    className="flex shrink-0 items-center justify-between gap-3"
                  >
                    <h2 className="text-base font-semibold text-foreground">
                      {t('capsule.tasks')}
                    </h2>
                    <SegmentedControl
                      label={t('capsule.tasks')}
                      size="sm"
                      layout="hug"
                      value={tasksSubTab}
                      onChange={(value: string) => {
                        setTasksSubTab(
                          value === 'items' ? 'items' : 'automations'
                        );
                      }}
                    >
                      <SegmentedControlItem
                        value="automations"
                        label={t('capsule.tasksAutomations')}
                      />
                      <SegmentedControlItem
                        value="items"
                        label={
                          activeTasksCount > 0
                            ? `${t('capsule.tasksItems')} (${activeTasksCount})`
                            : t('capsule.tasksItems')
                        }
                      />
                    </SegmentedControl>
                  </div>

                  {tasksSubTab === 'automations' ? (
                    <GroupAutomationsTab
                      groupId={groupDetail.group.id}
                      groupName={groupDetail.group.name}
                      memberships={groupDetail.memberships}
                      availableBots={availableBots}
                      leadBotId={leadBotId}
                    />
                  ) : (
                    <GroupSharedItemsPanel
                      groupId={groupDetail.group.id}
                      memberships={groupDetail.memberships}
                      availableBots={availableBots}
                      onOpenConversation={handleOpenWorkerTimeline}
                      onWorkerHandedOver={handleWorkerHandedOver}
                    />
                  )}
                </div>
              </div>
            )}

            {activeSection === 'files' && (
              <div
                className={`flex h-full min-h-0 flex-col overflow-hidden px-4 pb-4 ${inCanvasHeader ? 'pt-4' : 'pt-16'}`}
              >
                <div className="mx-auto flex h-full min-h-0 w-full max-w-4xl flex-1 flex-col gap-3">
                  <GroupCharterPanel
                    groupId={groupDetail.group.id}
                    groupSlug={groupDetail.group.slug}
                    homePath={groupDetail.group.homePath}
                    headerTitle={
                      <h2 className="text-base font-semibold text-foreground">
                        {t('capsule.files')}
                      </h2>
                    }
                  />
                </div>
              </div>
            )}

            {activeSection === 'details' && (
              <GroupDetailsPanel
                detail={groupDetail}
                availableBots={availableBots}
                sharedItems={sharedItems}
                onNavigateToBot={onNavigateToBot}
                onJumpToChat={() => setActiveSection(null)}
              />
            )}

            {activeSection === 'customize' && (
              <GroupCustomizePanel
                detail={groupDetail}
                availableBots={availableBots}
              />
            )}
          </ConversationErrorBoundary>
        )}
      </main>

      <CreateGroupDialog
        open={createOpen}
        onOpenChange={setCreateOpen}
        availableBots={availableBots}
        onCreated={handleCreated}
      />

      <WorkerTimelineDrawer
        conversationId={timelineTarget?.conversationId ?? null}
        targetEnvironmentId={timelineTarget?.targetEnvironmentId ?? null}
        targetProjectId={timelineTarget?.targetProjectId ?? null}
        onClose={() => setTimelineTarget(null)}
        onOpenInWorkspace={
          onOpenWorkspaceConversation && timelineTarget?.conversationId
            ? (workspaceId, conversationId, projectId) => {
                if (!workspaceId || !conversationId) return;
                onOpenWorkspaceConversation(
                  projectId ?? timelineTarget.targetProjectId ?? '',
                  workspaceId,
                  conversationId
                );
                setTimelineTarget(null);
              }
            : undefined
        }
      />
    </div>
  );
}

export function GlobalGroupWorkbench(props: GlobalGroupWorkbenchProps) {
  return (
    <ConversationErrorBoundary resetKey={props.initialGroupId ?? 'groups'}>
      <GlobalGroupWorkbenchInner {...props} />
    </ConversationErrorBoundary>
  );
}
