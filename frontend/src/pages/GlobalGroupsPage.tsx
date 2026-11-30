import { useCallback } from 'react';
import { useNavigate, useParams } from 'react-router-dom';
import type { BotItemRecord } from 'shared/types';

import { GlobalGroupWorkbench } from '@/features/groups';
import { paths } from '@/lib/paths';

export function GlobalGroupsPage() {
  const { groupId } = useParams<{ groupId?: string }>();
  const navigate = useNavigate();

  const handleSelectGroupId = useCallback(
    (nextGroupId: string) => {
      if (nextGroupId !== groupId) {
        navigate(paths.group(nextGroupId), { replace: true });
      }
    },
    [groupId, navigate]
  );

  const handleSelectItem = useCallback(
    (item: BotItemRecord) => {
      navigate(`${paths.bot(item.botId)}?tab=items`);
    },
    [navigate]
  );

  const handleNavigateToBot = useCallback(
    (botId: string) => {
      navigate(paths.bot(botId));
    },
    [navigate]
  );

  return (
    <div
      className="flex h-full min-h-0 w-full flex-col bg-background"
      data-testid="global-groups-page"
    >
      <GlobalGroupWorkbench
        initialGroupId={groupId ?? null}
        onSelectGroupId={handleSelectGroupId}
        onSelectItem={handleSelectItem}
        onNavigateToBot={handleNavigateToBot}
      />
    </div>
  );
}
