import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  type RefObject,
} from 'react';
import {
  DockviewReact,
  type DockviewApi,
  type DockviewReadyEvent,
} from 'dockview-react';
import { useTranslation } from 'react-i18next';
import {
  WorkspaceDockviewTab,
  panelComponents,
} from '@/components/layout/panels/PanelRegistry';
import { WorkspaceActivityRail } from '@/components/layout/WorkspaceActivityRail';
import { installSidebarHorizontalSashResize } from '@/components/layout/workspaceSidebarHorizontalSash';
import { setDockviewGroupRole } from '@/utils/dockviewGroupRole';
import { applyLeftGroupHeaderHiding } from '@/utils/dockviewHelpers';
import { installDockviewPointerTabDnd } from '@/utils/dockviewPointerTabDnd';
import { listLeftDockGroups } from '@/utils/dockviewGroupPolicy';
import {
  ACTIVITY_RAIL_ITEMS,
  ACTIVITY_RAIL_PANEL_TITLES,
  type ActivityRailItemId,
} from '@/lib/activityRailOrder';
import {
  MAX_SIDEBAR_WIDTH,
  MIN_SIDEBAR_PANEL_HEIGHT,
  MIN_SIDEBAR_PANEL_WIDTH,
  WORKSPACE_ACTIVITY_RAIL_WIDTH,
  type WorkspaceSidebarSide,
} from '@/lib/workspaceSidebarState';
import { Orientation, type SerializedDockview } from 'dockview-core';
import '@/styles/dockview-ayu.css';

type SerializedSidebarGridNode =
  | {
      type: 'branch';
      size?: number;
      data?: SerializedSidebarGridNode[];
    }
  | {
      type: 'leaf';
      size?: number;
      visible?: boolean;
      data?: {
        id?: string;
        views?: string[];
        activeView?: string;
      };
    };

function serializedSidebarNodesStructurallyEqual(
  left: SerializedSidebarGridNode | undefined,
  right: SerializedSidebarGridNode | undefined
): boolean {
  if (!left || !right || left.type !== right.type) return false;
  if (left.type === 'leaf' && right.type === 'leaf') {
    const leftViews = left.data?.views ?? [];
    const rightViews = right.data?.views ?? [];
    if (leftViews.length !== rightViews.length) return false;
    for (let i = 0; i < leftViews.length; i += 1) {
      if (leftViews[i] !== rightViews[i]) return false;
    }
    const leftActive = left.data?.activeView ?? leftViews[0];
    const rightActive = right.data?.activeView ?? rightViews[0];
    if (leftActive !== rightActive) return false;
    return (left.visible !== false) === (right.visible !== false);
  }
  if (left.type === 'branch' && right.type === 'branch') {
    const leftChildren = left.data ?? [];
    const rightChildren = right.data ?? [];
    if (leftChildren.length !== rightChildren.length) return false;
    for (let i = 0; i < leftChildren.length; i += 1) {
      if (
        !serializedSidebarNodesStructurallyEqual(
          leftChildren[i],
          rightChildren[i]
        )
      ) {
        return false;
      }
    }
    return true;
  }
  return false;
}

export function sidebarLayoutsStructurallyEqual(
  left: SerializedDockview | null | undefined,
  right: SerializedDockview | null | undefined
): boolean {
  if (!left?.grid?.root || !right?.grid?.root) return false;
  if (left.grid.orientation !== right.grid.orientation) return false;
  return serializedSidebarNodesStructurallyEqual(
    left.grid.root as unknown as SerializedSidebarGridNode,
    right.grid.root as unknown as SerializedSidebarGridNode
  );
}

export interface SidebarGridSnapshot {
  root: SerializedSidebarGridNode;
  orientation: 'HORIZONTAL' | 'VERTICAL';
  groupWidths: Map<string, number>;
  dockWidth: number;
  columnCount: number;
}

function measureSidebarGridSubtree(
  node: SerializedSidebarGridNode | undefined,
  orientation: 'HORIZONTAL' | 'VERTICAL',
  visibleGroupIds: ReadonlySet<string>,
  groupWidths: ReadonlyMap<string, number>
): { columns: number; width: number } {
  if (!node) return { columns: 0, width: 0 };
  if (node.type === 'leaf') {
    const id = node.data?.id;
    if (!id || !visibleGroupIds.has(id)) {
      return { columns: 0, width: 0 };
    }
    const width =
      groupWidths.get(id) ??
      (orientation === 'HORIZONTAL' && typeof node.size === 'number'
        ? node.size
        : 0);
    return { columns: 1, width: Math.max(0, width) };
  }
  if (node.type === 'branch' && Array.isArray(node.data)) {
    const childOrientation =
      orientation === 'HORIZONTAL' ? 'VERTICAL' : 'HORIZONTAL';
    const children = node.data
      .map((child) =>
        measureSidebarGridSubtree(
          child,
          childOrientation,
          visibleGroupIds,
          groupWidths
        )
      )
      .filter((child) => child.columns > 0);
    if (children.length === 0) return { columns: 0, width: 0 };
    if (orientation === 'HORIZONTAL') {
      return {
        columns: children.reduce((sum, child) => sum + child.columns, 0),
        width: children.reduce((sum, child) => sum + child.width, 0),
      };
    }
    return {
      columns: Math.max(...children.map((child) => child.columns)),
      width: Math.max(...children.map((child) => child.width)),
    };
  }
  return { columns: 0, width: 0 };
}

export function captureSidebarGridSnapshot(
  api: DockviewApi | null | undefined
): SidebarGridSnapshot | null {
  if (!api || typeof api.toJSON !== 'function') return null;
  let serialized: SerializedDockview;
  try {
    serialized = api.toJSON();
  } catch {
    return null;
  }
  const root = serialized?.grid?.root as SerializedSidebarGridNode | undefined;
  if (!root) return null;

  const orientation: 'HORIZONTAL' | 'VERTICAL' =
    serialized.grid.orientation === Orientation.VERTICAL
      ? 'VERTICAL'
      : 'HORIZONTAL';
  const visibleGroupIds = new Set<string>();
  const groupWidths = new Map<string, number>();
  for (const group of api.groups) {
    if (!group.api.isVisible || group.panels.length === 0) continue;
    visibleGroupIds.add(group.id);
    const width =
      group.api.width || group.element?.getBoundingClientRect().width || 0;
    if (width > 0) {
      groupWidths.set(group.id, Math.round(width));
    }
  }
  const measured = measureSidebarGridSubtree(
    root,
    orientation,
    visibleGroupIds,
    groupWidths
  );
  return {
    root,
    orientation,
    groupWidths,
    dockWidth: measured.width,
    columnCount: Math.max(1, measured.columns),
  };
}

export function projectSurvivingSidebarLayout(
  snapshot: SidebarGridSnapshot,
  survivingGroupIds: ReadonlySet<string>
): {
  columnCount: number;
  dockWidth: number;
  survivingWidths: Array<{ groupId: string; width: number }>;
} {
  const measured = measureSidebarGridSubtree(
    snapshot.root,
    snapshot.orientation,
    survivingGroupIds,
    snapshot.groupWidths
  );
  const survivingWidths: Array<{ groupId: string; width: number }> = [];
  for (const groupId of survivingGroupIds) {
    const width = snapshot.groupWidths.get(groupId);
    if (width && width > 0) {
      survivingWidths.push({ groupId, width });
    }
  }
  return {
    columnCount: measured.columns,
    dockWidth: measured.width,
    survivingWidths,
  };
}

export function countHorizontalSidebarColumns(
  api: DockviewApi | null | undefined
): number {
  if (!api) return 1;
  const visibleGroups = api.groups.filter(
    (group) => group.api.isVisible && group.panels.length > 0
  );
  if (visibleGroups.length <= 1) return 1;

  const snapshot = captureSidebarGridSnapshot(api);
  if (snapshot) {
    return snapshot.columnCount;
  }

  const columnLefts: number[] = [];
  for (const group of visibleGroups) {
    const rect = group.element?.getBoundingClientRect();
    if (!rect || rect.width < 1) continue;
    const matched = columnLefts.some((left) => Math.abs(left - rect.left) <= 8);
    if (!matched) {
      columnLefts.push(rect.left);
    }
  }
  if (columnLefts.length > 0) {
    return columnLefts.length;
  }

  // Fallback for mock Dockview APIs without toJSON() or DOM layout rects.
  const totalWidth = visibleGroups.reduce(
    (sum, group) => sum + Math.max(0, group.api.width),
    0
  );
  if (api.width > 0 && totalWidth > api.width + 8) {
    return Math.max(
      1,
      Math.min(
        visibleGroups.length,
        Math.round(totalWidth / Math.max(1, api.width))
      )
    );
  }
  return 1;
}

export function inferRestoredStageDockSide(
  api: DockviewApi,
  dockGroup: DockviewApi['groups'][number],
  fallbackSide: WorkspaceSidebarSide
): WorkspaceSidebarSide {
  const dockGroupSet = new Set(listLeftDockGroups(api.groups));
  const stageGroups = api.groups.filter(
    (group) =>
      group !== dockGroup &&
      !dockGroupSet.has(group) &&
      group.api.isVisible &&
      group.panels.length > 0
  );
  const dockRect = dockGroup.element?.getBoundingClientRect();
  if (dockRect && dockRect.width > 0) {
    for (const stageGroup of stageGroups) {
      const stageRect = stageGroup.element?.getBoundingClientRect();
      if (stageRect && stageRect.width > 0) {
        return dockRect.left + dockRect.width / 2 >
          stageRect.left + stageRect.width / 2
          ? 'right'
          : 'left';
      }
    }
  }
  try {
    const serialized = api.toJSON();
    const leafOrder: string[] = [];
    const visit = (node: SerializedSidebarGridNode | undefined) => {
      if (!node) return;
      if (node.type === 'leaf' && node.data?.id) {
        leafOrder.push(node.data.id);
        return;
      }
      if (node.type === 'branch' && Array.isArray(node.data)) {
        node.data.forEach(visit);
      }
    };
    visit(serialized?.grid?.root as SerializedSidebarGridNode | undefined);
    const dockIdx = leafOrder.indexOf(dockGroup.id);
    const stageIndices = stageGroups
      .map((group) => leafOrder.indexOf(group.id))
      .filter((idx) => idx >= 0);
    if (dockIdx >= 0 && stageIndices.length > 0) {
      return dockIdx < Math.min(...stageIndices) ? 'left' : 'right';
    }
  } catch {
    // Fall back to caller-supplied side.
  }
  return fallbackSide;
}

export function migrateStageShellPanelsToSidebar(
  stageApi: DockviewApi,
  sidebarApi: DockviewApi,
  options?: {
    onlySide?: WorkspaceSidebarSide;
    controller?: {
      setVisible?: (visible: boolean) => void;
      getWidth?: () => number;
      setWidth?: (width: number) => void;
    } | null;
  }
): number {
  if (stageApi === sidebarApi) return 0;

  const onlySide = options?.onlySide;
  const controller = options?.controller ?? null;
  const stageShellGroups = listLeftDockGroups(stageApi.groups)
    .filter((group) => {
      if (group.panels.length === 0) return false;
      if (!onlySide) return true;
      const attrSide = group.element?.getAttribute('data-shell-nav-side');
      const groupSide: WorkspaceSidebarSide =
        attrSide === 'left' || attrSide === 'right'
          ? attrSide
          : inferRestoredStageDockSide(stageApi, group, 'left');
      return groupSide === onlySide;
    })
    .sort((a, b) => {
      const aLeft = a.element?.getBoundingClientRect().left ?? 0;
      const bLeft = b.element?.getBoundingClientRect().left ?? 0;
      return aLeft - bLeft;
    });

  if (stageShellGroups.length === 0) return 0;

  const panelsToMove: Array<{ id: ActivityRailItemId; wasVisible: boolean }> =
    [];
  for (const group of stageShellGroups) {
    const wasVisible = group.api.isVisible;
    for (const panel of [...group.panels]) {
      if (ACTIVITY_RAIL_ITEMS.includes(panel.id as ActivityRailItemId)) {
        panelsToMove.push({
          id: panel.id as ActivityRailItemId,
          wasVisible,
        });
      }
      try {
        stageApi.removePanel(panel);
      } catch {
        // Ignore removal failures if already detached.
      }
    }
    if (group.panels.length === 0 && stageApi.groups.includes(group)) {
      try {
        stageApi.removeGroup(group);
      } catch {
        // Ignore group removal failures.
      }
    }
  }

  applyLeftGroupHeaderHiding(stageApi);
  if (panelsToMove.length === 0) return 0;

  const hadVisibleMovedPanel = panelsToMove.some((item) => item.wasVisible);
  const existingVisiblePanels = sidebarApi.panels.filter(
    (panel) => panel.group?.api.isVisible
  );
  let anchorPanel =
    existingVisiblePanels[existingVisiblePanels.length - 1] ??
    sidebarApi.panels[sidebarApi.panels.length - 1];

  let addedCount = 0;
  let addedColumns = 0;
  for (const item of panelsToMove) {
    if (sidebarApi.getPanel(item.id)) continue;
    const title = ACTIVITY_RAIL_PANEL_TITLES[item.id] ?? item.id;
    let created;
    if (anchorPanel) {
      created = sidebarApi.addPanel({
        id: item.id,
        component: item.id,
        title,
        position: { referencePanel: anchorPanel, direction: 'right' },
      });
      addedColumns += 1;
    } else {
      let hostGroup = sidebarApi.groups[0];
      if (!hostGroup) {
        hostGroup = sidebarApi.addGroup({
          id: 'group-sidebar',
          direction: 'right',
          hideHeader: true,
          constraints: {
            minimumWidth: MIN_SIDEBAR_PANEL_WIDTH,
            minimumHeight: MIN_SIDEBAR_PANEL_HEIGHT,
          },
        });
      }
      created = sidebarApi.addPanel({
        id: item.id,
        component: item.id,
        title,
        position: { referenceGroup: hostGroup.id, direction: 'within' },
      });
    }
    setDockviewGroupRole(created.group, 'left');
    created.group.header.hidden = true;
    created.group.element?.setAttribute('data-left-dock', 'true');
    created.group.element?.classList.add('dv-header-hidden');
    created.group.api.setConstraints({
      minimumWidth: MIN_SIDEBAR_PANEL_WIDTH,
      minimumHeight: MIN_SIDEBAR_PANEL_HEIGHT,
    });
    created.group.api.setVisible(true);
    anchorPanel = created;
    addedCount += 1;
  }

  if (hadVisibleMovedPanel) {
    controller?.setVisible?.(true);
  }
  const columns = Math.max(
    countHorizontalSidebarColumns(sidebarApi),
    addedColumns > 0
      ? addedColumns + (existingVisiblePanels.length > 0 ? 1 : 0)
      : 1
  );
  const maxDockWidth = MAX_SIDEBAR_WIDTH - WORKSPACE_ACTIVITY_RAIL_WIDTH;
  const requiredDockWidth = Math.min(
    maxDockWidth,
    columns * MIN_SIDEBAR_PANEL_WIDTH
  );
  const requiredSidebarWidth =
    WORKSPACE_ACTIVITY_RAIL_WIDTH + requiredDockWidth;
  const currentWidth =
    controller?.getWidth?.() ??
    sidebarApi.width + WORKSPACE_ACTIVITY_RAIL_WIDTH;
  if (currentWidth < requiredSidebarWidth) {
    controller?.setWidth?.(requiredSidebarWidth);
  }
  if (sidebarApi.width < requiredDockWidth && sidebarApi.height > 0) {
    try {
      sidebarApi.layout(requiredDockWidth, sidebarApi.height);
    } catch {
      // Ignore layout resize failures in test doubles.
    }
  }
  applyLeftGroupHeaderHiding(sidebarApi);
  return addedCount;
}

interface WorkspaceSidebarProps {
  projectKey?: string;
  side: WorkspaceSidebarSide;
  width: number;
  visible: boolean;
  mode: 'workspace' | 'kanban';
  isEditorAreaVisible: boolean;
  initialLayout: SerializedDockview | null;
  suppressLayoutPersistRef?: RefObject<boolean>;
  onToggleEditorArea: () => void;
  onReady: (api: DockviewApi) => void;
  onDispose: () => void;
  onLayoutChange: (layout: SerializedDockview) => void;
  onResizeStart?: () => void;
  onWidthChange?: (width: number) => void;
  onResizeEnd?: (width: number) => void;
}

function markSidebarGroup(group: DockviewApi['groups'][number]) {
  setDockviewGroupRole(group, 'left');
  group.header.hidden = true;
  group.element?.setAttribute('data-left-dock', 'true');
  group.element?.classList.add('dv-header-hidden');
  group.api.setConstraints({
    minimumWidth: MIN_SIDEBAR_PANEL_WIDTH,
    minimumHeight: MIN_SIDEBAR_PANEL_HEIGHT,
  });
}

export function WorkspaceSidebar({
  projectKey,
  side,
  width,
  visible,
  mode,
  isEditorAreaVisible,
  initialLayout,
  suppressLayoutPersistRef,
  onToggleEditorArea,
  onReady,
  onDispose,
  onLayoutChange,
  onResizeStart,
  onWidthChange,
  onResizeEnd,
}: WorkspaceSidebarProps) {
  const { t } = useTranslation('panels');
  const isPanelVisible = mode === 'workspace' && visible;
  const sideRef = useRef(side);
  sideRef.current = side;
  const modeRef = useRef(mode);
  modeRef.current = mode;
  const projectKeyRef = useRef(projectKey);
  projectKeyRef.current = projectKey;
  const initialLayoutRef = useRef(initialLayout);
  initialLayoutRef.current = initialLayout;
  const isPanelVisibleRef = useRef(isPanelVisible);
  isPanelVisibleRef.current = isPanelVisible;
  const onLayoutChangeRef = useRef(onLayoutChange);
  onLayoutChangeRef.current = onLayoutChange;
  const onResizeStartRef = useRef(onResizeStart);
  onResizeStartRef.current = onResizeStart;
  const onWidthChangeRef = useRef(onWidthChange);
  onWidthChangeRef.current = onWidthChange;
  const onResizeEndRef = useRef(onResizeEnd);
  onResizeEndRef.current = onResizeEnd;
  const sidebarApiRef = useRef<DockviewApi | null>(null);
  const layoutDisposableRef = useRef<{ dispose: () => void } | null>(null);
  const dockviewRootRef = useRef<HTMLDivElement | null>(null);
  const isApplyingProjectLayoutRef = useRef(false);
  const lastAppliedProjectKeyRef = useRef<string | undefined>(projectKey);

  const addDefaultFileTreePanel = useCallback(
    (api: DockviewApi) => {
      const group = api.addGroup({
        id: 'group-sidebar',
        direction: 'right',
        hideHeader: true,
        constraints: {
          minimumWidth: MIN_SIDEBAR_PANEL_WIDTH,
          minimumHeight: MIN_SIDEBAR_PANEL_HEIGHT,
        },
      });
      markSidebarGroup(group);
      api.addPanel({
        id: 'file-tree',
        component: 'file-tree',
        title: t('panelRegistry.fileTree', { defaultValue: 'Files' }),
        renderer: 'onlyWhenVisible',
        position: { referenceGroup: group.id, direction: 'within' },
      });
    },
    [t]
  );

  useEffect(() => {
    const root = dockviewRootRef.current;
    if (!root) return;
    const disposable = installDockviewPointerTabDnd(root);
    const sashResizeDisposable = installSidebarHorizontalSashResize({
      rootElement: root,
      getApi: () => sidebarApiRef.current,
      getSide: () => sideRef.current,
      onResizeStart: () => onResizeStartRef.current?.(),
      onWidthChange: (nextWidth) => onWidthChangeRef.current?.(nextWidth),
      onResizeEnd: (finalWidth) => onResizeEndRef.current?.(finalWidth),
    });
    const preventGroupDrag = (event: PointerEvent) => {
      if (
        event.target instanceof Element &&
        event.target.closest('.dv-void-container')
      ) {
        event.preventDefault();
      }
    };
    root.addEventListener('pointerdown', preventGroupDrag, true);
    return () => {
      sashResizeDisposable.dispose();
      disposable.dispose();
      root.removeEventListener('pointerdown', preventGroupDrag, true);
    };
  }, []);

  useEffect(
    () => () => {
      sidebarApiRef.current = null;
      layoutDisposableRef.current?.dispose();
      layoutDisposableRef.current = null;
      onDispose();
    },
    [onDispose]
  );

  useLayoutEffect(() => {
    if (lastAppliedProjectKeyRef.current === projectKey) return;
    lastAppliedProjectKeyRef.current = projectKey;

    const api = sidebarApiRef.current;
    if (!api) return;

    if (initialLayout) {
      let currentSerialized: SerializedDockview | null = null;
      try {
        currentSerialized = api.toJSON();
      } catch {
        currentSerialized = null;
      }
      if (sidebarLayoutsStructurallyEqual(currentSerialized, initialLayout)) {
        api.groups.forEach(markSidebarGroup);
        applyLeftGroupHeaderHiding(api);
        return;
      }
      isApplyingProjectLayoutRef.current = true;
      try {
        api.fromJSON(initialLayout);
      } catch {
        // Fall back to default layout below if restoration fails.
      } finally {
        if (api.panels.length === 0 && isPanelVisible) {
          addDefaultFileTreePanel(api);
        } else {
          api.groups.forEach(markSidebarGroup);
        }
        applyLeftGroupHeaderHiding(api);
        isApplyingProjectLayoutRef.current = false;
      }
      return;
    }

    const isAlreadyDefaultFileTree =
      api.groups.length === 1 &&
      api.panels.length === 1 &&
      api.panels[0]?.id === 'file-tree';
    if (isAlreadyDefaultFileTree) {
      api.groups.forEach(markSidebarGroup);
      applyLeftGroupHeaderHiding(api);
      return;
    }

    isApplyingProjectLayoutRef.current = true;
    try {
      for (const panel of [...api.panels]) {
        try {
          api.removePanel(panel);
        } catch {
          // Ignore removal failures if already detached.
        }
      }
      for (const group of [...api.groups]) {
        try {
          api.removeGroup(group);
        } catch {
          // Ignore group removal failures.
        }
      }
      addDefaultFileTreePanel(api);
      applyLeftGroupHeaderHiding(api);
    } finally {
      isApplyingProjectLayoutRef.current = false;
    }
  }, [addDefaultFileTreePanel, initialLayout, isPanelVisible, projectKey]);

  const handleReady = (event: DockviewReadyEvent) => {
    const api = event.api;
    sidebarApiRef.current = api;
    lastAppliedProjectKeyRef.current = projectKeyRef.current;
    const layoutToRestore = initialLayoutRef.current;
    if (layoutToRestore) {
      try {
        api.fromJSON(layoutToRestore);
      } catch {
        // Fall back to the default file-tree panel.
      }
    }
    if (
      api.panels.length === 0 &&
      (layoutToRestore === null || isPanelVisibleRef.current)
    ) {
      addDefaultFileTreePanel(api);
    } else {
      api.groups.forEach(markSidebarGroup);
    }
    applyLeftGroupHeaderHiding(api);
    let settleDividerFrame: number | null = null;
    if (typeof requestAnimationFrame === 'function') {
      settleDividerFrame = requestAnimationFrame(() => {
        settleDividerFrame = null;
        api.groups.forEach(markSidebarGroup);
        applyLeftGroupHeaderHiding(api);
      });
    }
    const addGroupDisposable = api.onDidAddGroup((group) => {
      markSidebarGroup(group);
      applyLeftGroupHeaderHiding(api);
    });
    const layoutDisposable = api.onDidLayoutChange(() => {
      api.groups.forEach(markSidebarGroup);
      applyLeftGroupHeaderHiding(api);
      if (modeRef.current !== 'workspace') return;
      if (suppressLayoutPersistRef?.current) return;
      if (isApplyingProjectLayoutRef.current) return;
      onLayoutChangeRef.current(api.toJSON());
    });
    layoutDisposableRef.current = {
      dispose: () => {
        if (
          settleDividerFrame !== null &&
          typeof cancelAnimationFrame === 'function'
        ) {
          cancelAnimationFrame(settleDividerFrame);
          settleDividerFrame = null;
        }
        addGroupDisposable.dispose();
        layoutDisposable.dispose();
      },
    };
    onReady(api);
    if (modeRef.current === 'workspace') {
      onLayoutChangeRef.current(api.toJSON());
    }
  };

  return (
    <aside
      data-testid="workspace-sidebar"
      data-workspace-sidebar-side={side}
      data-workspace-sidebar-panel-visible={isPanelVisible ? 'true' : 'false'}
      className={`workspace-sidebar ${isPanelVisible ? '' : 'is-panel-hidden'}`}
      style={isPanelVisible ? { width } : undefined}
    >
      <div
        className={`workspace-sidebar-body ${
          side === 'right' ? 'workspace-sidebar-body-right' : ''
        }`}
      >
        <WorkspaceActivityRail
          mode={mode}
          isEditorAreaVisible={isEditorAreaVisible}
          onToggleEditorArea={onToggleEditorArea}
        />
        <div
          ref={dockviewRootRef}
          data-testid="workspace-sidebar-panel"
          className={`workspace-sidebar-dockview min-h-0 min-w-0 ${
            isPanelVisible ? 'flex-1' : 'is-hidden'
          }`}
          aria-hidden={!isPanelVisible}
          inert={!isPanelVisible}
        >
          <DockviewReact
            components={panelComponents}
            defaultTabComponent={WorkspaceDockviewTab}
            onReady={handleReady}
            className="dockview-theme-light dockview-theme-ayu"
            disableFloatingGroups={true}
            dndEdges={{
              activationSize: { type: 'percentage', value: 20 },
              size: { type: 'percentage', value: 20 },
            }}
          />
        </div>
      </div>
    </aside>
  );
}

interface WorkspaceSidebarSashProps {
  side: WorkspaceSidebarSide;
  width: number;
  visible: boolean;
  onWidthChange: (width: number) => void;
  onResizeStart?: () => void;
  onResizeEnd?: (width: number) => void;
}

export function WorkspaceSidebarSash({
  side,
  width,
  visible,
  onWidthChange,
  onResizeStart,
  onResizeEnd,
}: WorkspaceSidebarSashProps) {
  const startRef = useRef<{
    x: number;
    width: number;
    latestWidth: number;
  } | null>(null);
  const cleanupRef = useRef<(() => void) | null>(null);

  useEffect(
    () => () => {
      cleanupRef.current?.();
    },
    []
  );

  const handlePointerDown = (event: React.PointerEvent<HTMLDivElement>) => {
    if (!visible) return;
    if (event.button !== 0 && event.pointerType === 'mouse') return;
    event.preventDefault();
    event.stopPropagation();

    const sashEl = event.currentTarget;
    const layoutRowEl = sashEl.closest('.workspace-layout-row');
    const pointerId = event.pointerId;
    startRef.current = { x: event.clientX, width, latestWidth: width };
    cleanupRef.current?.();

    sashEl.setAttribute('data-dragging', 'true');
    layoutRowEl?.setAttribute('data-sidebar-resizing', 'true');
    try {
      sashEl.setPointerCapture?.(pointerId);
    } catch {
      // Ignore synthetic PointerEvents without active capture state.
    }
    onResizeStart?.();

    const handleWindowPointerMove = (moveEvent: PointerEvent) => {
      const start = startRef.current;
      if (!start) return;
      const delta =
        side === 'left'
          ? moveEvent.clientX - start.x
          : start.x - moveEvent.clientX;
      const nextWidth = start.width + delta;
      start.latestWidth = nextWidth;
      onWidthChange(nextWidth);
    };
    const stopDragging = () => {
      const finalWidth = startRef.current?.latestWidth;
      startRef.current = null;
      cleanupRef.current?.();
      cleanupRef.current = null;
      if (typeof finalWidth === 'number') {
        onResizeEnd?.(finalWidth);
      }
    };
    window.addEventListener('pointermove', handleWindowPointerMove, true);
    window.addEventListener('pointerup', stopDragging, true);
    window.addEventListener('pointercancel', stopDragging, true);
    window.addEventListener('blur', stopDragging);
    cleanupRef.current = () => {
      sashEl.removeAttribute('data-dragging');
      layoutRowEl?.removeAttribute('data-sidebar-resizing');
      try {
        if (sashEl.hasPointerCapture?.(pointerId)) {
          sashEl.releasePointerCapture(pointerId);
        }
      } catch {
        // Ignore pointer capture release errors.
      }
      window.removeEventListener('pointermove', handleWindowPointerMove, true);
      window.removeEventListener('pointerup', stopDragging, true);
      window.removeEventListener('pointercancel', stopDragging, true);
      window.removeEventListener('blur', stopDragging);
    };
  };

  return (
    <div
      className={`workspace-sidebar-sash workspace-sidebar-sash-${side}`}
      data-testid="workspace-sidebar-sash"
      data-workspace-sidebar-visible={visible ? 'true' : 'false'}
      onPointerDown={handlePointerDown}
      style={{ cursor: visible ? 'ew-resize' : 'default' }}
    />
  );
}
