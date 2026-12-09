import { useCallback } from 'react';
import type { DockviewApi } from 'dockview-react';
import { GROUP_IDS } from '@/stores/useLayoutStore';
import { applyLeftGroupHeaderHiding } from '@/utils/dockviewHelpers';
import { assignDockviewGroupIdAndRole } from '@/utils/dockviewGroupRole';
import {
  getNextLeftGroupId,
  LEFT_GROUP_PREFIX,
  listLeftDockGroups,
  listSessionGroups,
} from '@/utils/dockviewGroupPolicy';
import { getLayoutArrangement } from '@/lib/layoutArrangement';
import {
  applyWorkspaceZoneConstraints,
  MIN_LEFT_PANEL_HEIGHT,
  MIN_LEFT_PANEL_WIDTH,
} from '@/utils/dockviewWorkspaceConstraints';
import {
  ACTIVITY_RAIL_ITEMS,
  ACTIVITY_RAIL_PANEL_TITLES,
  type ActivityRailItemId,
} from '@/lib/activityRailOrder';
import {
  MAX_SIDEBAR_WIDTH,
  WORKSPACE_ACTIVITY_RAIL_WIDTH,
} from '@/lib/workspaceSidebarState';
import {
  captureSidebarGridSnapshot,
  countHorizontalSidebarColumns,
  projectSurvivingSidebarLayout,
  type SidebarGridSnapshot,
} from '@/components/layout/WorkspaceSidebar';
import {
  applyLeftDockSplitSizes,
  rebalanceLeftDockWidth,
  isLeftDockSplit as readLeftDockSplit,
  measureLeftDockBox,
  measureShellNavPanels as readShellNavPanels,
  resolveShellNavDropTarget as readShellNavDropTarget,
  swapLeftDockPanels as performSwapLeftDockPanels,
  unsplitLeftDockKeepLeading,
} from '@/lib/leftDockPlacement';
import { settleDockviewGroupWidths } from '@/utils/dockviewStartupSizing';
import {
  dropZoneToDirection,
  isRowSplit,
  type LeftPanelDropZone,
  type Point,
} from '@/lib/leftPanelSplit';
import {
  intendedDockColumnWidth,
  setColumnVisible,
} from '@/utils/dockviewEditorGroup';
import type { DockviewCore, LeftDockPlacementShared } from './types';

export function useLeftDockPlacementActions(core: DockviewCore) {
  const {
    apiRef,
    sidebarApiRef,
    workspaceSidebarControllerRef,
    applyingLeftSplitRef,
    bumpShellNavRevision,
    getLeftGroup,
    getEditorGroups,
    normalizeEditorGroupIds,
    recreateWelcomeEditorGroup,
  } = core;

  const ensureLeftDockGroup = useCallback(() => {
    const dockviewApi = sidebarApiRef.current ?? apiRef.current;
    if (!dockviewApi) return null;

    const existingLeftGroup = getLeftGroup(dockviewApi);
    const savedLeftWidth = existingLeftGroup?.api.isVisible
      ? existingLeftGroup.api.width
      : 0;

    let leftGroup = existingLeftGroup ?? null;
    if (!leftGroup) {
      const editorHost =
        getEditorGroups(dockviewApi)[0] ??
        (sidebarApiRef.current === dockviewApi
          ? undefined
          : recreateWelcomeEditorGroup());
      const referencePanel = editorHost?.panels[0];
      if (referencePanel) {
        leftGroup = dockviewApi.addGroup({
          id: GROUP_IDS.LEFT,
          referencePanel,
          direction: 'left',
          hideHeader: true,
          constraints: {
            minimumWidth: MIN_LEFT_PANEL_WIDTH,
            minimumHeight: MIN_LEFT_PANEL_HEIGHT,
          },
          initialWidth: savedLeftWidth > 0 ? savedLeftWidth : 200,
        });
      } else if (sidebarApiRef.current === dockviewApi) {
        leftGroup = dockviewApi.addGroup({
          id: GROUP_IDS.LEFT,
          direction: 'right',
          hideHeader: true,
          constraints: {
            minimumWidth: MIN_LEFT_PANEL_WIDTH,
            minimumHeight: MIN_LEFT_PANEL_HEIGHT,
          },
          initialWidth: savedLeftWidth > 0 ? savedLeftWidth : 200,
        });
      } else {
        return null;
      }

      if (savedLeftWidth > 0) {
        try {
          leftGroup.api.setSize({ width: savedLeftWidth });
        } catch {
          // Ignore resize failures during initialization.
        }
      }
    }

    return leftGroup;
  }, [
    apiRef,
    getEditorGroups,
    getLeftGroup,
    recreateWelcomeEditorGroup,
    sidebarApiRef,
  ]);

  const finishLeftDockChange = useCallback(
    (zone?: LeftPanelDropZone, targetApi?: DockviewApi | null) => {
      const dockviewApi = targetApi ?? sidebarApiRef.current ?? apiRef.current;
      if (!dockviewApi) return;
      applyLeftGroupHeaderHiding(dockviewApi);
      if (dockviewApi === sidebarApiRef.current) {
        for (const group of dockviewApi.groups) {
          group.api.setConstraints({
            minimumWidth: MIN_LEFT_PANEL_WIDTH,
            minimumHeight: MIN_LEFT_PANEL_HEIGHT,
          });
        }
      } else {
        applyWorkspaceZoneConstraints(dockviewApi);
        if (zone) {
          applyingLeftSplitRef.current = true;
          applyLeftDockSplitSizes(
            dockviewApi,
            isRowSplit(zone) ? 'row' : 'stack'
          );
          requestAnimationFrame(() => {
            applyingLeftSplitRef.current = false;
          });
        }
        normalizeEditorGroupIds(dockviewApi);
      }
      bumpShellNavRevision();
    },
    [
      apiRef,
      applyingLeftSplitRef,
      bumpShellNavRevision,
      normalizeEditorGroupIds,
      sidebarApiRef,
    ]
  );

  const ensureStageShellNavGroup = useCallback(
    (stageApi: DockviewApi, side: 'left' | 'right') => {
      const existingEmpty = listLeftDockGroups(stageApi.groups).find(
        (group) =>
          group.panels.length === 0 &&
          group.element?.getAttribute('data-shell-nav-side') === side
      );
      if (existingEmpty) {
        existingEmpty.api.setConstraints({
          minimumWidth: MIN_LEFT_PANEL_WIDTH,
          minimumHeight: MIN_LEFT_PANEL_HEIGHT,
        });
        existingEmpty.api.setVisible(true);
        return existingEmpty;
      }

      const defaultWidth = Math.max(
        MIN_LEFT_PANEL_WIDTH,
        intendedDockColumnWidth(stageApi.width, 240)
      );
      const nextGroupId = (() => {
        if (side === 'left') return getNextLeftGroupId(stageApi);
        const existingIds = new Set(stageApi.groups.map((group) => group.id));
        let index = 1;
        while (existingIds.has(`${LEFT_GROUP_PREFIX}${index}`)) {
          index += 1;
        }
        return `${LEFT_GROUP_PREFIX}${index}`;
      })();

      const shellGroup = stageApi.addGroup({
        id: nextGroupId,
        direction: side,
        hideHeader: true,
        constraints: {
          minimumWidth: MIN_LEFT_PANEL_WIDTH,
          minimumHeight: MIN_LEFT_PANEL_HEIGHT,
        },
        initialWidth: defaultWidth,
      });
      shellGroup.element?.setAttribute('data-left-dock', 'true');
      shellGroup.element?.setAttribute('data-shell-nav-side', side);
      shellGroup.element?.classList.add('dv-header-hidden');
      shellGroup.api.setVisible(true);
      try {
        shellGroup.api.setSize({ width: defaultWidth });
      } catch {
        // Ignore early resize failures.
      }
      return shellGroup;
    },
    []
  );

  const shrinkSidebarAfterColumnRemoval = useCallback(
    (
      sidebarApi: DockviewApi,
      sidebarController: {
        setWidth?: (width: number) => void;
      } | null,
      beforeSnapshot: SidebarGridSnapshot | null
    ) => {
      if (!beforeSnapshot || beforeSnapshot.columnCount <= 1) return;

      const survivingGroups = sidebarApi.groups.filter(
        (group) => group.api.isVisible && group.panels.length > 0
      );
      if (survivingGroups.length === 0) return;

      const survivingIds = new Set(survivingGroups.map((group) => group.id));
      const projected = projectSurvivingSidebarLayout(
        beforeSnapshot,
        survivingIds
      );
      if (
        projected.columnCount >= beforeSnapshot.columnCount ||
        projected.columnCount <= 0 ||
        !(projected.dockWidth > 0)
      ) {
        return;
      }

      const maxDockWidth = MAX_SIDEBAR_WIDTH - WORKSPACE_ACTIVITY_RAIL_WIDTH;
      const nextDockWidth = Math.min(
        maxDockWidth,
        Math.max(
          projected.columnCount * MIN_LEFT_PANEL_WIDTH,
          Math.round(projected.dockWidth)
        )
      );
      const nextSidebarWidth = WORKSPACE_ACTIVITY_RAIL_WIDTH + nextDockWidth;
      sidebarController?.setWidth?.(nextSidebarWidth);

      const settleSurviving = () => {
        if (
          sidebarApi.height > 0 &&
          Math.abs(sidebarApi.width - nextDockWidth) > 1
        ) {
          try {
            sidebarApi.layout(nextDockWidth, sidebarApi.height);
          } catch {
            // Ignore layout resize failures in test doubles.
          }
        }
        if (
          projected.columnCount >= 2 &&
          projected.survivingWidths.length >= 2
        ) {
          const targets = projected.survivingWidths
            .map(({ groupId, width }) => {
              const group = sidebarApi.groups.find(
                (item) => item.id === groupId
              );
              return group
                ? { group, width: Math.max(MIN_LEFT_PANEL_WIDTH, width) }
                : null;
            })
            .filter(
              (entry): entry is NonNullable<typeof entry> => entry !== null
            );
          if (targets.length >= 2) {
            settleDockviewGroupWidths(targets);
          }
        }
      };

      settleSurviving();
      requestAnimationFrame(settleSurviving);
    },
    []
  );

  const placeLeftDockPanel = useCallback(
    (
      panelId: ActivityRailItemId,
      zone: LeftPanelDropZone,
      options?: {
        side?: 'left' | 'right';
        targetPanelId?: ActivityRailItemId;
      }
    ) => {
      const sidebarApi = sidebarApiRef.current;
      const stageApi = apiRef.current;
      const hasIndependentSidebar = Boolean(
        sidebarApi && stageApi && sidebarApi !== stageApi
      );
      const sidebarController = workspaceSidebarControllerRef.current;
      const sidebarSide = sidebarController?.getSide() ?? 'left';
      const requestedSide =
        options?.side ?? (hasIndependentSidebar ? sidebarSide : 'left');

      const targetIsIndependentSidebar = hasIndependentSidebar
        ? requestedSide === sidebarSide
        : Boolean(sidebarApi && !stageApi);
      const dockviewApi = targetIsIndependentSidebar
        ? sidebarApi
        : (stageApi ?? sidebarApi);
      if (!dockviewApi) return;

      const otherApi = hasIndependentSidebar
        ? targetIsIndependentSidebar
          ? stageApi
          : sidebarApi
        : null;

      // Remove from the opposite API when moving a single panel between the
      // primary WorkspaceSidebar and an opposite-side stage dock without
      // moving the sidebar rail or sibling sidebar panels.
      if (otherApi) {
        const otherExisting = otherApi.getPanel(panelId);
        if (otherExisting) {
          const otherSidebarBeforeSnapshot =
            otherApi === sidebarApi
              ? captureSidebarGridSnapshot(otherApi)
              : null;
          const otherGroup = otherExisting.group;
          try {
            otherApi.removePanel(otherExisting);
          } catch (error) {
            if (otherApi.getPanel(panelId)) throw error;
          }
          if (
            otherGroup &&
            otherGroup.panels.length === 0 &&
            otherApi.groups.includes(otherGroup)
          ) {
            if (otherApi === sidebarApi) {
              if (otherApi.groups.length > 1) {
                try {
                  otherApi.removeGroup(otherGroup);
                } catch {
                  // Ignore group removal failures.
                }
              }
            } else {
              try {
                otherApi.removeGroup(otherGroup);
              } catch {
                // Ignore group removal failures.
              }
            }
          }
          if (otherApi === sidebarApi) {
            if (otherApi.panels.length === 0) {
              sidebarController?.setVisible(false);
            } else {
              shrinkSidebarAfterColumnRemoval(
                otherApi,
                sidebarController,
                otherSidebarBeforeSnapshot
              );
            }
          }
          finishLeftDockChange(undefined, otherApi);
        }
      }

      if (targetIsIndependentSidebar && sidebarController) {
        sidebarController.setVisible(true);
      }

      const side: 'left' | 'right' = targetIsIndependentSidebar
        ? sidebarSide
        : requestedSide;
      const title = ACTIVITY_RAIL_PANEL_TITLES[panelId];
      const existing = dockviewApi.getPanel(panelId);
      const othersOnSide = ACTIVITY_RAIL_ITEMS.filter((id) => id !== panelId)
        .map((id) => dockviewApi.getPanel(id))
        .filter((panel): panel is NonNullable<typeof panel> => {
          if (!panel) return false;
          if (targetIsIndependentSidebar) return true;
          const panelSide =
            panel.group.element?.getAttribute('data-shell-nav-side') === 'right'
              ? 'right'
              : 'left';
          return panelSide === side;
        });

      const targetPanel =
        options?.targetPanelId && options.targetPanelId !== panelId
          ? dockviewApi.getPanel(options.targetPanelId)
          : undefined;

      if (existing && othersOnSide.length === 0 && !targetPanel) {
        const existingSide = targetIsIndependentSidebar
          ? sidebarSide
          : existing.group.element?.getAttribute('data-shell-nav-side') ===
              'right'
            ? 'right'
            : 'left';
        if (existingSide === side) {
          const existingGroup = existing.group;
          if (existingGroup) {
            existingGroup.api.setConstraints({
              minimumWidth: MIN_LEFT_PANEL_WIDTH,
              minimumHeight: MIN_LEFT_PANEL_HEIGHT,
            });
            if (targetIsIndependentSidebar || side === 'right') {
              existingGroup.api.setVisible(true);
            } else {
              setColumnVisible(
                dockviewApi,
                getLayoutArrangement(),
                existingGroup,
                true
              );
            }
          }
          finishLeftDockChange(undefined, dockviewApi);
          return;
        }
      }

      const minPaneWidth = MIN_LEFT_PANEL_WIDTH;
      const measureGroupWidth = (group: {
        api: { width: number };
        element?: HTMLElement;
      }) => {
        const raw =
          group.api.width || group.element?.getBoundingClientRect().width || 0;
        return raw > 0 ? Math.max(minPaneWidth, Math.round(raw)) : 0;
      };
      const measureGroupHeight = (group: {
        api: { height: number };
        element?: HTMLElement;
      }) => {
        const raw =
          group.api.height ||
          group.element?.getBoundingClientRect().height ||
          0;
        return raw > 0 ? Math.round(raw) : 0;
      };

      const existingGroupWidthsOnSide = othersOnSide
        .map((panel) => measureGroupWidth(panel.group))
        .filter((w) => w > 0);
      if (existingGroupWidthsOnSide.length === 0 && existing) {
        const w = measureGroupWidth(existing.group);
        if (w > 0) existingGroupWidthsOnSide.push(w);
      }
      const minExistingWidth =
        existingGroupWidthsOnSide.length > 0
          ? Math.max(minPaneWidth, Math.min(...existingGroupWidthsOnSide))
          : minPaneWidth;

      const stageSessionSnapshots = !targetIsIndependentSidebar
        ? listSessionGroups(dockviewApi.groups)
            .filter((group) => group.api.isVisible && group.api.width > 0)
            .map((group) => ({ group, width: Math.round(group.api.width) }))
        : [];

      const sameSidebarBeforeSnapshot =
        targetIsIndependentSidebar && existing && !isRowSplit(zone)
          ? captureSidebarGridSnapshot(dockviewApi)
          : null;

      const previousGroup = existing?.group;
      if (existing) {
        try {
          dockviewApi.removePanel(existing);
        } catch (error) {
          // A layout listener can remove the emptied group before Dockview
          // finishes removePanel, which throws. Keep going when the panel
          // itself is already gone so it can be placed again.
          if (dockviewApi.getPanel(panelId)) throw error;
        }
        if (
          previousGroup &&
          previousGroup.panels.length === 0 &&
          dockviewApi.groups.includes(previousGroup)
        ) {
          if (
            !hasIndependentSidebar &&
            previousGroup.id === GROUP_IDS.LEFT &&
            side === 'right'
          ) {
            setColumnVisible(
              dockviewApi,
              getLayoutArrangement(),
              previousGroup,
              false
            );
          } else if (
            targetIsIndependentSidebar
              ? dockviewApi.groups.length > 1
              : previousGroup.id !== GROUP_IDS.LEFT || hasIndependentSidebar
          ) {
            try {
              dockviewApi.removeGroup(previousGroup);
            } catch {
              // Ignore group removal failures.
            }
          }
        }
        if (sameSidebarBeforeSnapshot) {
          shrinkSidebarAfterColumnRemoval(
            dockviewApi,
            sidebarController,
            sameSidebarBeforeSnapshot
          );
        }
      }

      const visibleOthersOnSide = othersOnSide.filter(
        (panel) => panel.group.api.isVisible
      );
      const liveTargetPanel =
        targetPanel && dockviewApi.getPanel(targetPanel.id);
      const reference =
        (liveTargetPanel && liveTargetPanel.group.api.isVisible
          ? liveTargetPanel
          : undefined) ??
        visibleOthersOnSide
          .map((panel) => dockviewApi.getPanel(panel.id))
          .find(
            (panel): panel is NonNullable<typeof panel> =>
              panel !== undefined && panel.group.api.isVisible
          );

      if (!reference) {
        const hostGroup = targetIsIndependentSidebar
          ? ensureLeftDockGroup()
          : hasIndependentSidebar || side === 'right'
            ? ensureStageShellNavGroup(dockviewApi, side)
            : ensureLeftDockGroup();
        if (!hostGroup) return;

        const hostGroupElement = (hostGroup as { element?: HTMLElement })
          .element;
        hostGroupElement?.setAttribute('data-left-dock', 'true');
        hostGroupElement?.setAttribute('data-shell-nav-side', side);
        hostGroup.api.setConstraints({
          minimumWidth: MIN_LEFT_PANEL_WIDTH,
          minimumHeight: MIN_LEFT_PANEL_HEIGHT,
        });

        const created = dockviewApi.addPanel({
          id: panelId,
          component: panelId,
          title,
          position: { referenceGroup: hostGroup.id, direction: 'within' },
        });
        created.group.element?.setAttribute('data-left-dock', 'true');
        created.group.element?.setAttribute('data-shell-nav-side', side);
        created.group.api.setConstraints({
          minimumWidth: MIN_LEFT_PANEL_WIDTH,
          minimumHeight: MIN_LEFT_PANEL_HEIGHT,
        });

        if (
          targetIsIndependentSidebar ||
          hasIndependentSidebar ||
          side === 'right'
        ) {
          hostGroup.api.setVisible(true);
        } else {
          setColumnVisible(
            dockviewApi,
            getLayoutArrangement(),
            hostGroup,
            true
          );
        }
        finishLeftDockChange(undefined, dockviewApi);

        if (!targetIsIndependentSidebar) {
          const intendedWidth = Math.max(
            MIN_LEFT_PANEL_WIDTH,
            intendedDockColumnWidth(dockviewApi.width, 240)
          );
          const settleOppositeDock = () => {
            hostGroup.api.setConstraints({
              minimumWidth: MIN_LEFT_PANEL_WIDTH,
              minimumHeight: MIN_LEFT_PANEL_HEIGHT,
            });
            settleDockviewGroupWidths([
              ...stageSessionSnapshots.filter(({ group }) =>
                dockviewApi.groups.includes(group)
              ),
              { group: hostGroup, width: intendedWidth },
            ]);
          };
          settleOppositeDock();
          requestAnimationFrame(settleOppositeDock);
        }
        return;
      }

      const survivingGroups = Array.from(
        new Set(
          othersOnSide
            .map((panel) => dockviewApi.getPanel(panel.id)?.group)
            .filter((group): group is NonNullable<typeof group> =>
              Boolean(
                group &&
                  group.api.isVisible &&
                  dockviewApi.groups.includes(group)
              )
            )
        )
      );
      const survivingSnapshots = survivingGroups.map((group) => ({
        group,
        width: Math.max(
          minPaneWidth,
          measureGroupWidth(group) || minExistingWidth
        ),
        height: measureGroupHeight(group),
      }));

      const referenceGroup = reference.group;
      const refWidth = Math.max(
        minPaneWidth,
        measureGroupWidth(referenceGroup) || minExistingWidth
      );
      const refHeight = measureGroupHeight(referenceGroup);
      const horizontalPlacement = isRowSplit(zone);

      if (targetIsIndependentSidebar && horizontalPlacement) {
        const currentColumns = countHorizontalSidebarColumns(dockviewApi);
        const nextColumns = Math.max(2, currentColumns + 1);
        const maxDockWidth = MAX_SIDEBAR_WIDTH - WORKSPACE_ACTIVITY_RAIL_WIDTH;
        const requiredDockWidth = Math.min(
          maxDockWidth,
          nextColumns * MIN_LEFT_PANEL_WIDTH
        );
        const requiredSidebarWidth =
          WORKSPACE_ACTIVITY_RAIL_WIDTH + requiredDockWidth;
        const currentSidebarWidth =
          sidebarController?.getWidth?.() ??
          dockviewApi.width + WORKSPACE_ACTIVITY_RAIL_WIDTH;
        if (currentSidebarWidth < requiredSidebarWidth) {
          sidebarController?.setWidth?.(requiredSidebarWidth);
        }
        if (dockviewApi.width < requiredDockWidth && dockviewApi.height > 0) {
          try {
            dockviewApi.layout(requiredDockWidth, dockviewApi.height);
          } catch {
            // Ignore layout resize errors in test doubles.
          }
        }
      }

      const targetNewWidth = horizontalPlacement
        ? Math.max(
            minPaneWidth,
            targetIsIndependentSidebar
              ? Math.floor(Math.max(dockviewApi.width, refWidth * 2) / 2)
              : minExistingWidth
          )
        : refWidth;

      if (
        !targetIsIndependentSidebar &&
        !hasIndependentSidebar &&
        side === 'left'
      ) {
        const leftGroup = ensureLeftDockGroup();
        if (leftGroup) {
          setColumnVisible(
            dockviewApi,
            getLayoutArrangement(),
            leftGroup,
            true
          );
        }
      }

      const created = dockviewApi.addPanel({
        id: panelId,
        component: panelId,
        title,
        initialWidth: targetNewWidth,
        ...(!horizontalPlacement && refHeight > 0
          ? {
              initialHeight: Math.max(
                MIN_LEFT_PANEL_HEIGHT,
                Math.round(refHeight / 2)
              ),
            }
          : {}),
        position: {
          referencePanel: reference,
          direction: dropZoneToDirection(zone),
        },
      });
      created.group.element?.setAttribute('data-left-dock', 'true');
      created.group.element?.setAttribute('data-shell-nav-side', side);
      created.group.api.setConstraints({
        minimumWidth: MIN_LEFT_PANEL_WIDTH,
        minimumHeight: MIN_LEFT_PANEL_HEIGHT,
      });
      if (
        !created.group.id.startsWith(LEFT_GROUP_PREFIX) &&
        created.group.id !== GROUP_IDS.LEFT
      ) {
        assignDockviewGroupIdAndRole(
          dockviewApi,
          created.group,
          getNextLeftGroupId(dockviewApi),
          'left'
        );
      }

      finishLeftDockChange(undefined, dockviewApi);

      applyingLeftSplitRef.current = true;
      const applyPlacementSizes = () => {
        referenceGroup.api.setConstraints({
          minimumWidth: MIN_LEFT_PANEL_WIDTH,
          minimumHeight: MIN_LEFT_PANEL_HEIGHT,
        });
        created.group.api.setConstraints({
          minimumWidth: MIN_LEFT_PANEL_WIDTH,
          minimumHeight: MIN_LEFT_PANEL_HEIGHT,
        });
        if (horizontalPlacement) {
          if (targetIsIndependentSidebar) {
            const totalWidth = Math.max(
              MIN_LEFT_PANEL_WIDTH * 2,
              dockviewApi.width ||
                measureGroupWidth(referenceGroup) +
                  measureGroupWidth(created.group)
            );
            const halfWidth = Math.max(
              MIN_LEFT_PANEL_WIDTH,
              Math.floor(totalWidth / 2)
            );
            try {
              referenceGroup.api.setSize({ width: halfWidth });
              created.group.api.setSize({
                width: Math.max(MIN_LEFT_PANEL_WIDTH, totalWidth - halfWidth),
              });
            } catch {
              // Ignore width sizing errors in test doubles.
            }
          } else {
            settleDockviewGroupWidths([
              ...survivingSnapshots.map((snapshot) => ({
                group: snapshot.group,
                width: Math.max(MIN_LEFT_PANEL_WIDTH, snapshot.width),
              })),
              {
                group: created.group,
                width: Math.max(MIN_LEFT_PANEL_WIDTH, minExistingWidth),
              },
            ]);
          }
        } else {
          if (!targetIsIndependentSidebar) {
            settleDockviewGroupWidths([
              ...survivingSnapshots.map((snapshot) => ({
                group: snapshot.group,
                width: Math.max(
                  MIN_LEFT_PANEL_WIDTH,
                  snapshot.group === referenceGroup ? refWidth : snapshot.width
                ),
              })),
              {
                group: created.group,
                width: Math.max(MIN_LEFT_PANEL_WIDTH, refWidth),
              },
            ]);
          }
          const totalHeight =
            refHeight ||
            measureGroupHeight(referenceGroup) +
              measureGroupHeight(created.group);
          if (totalHeight > 0) {
            const halfHeight = Math.max(
              MIN_LEFT_PANEL_HEIGHT,
              Math.round(totalHeight / 2)
            );
            try {
              referenceGroup.api.setSize({ height: halfHeight });
              created.group.api.setSize({
                height: Math.max(
                  MIN_LEFT_PANEL_HEIGHT,
                  totalHeight - halfHeight
                ),
              });
            } catch {
              // Ignore height sizing errors in test doubles.
            }
          } else if (!targetIsIndependentSidebar && side === 'left') {
            applyLeftDockSplitSizes(dockviewApi, 'stack');
          }
        }
        applyLeftGroupHeaderHiding(dockviewApi);
      };

      applyPlacementSizes();
      if (
        !targetIsIndependentSidebar &&
        !hasIndependentSidebar &&
        side === 'left'
      ) {
        rebalanceLeftDockWidth(dockviewApi);
      }
      requestAnimationFrame(() => {
        applyPlacementSizes();
        if (
          !targetIsIndependentSidebar &&
          !hasIndependentSidebar &&
          side === 'left'
        ) {
          rebalanceLeftDockWidth(dockviewApi);
        }
        applyingLeftSplitRef.current = false;
      });
    },
    [
      apiRef,
      applyingLeftSplitRef,
      ensureLeftDockGroup,
      ensureStageShellNavGroup,
      finishLeftDockChange,
      shrinkSidebarAfterColumnRemoval,
      sidebarApiRef,
      workspaceSidebarControllerRef,
    ]
  );

  const swapLeftDockPanels = useCallback(
    (panelA: ActivityRailItemId, panelB: ActivityRailItemId) => {
      const candidates = [sidebarApiRef.current, apiRef.current].filter(
        (api, index, list): api is DockviewApi =>
          Boolean(api) && list.indexOf(api) === index
      );
      const targetApi = candidates.find(
        (api) => Boolean(api.getPanel(panelA)) && Boolean(api.getPanel(panelB))
      );
      if (!targetApi) return false;
      applyingLeftSplitRef.current = true;
      const swapped = performSwapLeftDockPanels(targetApi, panelA, panelB);
      if (swapped) {
        finishLeftDockChange(undefined, targetApi);
      }
      requestAnimationFrame(() => {
        applyingLeftSplitRef.current = false;
      });
      return swapped;
    },
    [apiRef, applyingLeftSplitRef, finishLeftDockChange, sidebarApiRef]
  );

  const resolveShellNavDropTarget = useCallback(
    (point: Point, sourcePanelId?: ActivityRailItemId) => {
      const sidebarApi = sidebarApiRef.current;
      const stageApi = apiRef.current;
      const dockviewApi = sidebarApi ?? stageApi;
      if (!dockviewApi) return null;
      return readShellNavDropTarget(
        dockviewApi,
        point,
        sourcePanelId,
        sidebarApi
          ? {
              independentSidebarSide:
                workspaceSidebarControllerRef.current?.getSide() ?? 'left',
              sidebarVisible:
                workspaceSidebarControllerRef.current?.isVisible() ?? true,
              stageApi,
            }
          : undefined
      );
    },
    [apiRef, sidebarApiRef, workspaceSidebarControllerRef]
  );

  const measureShellNavPanels = useCallback(() => {
    const sidebarApi = sidebarApiRef.current;
    const stageApi = apiRef.current;
    if (sidebarApi) {
      const sidebarVisible =
        workspaceSidebarControllerRef.current?.isVisible() ?? true;
      const sidebarSide =
        workspaceSidebarControllerRef.current?.getSide() ?? 'left';
      const primaryPanels = sidebarVisible
        ? readShellNavPanels(sidebarApi, { sideOverride: sidebarSide })
        : [];
      const stagePanels =
        stageApi && stageApi !== sidebarApi ? readShellNavPanels(stageApi) : [];
      return [...primaryPanels, ...stagePanels];
    }
    if (!stageApi) return [];
    return readShellNavPanels(stageApi);
  }, [apiRef, sidebarApiRef, workspaceSidebarControllerRef]);

  const measureLeftDock = useCallback(() => {
    const dockviewApi = sidebarApiRef.current ?? apiRef.current;
    if (!dockviewApi) return null;
    if (
      sidebarApiRef.current &&
      workspaceSidebarControllerRef.current &&
      !workspaceSidebarControllerRef.current.isVisible()
    ) {
      return null;
    }
    return measureLeftDockBox(dockviewApi);
  }, [apiRef, sidebarApiRef, workspaceSidebarControllerRef]);

  const isLeftDockSplit = useCallback(() => {
    const dockviewApi = sidebarApiRef.current ?? apiRef.current;
    if (!dockviewApi) return false;
    return readLeftDockSplit(dockviewApi);
  }, [apiRef, sidebarApiRef]);

  const unsplitLeftDock = useCallback(() => {
    const sidebarApi = sidebarApiRef.current;
    const dockviewApi = sidebarApi ?? apiRef.current;
    if (!dockviewApi) return;
    const beforeSnapshot =
      dockviewApi === sidebarApi
        ? captureSidebarGridSnapshot(dockviewApi)
        : null;
    if (!unsplitLeftDockKeepLeading(dockviewApi)) return;
    if (dockviewApi === sidebarApi) {
      shrinkSidebarAfterColumnRemoval(
        dockviewApi,
        workspaceSidebarControllerRef.current,
        beforeSnapshot
      );
    }
    finishLeftDockChange(undefined, dockviewApi);
  }, [
    apiRef,
    finishLeftDockChange,
    shrinkSidebarAfterColumnRemoval,
    sidebarApiRef,
    workspaceSidebarControllerRef,
  ]);

  const shared: LeftDockPlacementShared = {
    ensureLeftDockGroup,
    finishLeftDockChange,
    shrinkSidebarAfterColumnRemoval,
  };

  return {
    shared,
    placeLeftDockPanel,
    swapLeftDockPanels,
    resolveShellNavDropTarget,
    measureShellNavPanels,
    measureLeftDock,
    isLeftDockSplit,
    unsplitLeftDock,
  };
}
