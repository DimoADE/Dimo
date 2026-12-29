import type { DockviewApi } from 'dockview-react';
import {
  MAX_SIDEBAR_WIDTH,
  MIN_SIDEBAR_PANEL_WIDTH,
  WORKSPACE_ACTIVITY_RAIL_WIDTH,
  type WorkspaceSidebarSide,
} from '@/lib/workspaceSidebarState';

export interface SidebarHorizontalSashResizeInput {
  side: WorkspaceSidebarSide;
  columnWidths: readonly number[];
  sashIndex: number;
  deltaX: number;
  minColumnWidth: number;
  maxDockWidth: number;
}

export interface SidebarHorizontalSashResizeResult {
  columnWidths: number[];
  dockWidth: number;
}

function shrinkColumns(
  widths: number[],
  indices: readonly number[],
  amount: number,
  minWidth: number
): number {
  let remaining = amount;
  for (const idx of indices) {
    if (remaining <= 0) break;
    const available = Math.max(0, widths[idx] - minWidth);
    const take = Math.min(available, remaining);
    widths[idx] -= take;
    remaining -= take;
  }
  return amount - remaining;
}

/**
 * Compute updated column widths and outer sidebar dock width when dragging an
 * internal horizontal split sash inside `WorkspaceSidebar`.
 *
 * When columns on the inner side (toward Zone B) have reached their minimum
 * width, continuing to drag toward Zone B seamlessly expands the outer sidebar
 * container up to `maxDockWidth` so the user does not need to widen the outer
 * sidebar boundary first.
 */
export function computeSidebarHorizontalSashResize({
  side,
  columnWidths,
  sashIndex,
  deltaX,
  minColumnWidth,
  maxDockWidth,
}: SidebarHorizontalSashResizeInput): SidebarHorizontalSashResizeResult {
  const startWidths = columnWidths.map((width) =>
    Math.max(0, Math.round(width))
  );
  const startDockWidth = startWidths.reduce((sum, width) => sum + width, 0);
  if (
    startWidths.length < 2 ||
    sashIndex < 0 ||
    sashIndex >= startWidths.length - 1
  ) {
    return { columnWidths: startWidths, dockWidth: startDockWidth };
  }

  const roundedDelta = Math.round(deltaX);
  if (roundedDelta === 0) {
    return { columnWidths: startWidths, dockWidth: startDockWidth };
  }

  const effectiveMin = Math.max(1, Math.round(minColumnWidth));
  const effectiveMaxDockWidth = Math.max(
    startDockWidth,
    Math.round(maxDockWidth)
  );
  const growRoom = Math.max(0, effectiveMaxDockWidth - startDockWidth);
  const next = [...startWidths];

  if (roundedDelta > 0) {
    const rightIndices: number[] = [];
    for (let idx = sashIndex + 1; idx < next.length; idx += 1) {
      rightIndices.push(idx);
    }
    const shrunk = shrinkColumns(
      next,
      rightIndices,
      roundedDelta,
      effectiveMin
    );
    const overflow = roundedDelta - shrunk;
    const extra = side === 'left' ? Math.min(overflow, growRoom) : 0;
    next[sashIndex] += shrunk + extra;
    return {
      columnWidths: next,
      dockWidth: startDockWidth + extra,
    };
  }

  const want = -roundedDelta;
  const leftIndices: number[] = [];
  for (let idx = sashIndex; idx >= 0; idx -= 1) {
    leftIndices.push(idx);
  }
  const shrunk = shrinkColumns(next, leftIndices, want, effectiveMin);
  const overflow = want - shrunk;
  const extra = side === 'right' ? Math.min(overflow, growRoom) : 0;
  next[sashIndex + 1] += shrunk + extra;
  return {
    columnWidths: next,
    dockWidth: startDockWidth + extra,
  };
}

interface SidebarHorizontalColumn {
  groups: Array<DockviewApi['groups'][number]>;
  width: number;
}

function findDirectChildByClass(
  parent: Element,
  className: string
): HTMLElement | null {
  for (const child of Array.from(parent.children)) {
    if (child instanceof HTMLElement && child.classList.contains(className)) {
      return child;
    }
  }
  return null;
}

function resolveHorizontalSplitColumns(
  api: DockviewApi,
  splitContainer: HTMLElement
): SidebarHorizontalColumn[] {
  const viewContainer = findDirectChildByClass(
    splitContainer,
    'dv-view-container'
  );
  if (!viewContainer) return [];

  const visibleGroups = api.groups.filter(
    (group) => group.api.isVisible && group.panels.length > 0
  );
  const columns: SidebarHorizontalColumn[] = [];
  for (const child of Array.from(viewContainer.children)) {
    if (
      !(child instanceof HTMLElement) ||
      !child.classList.contains('dv-view')
    ) {
      continue;
    }
    const groups = visibleGroups.filter(
      (group) => Boolean(group.element) && child.contains(group.element!)
    );
    if (groups.length === 0) continue;

    const inlineWidth = Number.parseFloat(child.style.width);
    const rectWidth = child.getBoundingClientRect().width;
    const groupWidth = groups[0]?.api.width ?? 0;
    const measuredWidth =
      rectWidth > 0
        ? rectWidth
        : Number.isFinite(inlineWidth) && inlineWidth > 0
          ? inlineWidth
          : groupWidth;
    columns.push({
      groups,
      width: Math.max(MIN_SIDEBAR_PANEL_WIDTH, Math.round(measuredWidth)),
    });
  }
  return columns;
}

function applySidebarColumnWidths(
  api: DockviewApi,
  columns: readonly SidebarHorizontalColumn[],
  columnWidths: readonly number[],
  dockWidth: number
): void {
  const height = api.height;
  if (height > 0 && Math.round(api.width) !== dockWidth) {
    try {
      api.layout(dockWidth, height);
    } catch {
      // Ignore layout failures in test doubles.
    }
  }

  for (let pass = 0; pass < 2; pass += 1) {
    let anyAdjusted = false;
    for (let idx = 0; idx < columns.length; idx += 1) {
      const group = columns[idx]?.groups[0];
      const targetWidth = columnWidths[idx];
      if (!group || typeof targetWidth !== 'number') continue;
      if (pass > 0 && Math.round(group.api.width) === targetWidth) {
        continue;
      }
      try {
        group.api.setSize({ width: targetWidth });
        anyAdjusted = true;
      } catch {
        // Ignore sizing failures in test doubles.
      }
    }
    if (!anyAdjusted) break;
  }
}

export interface InstallSidebarHorizontalSashResizeOptions {
  rootElement: HTMLElement;
  getApi: () => DockviewApi | null;
  getSide: () => WorkspaceSidebarSide;
  onResizeStart?: () => void;
  onWidthChange?: (sidebarWidth: number) => void;
  onResizeEnd?: (sidebarWidth: number) => void;
}

export function installSidebarHorizontalSashResize({
  rootElement,
  getApi,
  getSide,
  onResizeStart,
  onWidthChange,
  onResizeEnd,
}: InstallSidebarHorizontalSashResizeOptions): { dispose: () => void } {
  let activeCleanup: (() => void) | null = null;

  const handlePointerDown = (event: PointerEvent) => {
    if (event.button !== 0 && event.pointerType === 'mouse') return;
    const target = event.target instanceof Element ? event.target : null;
    const sashEl = target?.closest('.dv-sash');
    if (!(sashEl instanceof HTMLElement) || !rootElement.contains(sashEl)) {
      return;
    }

    const sashContainer = sashEl.parentElement;
    if (
      !(sashContainer instanceof HTMLElement) ||
      !sashContainer.classList.contains('dv-sash-container')
    ) {
      return;
    }

    const splitContainer = sashContainer.parentElement;
    if (
      !(splitContainer instanceof HTMLElement) ||
      !splitContainer.classList.contains('dv-split-view-container') ||
      !splitContainer.classList.contains('dv-horizontal')
    ) {
      return;
    }

    const api = getApi();
    if (!api) return;

    const sashes = Array.from(sashContainer.children).filter(
      (child): child is HTMLElement =>
        child instanceof HTMLElement && child.classList.contains('dv-sash')
    );
    const sashIndex = sashes.indexOf(sashEl);
    if (sashIndex < 0) return;

    const columns = resolveHorizontalSplitColumns(api, splitContainer);
    if (columns.length < 2 || sashIndex >= columns.length - 1) return;

    event.preventDefault();
    event.stopPropagation();

    activeCleanup?.();

    const side = getSide();
    const startX = event.clientX;
    const startColumnWidths = columns.map((column) => column.width);
    const startDockWidth = startColumnWidths.reduce(
      (sum, width) => sum + width,
      0
    );
    const sidebarEl = rootElement.closest('.workspace-sidebar');
    const measuredSidebarWidth =
      sidebarEl instanceof HTMLElement
        ? sidebarEl.getBoundingClientRect().width
        : 0;
    const chromeWidth =
      measuredSidebarWidth > startDockWidth
        ? Math.round(measuredSidebarWidth - startDockWidth)
        : WORKSPACE_ACTIVITY_RAIL_WIDTH;
    const maxDockWidth = Math.max(
      startDockWidth,
      MAX_SIDEBAR_WIDTH - chromeWidth
    );
    let latestSidebarWidth = chromeWidth + startDockWidth;
    let latestResult: SidebarHorizontalSashResizeResult = {
      columnWidths: startColumnWidths,
      dockWidth: startDockWidth,
    };

    const layoutRowEl = rootElement.closest('.workspace-layout-row');
    sashEl.setAttribute('data-dragging', 'true');
    layoutRowEl?.setAttribute('data-sidebar-resizing', 'true');
    onResizeStart?.();

    const handleWindowPointerMove = (moveEvent: PointerEvent) => {
      const liveApi = getApi();
      if (!liveApi) return;
      const next = computeSidebarHorizontalSashResize({
        side,
        columnWidths: startColumnWidths,
        sashIndex,
        deltaX: moveEvent.clientX - startX,
        minColumnWidth: MIN_SIDEBAR_PANEL_WIDTH,
        maxDockWidth,
      });
      latestResult = next;
      latestSidebarWidth = chromeWidth + next.dockWidth;
      onWidthChange?.(latestSidebarWidth);
      applySidebarColumnWidths(
        liveApi,
        columns,
        next.columnWidths,
        next.dockWidth
      );
    };

    const stopDragging = () => {
      const cleanup = activeCleanup;
      activeCleanup = null;
      cleanup?.();
      const liveApi = getApi();
      if (liveApi) {
        applySidebarColumnWidths(
          liveApi,
          columns,
          latestResult.columnWidths,
          latestResult.dockWidth
        );
      }
      onResizeEnd?.(latestSidebarWidth);
    };

    window.addEventListener('pointermove', handleWindowPointerMove, true);
    window.addEventListener('pointerup', stopDragging, true);
    window.addEventListener('pointercancel', stopDragging, true);
    window.addEventListener('blur', stopDragging);

    activeCleanup = () => {
      sashEl.removeAttribute('data-dragging');
      layoutRowEl?.removeAttribute('data-sidebar-resizing');
      window.removeEventListener('pointermove', handleWindowPointerMove, true);
      window.removeEventListener('pointerup', stopDragging, true);
      window.removeEventListener('pointercancel', stopDragging, true);
      window.removeEventListener('blur', stopDragging);
    };
  };

  rootElement.addEventListener('pointerdown', handlePointerDown, true);

  return {
    dispose: () => {
      activeCleanup?.();
      activeCleanup = null;
      rootElement.removeEventListener('pointerdown', handlePointerDown, true);
    },
  };
}
