import { useCallback } from 'react';
import type { DockviewApi } from 'dockview-react';
import { PANEL_IDS, useLayoutStore } from '@/stores/useLayoutStore';
import {
  clearTerminalShelf,
  markTerminalShelf,
  terminalShelfGroupId,
} from '@/lib/terminalShelf';
import {
  editorTerminalPanelId,
  isEditorTerminalPanelId,
} from '@/lib/workspaceTerminalTabs';
import { generateTerminalTabId } from '@/stores/useTerminalStore';
import {
  getNextEditorGroupId,
  isEditorGroup,
  isPlaceholderPanelId,
} from '@/utils/dockviewGroupPolicy';
import { getLayoutArrangement } from '@/lib/layoutArrangement';
import {
  isEditorColumnCrushed,
  restoreFlexibleEditorColumn,
  revealEditorColumnForTerminal,
} from '@/utils/dockviewEditorGroup';
import {
  addGroupBelowEditorGroups,
  terminalShelfHeight,
} from '@/utils/dockviewEditorSplit';
import {
  releaseLegacyTerminalZones,
  rememberTerminalShelfFromApi,
} from '@/utils/terminalZoneRelease';
import { getCanvasWorkspaceController } from '@/components/kanban/canvas/canvasWorkspaceBridge';
import type { DockviewCore, DockviewGroup } from './types';

export function useTerminalPanelActions(core: DockviewCore) {
  const {
    apiRef,
    getLeftGroup,
    getEditorGroups,
    normalizeEditorGroupIds,
    addPanelToActiveEditorGroup,
  } = core;

  const findTerminalShelf = useCallback((dockviewApi: DockviewApi) => {
    releaseLegacyTerminalZones(dockviewApi);
    rememberTerminalShelfFromApi(dockviewApi);
    const shelfId = terminalShelfGroupId();
    if (!shelfId) return undefined;
    const group = dockviewApi.getGroup(shelfId);
    if (!group || !isEditorGroup(group)) {
      clearTerminalShelf(shelfId);
      return undefined;
    }
    return group;
  }, []);

  const addShelfTerminal = useCallback(
    (dockviewApi: DockviewApi, group: DockviewGroup, shell?: string) => {
      const tabId = generateTerminalTabId();
      return dockviewApi.addPanel({
        id: editorTerminalPanelId(tabId),
        component: PANEL_IDS.TERMINAL,
        title: 'Terminal',
        renderer: 'onlyWhenVisible',
        params: {
          surface: 'editor',
          tabId,
          terminalShelf: true,
          ...(shell ? { shell } : {}),
        },
        position: { referenceGroup: group.id, direction: 'within' },
      });
    },
    []
  );

  const setTerminalVisibility = useCallback(
    (toggleExisting: boolean) => {
      const canvasController = getCanvasWorkspaceController();
      if (canvasController) {
        const tabId = generateTerminalTabId();
        canvasController.openOrFocusPanel({
          id: editorTerminalPanelId(tabId),
          component: PANEL_IDS.TERMINAL,
          title: 'Terminal',
          params: {
            surface: 'editor',
            tabId,
          },
        });
        return;
      }
      const dockviewApi = apiRef.current;
      if (!dockviewApi) return;

      const existing = findTerminalShelf(dockviewApi);
      if (existing) {
        const nextVisible = toggleExisting ? !existing.api.isVisible : true;
        existing.api.setVisible(nextVisible);
        markTerminalShelf(existing.id, nextVisible);
        if (!nextVisible) return;

        if (isEditorColumnCrushed(dockviewApi)) {
          const leftGroup = getLeftGroup(dockviewApi);
          restoreFlexibleEditorColumn(
            dockviewApi,
            getLayoutArrangement(),
            useLayoutStore.getState().rightPanelWidth,
            leftGroup?.api.isVisible ? leftGroup.api.width : undefined
          );
        }

        const terminal =
          existing.panels.find((panel) => isEditorTerminalPanelId(panel.id)) ??
          null;
        const panel = terminal ?? addShelfTerminal(dockviewApi, existing);
        panel.api.setActive();
        normalizeEditorGroupIds(dockviewApi);
        return;
      }

      const visibleEditors = getEditorGroups(dockviewApi).filter(
        (group) => group.api.isVisible
      );
      if (visibleEditors.length === 0) {
        const leftGroup = getLeftGroup(dockviewApi);
        const group = revealEditorColumnForTerminal(dockviewApi, {
          arrangement: getLayoutArrangement(),
          sessionWidth: useLayoutStore.getState().rightPanelWidth,
          dockWidth: leftGroup?.api.isVisible ? leftGroup.api.width : undefined,
        });
        if (!group) return;

        const tabId = generateTerminalTabId();
        const placeholders = group.panels.filter((panel) =>
          isPlaceholderPanelId(panel.id)
        );
        const panel = dockviewApi.addPanel({
          id: editorTerminalPanelId(tabId),
          component: PANEL_IDS.TERMINAL,
          title: 'Terminal',
          renderer: 'onlyWhenVisible',
          params: { surface: 'editor', tabId },
          position: { referenceGroup: group.id, direction: 'within' },
        });
        for (const placeholder of placeholders) {
          const current = dockviewApi.getPanel(placeholder.id);
          if (!current) continue;
          try {
            dockviewApi.removePanel(current);
          } catch {
            // Ignore placeholder cleanup while the column is appearing.
          }
        }
        panel.api.setActive();
        normalizeEditorGroupIds(dockviewApi);
        return;
      }

      if (!visibleEditors[0]?.panels[0]) return;

      const height = terminalShelfHeight(dockviewApi.height);
      let shelf: ReturnType<DockviewApi['addGroup']>;
      try {
        shelf = addGroupBelowEditorGroups(dockviewApi, visibleEditors, {
          id: getNextEditorGroupId(dockviewApi),
          height,
        });
      } catch {
        return;
      }

      shelf.api.setVisible(true);
      if (height > 0) {
        try {
          shelf.api.setSize({ height });
        } catch {
          // The initial split size still applies when setSize is early.
        }
      }
      markTerminalShelf(shelf.id, true);
      const panel = addShelfTerminal(dockviewApi, shelf);
      panel.api.setActive();
      normalizeEditorGroupIds(dockviewApi);
    },
    [
      addShelfTerminal,
      apiRef,
      findTerminalShelf,
      getEditorGroups,
      getLeftGroup,
      normalizeEditorGroupIds,
    ]
  );

  const openNewTerminal = useCallback(
    () => setTerminalVisibility(true),
    [setTerminalVisibility]
  );

  const showTerminal = useCallback(
    () => setTerminalVisibility(false),
    [setTerminalVisibility]
  );

  const openTerminalEditorTab = useCallback(
    (shell?: string, options?: { cwd?: string | null }) => {
      const tabId = generateTerminalTabId();
      const cwd = options?.cwd?.trim() || undefined;
      const canvasController = getCanvasWorkspaceController();
      if (canvasController) {
        canvasController.openOrFocusPanel({
          id: editorTerminalPanelId(tabId),
          component: PANEL_IDS.TERMINAL,
          title: shell || 'Terminal',
          params: {
            surface: 'editor',
            tabId,
            ...(shell ? { shell } : {}),
            ...(cwd ? { cwd } : {}),
          },
        });
        return;
      }
      const panel = addPanelToActiveEditorGroup(
        {
          id: editorTerminalPanelId(tabId),
          component: PANEL_IDS.TERMINAL,
          title: 'Terminal',
          params: {
            surface: 'editor',
            tabId,
            ...(shell ? { shell } : {}),
            ...(cwd ? { cwd } : {}),
          },
        },
        'active'
      );
      panel?.api.setActive();
    },
    [addPanelToActiveEditorGroup]
  );

  return {
    openNewTerminal,
    showTerminal,
    openTerminalEditorTab,
  };
}
