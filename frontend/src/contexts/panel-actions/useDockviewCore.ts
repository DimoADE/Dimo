import { useCallback, useEffect, useRef, useState } from 'react';
import type { DockviewApi } from 'dockview-react';
import { GROUP_IDS, PANEL_IDS, useLayoutStore } from '@/stores/useLayoutStore';
import {
  applyLeftGroupHeaderHiding,
  syncDockviewGroupRegistry,
} from '@/utils/dockviewHelpers';
import { assignDockviewGroupIdAndRole } from '@/utils/dockviewGroupRole';
import { migrateStageShellPanelsToSidebar } from '@/components/layout/WorkspaceSidebar';
import { clearTerminalShelf } from '@/lib/terminalShelf';
import {
  compareEditorGroups,
  getNextLeftGroupId,
  getNextRightGroupId,
  isEditorGroup,
  isLeftGroup,
  isPlaceholderPanelId,
  isRightShellNavGroup,
  isSessionGroup,
  LEFT_GROUP_PREFIX,
  listLeftDockGroups,
  listLeftShellNavGroups,
  listRightShellNavGroups,
  listSessionGroups,
  RIGHT_GROUP_PREFIX,
} from '@/utils/dockviewGroupPolicy';
import { getLayoutArrangement } from '@/lib/layoutArrangement';
import { syncLeftDockSplitFromLayout } from '@/lib/leftDockPlacement';
import { createLeftDockPanelLifecycle } from '@/lib/leftDockPanelLifecycle';
import {
  ensureWelcomeEditorGroup,
  isEditorColumnCrushed,
  restoreFlexibleEditorColumn,
  setColumnVisible,
} from '@/utils/dockviewEditorGroup';
import {
  clearImagePreviewSources,
  releaseImagePreviewSource,
} from '@/lib/imagePreviewRegistry';
import { leastPopulatedEditorGroup } from '@/utils/dockviewEditorSplit';
import {
  releaseLegacyTerminalZones,
  rememberTerminalShelfFromApi,
} from '@/utils/terminalZoneRelease';
import { syncWorkspaceOpenSessionIdsFromDockview } from '@/lib/workspaceSessionTabSlots';
import { closeRemovedEditorTerminal } from './panelHelpers';
import type {
  AddPanelOptions,
  DockviewCore,
  LeftDockPanelLifecycle,
  WorkspaceSidebarController,
} from './types';

export function useDockviewCore(): DockviewCore {
  const apiRef = useRef<DockviewApi | null>(null);
  const sidebarApiRef = useRef<DockviewApi | null>(null);
  const sidebarDockLifecycleRef = useRef<LeftDockPanelLifecycle | null>(null);
  const sidebarLayoutDisposableRef = useRef<{ dispose: () => void } | null>(
    null
  );
  const workspaceSidebarControllerRef =
    useRef<WorkspaceSidebarController | null>(null);
  const [dockviewEpoch, setDockviewEpoch] = useState(0);
  const [shellNavRevision, setShellNavRevision] = useState(0);
  const imagePanelRemovalDisposableRef = useRef<{
    dispose: () => void;
  } | null>(null);
  const layoutDisposableRef = useRef<{ dispose: () => void } | null>(null);
  const leftSplitSnapshotRef = useRef<{
    split: 'stack' | 'row';
    total: number;
    first: number;
  } | null>(null);
  const applyingLeftSplitRef = useRef(false);
  const diffPreviewPanelQueueRef = useRef<string[]>([]);
  const preferredEditorGroupIdRef = useRef<string | null>(null);
  const leftDockLifecycleRef = useRef<LeftDockPanelLifecycle | null>(null);

  const bumpShellNavRevision = useCallback(() => {
    setShellNavRevision((revision) => revision + 1);
  }, []);

  const setSidebarDockviewApi = useCallback((api: DockviewApi | null) => {
    sidebarDockLifecycleRef.current?.dispose();
    sidebarDockLifecycleRef.current = null;
    sidebarLayoutDisposableRef.current?.dispose();
    sidebarLayoutDisposableRef.current = null;
    sidebarApiRef.current = api;
    if (api) {
      const computeSidebarSignature = () =>
        api.groups
          .map(
            (group) =>
              `${group.id}:${group.api.isVisible ? '1' : '0'}:${group.activePanel?.id ?? ''}:${group.panels.map((panel) => panel.id).join(',')}`
          )
          .join('|');
      let lastSidebarSignature = computeSidebarSignature();
      sidebarDockLifecycleRef.current = createLeftDockPanelLifecycle(api);
      sidebarLayoutDisposableRef.current = api.onDidLayoutChange(() => {
        const nextSignature = computeSidebarSignature();
        if (nextSignature !== lastSidebarSignature) {
          lastSidebarSignature = nextSignature;
          setShellNavRevision((revision) => revision + 1);
        }
      });
    }
    setShellNavRevision((revision) => revision + 1);
  }, []);

  const setWorkspaceSidebarController = useCallback(
    (controller: WorkspaceSidebarController | null) => {
      workspaceSidebarControllerRef.current = controller;
      setShellNavRevision((revision) => revision + 1);
    },
    []
  );

  const toggleWorkspaceSidebarSide = useCallback(() => {
    const controller = workspaceSidebarControllerRef.current;
    const stageApi = apiRef.current;
    const sidebarApi = sidebarApiRef.current;

    // Move every open shell-nav panel (including any panel docked in stageApi)
    // together with the workspace sidebar when switching left <-> right.
    if (stageApi && sidebarApi && stageApi !== sidebarApi) {
      migrateStageShellPanelsToSidebar(stageApi, sidebarApi, { controller });
    }

    controller?.toggleSide();
    setShellNavRevision((revision) => revision + 1);
  }, []);

  const getWorkspaceSidebarSide = useCallback(() => {
    void shellNavRevision;
    return workspaceSidebarControllerRef.current?.getSide() ?? 'left';
  }, [shellNavRevision]);

  const setDockviewApi = useCallback((api: DockviewApi | null) => {
    imagePanelRemovalDisposableRef.current?.dispose();
    imagePanelRemovalDisposableRef.current = null;
    layoutDisposableRef.current?.dispose();
    layoutDisposableRef.current = null;
    leftDockLifecycleRef.current = null;
    leftSplitSnapshotRef.current = null;
    apiRef.current = api;
    syncWorkspaceOpenSessionIdsFromDockview(api);
    setDockviewEpoch((epoch) => epoch + 1);
    if (!api) {
      diffPreviewPanelQueueRef.current = [];
      clearImagePreviewSources();
      return;
    }

    const computeShellNavSignature = () => {
      const leftGroups = listLeftShellNavGroups(api.groups).filter(
        (group) => group.panels.length > 0
      );
      const rightGroups = listRightShellNavGroups(api.groups).filter(
        (group) => group.panels.length > 0
      );
      const leftVisible = leftGroups.some((group) => group.api.isVisible);
      const hasRight = rightGroups.length > 0;
      const rightVisible = rightGroups.some((group) => group.api.isVisible);
      return (
        (leftVisible ? 1 : 0) | (hasRight ? 2 : 0) | (rightVisible ? 4 : 0)
      );
    };
    let lastShellNavSignature = computeShellNavSignature();
    const bumpShellNavRevisionIfChanged = () => {
      const nextSignature = computeShellNavSignature();
      if (nextSignature !== lastShellNavSignature) {
        lastShellNavSignature = nextSignature;
        setShellNavRevision((rev) => rev + 1);
      }
    };

    imagePanelRemovalDisposableRef.current = api.onDidRemovePanel((panel) => {
      releaseImagePreviewSource(panel.id);
      closeRemovedEditorTerminal(panel.id);
      syncWorkspaceOpenSessionIdsFromDockview(api);
      bumpShellNavRevisionIfChanged();
    });
    const leftDockLifecycle = createLeftDockPanelLifecycle(api);
    leftDockLifecycleRef.current = leftDockLifecycle;
    const removeGroupDisposable = api.onDidRemoveGroup((group) => {
      clearTerminalShelf(group.id);
      syncWorkspaceOpenSessionIdsFromDockview(api);
      bumpShellNavRevisionIfChanged();
    });

    let frame = 0;
    let resetSplitFrame = 0;
    const syncSplit = () => {
      frame = 0;
      applyingLeftSplitRef.current = true;
      leftSplitSnapshotRef.current = syncLeftDockSplitFromLayout(
        api,
        leftSplitSnapshotRef.current
      );
      if (resetSplitFrame) {
        cancelAnimationFrame(resetSplitFrame);
      }
      resetSplitFrame = requestAnimationFrame(() => {
        resetSplitFrame = 0;
        applyingLeftSplitRef.current = false;
      });
    };
    const layoutDisposable = api.onDidLayoutChange(() => {
      syncWorkspaceOpenSessionIdsFromDockview(api);
      applyLeftGroupHeaderHiding(api);
      bumpShellNavRevisionIfChanged();
      if (applyingLeftSplitRef.current) return;
      if (frame) return;
      frame = requestAnimationFrame(syncSplit);
    });
    layoutDisposableRef.current = {
      dispose: () => {
        if (frame) {
          cancelAnimationFrame(frame);
          frame = 0;
        }
        if (resetSplitFrame) {
          cancelAnimationFrame(resetSplitFrame);
          resetSplitFrame = 0;
          applyingLeftSplitRef.current = false;
        }
        layoutDisposable.dispose();
        removeGroupDisposable.dispose();
        leftDockLifecycle.dispose();
      },
    };
  }, []);

  useEffect(
    () => () => {
      imagePanelRemovalDisposableRef.current?.dispose();
      imagePanelRemovalDisposableRef.current = null;
      layoutDisposableRef.current?.dispose();
      layoutDisposableRef.current = null;
      clearImagePreviewSources();
      sidebarDockLifecycleRef.current?.dispose();
      sidebarDockLifecycleRef.current = null;
      sidebarLayoutDisposableRef.current?.dispose();
      sidebarLayoutDisposableRef.current = null;
      sidebarApiRef.current = null;
      workspaceSidebarControllerRef.current = null;
    },
    []
  );

  const getLeftGroup = useCallback((dockviewApi: DockviewApi) => {
    const canonical = dockviewApi.getGroup(GROUP_IDS.LEFT);
    if (canonical && !isRightShellNavGroup(canonical)) return canonical;
    return dockviewApi.groups.find(
      (group) => isLeftGroup(group) && !isRightShellNavGroup(group)
    );
  }, []);

  const getEditorGroups = useCallback((dockviewApi: DockviewApi) => {
    return dockviewApi.groups
      .filter((group) => isEditorGroup(group))
      .sort(compareEditorGroups);
  }, []);

  const getRightGroup = useCallback((dockviewApi: DockviewApi) => {
    return (
      dockviewApi.getGroup(GROUP_IDS.RIGHT) ??
      dockviewApi.groups.find((group) => isSessionGroup(group))
    );
  }, []);

  const normalizeEditorGroupIds = useCallback((dockviewApi: DockviewApi) => {
    const leftGroups = listLeftDockGroups(dockviewApi.groups);
    if (leftGroups.length > 0) {
      const primary =
        leftGroups.find(
          (group) =>
            group.id === GROUP_IDS.LEFT &&
            group.element?.getAttribute('data-shell-nav-side') !== 'right'
        ) ??
        leftGroups.find(
          (group) =>
            group.element?.getAttribute('data-shell-nav-side') !== 'right'
        ) ??
        leftGroups[0];
      if (
        primary &&
        primary.element?.getAttribute('data-shell-nav-side') !== 'right'
      ) {
        assignDockviewGroupIdAndRole(
          dockviewApi,
          primary,
          GROUP_IDS.LEFT,
          'left'
        );
      }
      for (const group of leftGroups) {
        if (
          group === primary &&
          group.element?.getAttribute('data-shell-nav-side') !== 'right'
        ) {
          continue;
        }
        if (!group.id.startsWith(LEFT_GROUP_PREFIX)) {
          assignDockviewGroupIdAndRole(
            dockviewApi,
            group,
            getNextLeftGroupId(dockviewApi),
            'left'
          );
        }
      }
    }

    releaseLegacyTerminalZones(dockviewApi);
    rememberTerminalShelfFromApi(dockviewApi);

    const sessionGroups = listSessionGroups(dockviewApi.groups);
    if (sessionGroups.length > 0) {
      const primary =
        sessionGroups.find((group) => group.id === GROUP_IDS.RIGHT) ??
        sessionGroups[0];
      assignDockviewGroupIdAndRole(
        dockviewApi,
        primary,
        GROUP_IDS.RIGHT,
        'session'
      );
      for (const group of sessionGroups) {
        if (group === primary) continue;
        if (!group.id.startsWith(RIGHT_GROUP_PREFIX)) {
          assignDockviewGroupIdAndRole(
            dockviewApi,
            group,
            getNextRightGroupId(dockviewApi),
            'session'
          );
        }
      }
    }

    syncDockviewGroupRegistry(dockviewApi);
    applyLeftGroupHeaderHiding(dockviewApi);
    syncWorkspaceOpenSessionIdsFromDockview(dockviewApi);
  }, []);

  const recreateWelcomeEditorGroup = useCallback(() => {
    const dockviewApi = apiRef.current;
    if (!dockviewApi) return undefined;

    const leftGroup = getLeftGroup(dockviewApi);
    const group = ensureWelcomeEditorGroup(dockviewApi, {
      arrangement: getLayoutArrangement(),
      sessionWidth: useLayoutStore.getState().rightPanelWidth,
      dockWidth: leftGroup?.api.isVisible ? leftGroup.api.width : undefined,
    });
    normalizeEditorGroupIds(dockviewApi);
    return group;
  }, [getLeftGroup, normalizeEditorGroupIds]);

  const getVisibleTabBarGroups = useCallback((dockviewApi: DockviewApi) => {
    return dockviewApi.groups
      .filter(
        (group) =>
          group.api.isVisible && (isEditorGroup(group) || isSessionGroup(group))
      )
      .sort(compareEditorGroups);
  }, []);

  const getActiveEditorGroup = useCallback(() => {
    const dockviewApi = apiRef.current;
    if (!dockviewApi) return undefined;

    if (
      dockviewApi.activeGroup &&
      dockviewApi.activeGroup.api.isVisible &&
      (isEditorGroup(dockviewApi.activeGroup) ||
        isSessionGroup(dockviewApi.activeGroup))
    ) {
      return dockviewApi.activeGroup;
    }

    if (
      dockviewApi.activePanel &&
      dockviewApi.activePanel.group.api.isVisible &&
      (isEditorGroup(dockviewApi.activePanel.group) ||
        isSessionGroup(dockviewApi.activePanel.group))
    ) {
      return dockviewApi.activePanel.group;
    }

    return (
      getVisibleTabBarGroups(dockviewApi)[0] ??
      getEditorGroups(dockviewApi)[0] ??
      recreateWelcomeEditorGroup()
    );
  }, [getEditorGroups, getVisibleTabBarGroups, recreateWelcomeEditorGroup]);

  const runInEditorGroup = useCallback(
    (groupId: string, action: () => void) => {
      const previous = preferredEditorGroupIdRef.current;
      preferredEditorGroupIdRef.current = groupId;
      try {
        action();
      } finally {
        preferredEditorGroupIdRef.current = previous;
      }
    },
    []
  );

  const addPanelToActiveEditorGroup = useCallback(
    (options: AddPanelOptions, placement: 'active' | 'least' = 'least') => {
      const dockviewApi = apiRef.current;
      if (!dockviewApi) return undefined;

      const preferredId = preferredEditorGroupIdRef.current;
      const preferred = preferredId
        ? dockviewApi.getGroup(preferredId)
        : undefined;
      let targetGroup =
        preferred &&
        (isEditorGroup(preferred) ||
          isLeftGroup(preferred) ||
          isSessionGroup(preferred))
          ? preferred
          : undefined;
      if (!targetGroup && options.id === PANEL_IDS.AI_CHAT) {
        const sessionGroups = listSessionGroups(dockviewApi.groups);
        const visibleSessionGroups = sessionGroups.filter(
          (group) => group.api.isVisible
        );
        const activeSessionId =
          dockviewApi.activeGroup && isSessionGroup(dockviewApi.activeGroup)
            ? dockviewApi.activeGroup.id
            : undefined;
        targetGroup =
          leastPopulatedEditorGroup(
            visibleSessionGroups.length > 0
              ? visibleSessionGroups
              : sessionGroups,
            activeSessionId
          ) ?? getRightGroup(dockviewApi);
      }
      if (!targetGroup && placement === 'least') {
        const visible = getVisibleTabBarGroups(dockviewApi);
        const activeId =
          dockviewApi.activeGroup &&
          dockviewApi.activeGroup.api.isVisible &&
          (isEditorGroup(dockviewApi.activeGroup) ||
            isSessionGroup(dockviewApi.activeGroup))
            ? dockviewApi.activeGroup.id
            : undefined;
        targetGroup = leastPopulatedEditorGroup(visible, activeId);
      }

      let createdBootstrapWelcomeGroup = false;
      if (!targetGroup) {
        const hadEditorGroups = getEditorGroups(dockviewApi).length > 0;
        const hadWelcomePanel = Boolean(
          dockviewApi.getPanel(PANEL_IDS.WELCOME)
        );
        targetGroup = getActiveEditorGroup();
        createdBootstrapWelcomeGroup =
          !hadEditorGroups &&
          !hadWelcomePanel &&
          Boolean(targetGroup) &&
          options.id !== PANEL_IDS.WELCOME;
      }
      if (!targetGroup) return undefined;

      const wasVisible = targetGroup.api.isVisible;
      const shouldReplaceAnchorWelcome =
        options.id !== PANEL_IDS.WELCOME &&
        targetGroup.panels.length > 0 &&
        targetGroup.panels.every((panel) => panel.id === PANEL_IDS.WELCOME) &&
        (!wasVisible || createdBootstrapWelcomeGroup);

      if (isLeftGroup(targetGroup) || isSessionGroup(targetGroup)) {
        setColumnVisible(
          dockviewApi,
          getLayoutArrangement(),
          targetGroup,
          true
        );
      } else {
        targetGroup.api.setVisible(true);

        if (isEditorColumnCrushed(dockviewApi)) {
          const leftGroup = getLeftGroup(dockviewApi);
          restoreFlexibleEditorColumn(
            dockviewApi,
            getLayoutArrangement(),
            useLayoutStore.getState().rightPanelWidth,
            leftGroup?.api.isVisible ? leftGroup.api.width : undefined
          );
        }
      }

      const placeholderPanels = targetGroup.panels.filter(
        (panel) =>
          isPlaceholderPanelId(panel.id) ||
          (shouldReplaceAnchorWelcome && panel.id === PANEL_IDS.WELCOME)
      );

      const panel = dockviewApi.addPanel({
        ...options,
        renderer:
          options.component === PANEL_IDS.PREVIEW ||
          options.component === PANEL_IDS.EXTERNAL_DIRECTORY ||
          options.component === 'plugin-panel' ||
          options.component === PANEL_IDS.TERMINAL
            ? 'onlyWhenVisible'
            : options.renderer,
        position: {
          referenceGroup: targetGroup.id,
          direction: 'within',
          ...(placeholderPanels.length > 0 ? { index: 0 } : {}),
        },
      });

      for (const placeholder of placeholderPanels) {
        const current = dockviewApi.getPanel(placeholder.id);
        if (current) {
          try {
            dockviewApi.removePanel(current);
          } catch {
            // Ignore placeholder cleanup failures during layout transitions.
          }
        }
      }

      normalizeEditorGroupIds(dockviewApi);
      return panel;
    },
    [
      getActiveEditorGroup,
      getEditorGroups,
      getLeftGroup,
      getRightGroup,
      getVisibleTabBarGroups,
      normalizeEditorGroupIds,
    ]
  );

  return {
    apiRef,
    sidebarApiRef,
    sidebarDockLifecycleRef,
    leftDockLifecycleRef,
    workspaceSidebarControllerRef,
    applyingLeftSplitRef,
    diffPreviewPanelQueueRef,
    preferredEditorGroupIdRef,
    dockviewEpoch,
    shellNavRevision,
    bumpShellNavRevision,
    setDockviewApi,
    setSidebarDockviewApi,
    setWorkspaceSidebarController,
    toggleWorkspaceSidebarSide,
    getWorkspaceSidebarSide,
    getLeftGroup,
    getEditorGroups,
    getRightGroup,
    normalizeEditorGroupIds,
    recreateWelcomeEditorGroup,
    getVisibleTabBarGroups,
    getActiveEditorGroup,
    runInEditorGroup,
    addPanelToActiveEditorGroup,
  };
}
