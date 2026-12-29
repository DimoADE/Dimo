import { AlertTriangle } from 'lucide-react';
import { Button } from '@/components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { getGroupTagHue } from '@/features/bots/api/botAvatarStore';
import { GroupAvatar } from '@/features/collaboration/GroupAvatar';
import type { WorkspaceBotsDockViewProps } from './WorkspaceBotsDockPanel';

type WorkspaceBotsDockDialogsProps = Pick<
  WorkspaceBotsDockViewProps,
  | 'activeTarget'
  | 'batchDeleteConfirmGroups'
  | 'deleteGroupMutation'
  | 'deleteGroupTarget'
  | 'executeBatchDelete'
  | 'isDeletingBatch'
  | 'resolveGroupMemberAvatars'
  | 'setActiveTarget'
  | 'setBatchDeleteConfirmGroups'
  | 'setDeleteGroupTarget'
  | 'storeVersion'
  | 't'
>;

export function WorkspaceBotsDockDialogs(props: WorkspaceBotsDockDialogsProps) {
  const {
    activeTarget,
    batchDeleteConfirmGroups,
    deleteGroupMutation,
    deleteGroupTarget,
    executeBatchDelete,
    isDeletingBatch,
    resolveGroupMemberAvatars,
    setActiveTarget,
    setBatchDeleteConfirmGroups,
    setDeleteGroupTarget,
    storeVersion,
    t,
  } = props;

  return (
    <>
      <Dialog
        open={Boolean(batchDeleteConfirmGroups?.length)}
        onOpenChange={(nextOpen) => {
          if (!nextOpen) setBatchDeleteConfirmGroups(null);
        }}
        className="max-w-md"
      >
        <DialogHeader>
          <DialogTitle className="text-[14px] font-semibold">
            {t('deleteDialog.batchInGroupsTitle')}
          </DialogTitle>
        </DialogHeader>
        <DialogContent data-testid="batch-delete-bot-group-dialog">
          <div className="space-y-3">
            <div
              className="rounded-md border border-[hsl(var(--warning)/0.35)] bg-[hsl(var(--warning)/0.08)] p-3 text-xs"
              data-testid="batch-delete-bot-group-warning"
              role="alert"
            >
              <div className="flex items-start gap-2 text-[var(--status-warning-text)]">
                <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0" />
                <div className="min-w-0 flex-1 space-y-2">
                  <p className="font-medium leading-snug">
                    {t('deleteDialog.batchInGroupsWarning')}
                  </p>
                  {batchDeleteConfirmGroups ? (
                    <div className="space-y-1">
                      <p className="text-2xs font-medium text-muted-foreground">
                        {t('deleteDialog.affectedGroupsLabel', {
                          count: batchDeleteConfirmGroups.length,
                        })}
                      </p>
                      <ul
                        className="max-h-36 space-y-1 overflow-y-auto pr-1"
                        data-testid="batch-delete-bot-group-list"
                      >
                        {batchDeleteConfirmGroups.map((group) => (
                          <li
                            key={group.id}
                            className="flex items-center gap-2 rounded border border-[var(--border-subtle)] bg-[var(--surface-panel)] px-2 py-1.5 text-foreground"
                            data-testid={`batch-delete-bot-group-item-${group.id}`}
                          >
                            <GroupAvatar
                              avatars={resolveGroupMemberAvatars(group)}
                              tagHue={
                                group.tagHue ??
                                getGroupTagHue(group.id, storeVersion)
                              }
                              size={20}
                            />
                            <span className="truncate font-medium">
                              {group.name}
                            </span>
                          </li>
                        ))}
                      </ul>
                    </div>
                  ) : null}
                </div>
              </div>
            </div>
          </div>
          <DialogFooter className="mt-4">
            <Button
              type="button"
              variant="secondary"
              size="sm"
              onClick={() => setBatchDeleteConfirmGroups(null)}
            >
              {t('common.cancel')}
            </Button>
            <Button
              type="button"
              variant="destructive"
              size="sm"
              disabled={isDeletingBatch}
              onClick={() => void executeBatchDelete()}
            >
              {isDeletingBatch
                ? t('deleteDialog.deleting')
                : t('deleteDialog.confirm')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <Dialog
        open={Boolean(deleteGroupTarget)}
        onOpenChange={(nextOpen) => {
          if (!nextOpen) setDeleteGroupTarget(null);
        }}
        className="max-w-[400px]"
      >
        <DialogHeader>
          <DialogTitle className="text-[14px] font-semibold">
            {deleteGroupTarget
              ? t('groups.members.confirmDeleteTitle', {
                  name: deleteGroupTarget.name,
                })
              : t('groups.members.deleteGroup')}
          </DialogTitle>
          <DialogDescription>
            {t('groups.members.confirmDeleteBody')}
          </DialogDescription>
        </DialogHeader>
        <DialogContent>
          <DialogFooter>
            <Button
              type="button"
              variant="secondary"
              size="sm"
              onClick={() => setDeleteGroupTarget(null)}
            >
              {t('common.cancel')}
            </Button>
            <Button
              type="button"
              variant="destructive"
              size="sm"
              disabled={deleteGroupMutation.isPending}
              onClick={() => {
                if (!deleteGroupTarget) return;
                const targetId = deleteGroupTarget.id;
                void deleteGroupMutation
                  .mutateAsync({ groupId: targetId, deleteHomeDir: false })
                  .then(() => {
                    if (
                      activeTarget?.type === 'group' &&
                      activeTarget.id === targetId
                    ) {
                      setActiveTarget(null);
                    }
                    setDeleteGroupTarget(null);
                  });
              }}
            >
              {deleteGroupMutation.isPending
                ? t('groups.members.deleting')
                : t('groups.members.confirmDeleteAction')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
