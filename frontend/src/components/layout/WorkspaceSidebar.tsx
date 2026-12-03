import { useEffect, useRef } from 'react';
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
import { setDockviewGroupRole } from '@/utils/dockviewGroupRole';
import { installDockviewPointerTabDnd } from '@/utils/dockviewPointerTabDnd';
import {
  MIN_SIDEBAR_PANEL_HEIGHT,
  MIN_SIDEBAR_PANEL_WIDTH,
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
      data?: { id?: string };
    };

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

interface WorkspaceSidebarProps {
  side: WorkspaceSidebarSide;
  width: number;
  visible: boolean;
  mode: 'workspace' | 'kanban';
  isEditorAreaVisible: boolean;
  initialLayout: SerializedDockview | null;
  onToggleEditorArea: () => void;
  onReady: (api: DockviewApi) => void;
  onDispose: () => void;
  onLayoutChange: (layout: SerializedDockview) => void;
}

export function WorkspaceSidebar({
  side,
  width,
  visible,
  mode,
  isEditorAreaVisible,
  initialLayout,
  onToggleEditorArea,
  onReady,
  onDispose,
  onLayoutChange,
}: WorkspaceSidebarProps) {
  const { t } = useTranslation('panels');
  const isPanelVisible = mode === 'workspace' && visible;
  const modeRef = useRef(mode);
  modeRef.current = mode;
  const layoutDisposableRef = useRef<{ dispose: () => void } | null>(null);
  const dockviewRootRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    const root = dockviewRootRef.current;
    if (!root) return;
    const disposable = installDockviewPointerTabDnd(root);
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
      disposable.dispose();
      root.removeEventListener('pointerdown', preventGroupDrag, true);
    };
  }, []);

  useEffect(
    () => () => {
      layoutDisposableRef.current?.dispose();
      layoutDisposableRef.current = null;
      onDispose();
    },
    [onDispose]
  );

  const handleReady = (event: DockviewReadyEvent) => {
    const api = event.api;
    const markSidebarGroup = (group: (typeof api.groups)[number]) => {
      setDockviewGroupRole(group, 'left');
      group.header.hidden = true;
      group.element?.setAttribute('data-left-dock', 'true');
      group.element?.classList.add('dv-header-hidden');
      group.api.setConstraints({
        minimumWidth: MIN_SIDEBAR_PANEL_WIDTH,
        minimumHeight: MIN_SIDEBAR_PANEL_HEIGHT,
      });
    };
    if (initialLayout) {
      try {
        api.fromJSON(initialLayout);
      } catch {
        // Fall back to the default file-tree panel.
      }
    }
    if (api.panels.length === 0 && (initialLayout === null || isPanelVisible)) {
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
    } else {
      api.groups.forEach(markSidebarGroup);
    }
    const addGroupDisposable = api.onDidAddGroup((group) => {
      markSidebarGroup(group);
    });
    const layoutDisposable = api.onDidLayoutChange(() => {
      api.groups.forEach(markSidebarGroup);
      if (modeRef.current !== 'workspace') return;
      onLayoutChange(api.toJSON());
    });
    layoutDisposableRef.current = {
      dispose: () => {
        addGroupDisposable.dispose();
        layoutDisposable.dispose();
      },
    };
    onReady(api);
    if (modeRef.current === 'workspace') {
      onLayoutChange(api.toJSON());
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
}

export function WorkspaceSidebarSash({
  side,
  width,
  visible,
  onWidthChange,
}: WorkspaceSidebarSashProps) {
  const startRef = useRef<{ x: number; width: number } | null>(null);
  const cleanupRef = useRef<(() => void) | null>(null);

  useEffect(
    () => () => {
      cleanupRef.current?.();
    },
    []
  );

  const handlePointerDown = (event: React.PointerEvent<HTMLDivElement>) => {
    if (!visible) return;
    event.preventDefault();
    startRef.current = { x: event.clientX, width };
    cleanupRef.current?.();

    const handleWindowPointerMove = (moveEvent: PointerEvent) => {
      const start = startRef.current;
      if (!start) return;
      const delta =
        side === 'left'
          ? moveEvent.clientX - start.x
          : start.x - moveEvent.clientX;
      onWidthChange(start.width + delta);
    };
    const stopDragging = () => {
      startRef.current = null;
      cleanupRef.current?.();
      cleanupRef.current = null;
    };
    window.addEventListener('pointermove', handleWindowPointerMove, true);
    window.addEventListener('pointerup', stopDragging, true);
    window.addEventListener('pointercancel', stopDragging, true);
    cleanupRef.current = () => {
      window.removeEventListener('pointermove', handleWindowPointerMove, true);
      window.removeEventListener('pointerup', stopDragging, true);
      window.removeEventListener('pointercancel', stopDragging, true);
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
