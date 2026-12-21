import type { MutableRefObject } from 'react';
import type { DockviewApi } from 'dockview-react';
import type {
  OpenDirectoryExplorerOptions,
  OpenFilePreviewOptions,
  OpenFilePreviewResult,
} from '@/types/panels';
import type { ActivityRailItemId } from '@/lib/activityRailOrder';
import type { WorkspaceSidebarSide } from '@/lib/workspaceSidebarState';
import type {
  ShellNavDropTarget,
  ShellNavPanelMeasurement,
} from '@/lib/leftDockPlacement';
import type { createLeftDockPanelLifecycle } from '@/lib/leftDockPanelLifecycle';
import type { LeftPanelDropZone, Point } from '@/lib/leftPanelSplit';
import type { EditorSplitDirection } from '@/utils/dockviewEditorSplit';
import type { SidebarGridSnapshot } from '@/components/layout/WorkspaceSidebar';

export type RevealInFileTreeOptions = {
  displayPath?: string | null;
  nodeType?: 'file' | 'folder';
};

export type AddPanelOptions = Omit<
  Parameters<DockviewApi['addPanel']>[0],
  'position' | 'floating'
>;

export interface WorkspaceSidebarController {
  isVisible: () => boolean;
  setVisible: (visible: boolean) => void;
  getSide: () => WorkspaceSidebarSide;
  setSide?: (side: WorkspaceSidebarSide) => void;
  toggleSide: () => void;
  getWidth?: () => number;
  setWidth?: (width: number) => void;
}

export interface OpenPluginPanelOptions {
  panelId?: string;
  title: string;
  pluginId: string;
  contributionId: string;
  icon?: string | null;
  activate?: boolean;
  multiInstance?: boolean;
  instance?: 'new' | 'focus';
  requestedUrl?: string | null;
  nativeTabId?: string | null;
  projectId?: string | null;
  parentNodeId?: string | null;
}

export interface OpenSessionTabOptions {
  sessionId: string;
  workspaceId: string;
  title?: string | null;
  agentId?: string | null;
  activate?: boolean;
  targetGroupId?: string | null;
}

export interface PanelActions {
  openOrFocusPanel: (
    panelId: string,
    title: string,
    params?: Record<string, unknown>
  ) => void;
  openSessionTab: (options: OpenSessionTabOptions) => void;
  openFilePreview: (
    filePath: string,
    options?: OpenFilePreviewOptions
  ) => OpenFilePreviewResult;
  renameFilePreviews: (oldPath: string, newPath: string) => void;
  openImagePreview: (
    imageUrl: string,
    options?: { title?: string | null }
  ) => void;
  openWebPreview: (url?: string | null) => void;
  canOpenWebPreview?: boolean;
  openDirectoryExplorer: (
    dirPath: string,
    options?: OpenDirectoryExplorerOptions
  ) => void;
  revealInFileTree: (path: string, options?: RevealInFileTreeOptions) => void;
  openDiffPreview: () => void;
  openDiffPreviewAtPath: (
    path: string,
    options?: OpenFilePreviewOptions & { title?: string }
  ) => void;
  openMergePanel: (params: {
    workspaceId: string;
    repoId: string;
    filePath: string;
  }) => void;
  openCommitDiff: () => void;
  openNewTerminal: () => void;
  openTerminalEditorTab: (
    shell?: string,
    options?: { cwd?: string | null }
  ) => void;
  showTerminal: () => void;
  toggleEditorArea: () => void;
  runInEditorGroup: (groupId: string, action: () => void) => void;
  splitEditorPanel: (
    panelId: string,
    direction: EditorSplitDirection
  ) => boolean;
  sortEditorGroupByName: (groupId: string) => void;
  openPanelInNewEditorGroup: (panelId: string) => boolean;
  canOpenPanelInNewEditorGroup: (panelId: string) => boolean;
  splitActiveEditor: () => boolean;
  canSplitActiveEditor: () => boolean;
  closePanel: (panelId: string) => void;
  toggleFileTree: () => void;
  showFileTree: () => void;
  toggleGitPanel: () => void;
  toggleSearchPanel: () => void;
  toggleSessionList: () => void;
  toggleBotsPanel: () => void;
  openWelcomeTab: () => void;
  autoArrangeLayout: () => void;
  toggleLeftSidebar: () => void;
  isLeftSidebarVisible: () => boolean;
  toggleWorkspaceSidebarSide: () => void;
  getWorkspaceSidebarSide: () => WorkspaceSidebarSide;
  toggleRightSidebar: () => void;
  isRightSidebarVisible: () => boolean;
  hasRightSidebarPanels: () => boolean;
  placeLeftDockPanel: (
    panelId: ActivityRailItemId,
    zone: LeftPanelDropZone,
    options?: {
      side?: 'left' | 'right';
      targetPanelId?: ActivityRailItemId;
    }
  ) => void;
  swapLeftDockPanels: (
    panelA: ActivityRailItemId,
    panelB: ActivityRailItemId
  ) => boolean;
  resolveShellNavDropTarget: (
    point: Point,
    sourcePanelId?: ActivityRailItemId
  ) => ShellNavDropTarget | null;
  measureShellNavPanels: () => ShellNavPanelMeasurement[];
  measureLeftDock: () => {
    x: number;
    y: number;
    width: number;
    height: number;
  } | null;
  isLeftDockSplit: () => boolean;
  unsplitLeftDock: () => void;
  isPanelOpen: (panelId: string) => boolean;
  focusKanban: () => void;
  openLogs: () => void;
  openNotes: () => void;
  openPluginPanel: (options: OpenPluginPanelOptions) => void;
  setDockviewApi: (api: DockviewApi | null) => void;
  setSidebarDockviewApi: (api: DockviewApi | null) => void;
  setWorkspaceSidebarController: (
    controller: WorkspaceSidebarController | null
  ) => void;
}

const noopPanelAction = () => {};
const noopFalsePanelAction = () => false;

export const NOOP_PANEL_ACTIONS: PanelActions = {
  openOrFocusPanel: noopPanelAction,
  openSessionTab: noopPanelAction,
  openFilePreview: () => 'opened' as const,
  renameFilePreviews: noopPanelAction,
  openImagePreview: noopPanelAction,
  openWebPreview: noopPanelAction,
  openDirectoryExplorer: noopPanelAction,
  revealInFileTree: noopPanelAction,
  openDiffPreview: noopPanelAction,
  openDiffPreviewAtPath: noopPanelAction,
  openMergePanel: noopPanelAction,
  openCommitDiff: noopPanelAction,
  openNewTerminal: noopPanelAction,
  openTerminalEditorTab: noopPanelAction,
  showTerminal: noopPanelAction,
  toggleEditorArea: noopPanelAction,
  runInEditorGroup: (_groupId, action) => action(),
  splitEditorPanel: noopFalsePanelAction,
  sortEditorGroupByName: noopPanelAction,
  openPanelInNewEditorGroup: noopFalsePanelAction,
  canOpenPanelInNewEditorGroup: noopFalsePanelAction,
  splitActiveEditor: noopFalsePanelAction,
  canSplitActiveEditor: noopFalsePanelAction,
  closePanel: noopPanelAction,
  toggleFileTree: noopPanelAction,
  showFileTree: noopPanelAction,
  toggleGitPanel: noopPanelAction,
  toggleSearchPanel: noopPanelAction,
  toggleSessionList: noopPanelAction,
  toggleBotsPanel: noopPanelAction,
  openWelcomeTab: noopPanelAction,
  autoArrangeLayout: noopPanelAction,
  toggleLeftSidebar: noopPanelAction,
  isLeftSidebarVisible: noopFalsePanelAction,
  toggleWorkspaceSidebarSide: noopPanelAction,
  getWorkspaceSidebarSide: () => 'left',
  toggleRightSidebar: noopPanelAction,
  isRightSidebarVisible: noopFalsePanelAction,
  hasRightSidebarPanels: noopFalsePanelAction,
  placeLeftDockPanel: noopPanelAction,
  swapLeftDockPanels: noopFalsePanelAction,
  resolveShellNavDropTarget: () => null,
  measureShellNavPanels: () => [],
  measureLeftDock: () => null,
  isLeftDockSplit: noopFalsePanelAction,
  unsplitLeftDock: noopPanelAction,
  isPanelOpen: noopFalsePanelAction,
  focusKanban: () => {},
  openLogs: noopPanelAction,
  openNotes: noopPanelAction,
  openPluginPanel: noopPanelAction,
  setDockviewApi: noopPanelAction,
  setSidebarDockviewApi: noopPanelAction,
  setWorkspaceSidebarController: noopPanelAction,
};

export type LeftDockPanelLifecycle = ReturnType<
  typeof createLeftDockPanelLifecycle
>;

export type DockviewGroup = NonNullable<ReturnType<DockviewApi['getGroup']>>;
export type DockviewGroupList = DockviewApi['groups'];

export interface DockviewCore {
  apiRef: MutableRefObject<DockviewApi | null>;
  sidebarApiRef: MutableRefObject<DockviewApi | null>;
  sidebarDockLifecycleRef: MutableRefObject<LeftDockPanelLifecycle | null>;
  leftDockLifecycleRef: MutableRefObject<LeftDockPanelLifecycle | null>;
  workspaceSidebarControllerRef: MutableRefObject<WorkspaceSidebarController | null>;
  applyingLeftSplitRef: MutableRefObject<boolean>;
  diffPreviewPanelQueueRef: MutableRefObject<string[]>;
  preferredEditorGroupIdRef: MutableRefObject<string | null>;
  dockviewEpoch: number;
  shellNavRevision: number;
  bumpShellNavRevision: () => void;
  setDockviewApi: (api: DockviewApi | null) => void;
  setSidebarDockviewApi: (api: DockviewApi | null) => void;
  setWorkspaceSidebarController: (
    controller: WorkspaceSidebarController | null
  ) => void;
  toggleWorkspaceSidebarSide: () => void;
  getWorkspaceSidebarSide: () => WorkspaceSidebarSide;
  getLeftGroup: (dockviewApi: DockviewApi) => DockviewGroup | undefined;
  getEditorGroups: (dockviewApi: DockviewApi) => DockviewGroupList;
  getRightGroup: (dockviewApi: DockviewApi) => DockviewGroup | undefined;
  normalizeEditorGroupIds: (dockviewApi: DockviewApi) => void;
  recreateWelcomeEditorGroup: () => DockviewGroup | undefined;
  getVisibleTabBarGroups: (dockviewApi: DockviewApi) => DockviewGroupList;
  getActiveEditorGroup: () => DockviewGroup | undefined;
  runInEditorGroup: (groupId: string, action: () => void) => void;
  addPanelToActiveEditorGroup: (
    options: AddPanelOptions,
    placement?: 'active' | 'least'
  ) => ReturnType<DockviewApi['addPanel']> | undefined;
}

export interface LeftDockPlacementShared {
  ensureLeftDockGroup: () => DockviewGroup | null;
  finishLeftDockChange: (
    zone?: LeftPanelDropZone,
    targetApi?: DockviewApi | null
  ) => void;
  shrinkSidebarAfterColumnRemoval: (
    sidebarApi: DockviewApi,
    sidebarController: { setWidth?: (width: number) => void } | null,
    beforeSnapshot: SidebarGridSnapshot | null
  ) => void;
}
