import { useCallback } from 'react';
import type { DockviewGroupPanel } from 'dockview-core';
import {
  MAX_EDITOR_GROUPS,
  PANEL_IDS,
  useLayoutStore,
} from '@/stores/useLayoutStore';
import { confirmCloseWorkspacePanel } from '@/components/panels/previewPanelDirty';
import {
  getNextEditorGroupId,
  getNextLeftGroupId,
  getNextRightGroupId,
  isEditorGroup,
  isLeftGroup,
  isSessionGroup,
  isSplittableEditorPanel,
  listLeftDockGroups,
  listSessionGroups,
} from '@/utils/dockviewGroupPolicy';
import { builtinPanelTitle } from '@/lib/builtinPanelTitles';
import { getLayoutArrangement } from '@/lib/layoutArrangement';
import {
  captureZoneColumnWidths,
  isEditorColumnCrushed,
  rebalanceZoneColumnsAfterGroupAdded,
  restoreFlexibleEditorColumn,
  setColumnVisible,
} from '@/utils/dockviewEditorGroup';
import type { EditorSplitDirection } from '@/utils/dockviewEditorSplit';
import { getCanvasWorkspaceController } from '@/components/kanban/canvas/canvasWorkspaceBridge';
import { autoArrangeDockviewLayout } from '@/utils/dockviewAutoArrange';
import type { DockviewCore } from './types';

export function useEditorLayoutActions(core: DockviewCore) {
  const {
    apiRef,
    preferredEditorGroupIdRef,
    getLeftGroup,
    getEditorGroups,
    normalizeEditorGroupIds,
    recreateWelcomeEditorGroup,
  } = core;

  const toggleEditorArea = useCallback(() => {
    const dockviewApi = apiRef.current;
    if (!dockviewApi) return;

    const editorGroups = getEditorGroups(dockviewApi);
    if (editorGroups.length === 0) {
      const welcomeGroup = recreateWelcomeEditorGroup();
      welcomeGroup?.api.setVisible(true);
      dockviewApi.getPanel(PANEL_IDS.WELCOME)?.api.setActive();
      return;
    }

    const activeEditorGroup =
      dockviewApi.activeGroup && isEditorGroup(dockviewApi.activeGroup)
        ? dockviewApi.activeGroup
        : editorGroups[0];

    activeEditorGroup?.api.setVisible(true);

    const focusPanel =
      activeEditorGroup?.activePanel ??
      activeEditorGroup?.panels[0] ??
      dockviewApi.getPanel(PANEL_IDS.WELCOME);

    if (focusPanel) {
      focusPanel.api.setActive();
    } else {
      const welcomeGroup = recreateWelcomeEditorGroup();
      welcomeGroup?.api.setVisible(true);
      dockviewApi.getPanel(PANEL_IDS.WELCOME)?.api.setActive();
    }

    normalizeEditorGroupIds(dockviewApi);
  }, [
    apiRef,
    getEditorGroups,
    normalizeEditorGroupIds,
    recreateWelcomeEditorGroup,
  ]);

  const canOpenPanelInNewEditorGroup = useCallback(
    (panelId: string) => {
      const dockviewApi = apiRef.current;
      if (!dockviewApi) return false;

      const panel = dockviewApi.getPanel(panelId);
      if (!panel || !isSplittableEditorPanel(panel)) {
        return false;
      }

      const state = panel.toJSON();
      if (!state.contentComponent) {
        return false;
      }

      if (isLeftGroup(panel.group)) {
        return (
          listLeftDockGroups(dockviewApi.groups).length < MAX_EDITOR_GROUPS
        );
      }

      if (isSessionGroup(panel.group)) {
        return listSessionGroups(dockviewApi.groups).length < MAX_EDITOR_GROUPS;
      }

      return getEditorGroups(dockviewApi).length < MAX_EDITOR_GROUPS;
    },
    [apiRef, getEditorGroups]
  );

  const splitEditorPanel = useCallback(
    (panelId: string, direction: EditorSplitDirection) => {
      const dockviewApi = apiRef.current;
      if (!dockviewApi || !canOpenPanelInNewEditorGroup(panelId)) {
        return false;
      }

      const panel = dockviewApi.getPanel(panelId);
      if (!panel) return false;

      const preSnapshot = captureZoneColumnWidths(dockviewApi);
      const isLeft = isLeftGroup(panel.group);
      const isSession = !isLeft && isSessionGroup(panel.group);
      const newGroup = dockviewApi.addGroup({
        id: isLeft
          ? getNextLeftGroupId(dockviewApi)
          : isSession
            ? getNextRightGroupId(dockviewApi)
            : getNextEditorGroupId(dockviewApi),
        referencePanel: panel,
        direction,
        skipSetActive: true,
      });
      if (isLeft) {
        newGroup.element?.setAttribute('data-left-dock', 'true');
      } else if (isSession) {
        newGroup.element?.setAttribute('data-session-dock', 'true');
      }
      if (direction === 'left' || direction === 'right') {
        rebalanceZoneColumnsAfterGroupAdded(
          dockviewApi,
          preSnapshot,
          newGroup,
          {
            donorGroup: panel.group,
          }
        );
      }

      const host = (
        dockviewApi as unknown as {
          component?: {
            moveGroupOrPanel: (options: {
              from: { groupId: string; panelId?: string };
              to: { group: typeof newGroup; position: 'center' };
              skipSetActive?: boolean;
              keepEmptyGroups?: boolean;
            }) => void;
          };
        }
      ).component;

      try {
        if (host?.moveGroupOrPanel) {
          host.moveGroupOrPanel({
            from: { groupId: panel.group.id, panelId: panel.id },
            to: { group: newGroup, position: 'center' },
            skipSetActive: true,
            keepEmptyGroups: true,
          });
        } else {
          panel.api.moveTo({ group: newGroup, skipSetActive: true });
        }
      } catch {
        try {
          dockviewApi.removeGroup(newGroup);
        } catch {
          // Ignore cleanup failures.
        }
        return false;
      }

      newGroup.api.setVisible(true);
      panel.api.setActive();
      normalizeEditorGroupIds(dockviewApi);
      return true;
    },
    [apiRef, canOpenPanelInNewEditorGroup, normalizeEditorGroupIds]
  );

  const openPanelInNewEditorGroup = useCallback(
    (panelId: string) => splitEditorPanel(panelId, 'right'),
    [splitEditorPanel]
  );

  const sortEditorGroupByName = useCallback(
    (groupId: string) => {
      const dockviewApi = apiRef.current;
      const group = dockviewApi?.getGroup(groupId);
      if (
        !group ||
        (!isEditorGroup(group) && !isLeftGroup(group) && !isSessionGroup(group))
      ) {
        return;
      }

      const ordered = [...group.panels].sort((a, b) =>
        (a.title ?? a.id).localeCompare(b.title ?? b.id, undefined, {
          numeric: true,
          sensitivity: 'base',
        })
      );
      ordered.forEach((panel, index) => {
        panel.api.moveTo({
          group: group as unknown as DockviewGroupPanel,
          index,
          skipSetActive: true,
        });
      });
    },
    [apiRef]
  );

  const splitActiveEditor = useCallback(() => {
    const dockviewApi = apiRef.current;
    const activePanel = dockviewApi?.activePanel;
    if (!activePanel) {
      return false;
    }

    return openPanelInNewEditorGroup(activePanel.id);
  }, [apiRef, openPanelInNewEditorGroup]);

  const canSplitActiveEditor = useCallback(() => {
    const dockviewApi = apiRef.current;
    const activePanel = dockviewApi?.activePanel;
    return activePanel ? canOpenPanelInNewEditorGroup(activePanel.id) : false;
  }, [apiRef, canOpenPanelInNewEditorGroup]);

  const closePanel = useCallback(
    (panelId: string) => {
      const dockviewApi = apiRef.current;
      if (!dockviewApi) return;

      const panel = dockviewApi.getPanel(panelId);
      if (!panel) return;
      if (!confirmCloseWorkspacePanel(panel.id, panel.api?.component)) {
        return;
      }

      dockviewApi.removePanel(panel);
    },
    [apiRef]
  );

  const autoArrangeLayout = useCallback(() => {
    const canvasController = getCanvasWorkspaceController();
    if (canvasController?.autoArrange) {
      canvasController.autoArrange();
      return;
    }
    const dockviewApi = apiRef.current;
    if (!dockviewApi) return;
    autoArrangeDockviewLayout(dockviewApi);
  }, [apiRef]);

  const openWelcomeTab = useCallback(() => {
    const dockviewApi = apiRef.current;
    if (!dockviewApi) return;

    const leftGroup = getLeftGroup(dockviewApi);
    const dockWidthBefore = leftGroup?.api.isVisible
      ? leftGroup.api.width
      : undefined;

    const existingWelcome = dockviewApi.getPanel(PANEL_IDS.WELCOME);
    if (existingWelcome) {
      setColumnVisible(
        dockviewApi,
        getLayoutArrangement(),
        existingWelcome.group,
        true
      );
      if (isEditorColumnCrushed(dockviewApi)) {
        restoreFlexibleEditorColumn(
          dockviewApi,
          getLayoutArrangement(),
          useLayoutStore.getState().rightPanelWidth,
          dockWidthBefore
        );
      }
      existingWelcome.api.setActive();
      return;
    }

    const preferredGroup = preferredEditorGroupIdRef.current
      ? dockviewApi.getGroup(preferredEditorGroupIdRef.current)
      : undefined;
    const activeEditorGroup =
      (preferredGroup &&
      (isEditorGroup(preferredGroup) || isSessionGroup(preferredGroup))
        ? preferredGroup
        : undefined) ??
      (dockviewApi.activeGroup &&
      (isEditorGroup(dockviewApi.activeGroup) ||
        isSessionGroup(dockviewApi.activeGroup))
        ? dockviewApi.activeGroup
        : undefined) ??
      getEditorGroups(dockviewApi).find((group) => group.api.isVisible) ??
      listSessionGroups(dockviewApi.groups).find(
        (group) => group.api.isVisible
      ) ??
      getEditorGroups(dockviewApi)[0];

    if (activeEditorGroup) {
      setColumnVisible(
        dockviewApi,
        getLayoutArrangement(),
        activeEditorGroup,
        true
      );
      if (isEditorColumnCrushed(dockviewApi)) {
        restoreFlexibleEditorColumn(
          dockviewApi,
          getLayoutArrangement(),
          useLayoutStore.getState().rightPanelWidth,
          dockWidthBefore
        );
      }
      const panel = dockviewApi.addPanel({
        id: PANEL_IDS.WELCOME,
        component: PANEL_IDS.WELCOME,
        title: builtinPanelTitle(PANEL_IDS.WELCOME),
        position: {
          referenceGroup: activeEditorGroup.id,
          direction: 'within',
        },
      });
      panel.api.setActive();
      normalizeEditorGroupIds(dockviewApi);
      return;
    }

    const group = recreateWelcomeEditorGroup();
    if (group) {
      setColumnVisible(dockviewApi, getLayoutArrangement(), group, true);
      restoreFlexibleEditorColumn(
        dockviewApi,
        getLayoutArrangement(),
        useLayoutStore.getState().rightPanelWidth,
        dockWidthBefore
      );
    }
    dockviewApi.getPanel(PANEL_IDS.WELCOME)?.api.setActive();
  }, [
    apiRef,
    getEditorGroups,
    getLeftGroup,
    normalizeEditorGroupIds,
    preferredEditorGroupIdRef,
    recreateWelcomeEditorGroup,
  ]);

  return {
    toggleEditorArea,
    canOpenPanelInNewEditorGroup,
    splitEditorPanel,
    openPanelInNewEditorGroup,
    sortEditorGroupByName,
    splitActiveEditor,
    canSplitActiveEditor,
    closePanel,
    autoArrangeLayout,
    openWelcomeTab,
  };
}
