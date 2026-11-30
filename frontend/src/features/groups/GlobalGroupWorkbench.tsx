import { useEffect, useState } from 'react';
import { FolderRoot, Plus, Users } from 'lucide-react';
import type { BotItemRecord, BotRecord } from 'shared/types';

import { Button } from '@/components/ui/button';
import { EmptyState } from '@/components/ui/empty-state';

import { CreateGroupDialog } from './CreateGroupDialog';
import { GroupMembersGovernancePanel } from './GroupMembersGovernancePanel';
import { GroupSharedItemsPanel } from './GroupSharedItemsPanel';
import { GroupSidebarList } from './GroupSidebarList';
import {
  GOVERNANCE_MODE_OPTIONS,
  useAvailableBotsForGroups,
  useGlobalGroupDetail,
  useGlobalGroups,
  type GroupSpaceV2Detail,
} from './useGlobalGroups';

export interface GlobalGroupWorkbenchProps {
  initialGroupId?: string | null;
  availableBots?: BotRecord[];
  onSelectItem?: (item: BotItemRecord) => void;
}

export function GlobalGroupWorkbench({
  initialGroupId = null,
  availableBots: providedBots,
  onSelectItem,
}: GlobalGroupWorkbenchProps) {
  const { data: groups = [], isLoading: loadingGroups } = useGlobalGroups();
  const { data: fetchedBots = [] } = useAvailableBotsForGroups(
    providedBots === undefined
  );
  const availableBots = providedBots ?? fetchedBots;

  const [selectedGroupId, setSelectedGroupId] = useState<string | null>(
    initialGroupId
  );
  const [createOpen, setCreateOpen] = useState(false);

  useEffect(() => {
    if (selectedGroupId && groups.some((g) => g.id === selectedGroupId)) {
      return;
    }
    setSelectedGroupId(groups[0]?.id ?? null);
  }, [groups, selectedGroupId]);

  const { data: groupDetail, isLoading: loadingDetail } =
    useGlobalGroupDetail(selectedGroupId);

  const handleCreated = (detail: GroupSpaceV2Detail) => {
    setSelectedGroupId(detail.group.id);
  };

  const handleDeleted = (deletedId: string) => {
    const next = groups.find((g) => g.id !== deletedId);
    setSelectedGroupId(next?.id ?? null);
  };

  const activeModeLabel =
    GOVERNANCE_MODE_OPTIONS.find(
      (opt) => opt.value === groupDetail?.group.governanceMode
    )?.shortLabel ?? groupDetail?.group.governanceMode;

  return (
    <div className="flex h-full min-h-0 w-full gap-4 p-4">
      <GroupSidebarList
        groups={groups}
        selectedGroupId={selectedGroupId}
        isLoading={loadingGroups}
        onSelectGroup={setSelectedGroupId}
        onOpenCreate={() => setCreateOpen(true)}
      />

      <main className="flex min-h-0 min-w-0 flex-1 flex-col gap-4 overflow-y-auto">
        {!selectedGroupId ? (
          <div className="settings-surface flex flex-1 items-center justify-center rounded-lg">
            <EmptyState
              icon={<Users />}
              title="Select or create a Global Group Space"
              description="Coordinate multiple workspace-independent Bots with shared governance and a unified BotItem feed."
              action={
                <Button
                  variant="primary"
                  size="sm"
                  onClick={() => setCreateOpen(true)}
                >
                  <Plus className="h-3.5 w-3.5" />
                  Create Group Space
                </Button>
              }
            />
          </div>
        ) : loadingDetail || !groupDetail ? (
          <div className="settings-surface rounded-lg p-6 text-center text-xs text-muted-foreground">
            Loading Group Space details…
          </div>
        ) : (
          <>
            <header className="flex flex-wrap items-center justify-between gap-2">
              <div className="min-w-0">
                <div className="flex flex-wrap items-center gap-2">
                  <h1 className="truncate text-lg font-semibold tracking-tight text-foreground">
                    {groupDetail.group.name}
                  </h1>
                  <span className="rounded-full bg-[var(--surface-control)] px-2 py-0.5 text-2xs font-medium text-muted-foreground">
                    {activeModeLabel}
                  </span>
                  <span className="rounded-full bg-[var(--surface-control)] px-2 py-0.5 text-2xs font-medium text-muted-foreground">
                    {groupDetail.memberships.length} Bots
                  </span>
                </div>
                <div className="mt-0.5 flex items-center gap-1.5 font-mono text-xs text-muted-foreground">
                  <FolderRoot className="h-3.5 w-3.5 shrink-0" />
                  <span className="truncate">{groupDetail.group.homePath}</span>
                </div>
              </div>
            </header>

            <div className="grid grid-cols-1 gap-4 xl:grid-cols-12">
              <div className="xl:col-span-5">
                <GroupMembersGovernancePanel
                  detail={groupDetail}
                  availableBots={availableBots}
                  onDeleted={handleDeleted}
                />
              </div>
              <div className="xl:col-span-7">
                <GroupSharedItemsPanel
                  groupId={groupDetail.group.id}
                  memberships={groupDetail.memberships}
                  availableBots={availableBots}
                  onSelectItem={onSelectItem}
                />
              </div>
            </div>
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
