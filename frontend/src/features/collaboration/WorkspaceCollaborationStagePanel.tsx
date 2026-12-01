import { useCallback, useEffect, useState } from 'react';
import type { IDockviewPanelProps } from 'dockview-react';
import { useOptionalPanelActionsContext } from '@/contexts/PanelActionsContext';
import { GlobalBotsWorkbench } from '@/features/bots/shell';
import { GlobalGroupWorkbench } from '@/features/groups';

export interface WorkspaceCollaborationStageParams {
  targetType?: 'bot' | 'direct' | 'group';
  botId?: string | null;
  spaceId?: string | null;
  spaceName?: string;
  threadId?: string;
  conversationId?: string;
  memberId?: string;
  memberNickname?: string;
  workspaceId?: string;
  initialSection?: 'tasks' | 'files' | 'details' | 'customize' | null;
  initialTaskCreateKind?: 'event' | 'schedule' | null;
  createTaskNonce?: number;
  sectionNonce?: number;
}

export default function WorkspaceCollaborationStagePanel(
  props?: Partial<IDockviewPanelProps<WorkspaceCollaborationStageParams>>
) {
  const panelActions = useOptionalPanelActionsContext();
  const [panelParams, setPanelParams] =
    useState<WorkspaceCollaborationStageParams>(() => props?.params ?? {});

  useEffect(() => {
    if (props?.params) {
      setPanelParams(props.params);
    }
  }, [props?.params]);

  useEffect(() => {
    const api = props?.api;
    if (!api?.onDidParametersChange) return;
    const disposable = api.onDidParametersChange((nextParams) => {
      setPanelParams((nextParams as WorkspaceCollaborationStageParams) ?? {});
    });
    return () => disposable.dispose();
  }, [props?.api]);

  const handleOpenWorkspaceConversation = useCallback(
    (_projectId: string, workspaceId: string, conversationId: string) => {
      panelActions?.openSessionTab({
        sessionId: conversationId,
        workspaceId,
      });
    },
    [panelActions]
  );

  const handleNavigateToBot = useCallback(
    (botId: string) => {
      const nextParams: WorkspaceCollaborationStageParams = {
        targetType: 'bot',
        botId,
        spaceId: null,
        initialSection: null,
        initialTaskCreateKind: null,
        sectionNonce: Date.now(),
      };
      setPanelParams(nextParams);
      props?.api?.updateParameters(nextParams);
    },
    [props?.api]
  );

  const botId =
    typeof panelParams.botId === 'string' && panelParams.botId.length > 0
      ? panelParams.botId
      : null;
  const groupId =
    typeof panelParams.spaceId === 'string' && panelParams.spaceId.length > 0
      ? panelParams.spaceId
      : null;

  const isBotMode =
    panelParams.targetType === 'bot' ||
    (botId !== null && panelParams.targetType !== 'group');

  return (
    <div
      className="flex h-full min-h-0 w-full flex-col overflow-hidden bg-[var(--surface-content)]"
      data-testid="workspace-collaboration-stage-panel"
      data-stage-mode={isBotMode ? 'bot' : 'group'}
    >
      {isBotMode ? (
        <GlobalBotsWorkbench
          initialBotId={botId}
          initialSection={panelParams.initialSection ?? null}
          initialTaskCreateKind={panelParams.initialTaskCreateKind ?? null}
          createTaskNonce={panelParams.createTaskNonce}
          sectionNonce={panelParams.sectionNonce}
          hideSidebar
          onOpenWorkspaceConversation={
            panelActions ? handleOpenWorkspaceConversation : undefined
          }
        />
      ) : (
        <GlobalGroupWorkbench
          initialGroupId={groupId}
          hideSidebar
          onNavigateToBot={handleNavigateToBot}
        />
      )}
    </div>
  );
}
