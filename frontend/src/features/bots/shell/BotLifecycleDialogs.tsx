import { useEffect, useMemo, useState } from 'react';
import { useQueries, useQuery, useQueryClient } from '@tanstack/react-query';
import { AlertTriangle } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import type {
  BotRecord,
  GroupMembershipV2Record,
  GroupSpaceV2Record,
} from 'shared/types';
import { Button } from '@/components/ui/button';
import { Checkbox } from '@/components/ui/checkbox';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { GroupAvatar } from '@/features/collaboration/GroupAvatar';
import { useBackendTransport } from '@/lib/transport';
import {
  deriveFallbackGroupAvatars,
  getBotAvatar,
  getGroupTagHue,
  useBotAvatarVersion,
} from '../api/botAvatarStore';
import { useDeleteBotMutation } from '../api';

interface GroupDetailLike {
  group: GroupSpaceV2Record;
  memberships: GroupMembershipV2Record[];
}

export interface DeleteBotDialogProps {
  bot: BotRecord;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onDeleted?: (botId: string) => void;
  /** Optional precomputed groups containing this bot (merged with live group queries). */
  memberGroups?: GroupSpaceV2Record[];
}

export function DeleteBotDialog({
  bot,
  open,
  onOpenChange,
  onDeleted,
  memberGroups: propMemberGroups,
}: DeleteBotDialogProps) {
  const { t } = useTranslation('bots');
  const transport = useBackendTransport();
  const queryClient = useQueryClient();
  const avatarVersion = useBotAvatarVersion();
  const [deleteHomeDir, setDeleteHomeDir] = useState(false);
  const [errorText, setErrorText] = useState<string | null>(null);
  const deleteMutation = useDeleteBotMutation();

  const groupsQuery = useQuery<GroupSpaceV2Record[]>({
    queryKey: ['group_v2', 'list', 'all'],
    queryFn: async () => {
      const result = await transport.call('group_v2.list', {});
      return Array.isArray(result) ? (result as GroupSpaceV2Record[]) : [];
    },
    enabled: open,
    staleTime: 0,
  });

  const groups = useMemo(
    () => (Array.isArray(groupsQuery.data) ? groupsQuery.data : []),
    [groupsQuery.data]
  );

  const groupDetailQueries = useQueries({
    queries: groups.map((group) => ({
      queryKey: ['group_v2', 'detail', group.id] as const,
      queryFn: async (): Promise<GroupDetailLike | null> => {
        const result = await transport.call('group_v2.get', {
          groupId: group.id,
        });
        if (
          result &&
          typeof result === 'object' &&
          'group' in result &&
          'memberships' in result &&
          Array.isArray((result as GroupDetailLike).memberships)
        ) {
          return result as GroupDetailLike;
        }
        return null;
      },
      enabled: open && groups.length > 0,
      staleTime: 0,
    })),
  });

  const cachedBots = queryClient.getQueryData<BotRecord[]>(['bot_v2', 'bots']);

  const affectedGroups = useMemo(() => {
    const byId = new Map<
      string,
      { group: GroupSpaceV2Record; memberships: GroupMembershipV2Record[] }
    >();
    const hasLiveDetailResults = groupDetailQueries.some(
      (q) => q.data !== undefined
    );

    for (const query of groupDetailQueries) {
      const detail = query.data;
      if (!detail || !Array.isArray(detail.memberships)) continue;
      if (detail.memberships.some((m) => m.botId === bot.id)) {
        byId.set(detail.group.id, {
          group: detail.group,
          memberships: detail.memberships,
        });
      }
    }

    if (
      !hasLiveDetailResults &&
      propMemberGroups &&
      propMemberGroups.length > 0
    ) {
      for (const group of propMemberGroups) {
        if (!byId.has(group.id)) {
          byId.set(group.id, { group, memberships: [] });
        }
      }
    }

    return [...byId.values()];
  }, [bot.id, groupDetailQueries, propMemberGroups]);

  const botsById = useMemo(
    () =>
      new Map(
        (Array.isArray(cachedBots) ? cachedBots : []).map((entry) => [
          entry.id,
          entry,
        ])
      ),
    [cachedBots]
  );

  useEffect(() => {
    if (open) {
      setDeleteHomeDir(false);
      setErrorText(null);
    }
  }, [bot.id, open]);

  const handleConfirm = async () => {
    setErrorText(null);
    try {
      await deleteMutation.mutateAsync({
        botId: bot.id,
        deleteHomeDir,
      });
      onOpenChange(false);
      onDeleted?.(bot.id);
    } catch (error) {
      setErrorText(
        error instanceof Error ? error.message : t('deleteDialog.errorFallback')
      );
    }
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-w-md">
        <DialogHeader>
          <DialogTitle>{t('deleteDialog.title')}</DialogTitle>
          <DialogDescription>
            {t('deleteDialog.description', { name: bot.name })}
          </DialogDescription>
        </DialogHeader>

        <div className="space-y-3">
          {affectedGroups.length > 0 && (
            <div
              className="rounded-md border border-[hsl(var(--warning)/0.35)] bg-[hsl(var(--warning)/0.08)] p-3 text-xs"
              data-testid="delete-bot-group-warning"
              role="alert"
            >
              <div className="flex items-start gap-2 text-[var(--status-warning-text)]">
                <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0" />
                <div className="min-w-0 flex-1 space-y-2">
                  <p className="font-medium leading-snug">
                    {t('deleteDialog.inGroupsWarning')}
                  </p>
                  <div className="space-y-1">
                    <p className="text-2xs font-medium text-muted-foreground">
                      {t('deleteDialog.affectedGroupsLabel', {
                        count: affectedGroups.length,
                      })}
                    </p>
                    <ul
                      className="max-h-36 space-y-1 overflow-y-auto pr-1"
                      data-testid="delete-bot-group-list"
                    >
                      {affectedGroups.map(({ group, memberships }) => {
                        const avatars =
                          memberships.length > 0
                            ? memberships.slice(0, 4).map((member) => {
                                const memberBot = botsById.get(member.botId);
                                return getBotAvatar(
                                  member.botId,
                                  memberBot?.name ?? member.botId,
                                  avatarVersion
                                );
                              })
                            : deriveFallbackGroupAvatars(group.id, group.name);
                        return (
                          <li
                            key={group.id}
                            className="flex items-center gap-2 rounded border border-[var(--border-subtle)] bg-[var(--surface-panel)] px-2 py-1.5 text-foreground"
                            data-testid={`delete-bot-group-item-${group.id}`}
                          >
                            <GroupAvatar
                              avatars={avatars}
                              tagHue={
                                group.tagHue ??
                                getGroupTagHue(group.id, avatarVersion)
                              }
                              size={20}
                            />
                            <span className="truncate font-medium">
                              {group.name}
                            </span>
                          </li>
                        );
                      })}
                    </ul>
                  </div>
                </div>
              </div>
            </div>
          )}

          <label
            htmlFor="bot-delete-home-dir"
            className="flex items-start gap-2.5 rounded-md border border-[var(--border-subtle)] bg-[var(--surface-panel-subtle)] p-2.5 text-xs text-foreground cursor-pointer"
          >
            <Checkbox
              id="bot-delete-home-dir"
              checked={deleteHomeDir}
              onCheckedChange={(checked) => setDeleteHomeDir(checked === true)}
              className="mt-0.5"
            />
            <span className="space-y-0.5">
              <span className="block font-medium">
                {t('deleteDialog.deleteHomeLabel')}
              </span>
              <span className="block text-2xs text-muted-foreground">
                {t('deleteDialog.deleteHomeHint')}
              </span>
            </span>
          </label>

          {errorText && (
            <p
              className="text-xs text-[var(--status-danger-text)]"
              role="alert"
            >
              {errorText}
            </p>
          )}
        </div>

        <DialogFooter>
          <Button
            type="button"
            variant="secondary"
            size="sm"
            onClick={() => onOpenChange(false)}
          >
            {t('common.cancel')}
          </Button>
          <Button
            type="button"
            variant="destructive"
            size="sm"
            disabled={deleteMutation.isPending}
            onClick={() => void handleConfirm()}
          >
            {deleteMutation.isPending
              ? t('deleteDialog.deleting')
              : t('deleteDialog.confirm')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
