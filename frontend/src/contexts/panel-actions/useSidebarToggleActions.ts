import { useCallback } from 'react';
import { PANEL_IDS, useLayoutStore } from '@/stores/useLayoutStore';
import {
  isRightShellNavGroup,
  LEFT_PANEL_IDS,
  listLeftDockGroups,
  listLeftShellNavGroups,
  listRightShellNavGroups,
  listSessionGroups,
} from '@/utils/dockviewGroupPolicy';
import { getLayoutArrangement } from '@/lib/layoutArrangement';
import { MIN_LEFT_PANEL_WIDTH } from '@/utils/dockviewWorkspaceConstraints';
import {
  ACTIVITY_RAIL_PANEL_TITLES,
  getDefaultActivityRailPanelId,
  type ActivityRailItemId,
} from '@/lib/activityRailOrder';
import { captureSidebarGridSnapshot } from '@/components/layout/WorkspaceSidebar';
import { settleDockviewGroupWidths } from '@/utils/dockviewStartupSizing';
import {
  intendedDockColumnWidth,
  setColumnsVisible,
  setColumnVisible,
  setLeftDockVisible,
  setRightShellNavVisible,
} from '@/utils/dockviewEditorGroup';
import type { DockviewCore, LeftDockPlacementShared } from './types';

export function useSidebarToggleActions(
  core: DockviewCore,
  placement: LeftDockPlacementShared
) {
  const {
    apiRef,
    sidebarApiRef,
    sidebarDockLifecycleRef,
    leftDockLifecycleRef,
    workspaceSidebarControllerRef,
    shellNavRevision,
    bumpShellNavRevision,
  } = core;
  const {
    ensureLeftDockGroup,
    finishLeftDockChange,
    shrinkSidebarAfterColumnRemoval,
  } = placement;

  const setFileTreeVisible = useLayoutStore(
    (state) => state.setFileTreeVisible
  );

  const showOnlyLeftDockPanel = useCallback(
    (panelId: ActivityRailItemId) => {
      const sidebarApi = sidebarApiRef.current;
      const stageApi = apiRef.current;
      if (sidebarApi && stageApi && stageApi !== sidebarApi) {
        const stagePanel = stageApi.getPanel(panelId);
        if (stagePanel) {
          const stageGroup = stagePanel.group;
          stageApi.removePanel(stagePanel);
          if (
            stageGroup &&
            stageGroup.panels.length === 0 &&
            stageApi.groups.includes(stageGroup)
          ) {
            try {
              stageApi.removeGroup(stageGroup);
            } catch {
              // Ignore group removal failures.
            }
          }
          finishLeftDockChange(undefined, stageApi);
        }
      }

      workspaceSidebarControllerRef.current?.setVisible(true);
      const dockviewApi = sidebarApi ?? stageApi;
      if (!dockviewApi) return;

      const title = ACTIVITY_RAIL_PANEL_TITLES[panelId];
      let existing = dockviewApi.getPanel(panelId);
      const sideWidths = [
        ...listLeftDockGroups(dockviewApi.groups),
        ...listSessionGroups(dockviewApi.groups),
      ]
        .filter((group) => group.api.isVisible)
        .map((group) => ({ group, width: group.api.width }));
      const leftGroup =
        (existing?.group.api.isVisible && !isRightShellNavGroup(existing.group)
          ? existing.group
          : (
              sidebarDockLifecycleRef.current ?? leftDockLifecycleRef.current
            )?.oldestVisiblePanel()?.group) ?? ensureLeftDockGroup();
      if (!leftGroup) return;
      const isNewSlot = !sideWidths.some(({ group }) => group === leftGroup);

      if (existing && existing.group !== leftGroup) {
        dockviewApi.removePanel(existing);
        existing = undefined;
      }

      if (!existing) {
        dockviewApi.addPanel({
          id: panelId,
          component: panelId,
          title,
          position: { referenceGroup: leftGroup.id, direction: 'within' },
        });
      }

      // Replace the slot's content before removing its old tab so Dockview
      // keeps the group, its split position, and its current pixel width.
      for (const other of [...leftGroup.panels]) {
        if (other.id !== panelId && LEFT_PANEL_IDS.has(other.id)) {
          dockviewApi.removePanel(other);
        }
      }

      const panel = dockviewApi.getPanel(panelId);
      if (panel) {
        setColumnVisible(
          dockviewApi,
          getLayoutArrangement(),
          panel.group,
          true
        );
        panel.api.setActive();
      }
      finishLeftDockChange(undefined, dockviewApi);
      if (dockviewApi !== sidebarApi) {
        settleDockviewGroupWidths(
          [
            ...sideWidths,
            ...(isNewSlot
              ? [{ group: leftGroup, width: MIN_LEFT_PANEL_WIDTH }]
              : []),
          ].filter(({ group }) =>
            dockviewApi.groups.some((current) => current === group)
          )
        );
      }
    },
    [
      apiRef,
      ensureLeftDockGroup,
      finishLeftDockChange,
      leftDockLifecycleRef,
      sidebarApiRef,
      sidebarDockLifecycleRef,
      workspaceSidebarControllerRef,
    ]
  );

  const toggleLeftDockPanel = useCallback(
    (panelId: ActivityRailItemId) => {
      const sidebarApi = sidebarApiRef.current;
      const stageApi = apiRef.current;
      if (sidebarApi && stageApi && stageApi !== sidebarApi) {
        const stagePanel = stageApi.getPanel(panelId);
        if (stagePanel) {
          const nextVisible = !stagePanel.group.api.isVisible;
          const stageGroups = listLeftDockGroups(stageApi.groups).filter(
            (group) => group.panels.length > 0
          );
          setColumnsVisible(
            stageApi,
            getLayoutArrangement(),
            stageGroups.map((group) => ({ group, visible: nextVisible }))
          );
          if (nextVisible) {
            const targets = stageGroups
              .filter((group) => group.api.width < MIN_LEFT_PANEL_WIDTH)
              .map((group) => ({
                group,
                width: Math.max(
                  MIN_LEFT_PANEL_WIDTH,
                  intendedDockColumnWidth(stageApi.width, group.api.width)
                ),
              }));
            if (targets.length > 0) {
              settleDockviewGroupWidths(targets);
            }
          }
          finishLeftDockChange(undefined, stageApi);
          return;
        }
      }

      const dockviewApi = sidebarApi ?? stageApi;
      if (!dockviewApi) return;

      const controller = workspaceSidebarControllerRef.current;
      if (controller && !controller.isVisible()) {
        showOnlyLeftDockPanel(panelId);
        return;
      }

      const existing = dockviewApi.getPanel(panelId);
      if (existing && isRightShellNavGroup(existing.group)) {
        const nextVisible = !existing.group.api.isVisible;
        setRightShellNavVisible(
          dockviewApi,
          getLayoutArrangement(),
          nextVisible
        );
        finishLeftDockChange(undefined, dockviewApi);
        return;
      }

      if (
        existing?.group.api.isVisible &&
        existing.group.activePanel === existing
      ) {
        if (controller && dockviewApi.panels.length <= 1) {
          controller.setVisible(false);
          finishLeftDockChange(undefined, dockviewApi);
          return;
        }
        const beforeSnapshot =
          dockviewApi === sidebarApi
            ? captureSidebarGridSnapshot(dockviewApi)
            : null;
        const removedGroup = existing.group;
        dockviewApi.removePanel(existing);
        if (
          dockviewApi === sidebarApi &&
          removedGroup &&
          removedGroup.panels.length === 0 &&
          dockviewApi.groups.includes(removedGroup) &&
          dockviewApi.groups.length > 1
        ) {
          try {
            dockviewApi.removeGroup(removedGroup);
          } catch {
            // Ignore group removal failures.
          }
        }
        if (dockviewApi === sidebarApi) {
          shrinkSidebarAfterColumnRemoval(
            dockviewApi,
            controller,
            beforeSnapshot
          );
        }
        finishLeftDockChange(undefined, dockviewApi);
        return;
      }

      showOnlyLeftDockPanel(panelId);
    },
    [
      apiRef,
      finishLeftDockChange,
      showOnlyLeftDockPanel,
      shrinkSidebarAfterColumnRemoval,
      sidebarApiRef,
      workspaceSidebarControllerRef,
    ]
  );

  const isLeftSidebarVisible = useCallback(() => {
    void shellNavRevision;
    const controller = workspaceSidebarControllerRef.current;
    if (controller) return controller.isVisible();
    const dockviewApi = sidebarApiRef.current ?? apiRef.current;
    if (!dockviewApi) return false;
    const leftGroups = listLeftShellNavGroups(dockviewApi.groups).filter(
      (group) => group.panels.length > 0
    );
    return leftGroups.some((group) => group.api.isVisible);
  }, [apiRef, shellNavRevision, sidebarApiRef, workspaceSidebarControllerRef]);

  const toggleLeftSidebar = useCallback(() => {
    const controller = workspaceSidebarControllerRef.current;
    if (controller) {
      const visible = !controller.isVisible();
      controller.setVisible(visible);
      setFileTreeVisible(visible);
      if (
        visible &&
        sidebarApiRef.current &&
        sidebarApiRef.current.panels.length === 0
      ) {
        showOnlyLeftDockPanel(getDefaultActivityRailPanelId());
        return;
      }
      bumpShellNavRevision();
      return;
    }
    const dockviewApi = sidebarApiRef.current ?? apiRef.current;
    if (!dockviewApi) return;
    const leftGroups = listLeftShellNavGroups(dockviewApi.groups).filter(
      (group) => group.panels.length > 0
    );
    if (leftGroups.length === 0) {
      showOnlyLeftDockPanel(PANEL_IDS.FILE_TREE);
      return;
    }
    const currentlyVisible = leftGroups.some((group) => group.api.isVisible);
    setLeftDockVisible(dockviewApi, getLayoutArrangement(), !currentlyVisible);
    setFileTreeVisible(!currentlyVisible);
    finishLeftDockChange(undefined, dockviewApi);
  }, [
    apiRef,
    bumpShellNavRevision,
    finishLeftDockChange,
    setFileTreeVisible,
    showOnlyLeftDockPanel,
    sidebarApiRef,
    workspaceSidebarControllerRef,
  ]);

  const getOppositeSidebarGroups = useCallback(() => {
    const stageApi = apiRef.current;
    if (!stageApi) return [];
    if (sidebarApiRef.current && sidebarApiRef.current !== stageApi) {
      return listLeftDockGroups(stageApi.groups).filter(
        (group) => group.panels.length > 0
      );
    }
    return listRightShellNavGroups(stageApi.groups).filter(
      (group) => group.panels.length > 0
    );
  }, [apiRef, sidebarApiRef]);

  const hasRightSidebarPanels = useCallback(() => {
    void shellNavRevision;
    return getOppositeSidebarGroups().length > 0;
  }, [getOppositeSidebarGroups, shellNavRevision]);

  const isRightSidebarVisible = useCallback(() => {
    void shellNavRevision;
    return getOppositeSidebarGroups().some((group) => group.api.isVisible);
  }, [getOppositeSidebarGroups, shellNavRevision]);

  const toggleRightSidebar = useCallback(() => {
    const stageApi = apiRef.current;
    if (!stageApi) return;
    const oppositeGroups = getOppositeSidebarGroups();
    if (oppositeGroups.length === 0) return;
    const nextVisible = !oppositeGroups.some((group) => group.api.isVisible);
    if (sidebarApiRef.current && sidebarApiRef.current !== stageApi) {
      setColumnsVisible(
        stageApi,
        getLayoutArrangement(),
        oppositeGroups.map((group) => ({ group, visible: nextVisible }))
      );
      if (nextVisible) {
        const targets = oppositeGroups
          .filter((group) => group.api.width < MIN_LEFT_PANEL_WIDTH)
          .map((group) => ({
            group,
            width: Math.max(
              MIN_LEFT_PANEL_WIDTH,
              intendedDockColumnWidth(stageApi.width, group.api.width)
            ),
          }));
        if (targets.length > 0) {
          settleDockviewGroupWidths(targets);
        }
      }
    } else {
      setRightShellNavVisible(stageApi, getLayoutArrangement(), nextVisible);
    }
    finishLeftDockChange(undefined, stageApi);
  }, [
    apiRef,
    finishLeftDockChange,
    getOppositeSidebarGroups,
    sidebarApiRef,
  ]);

  const toggleFileTree = useCallback(() => {
    toggleLeftDockPanel(PANEL_IDS.FILE_TREE);
  }, [toggleLeftDockPanel]);

  const toggleGitPanel = useCallback(() => {
    toggleLeftDockPanel(PANEL_IDS.GIT);
  }, [toggleLeftDockPanel]);

  const toggleSearchPanel = useCallback(() => {
    toggleLeftDockPanel(PANEL_IDS.SEARCH);
  }, [toggleLeftDockPanel]);

  const toggleSessionList = useCallback(() => {
    toggleLeftDockPanel(PANEL_IDS.SESSION_LIST);
  }, [toggleLeftDockPanel]);

  const toggleBotsPanel = useCallback(() => {
    toggleLeftDockPanel(PANEL_IDS.BOTS);
  }, [toggleLeftDockPanel]);

  const showFileTree = useCallback(() => {
    setFileTreeVisible(true);
    showOnlyLeftDockPanel(PANEL_IDS.FILE_TREE);
  }, [setFileTreeVisible, showOnlyLeftDockPanel]);

  return {
    toggleLeftSidebar,
    isLeftSidebarVisible,
    toggleRightSidebar,
    isRightSidebarVisible,
    hasRightSidebarPanels,
    toggleFileTree,
    showFileTree,
    toggleGitPanel,
    toggleSearchPanel,
    toggleSessionList,
    toggleBotsPanel,
  };
}
