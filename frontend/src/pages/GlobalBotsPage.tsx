import { useCallback } from 'react';
import { useNavigate, useParams } from 'react-router-dom';

import { GlobalBotsWorkbench } from '@/features/bots/shell';
import { paths } from '@/lib/paths';

export function GlobalBotsPage() {
  const { botId } = useParams<{ botId?: string }>();
  const navigate = useNavigate();

  const handleSelectBotId = useCallback(
    (nextBotId: string) => {
      if (nextBotId !== botId) {
        navigate(paths.bot(nextBotId));
      }
    },
    [botId, navigate]
  );

  return (
    <div
      className="flex h-full min-h-0 w-full flex-col bg-background"
      data-testid="global-bots-page"
    >
      <GlobalBotsWorkbench
        initialBotId={botId ?? null}
        onSelectBotId={handleSelectBotId}
      />
    </div>
  );
}
