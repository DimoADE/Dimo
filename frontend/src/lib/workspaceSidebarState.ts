import type { SerializedDockview } from 'dockview-core';
import { LEFT_PANEL_IDS } from '@/utils/dockviewGroupPolicy';
import {
  MIN_LEFT_PANEL_HEIGHT,
  MIN_LEFT_PANEL_WIDTH,
} from '@/utils/dockviewWorkspaceConstraints';

export type WorkspaceSidebarSide = 'left' | 'right';

export interface WorkspaceSidebarState {
  side: WorkspaceSidebarSide;
  visible: boolean;
  leftWidth: number;
  rightWidth: number;
  layout: SerializedDockview | null;
}

type SerializedNode = {
  type: 'leaf' | 'branch';
  data: unknown;
  size?: number;
  visible?: boolean;
};

type SerializedLeaf = SerializedNode & {
  type: 'leaf';
  data: {
    id: string;
    views: string[];
    activeView?: string;
    [key: string]: unknown;
  };
};

type SerializedBranch = SerializedNode & {
  type: 'branch';
  data: SerializedNode[];
};

const STORAGE_PREFIX = 'dimo:workspace-sidebar:';
export const WORKSPACE_ACTIVITY_RAIL_WIDTH = 36;
export const MIN_SIDEBAR_PANEL_WIDTH = MIN_LEFT_PANEL_WIDTH;
export const MIN_SIDEBAR_PANEL_HEIGHT = MIN_LEFT_PANEL_HEIGHT;
export const MIN_SIDEBAR_WIDTH =
  WORKSPACE_ACTIVITY_RAIL_WIDTH + MIN_SIDEBAR_PANEL_WIDTH;
export const MAX_SIDEBAR_WIDTH = 720;

export const DEFAULT_WORKSPACE_SIDEBAR_STATE: WorkspaceSidebarState = {
  side: 'left',
  visible: true,
  leftWidth: 240,
  rightWidth: 240,
  layout: null,
};

function isLeaf(node: SerializedNode): node is SerializedLeaf {
  return node.type === 'leaf';
}

function isBranch(node: SerializedNode): node is SerializedBranch {
  return node.type === 'branch';
}

function isSidebarPanelId(panelId: string): boolean {
  return LEFT_PANEL_IDS.has(panelId);
}

function copyNode(
  node: SerializedNode,
  views: string[],
  shouldInclude: (panelId: string) => boolean
): SerializedLeaf {
  const leaf = node as SerializedLeaf;
  const activeView = shouldInclude(leaf.data.activeView ?? '')
    ? leaf.data.activeView
    : views[0];
  return {
    ...leaf,
    data: {
      ...leaf.data,
      views,
      ...(activeView ? { activeView } : {}),
    },
  };
}

function filterNode(
  node: SerializedNode,
  shouldInclude: (panelId: string) => boolean
): SerializedNode | null {
  if (isLeaf(node)) {
    const views = node.data.views.filter((panelId) => shouldInclude(panelId));
    return views.length > 0 ? copyNode(node, views, shouldInclude) : null;
  }

  if (!isBranch(node)) return null;
  const children = node.data
    .map((child) => filterNode(child, shouldInclude))
    .filter((child): child is SerializedNode => child !== null);
  if (children.length === 0) return null;
  if (children.length === 1) return children[0];
  return { ...node, data: children };
}

function filterLayoutByPredicate(
  layout: SerializedDockview | null,
  shouldInclude: (panelId: string) => boolean
): SerializedDockview | null {
  if (!layout?.grid?.root) return null;
  const root = filterNode(
    layout.grid.root as unknown as SerializedNode,
    shouldInclude
  );
  if (!root) return null;

  const panels = Object.fromEntries(
    Object.entries(layout.panels).filter(([panelId]) => shouldInclude(panelId))
  );
  const rootGroupIds = new Set<string>();
  const collectGroupIds = (node: SerializedNode) => {
    if (isLeaf(node)) {
      rootGroupIds.add(node.data.id);
      return;
    }
    if (isBranch(node)) node.data.forEach(collectGroupIds);
  };
  collectGroupIds(root);

  const activeGroup =
    layout.activeGroup && rootGroupIds.has(layout.activeGroup)
      ? layout.activeGroup
      : undefined;
  const { activeGroup: _ignoredActiveGroup, ...layoutWithoutActiveGroup } =
    layout;

  return {
    ...layoutWithoutActiveGroup,
    grid: {
      ...layout.grid,
      root: root as SerializedDockview['grid']['root'],
    },
    panels,
    ...(activeGroup ? { activeGroup } : {}),
  };
}

export function extractSidebarLayout(
  layout: SerializedDockview | null
): SerializedDockview | null {
  return filterLayoutByPredicate(layout, isSidebarPanelId);
}

export function removeSidebarPanels(
  layout: SerializedDockview | null
): SerializedDockview | null {
  return filterLayoutByPredicate(layout, (panelId) => !isSidebarPanelId(panelId));
}

export function removePanelsFromLayout(
  layout: SerializedDockview | null,
  panelIds: ReadonlySet<string>
): SerializedDockview | null {
  if (!layout || panelIds.size === 0) return layout;
  return filterLayoutByPredicate(layout, (panelId) => !panelIds.has(panelId));
}

export function clampWorkspaceSidebarWidth(
  width: number,
  minWidth = MIN_SIDEBAR_WIDTH
): number {
  const effectiveMin = Math.min(
    MAX_SIDEBAR_WIDTH,
    Math.max(MIN_SIDEBAR_WIDTH, Math.round(minWidth))
  );
  return Math.min(
    MAX_SIDEBAR_WIDTH,
    Math.max(effectiveMin, Math.round(width))
  );
}

function clampWidth(width: unknown, fallback: number): number {
  return typeof width === 'number' && Number.isFinite(width)
    ? clampWorkspaceSidebarWidth(width)
    : fallback;
}

function storageKey(projectKey: string): string {
  return `${STORAGE_PREFIX}${projectKey}`;
}

export function readWorkspaceSidebarState(
  projectKey: string,
  fallbackVisible = DEFAULT_WORKSPACE_SIDEBAR_STATE.visible
): WorkspaceSidebarState {
  const fallback = {
    ...DEFAULT_WORKSPACE_SIDEBAR_STATE,
    visible: fallbackVisible,
  };
  if (typeof localStorage === 'undefined') return fallback;

  try {
    const raw = localStorage.getItem(storageKey(projectKey));
    if (!raw) return fallback;
    const parsed = JSON.parse(raw) as Partial<WorkspaceSidebarState>;
    return {
      side: parsed.side === 'right' ? 'right' : 'left',
      visible: parsed.visible !== false,
      leftWidth: clampWidth(parsed.leftWidth, fallback.leftWidth),
      rightWidth: clampWidth(parsed.rightWidth, fallback.rightWidth),
      layout: parsed.layout ?? null,
    };
  } catch {
    return fallback;
  }
}

export function writeWorkspaceSidebarState(
  projectKey: string,
  state: WorkspaceSidebarState
): void {
  if (typeof localStorage === 'undefined') return;
  try {
    localStorage.setItem(storageKey(projectKey), JSON.stringify(state));
  } catch {
    // Keep the live layout when browser storage is unavailable.
  }
}
