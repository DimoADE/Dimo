import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
  FileText,
  FolderRoot,
  LayoutGrid,
  MessageSquare,
  Plus,
  Users,
} from 'lucide-react';
import type { BotItemRecord, BotRecord } from 'shared/types';

import { Button } from '@/components/ui/button';
import { EmptyState } from '@/components/ui/empty-state';
import { useBotHostEvents } from '@/features/bots/api';
import { translateGroupGovernanceShort } from '@/features/bots/api/botFormatters';

import { CreateGroupDialog } from './CreateGroupDialog';
import { GroupCharterPanel } from './GroupCharterPanel';
import { GroupChatPanel } from './GroupChatPanel';
import { GroupMembersGovernancePanel } from './GroupMembersGovernancePanel';
import { GroupSharedItemsPanel } from './GroupSharedItemsPanel';
import { GroupSidebarList } from './GroupSidebarList';
import {
  useAvailableBotsForGroups,
  useGlobalGroupDetail,
  useGlobalGroups,
  type GroupSpaceV2Detail,
} from './useGlobalGroups';

type GroupWorkbenchTab = 'overview' | 'chat' | 'charter';

const GROUP_TABS: Array<{
  id: GroupWorkbenchTab;
  labelKey: string;
  icon: typeof LayoutGrid;
}> = [
  { id: 'overview', labelKey: 'groups.tabs.overview', icon: LayoutGrid },
  { id: 'chat', labelKey: 'groups.tabs.chat', icon: MessageSquare },
  { id: 'charter', labelKey: 'groups.tabs.charter', icon: FileText },
];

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

  const { data: groups = [], isLoading: loadingGroups } = useGlobalGroups();
  const { data: fetchedBots = [] } = useAvailableBotsForGroups(
    providedBots === undefined
  );
  const availableBots = providedBots ?? fetchedBots;

  const [selectedGroupId, setSelectedGroupId] = useState<string | null>(
    initialGroupId
  );
  const [activeTab, setActiveTab] = useState<GroupWorkbenchTab>('overview');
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
    onSelectGroupId?.(groupId);
  };

  const { data: groupDetail, isLoading: loadingDetail } =
    useGlobalGroupDetail(selectedGroupId);

  const handleCreated = (detail: GroupSpaceV2Detail) => {
    setSelectedGroupId(detail.group.id);
    onSelectGroupId?.(detail.group.id);
  };

  const handleDeleted = (deletedId: string) => {
    const next = groups.find((g) => g.id !== deletedId);
    const nextId = next?.id ?? null;
    setSelectedGroupId(nextId);
    if (nextId) {
      onSelectGroupId?.(nextId);
    }
  };

  return (
    <div
      className={
        hideSidebar
          ? 'flex h-full min-h-0 w-full flex-col gap-3 p-3'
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
            <select
              aria-label={t('groups.compactSwitcherLabel')}
              className="flex h-8 min-w-0 flex-1 rounded-[var(--_field-radius,var(--radius-element,var(--radius)))] border border-[var(--color-border-emphasized,hsl(var(--input)))] bg-[var(--color-background-surface,var(--surface-raised-control))] px-2.5 text-sm text-foreground focus-visible:border-[var(--color-accent,hsl(var(--primary)))] focus-visible:outline-none"
              value={selectedGroupId ?? ''}
              onChange={(e) => {
                if (e.target.value) handleSelectGroup(e.target.value);
              }}
              disabled={groups.length === 0}
            >
              {groups.length === 0 ? (
                <option value="">{t('groups.noGroups')}</option>
              ) : (
                groups.map((group) => (
                  <option key={group.id} value={group.id}>
                    {group.name}
                  </option>
                ))
              )}
            </select>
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
            selectedGroupId={selectedGroupId}
            isLoading={loadingGroups}
            onSelectGroup={handleSelectGroup}
            onOpenCreate={() => setCreateOpen(true)}
          />
        ))}

      <main className="flex min-h-0 min-w-0 flex-1 flex-col gap-4 overflow-y-auto">
        {!selectedGroupId ? (
          <div className="settings-surface flex flex-1 items-center justify-center rounded-lg">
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
          <div className="settings-surface rounded-lg p-6 text-center text-xs text-muted-foreground">
            {t('groups.loadingDetail')}
          </div>
        ) : (
          <>
            <header className="flex flex-wrap items-center justify-between gap-3">
              <div className="min-w-0">
                <div className="flex flex-wrap items-center gap-2">
                  <h1 className="truncate text-lg font-semibold tracking-tight text-foreground">
                    {groupDetail.group.name}
                  </h1>
                  <span className="text-xs text-muted-foreground">
                    {translateGroupGovernanceShort(
                      t,
                      groupDetail.group.governanceMode
                    )}
                  </span>
                  <span className="rounded-full bg-[var(--surface-control)] px-2 py-0.5 text-2xs font-medium text-muted-foreground">
                    {t('groups.botsCount', {
                      count: groupDetail.memberships.length,
                    })}
                  </span>
                </div>
                <div className="mt-0.5 flex items-center gap-1.5 font-mono text-xs text-muted-foreground">
                  <FolderRoot className="h-3.5 w-3.5 shrink-0" />
                  <span className="truncate">{groupDetail.group.homePath}</span>
                </div>
              </div>

              <div
                role="tablist"
                aria-label={t('groups.title')}
                className="flex items-center gap-1 rounded-md bg-[var(--surface-panel-subtle)] p-1"
              >
                {GROUP_TABS.map((tab) => {
                  const Icon = tab.icon;
                  const active = activeTab === tab.id;
                  return (
                    <button
                      key={tab.id}
                      type="button"
                      role="tab"
                      aria-selected={active}
                      onClick={() => setActiveTab(tab.id)}
                      className={`inline-flex items-center gap-1.5 rounded px-2.5 py-1 text-xs font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)] ${
                        active
                          ? 'bg-[var(--surface-panel)] text-foreground shadow-sm'
                          : 'text-muted-foreground hover:text-foreground'
                      }`}
                    >
                      <Icon className="h-3.5 w-3.5" />
                      {t(tab.labelKey as never)}
                    </button>
                  );
                })}
              </div>
            </header>

            {activeTab === 'overview' && (
              <div
                className={
                  compact
                    ? 'flex flex-col gap-4'
                    : 'grid grid-cols-1 gap-4 xl:grid-cols-12'
                }
              >
                <div className={compact ? '' : 'xl:col-span-5'}>
                  <GroupMembersGovernancePanel
                    detail={groupDetail}
                    availableBots={availableBots}
                    onDeleted={handleDeleted}
                  />
                </div>
                <div className={compact ? '' : 'xl:col-span-7'}>
                  <GroupSharedItemsPanel
                    groupId={groupDetail.group.id}
                    memberships={groupDetail.memberships}
                    availableBots={availableBots}
                    onSelectItem={onSelectItem}
                  />
                </div>
              </div>
            )}

            {activeTab === 'chat' && (
              <GroupChatPanel
                groupId={groupDetail.group.id}
                groupName={groupDetail.group.name}
                memberships={groupDetail.memberships}
                availableBots={availableBots}
                onNavigateToBot={onNavigateToBot}
              />
            )}

            {activeTab === 'charter' && (
              <GroupCharterPanel groupId={groupDetail.group.id} />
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
