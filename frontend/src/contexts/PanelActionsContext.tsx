import {
  createContext,
  useContext,
  useMemo,
  type Context,
  type ReactNode,
} from 'react';
import {
  NOOP_PANEL_ACTIONS,
  type OpenSessionTabOptions,
  type PanelActions,
} from './panel-actions/types';
import { useDockviewCore } from './panel-actions/useDockviewCore';
import { useLeftDockPlacementActions } from './panel-actions/useLeftDockPlacementActions';
import { useSidebarToggleActions } from './panel-actions/useSidebarToggleActions';
import { useTerminalPanelActions } from './panel-actions/useTerminalPanelActions';
import { useEditorLayoutActions } from './panel-actions/useEditorLayoutActions';
import { useSessionAndGeneralPanelActions } from './panel-actions/useSessionAndGeneralPanelActions';
import { usePluginPanelActions } from './panel-actions/usePluginPanelActions';
import { usePreviewAndDiffPanelActions } from './panel-actions/usePreviewAndDiffPanelActions';

export { NOOP_PANEL_ACTIONS, type OpenSessionTabOptions, type PanelActions };

const GLOBAL_PANEL_ACTIONS_CONTEXT_KEY =
  '__DIMO_PANEL_ACTIONS_CONTEXT__' as const;

const globalPanelActionsScope = globalThis as typeof globalThis & {
  [GLOBAL_PANEL_ACTIONS_CONTEXT_KEY]?: Context<PanelActions | null>;
};

export const PanelActionsContext: Context<PanelActions | null> =
  globalPanelActionsScope[GLOBAL_PANEL_ACTIONS_CONTEXT_KEY] ??
  (globalPanelActionsScope[GLOBAL_PANEL_ACTIONS_CONTEXT_KEY] =
    createContext<PanelActions | null>(null));

export function PanelActionsProvider({ children }: { children: ReactNode }) {
  const core = useDockviewCore();
  const leftDockPlacement = useLeftDockPlacementActions(core);
  const sidebarToggles = useSidebarToggleActions(
    core,
    leftDockPlacement.shared
  );
  const terminalActions = useTerminalPanelActions(core);
  const editorLayoutActions = useEditorLayoutActions(core);
  const sessionAndGeneralActions = useSessionAndGeneralPanelActions(core, {
    openNewTerminal: terminalActions.openNewTerminal,
    toggleFileTree: sidebarToggles.toggleFileTree,
    toggleGitPanel: sidebarToggles.toggleGitPanel,
    toggleSearchPanel: sidebarToggles.toggleSearchPanel,
    toggleSessionList: sidebarToggles.toggleSessionList,
    toggleBotsPanel: sidebarToggles.toggleBotsPanel,
  });
  const pluginActions = usePluginPanelActions(core);
  const previewAndDiffActions = usePreviewAndDiffPanelActions(core, {
    showFileTree: sidebarToggles.showFileTree,
    openOrFocusPanel: sessionAndGeneralActions.openOrFocusPanel,
  });

  const {
    runInEditorGroup,
    toggleWorkspaceSidebarSide,
    getWorkspaceSidebarSide,
    setDockviewApi,
    setSidebarDockviewApi,
    setWorkspaceSidebarController,
  } = core;
  const {
    placeLeftDockPanel,
    swapLeftDockPanels,
    resolveShellNavDropTarget,
    measureShellNavPanels,
    measureLeftDock,
    isLeftDockSplit,
    unsplitLeftDock,
  } = leftDockPlacement;
  const {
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
  } = sidebarToggles;
  const { openNewTerminal, openTerminalEditorTab, showTerminal } =
    terminalActions;
  const {
    toggleEditorArea,
    splitEditorPanel,
    sortEditorGroupByName,
    openPanelInNewEditorGroup,
    canOpenPanelInNewEditorGroup,
    splitActiveEditor,
    canSplitActiveEditor,
    closePanel,
    openWelcomeTab,
    autoArrangeLayout,
  } = editorLayoutActions;
  const {
    openOrFocusPanel,
    openSessionTab,
    isPanelOpen,
    focusKanban,
    openLogs,
    openNotes,
  } = sessionAndGeneralActions;
  const { openPluginPanel, openWebPreview, canOpenWebPreview } = pluginActions;
  const {
    openFilePreview,
    renameFilePreviews,
    openImagePreview,
    openDirectoryExplorer,
    revealInFileTree,
    openDiffPreview,
    openDiffPreviewAtPath,
    openMergePanel,
    openCommitDiff,
  } = previewAndDiffActions;

  const value = useMemo<PanelActions>(() => {
    return {
      openOrFocusPanel,
      openSessionTab,
      openFilePreview,
      renameFilePreviews,
      openImagePreview,
      openWebPreview,
      canOpenWebPreview,
      openDirectoryExplorer,
      revealInFileTree,
      openDiffPreview,
      openDiffPreviewAtPath,
      openMergePanel,
      openCommitDiff,
      openNewTerminal,
      openTerminalEditorTab,
      showTerminal,
      toggleEditorArea,
      runInEditorGroup,
      splitEditorPanel,
      sortEditorGroupByName,
      openPanelInNewEditorGroup,
      canOpenPanelInNewEditorGroup,
      splitActiveEditor,
      canSplitActiveEditor,
      closePanel,
      toggleFileTree,
      showFileTree,
      toggleGitPanel,
      toggleSearchPanel,
      toggleSessionList,
      toggleBotsPanel,
      openWelcomeTab,
      autoArrangeLayout,
      toggleLeftSidebar,
      isLeftSidebarVisible,
      toggleWorkspaceSidebarSide,
      getWorkspaceSidebarSide,
      toggleRightSidebar,
      isRightSidebarVisible,
      hasRightSidebarPanels,
      placeLeftDockPanel,
      swapLeftDockPanels,
      resolveShellNavDropTarget,
      measureShellNavPanels,
      measureLeftDock,
      isLeftDockSplit,
      unsplitLeftDock,
      isPanelOpen,
      focusKanban,
      openLogs,
      openNotes,
      openPluginPanel,
      setDockviewApi,
      setSidebarDockviewApi,
      setWorkspaceSidebarController,
    };
  }, [
    canOpenPanelInNewEditorGroup,
    canSplitActiveEditor,
    closePanel,
    focusKanban,
    isPanelOpen,
    openCommitDiff,
    openDiffPreview,
    openDiffPreviewAtPath,
    openMergePanel,
    openFilePreview,
    renameFilePreviews,
    openImagePreview,
    openWebPreview,
    canOpenWebPreview,
    openDirectoryExplorer,
    revealInFileTree,
    openLogs,
    openNewTerminal,
    openTerminalEditorTab,
    showTerminal,
    runInEditorGroup,
    splitEditorPanel,
    sortEditorGroupByName,
    openNotes,
    openPluginPanel,
    openOrFocusPanel,
    openSessionTab,
    openPanelInNewEditorGroup,
    setDockviewApi,
    setSidebarDockviewApi,
    setWorkspaceSidebarController,
    splitActiveEditor,
    toggleEditorArea,
    toggleFileTree,
    showFileTree,
    toggleGitPanel,
    toggleSearchPanel,
    toggleSessionList,
    toggleBotsPanel,
    openWelcomeTab,
    autoArrangeLayout,
    toggleLeftSidebar,
    isLeftSidebarVisible,
    toggleWorkspaceSidebarSide,
    getWorkspaceSidebarSide,
    toggleRightSidebar,
    isRightSidebarVisible,
    hasRightSidebarPanels,
    placeLeftDockPanel,
    swapLeftDockPanels,
    resolveShellNavDropTarget,
    measureShellNavPanels,
    measureLeftDock,
    isLeftDockSplit,
    unsplitLeftDock,
  ]);

  return (
    <PanelActionsContext.Provider value={value}>
      {children}
    </PanelActionsContext.Provider>
  );
}

export function usePanelActionsContext(): PanelActions {
  return useContext(PanelActionsContext) ?? NOOP_PANEL_ACTIONS;
}

export function useOptionalPanelActionsContext(): PanelActions | null {
  return useContext(PanelActionsContext);
}
