import { useCallback, useEffect, useRef } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import type { DockviewApi } from 'dockview-react';
import { GROUP_IDS, PANEL_IDS, useLayoutStore } from '@/stores/useLayoutStore';
import { terminalShelfGroupId } from '@/lib/terminalShelf';
import {
  BOTTOM_PANEL_IDS,
  isEditorGroup,
  isLeftGroup,
  isPlaceholderPanelId,
  isSessionGroup,
  LEFT_PANEL_IDS,
  listSessionGroups,
  sessionPanelId,
} from '@/utils/dockviewGroupPolicy';
import { isWorkflowRunSession } from '@/lib/workflowRunSession';
import { getLayoutArrangement } from '@/lib/layoutArrangement';
import {
  preserveLeftDockGroupWidths,
  setColumnVisible,
} from '@/utils/dockviewEditorGroup';
import { leastPopulatedEditorGroup } from '@/utils/dockviewEditorSplit';
import { syncWorkspaceOpenSessionIdsFromDockview } from '@/lib/workspaceSessionTabSlots';
import { getCanvasWorkspaceController } from '@/components/kanban/canvas/canvasWorkspaceBridge';
import { activatePanelWithoutDetaching } from '@/utils/dockviewSessionPanel';
import type { DockviewCore, OpenSessionTabOptions } from './types';

function havePanelParamsChanged(
  current: Record<string, unknown> | undefined,
  next: Record<string, unknown>
): boolean {
  if (!current) return true;
  for (const key of Object.keys(next)) {
    if (!Object.is(current[key], next[key])) {
      return true;
    }
  }
  return false;
}

interface SessionAndGeneralPanelDeps {
  openNewTerminal: () => void;
  toggleFileTree: () => void;
  toggleGitPanel: () => void;
  toggleSearchPanel: () => void;
  toggleSessionList: () => void;
  toggleBotsPanel: () => void;
}

function removeUnboundSessionPlaceholder(dockviewApi: DockviewApi): void {
  const placeholder = dockviewApi.getPanel(PANEL_IDS.AI_CHAT);
  if (!placeholder) return;
  try {
    dockviewApi.removePanel(placeholder);
  } catch {
    // Ignore placeholder cleanup failures during layout transitions.
  }
}

export function useSessionAndGeneralPanelActions(
  core: DockviewCore,
  deps: SessionAndGeneralPanelDeps
) {
  const queryClient = useQueryClient();
  const {
    apiRef,
    dockviewEpoch,
    sidebarApiRef,
    workspaceSidebarControllerRef,
    preferredEditorGroupIdRef,
    shellNavRevision,
    getLeftGroup,
    getEditorGroups,
    getVisibleTabBarGroups,
    getActiveEditorGroup,
    normalizeEditorGroupIds,
    addPanelToActiveEditorGroup,
  } = core;
  const {
    openNewTerminal,
    toggleFileTree,
    toggleGitPanel,
    toggleSearchPanel,
    toggleSessionList,
    toggleBotsPanel,
  } = deps;

  const openOrFocusPanel = useCallback(
    (panelId: string, title: string, params?: Record<string, unknown>) => {
      const canvasController = getCanvasWorkspaceController();
      const dockviewApi = apiRef.current;
      if (!dockviewApi && !canvasController) return;

      if (panelId === PANEL_IDS.TERMINAL) {
        openNewTerminal();
        return;
      }

      if (!preferredEditorGroupIdRef.current) {
        if (panelId === PANEL_IDS.FILE_TREE) {
          toggleFileTree();
          return;
        }

        if (panelId === PANEL_IDS.GIT) {
          toggleGitPanel();
          return;
        }

        if (panelId === PANEL_IDS.SEARCH) {
          toggleSearchPanel();
          return;
        }

        if (panelId === PANEL_IDS.SESSION_LIST) {
          toggleSessionList();
          return;
        }

        if (panelId === PANEL_IDS.BOTS) {
          toggleBotsPanel();
          return;
        }
      }

      const component =
        typeof params?.__component === 'string' &&
        params.__component.trim().length > 0
          ? params.__component.trim()
          : panelId;

      if (canvasController) {
        canvasController.openOrFocusPanel({
          id: panelId,
          component,
          title,
          params,
        });
        return;
      }
      if (!dockviewApi) return;

      const existingPanel = dockviewApi.getPanel(panelId);
      if (existingPanel) {
        if (params) {
          const existingParams = existingPanel.params as
            | Record<string, unknown>
            | undefined;
          if (havePanelParamsChanged(existingParams, params)) {
            existingPanel.api.updateParameters({
              ...existingParams,
              ...params,
            });
          }
        }
        if (existingPanel.title !== title) {
          existingPanel.api.setTitle(title);
        }
        if (!existingPanel.group.api.isVisible) {
          if (
            isLeftGroup(existingPanel.group) ||
            isSessionGroup(existingPanel.group)
          ) {
            setColumnVisible(
              dockviewApi,
              getLayoutArrangement(),
              existingPanel.group,
              true
            );
          } else {
            existingPanel.group.api.setVisible(true);
          }
        }
        activatePanelWithoutDetaching(existingPanel, dockviewApi);
        return;
      }

      const panel = addPanelToActiveEditorGroup({
        id: panelId,
        component,
        title,
        ...(params ? { params } : {}),
      });

      panel?.api.setActive();
    },
    [
      addPanelToActiveEditorGroup,
      apiRef,
      openNewTerminal,
      preferredEditorGroupIdRef,
      toggleBotsPanel,
      toggleFileTree,
      toggleGitPanel,
      toggleSearchPanel,
      toggleSessionList,
    ]
  );

  const pendingSessionTabRef = useRef<{
    options: OpenSessionTabOptions;
    projectKey: string;
  } | null>(null);

  const openSessionTab = useCallback(
    (options: OpenSessionTabOptions) => {
      if (!options.sessionId || !options.workspaceId) return;
      const cachedSession = queryClient.getQueryData<{
        executor?: string | null;
      }>(['session', options.sessionId]);
      if (isWorkflowRunSession(cachedSession)) {
        return;
      }
      const canvasController = getCanvasWorkspaceController();
      if (canvasController) {
        pendingSessionTabRef.current = null;
        canvasController.openOrFocusSession({
          sessionId: options.sessionId,
          expanded: true,
        });
        return;
      }
      const dockviewApi = apiRef.current;
      if (!dockviewApi) {
        pendingSessionTabRef.current = {
          options,
          projectKey: useLayoutStore.getState().currentProjectKey,
        };
        return;
      }
      pendingSessionTabRef.current = null;

      const activate = options.activate ?? true;
      const panelId = sessionPanelId(options.sessionId);
      const title = options.title?.trim() || 'AI Chat';
      const existingPanel = dockviewApi.getPanel(panelId);
      const existingParams = existingPanel?.params as
        | {
            sessionId?: string;
            workspaceId?: string;
            title?: string | null;
            agentId?: string | null;
          }
        | undefined;
      const params = {
        sessionId: options.sessionId,
        workspaceId: options.workspaceId,
        title: options.title ?? existingParams?.title ?? null,
        agentId: options.agentId ?? existingParams?.agentId ?? null,
      };

      if (existingPanel) {
        if (
          isSessionGroup(existingPanel.group) &&
          !useLayoutStore.getState().isRightPanelVisible
        ) {
          useLayoutStore.getState().setRightPanelVisible(true);
        }
        if (
          havePanelParamsChanged(
            existingParams as Record<string, unknown> | undefined,
            params
          )
        ) {
          existingPanel.api.updateParameters(params);
        }
        if (options.title?.trim() && existingPanel.title !== title) {
          existingPanel.api.setTitle(title);
        }
        if (!existingPanel.group.api.isVisible) {
          if (
            isLeftGroup(existingPanel.group) ||
            isSessionGroup(existingPanel.group)
          ) {
            setColumnVisible(
              dockviewApi,
              getLayoutArrangement(),
              existingPanel.group,
              true
            );
          } else {
            existingPanel.group.api.setVisible(true);
          }
        }
        if (activate) {
          activatePanelWithoutDetaching(existingPanel, dockviewApi);
        }
        removeUnboundSessionPlaceholder(dockviewApi);
        syncWorkspaceOpenSessionIdsFromDockview(dockviewApi);
        return;
      }

      const explicitGroupId =
        options.targetGroupId ?? preferredEditorGroupIdRef.current;
      const explicitGroup = explicitGroupId
        ? dockviewApi.getGroup(explicitGroupId)
        : undefined;

      let targetGroup =
        explicitGroup &&
        (isSessionGroup(explicitGroup) ||
          isEditorGroup(explicitGroup) ||
          isLeftGroup(explicitGroup))
          ? explicitGroup
          : undefined;

      if (!targetGroup) {
        const visibleTabBars = getVisibleTabBarGroups(dockviewApi);
        if (visibleTabBars.length > 0) {
          const orderedVisibleTabBars = [
            ...visibleTabBars.filter((group) => isSessionGroup(group)),
            ...visibleTabBars.filter((group) => !isSessionGroup(group)),
          ];
          const activeTabBarId =
            dockviewApi.activeGroup &&
            dockviewApi.activeGroup.api.isVisible &&
            (isEditorGroup(dockviewApi.activeGroup) ||
              isSessionGroup(dockviewApi.activeGroup))
              ? dockviewApi.activeGroup.id
              : undefined;
          targetGroup = leastPopulatedEditorGroup(
            orderedVisibleTabBars,
            activeTabBarId
          );
        } else {
          const sessionGroups = listSessionGroups(dockviewApi.groups);
          const nonEmptyHiddenSessionGroups = sessionGroups.filter(
            (group) => !group.api.isVisible && group.panels.length > 0
          );
          targetGroup = leastPopulatedEditorGroup(
            nonEmptyHiddenSessionGroups.length > 0
              ? nonEmptyHiddenSessionGroups
              : sessionGroups
          );
        }
      }

      let createdBootstrapWelcomeGroup = false;
      if (!targetGroup) {
        const hadEditorGroups = getEditorGroups(dockviewApi).length > 0;
        const hadWelcomePanel = Boolean(
          dockviewApi.getPanel(PANEL_IDS.WELCOME)
        );
        targetGroup = getActiveEditorGroup() ?? getEditorGroups(dockviewApi)[0];
        createdBootstrapWelcomeGroup =
          !hadEditorGroups && !hadWelcomePanel && Boolean(targetGroup);
      }

      if (!targetGroup) {
        const fallbackReference =
          getEditorGroups(dockviewApi)[0]?.panels[0] ??
          getLeftGroup(dockviewApi)?.panels[0] ??
          dockviewApi.panels[0];
        targetGroup = preserveLeftDockGroupWidths(dockviewApi, () =>
          fallbackReference
            ? dockviewApi.addGroup({
                id: GROUP_IDS.RIGHT,
                referencePanel: fallbackReference,
                direction: 'right',
              })
            : dockviewApi.addGroup({
                id: GROUP_IDS.RIGHT,
                direction: 'right',
              })
        );
        (
          targetGroup as unknown as { element?: HTMLElement }
        ).element?.setAttribute('data-session-dock', 'true');
      }

      const wasVisible = targetGroup.api.isVisible;
      const shouldReplaceAnchorWelcome =
        targetGroup.panels.length > 0 &&
        targetGroup.panels.every((panel) => panel.id === PANEL_IDS.WELCOME) &&
        (!wasVisible || createdBootstrapWelcomeGroup);

      if (isSessionGroup(targetGroup)) {
        useLayoutStore.getState().setRightPanelVisible(true);
      }
      setColumnVisible(dockviewApi, getLayoutArrangement(), targetGroup, true);

      const unboundPlaceholders = targetGroup.panels.filter(
        (panel) =>
          panel.id === PANEL_IDS.AI_CHAT ||
          isPlaceholderPanelId(panel.id) ||
          (shouldReplaceAnchorWelcome && panel.id === PANEL_IDS.WELCOME)
      );

      const panel = dockviewApi.addPanel({
        id: panelId,
        component: PANEL_IDS.AI_CHAT,
        title,
        params,
        inactive: !activate,
        position: {
          referenceGroup: targetGroup.id,
          direction: 'within',
        },
      });

      for (const placeholder of unboundPlaceholders) {
        const current = dockviewApi.getPanel(placeholder.id);
        if (current) {
          try {
            dockviewApi.removePanel(current);
          } catch {
            // Ignore placeholder cleanup failures during layout transitions.
          }
        }
      }
      removeUnboundSessionPlaceholder(dockviewApi);

      if (activate) {
        panel.api.setActive();
      }
      normalizeEditorGroupIds(dockviewApi);
    },
    [
      apiRef,
      getActiveEditorGroup,
      getEditorGroups,
      getLeftGroup,
      getVisibleTabBarGroups,
      normalizeEditorGroupIds,
      preferredEditorGroupIdRef,
      queryClient,
    ]
  );

  useEffect(() => {
    const pending = pendingSessionTabRef.current;
    if (!pending) return;
    if (!apiRef.current && !getCanvasWorkspaceController()) return;
    pendingSessionTabRef.current = null;
    if (useLayoutStore.getState().currentProjectKey !== pending.projectKey) {
      return;
    }
    openSessionTab(pending.options);
  }, [apiRef, dockviewEpoch, openSessionTab]);

  const isPanelOpen = useCallback(
    (panelId: string) => {
      void shellNavRevision;
      if (LEFT_PANEL_IDS.has(panelId)) {
        const sidebarApi = sidebarApiRef.current;
        const stageApi = apiRef.current;
        if (sidebarApi && stageApi && stageApi !== sidebarApi) {
          const stagePanel = stageApi.getPanel(panelId);
          if (stagePanel) {
            return (
              stagePanel.group.api.isVisible &&
              stagePanel.group.activePanel === stagePanel
            );
          }
        }
        const controller = workspaceSidebarControllerRef.current;
        if (controller && !controller.isVisible()) {
          return false;
        }
        const dockviewApi = sidebarApi ?? stageApi;
        if (!dockviewApi) return false;
        const panel = dockviewApi.getPanel(panelId);
        if (!panel) return false;
        return panel.group.api.isVisible && panel.group.activePanel === panel;
      }

      const dockviewApi = apiRef.current;
      if (!dockviewApi) return false;

      if (panelId === PANEL_IDS.TERMINAL) {
        const shelfId = terminalShelfGroupId();
        const shelf = shelfId ? dockviewApi.getGroup(shelfId) : undefined;
        return Boolean(shelf && isEditorGroup(shelf) && shelf.api.isVisible);
      }

      const panel = dockviewApi.getPanel(panelId);
      if (!panel) return false;

      if (BOTTOM_PANEL_IDS.has(panelId)) {
        return panel.group.api.isVisible;
      }

      return true;
    },
    [apiRef, shellNavRevision, sidebarApiRef, workspaceSidebarControllerRef]
  );

  const focusKanban = useCallback(() => {
    const dockviewApi = apiRef.current;
    const kanbanPanel = dockviewApi?.getPanel(PANEL_IDS.KANBAN);
    kanbanPanel?.api.setActive();
  }, [apiRef]);

  const openLogs = useCallback(() => {
    openOrFocusPanel(PANEL_IDS.LOGS, 'Logs');
  }, [openOrFocusPanel]);

  const openNotes = useCallback(() => {
    openOrFocusPanel(PANEL_IDS.NOTES, 'Notes');
  }, [openOrFocusPanel]);

  return {
    openOrFocusPanel,
    openSessionTab,
    isPanelOpen,
    focusKanban,
    openLogs,
    openNotes,
  };
}
