import { useCallback } from 'react';
import { useNavigate, useParams, useSearchParams } from 'react-router-dom';

import type { BotWorkbenchTabId } from '@/features/bots/api';
import { GlobalBotsWorkbench } from '@/features/bots/shell';
import { paths } from '@/lib/paths';

const VALID_TABS = new Set<BotWorkbenchTabId>([
  'chat',
  'items',
  'files',
  'memory',
  'connectors',
  'automations',
]);

export function GlobalBotsPage() {
  const { botId } = useParams<{ botId?: string }>();
  const [searchParams] = useSearchParams();
  const navigate = useNavigate();

  const tabParam = searchParams.get('tab') as BotWorkbenchTabId | null;
  const initialTab: BotWorkbenchTabId =
    tabParam && VALID_TABS.has(tabParam) ? tabParam : 'chat';

  const handleSelectBotId = useCallback(
    (nextBotId: string) => {
      if (nextBotId !== botId) {
        navigate(paths.bot(nextBotId));
      }
    },
    [botId, navigate]
  );

  const handleOpenWorkspaceConversation = useCallback(
    (projectId: string, workspaceId: string, conversationId: string) => {
      navigate(paths.projectSession(projectId, workspaceId, conversationId));
    },
    [navigate]
  );

  return (
    <div
      className="flex h-full min-h-0 w-full flex-col bg-background"
      data-testid="global-bots-page"
    >
      <GlobalBotsWorkbench
        initialBotId={botId ?? null}
        initialTab={initialTab}
        onSelectBotId={handleSelectBotId}
        onOpenWorkspaceConversation={handleOpenWorkspaceConversation}
      />
    </div>
  );
}
