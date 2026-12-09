import { useCallback, useEffect, useState } from 'react';
import type { IDockviewPanelProps } from 'dockview-react';
import type { BotItemRecord } from 'shared/types';
import { useOptionalPanelActionsContext } from '@/contexts/PanelActionsContext';
import { useBotsQuery } from '@/features/bots/api';
import { GlobalBotsWorkbench } from '@/features/bots/shell';
import { GlobalGroupWorkbench, useGlobalGroups } from '@/features/groups';
import { PANEL_IDS } from '@/stores/useLayoutStore';
import {
  botCollaborationPanelId,
  groupCollaborationPanelId,
  parseCollaborationPanelId,
} from './collaborationPanelId';

export {
  botCollaborationPanelId,
  groupCollaborationPanelId,
  parseCollaborationPanelId,
};

export interface WorkspaceCollaborationStageParams {
  __component?: string;
  targetType?: 'bot' | 'group';
  botId?: string | null;
  spaceId?: string | null;
  initialSection?: 'tasks' | 'files' | 'details' | 'customize' | null;
  initialSelectedItemId?: string | null;
  initialTaskCreateKind?: 'event' | 'schedule' | null;
  createTaskNonce?: number;
  sectionNonce?: number;
}

function mergeStageParams(
  prev: WorkspaceCollaborationStageParams,
  incoming: WorkspaceCollaborationStageParams | null | undefined
): WorkspaceCollaborationStageParams {
  if (!incoming) return prev;
  const merged: Record<string, unknown> = { ...prev, ...incoming };
  for (const [key, value] of Object.entries(incoming)) {
    if (value === undefined) {
      delete merged[key];
    }
  }
  return merged as WorkspaceCollaborationStageParams;
}

export default function WorkspaceCollaborationStagePanel(
  props?: Partial<IDockviewPanelProps<WorkspaceCollaborationStageParams>>
) {
  const panelActions = useOptionalPanelActionsContext();
  const [panelParams, setPanelParams] =
    useState<WorkspaceCollaborationStageParams>(() => props?.params ?? {});
  const { data: bots = [] } = useBotsQuery();
  const { data: groups = [] } = useGlobalGroups();

  useEffect(() => {
    if (props?.params) {
      setPanelParams(props.params);
    }
  }, [props?.params]);

  useEffect(() => {
    const api = props?.api;
    if (!api?.onDidParametersChange) return;
    const disposable = api.onDidParametersChange((nextParams) => {
      setPanelParams((prev) =>
        mergeStageParams(
          prev,
          nextParams as WorkspaceCollaborationStageParams | null | undefined
        )
      );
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
        __component: PANEL_IDS.COLLABORATION_SPACE,
        targetType: 'bot',
        botId,
        spaceId: null,
        initialSection: null,
        initialSelectedItemId: null,
        initialTaskCreateKind: null,
        sectionNonce: Date.now(),
      };
      if (panelActions) {
        const targetBot = bots.find((b) => b.id === botId);
        panelActions.openOrFocusPanel(
          botCollaborationPanelId(botId),
          targetBot?.name ?? botId,
          nextParams as Record<string, unknown>
        );
        return;
      }
      setPanelParams(nextParams);
      props?.api?.updateParameters(nextParams);
    },
    [bots, panelActions, props?.api]
  );

  const handleSelectItem = useCallback(
    (item: BotItemRecord) => {
      const nextParams: WorkspaceCollaborationStageParams = {
        __component: PANEL_IDS.COLLABORATION_SPACE,
        targetType: 'bot',
        botId: item.botId,
        spaceId: null,
        initialSection: 'tasks',
        initialSelectedItemId: item.id,
        initialTaskCreateKind: null,
        sectionNonce: Date.now(),
      };
      if (panelActions) {
        const targetBot = bots.find((b) => b.id === item.botId);
        panelActions.openOrFocusPanel(
          botCollaborationPanelId(item.botId),
          targetBot?.name ?? item.botId,
          nextParams as Record<string, unknown>
        );
        return;
      }
      setPanelParams(nextParams);
      props?.api?.updateParameters(nextParams);
    },
    [bots, panelActions, props?.api]
  );

  const handleSelectBotId = useCallback(
    (nextBotId: string) => {
      if (!nextBotId) {
        props?.api?.close();
        return;
      }
      const nextParams: WorkspaceCollaborationStageParams = {
        ...panelParams,
        __component: PANEL_IDS.COLLABORATION_SPACE,
        targetType: 'bot',
        botId: nextBotId,
        spaceId: null,
      };
      setPanelParams(nextParams);
      props?.api?.updateParameters(nextParams);
    },
    [panelParams, props?.api]
  );

  const handleSelectGroupId = useCallback(
    (nextGroupId: string) => {
      if (!nextGroupId) {
        props?.api?.close();
        return;
      }
      const nextParams: WorkspaceCollaborationStageParams = {
        ...panelParams,
        targetType: 'group',
        spaceId: nextGroupId,
        botId: null,
      };
      setPanelParams(nextParams);
      props?.api?.updateParameters(nextParams);
    },
    [panelParams, props?.api]
  );

  const parsedPanelId = parseCollaborationPanelId(props?.api?.id);
  const explicitBotId =
    typeof panelParams.botId === 'string' && panelParams.botId.length > 0
      ? panelParams.botId
      : null;
  const explicitGroupId =
    typeof panelParams.spaceId === 'string' && panelParams.spaceId.length > 0
      ? panelParams.spaceId
      : null;

  const isBotMode =
    panelParams.targetType === 'bot' ||
    (panelParams.targetType !== 'group' &&
      (explicitBotId !== null || parsedPanelId?.targetType === 'bot'));

  const botId =
    explicitBotId ??
    (isBotMode && parsedPanelId?.targetType === 'bot'
      ? parsedPanelId.botId
      : null);
  const groupId =
    explicitGroupId ??
    (!isBotMode && parsedPanelId?.targetType === 'group'
      ? parsedPanelId.groupId
      : null);

  const resolvedTitle = isBotMode
    ? bots.find((b) => b.id === botId)?.name
    : groups.find((g) => g.id === groupId)?.name;

  useEffect(() => {
    if (resolvedTitle && props?.api?.setTitle) {
      props.api.setTitle(resolvedTitle);
    }
  }, [props?.api, resolvedTitle]);

  return (
    <div
      className="flex h-full min-h-0 w-full flex-col overflow-hidden bg-[var(--surface-content)]"
      data-testid="workspace-collaboration-stage-panel"
      data-stage-mode={isBotMode ? 'bot' : 'group'}
    >
      {isBotMode ? (
        <GlobalBotsWorkbench
          key={botId ?? 'default-bot'}
          initialBotId={botId}
          initialSection={panelParams.initialSection ?? null}
          initialSelectedItemId={panelParams.initialSelectedItemId ?? null}
          initialTaskCreateKind={panelParams.initialTaskCreateKind ?? null}
          createTaskNonce={panelParams.createTaskNonce}
          sectionNonce={panelParams.sectionNonce}
          hideSidebar
          onSelectBotId={handleSelectBotId}
          onOpenWorkspaceConversation={
            panelActions ? handleOpenWorkspaceConversation : undefined
          }
        />
      ) : (
        <GlobalGroupWorkbench
          key={groupId ?? 'default-group'}
          initialGroupId={groupId}
          initialSection={panelParams.initialSection ?? null}
          sectionNonce={panelParams.sectionNonce}
          hideSidebar
          onSelectGroupId={handleSelectGroupId}
          onSelectItem={handleSelectItem}
          onNavigateToBot={handleNavigateToBot}
          onOpenWorkspaceConversation={
            panelActions ? handleOpenWorkspaceConversation : undefined
          }
        />
      )}
    </div>
  );
}
