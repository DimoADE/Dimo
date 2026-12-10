import {
  TAB_STRIP_CLOSE_INSET,
  TAB_STRIP_DEFAULT_WIDTH,
  TAB_STRIP_SETTLE_MS,
  dropGapWidth,
  steadyTabWidths,
  widthsAfterClose,
} from './tabStripGeometry';

const GAP_ATTR = 'data-workspace-tab-drop-gap';
const DRAG_SOURCE_CLASS = 'workspace-tab-drag-source';
const SETTLING_CLASS = 'workspace-tab-strip-settling';

interface PendingClose {
  tab: HTMLElement;
  index: number;
  mouseX: number;
}

interface HeaderState {
  mode: 'idle' | 'frozen' | 'dragging';
  widths: number[];
  budget: number;
  settleTimer: ReturnType<typeof setTimeout> | null;
  settlingClassTimer: ReturnType<typeof setTimeout> | null;
  pendingClose: PendingClose | null;
}

const headerStates = new WeakMap<HTMLElement, HeaderState>();
const widthByPanelId = new Map<string, number>();
let draggedPanelId: string | null = null;
let draggedPanelWidth = 0;

function panelIdOf(tab: HTMLElement): string | null {
  const stamped = tab.dataset.panelId;
  if (stamped) return stamped;
  const marked = tab.querySelector('[data-panel-id]');
  const id = marked?.getAttribute('data-panel-id')?.trim();
  if (id) {
    tab.dataset.panelId = id;
    return id;
  }
  return null;
}

function rememberPanelWidth(panelId: string | null, width: number): void {
  if (!panelId || !(width > 0)) return;
  widthByPanelId.set(panelId, width);
}

function applyWidth(tab: HTMLElement, width: number): void {
  if (!(width > 0) || tab.classList.contains(DRAG_SOURCE_CLASS)) return;
  const px = `${Math.round(width)}px`;
  tab.style.flex = '0 0 auto';
  tab.style.width = px;
  tab.style.minWidth = px;
  tab.style.maxWidth = px;
}

function tabsOf(header: HTMLElement): HTMLElement[] {
  const container = header.querySelector(
    ':scope > .dv-scrollable, :scope > .dv-tabs'
  );
  const list =
    container?.querySelector(':scope > .dv-tabs-container') ??
    header.querySelector('.dv-tabs-container');
  if (!list) return [];
  return Array.from(list.querySelectorAll(':scope > .dv-tab'));
}

function tabListElement(header: HTMLElement): HTMLElement | null {
  const container = header.querySelector(
    ':scope > .dv-scrollable, :scope > .dv-tabs'
  );
  const list =
    container?.querySelector<HTMLElement>(':scope > .dv-tabs-container') ??
    header.querySelector<HTMLElement>('.dv-tabs-container');
  return list ?? tabsOf(header)[0]?.parentElement ?? null;
}

function measureInnerWidth(header: HTMLElement): number {
  const side = (selector: string) =>
    header.querySelector<HTMLElement>(`:scope > ${selector}`)?.offsetWidth ?? 0;
  const overflow =
    header.querySelector<HTMLElement>('.dv-tabs-overflow-dropdown-default')
      ?.offsetWidth ?? 0;
  const reserved =
    side('.dv-pre-actions-container') +
    side('.dv-left-actions-container') +
    side('.dv-right-actions-container') -
    overflow;
  // One pixel of slack so rounded tab widths cannot trip Dockview's
  // scrollWidth > clientWidth overflow menu.
  return Math.max(0, header.clientWidth - reserved - 1);
}

function readWidths(tabs: readonly HTMLElement[]): number[] {
  return tabs.map((tab) => {
    const inline = Number.parseFloat(tab.style.width);
    if (Number.isFinite(inline) && inline > 0) return inline;
    const measured = tab.getBoundingClientRect().width;
    return measured > 0 ? measured : TAB_STRIP_DEFAULT_WIDTH;
  });
}

function applyWidths(
  tabs: readonly HTMLElement[],
  widths: readonly number[]
): void {
  tabs.forEach((tab, index) => {
    const width = widths[index];
    if (width === undefined) return;
    rememberPanelWidth(panelIdOf(tab), width);
    applyWidth(tab, width);
  });
}

export function restoreTabStripWidths(header: HTMLElement): void {
  restoreRememberedTabWidths(header);
}

function restoreRememberedTabWidths(header: HTMLElement): void {
  const tabs = tabsOf(header);
  const unstyled: HTMLElement[] = [];
  for (const tab of tabs) {
    if (tab.classList.contains(DRAG_SOURCE_CLASS)) continue;
    const panelId = panelIdOf(tab);
    const remembered = panelId ? widthByPanelId.get(panelId) : undefined;
    if (remembered) {
      applyWidth(tab, remembered);
      continue;
    }
    if (!tab.style.width) unstyled.push(tab);
  }
  // Dockview rebuilds the moved tab. Until its panel id is mounted, it is the
  // only tab without a width, and it must keep the width it had while dragging.
  if (unstyled.length === 1 && draggedPanelWidth > 0) {
    applyWidth(unstyled[0], draggedPanelWidth);
    if (draggedPanelId) unstyled[0].dataset.panelId = draggedPanelId;
  }
}

function headerFromTab(tab: HTMLElement): HTMLElement | null {
  const header = tab.closest('.dv-tabs-and-actions-container');
  return header instanceof HTMLElement ? header : null;
}

interface DragSnapshot {
  header: HTMLElement;
  tabs: HTMLElement[];
  lefts: number[];
  rights: number[];
}

const dragSnapshots = new WeakMap<HTMLElement, DragSnapshot>();
let activeGap: HTMLElement | null = null;
let gapHeader: HTMLElement | null = null;

export function pointerInTabHeader(
  sourceTab: HTMLElement,
  clientX: number,
  clientY: number
): boolean {
  const header = headerFromTab(sourceTab);
  if (!header) return false;
  const rect = header.getBoundingClientRect();
  return (
    clientX >= rect.left &&
    clientX <= rect.right &&
    clientY >= rect.top &&
    clientY <= rect.bottom
  );
}

export function dragInsertionFromPointer(
  sourceTab: HTMLElement,
  clientX: number
): number | null {
  const snapshot = dragSnapshots.get(sourceTab);
  if (!snapshot) return null;
  for (let index = 0; index < snapshot.lefts.length; index += 1) {
    const mid = (snapshot.lefts[index] + snapshot.rights[index]) / 2;
    if (clientX < mid) return index;
  }
  return snapshot.lefts.length;
}

/** Tab or void container that Dockview should receive the drop on. */
export function sameStripDropElement(
  sourceTab: HTMLElement,
  clientX: number
): HTMLElement | null {
  const snapshot = dragSnapshots.get(sourceTab);
  if (!snapshot) return null;
  const insertAt =
    dragInsertionFromPointer(sourceTab, clientX) ?? snapshot.tabs.length;
  const sourceIndex = snapshot.tabs.indexOf(sourceTab);
  if (sourceIndex < 0) return null;
  // Dockview inserts at the drop tab's index after removing the source.
  // The last slot is that last tab, not the empty void, which often has no width.
  const finalIndex =
    insertAt >= snapshot.tabs.length
      ? snapshot.tabs.length - 1
      : sourceIndex < insertAt
        ? insertAt - 1
        : insertAt;
  return snapshot.tabs[finalIndex] ?? null;
}

function localMouseX(header: HTMLElement, clientX: number): number {
  const list = tabListElement(header);
  const left =
    list?.getBoundingClientRect().left ?? header.getBoundingClientRect().left;
  return clientX - left;
}

/**
 * Owns resting widths, the close-preview freeze, and the in-strip drop gap
 * for every tab header under `root`.
 */
export function installTabStripLayout(root: HTMLElement): {
  dispose: () => void;
} {
  const headerCleanups = new Map<HTMLElement, () => void>();
  const structuralObservers = new Map<HTMLElement, MutationObserver>();

  const stateFor = (header: HTMLElement): HeaderState => {
    const existing = headerStates.get(header);
    if (existing) return existing;
    const created: HeaderState = {
      mode: 'idle',
      widths: [],
      budget: -1,
      settleTimer: null,
      settlingClassTimer: null,
      pendingClose: null,
    };
    headerStates.set(header, created);
    return created;
  };

  const cancelSettle = (state: HeaderState) => {
    if (state.settleTimer !== null) {
      clearTimeout(state.settleTimer);
      state.settleTimer = null;
    }
    if (state.settlingClassTimer !== null) {
      clearTimeout(state.settlingClassTimer);
      state.settlingClassTimer = null;
    }
  };

  const layoutIdle = (header: HTMLElement) => {
    if (!header.isConnected) return;
    const state = stateFor(header);
    if (state.mode !== 'idle') return;
    const tabs = tabsOf(header);
    const budget = measureInnerWidth(header);
    const widths = steadyTabWidths(tabs.length, budget);
    const unchanged =
      state.budget === budget &&
      widths.length === state.widths.length &&
      widths.every(
        (width, index) =>
          Math.round(width) === Math.round(state.widths[index] ?? -1)
      );
    if (unchanged) return;
    state.budget = budget;
    state.widths = widths;
    applyWidths(tabs, widths);
  };

  const freeze = (header: HTMLElement) => {
    const state = stateFor(header);
    cancelSettle(state);
    header.classList.remove(SETTLING_CLASS);
    const tabs = tabsOf(header);
    if (state.mode === 'idle' || state.widths.length !== tabs.length) {
      state.widths = readWidths(tabs);
    }
    state.mode = 'frozen';
    applyWidths(tabs, state.widths);
  };

  const settle = (header: HTMLElement) => {
    const state = stateFor(header);
    state.mode = 'idle';
    state.pendingClose = null;
    header.classList.add(SETTLING_CLASS);
    layoutIdle(header);
    if (state.settlingClassTimer !== null) {
      clearTimeout(state.settlingClassTimer);
    }
    state.settlingClassTimer = setTimeout(() => {
      state.settlingClassTimer = null;
      header.classList.remove(SETTLING_CLASS);
    }, 180);
  };

  const scheduleSettle = (header: HTMLElement) => {
    const state = stateFor(header);
    if (state.mode === 'dragging') return;
    cancelSettle(state);
    state.settleTimer = setTimeout(() => {
      state.settleTimer = null;
      settle(header);
    }, TAB_STRIP_SETTLE_MS);
  };

  const onTabsChanged = (header: HTMLElement) => {
    if (!header.isConnected) return;
    const state = stateFor(header);
    const tabs = tabsOf(header);
    const pending = state.pendingClose;
    if (pending && !pending.tab.isConnected) {
      state.widths = widthsAfterClose(state.widths, pending.index, {
        mouseX: pending.mouseX,
        closeInset: TAB_STRIP_CLOSE_INSET,
      });
      state.pendingClose = null;
      state.mode = 'frozen';
      applyWidths(tabs, state.widths);
      return;
    }
    restoreRememberedTabWidths(header);
    if (state.mode === 'idle') {
      layoutIdle(header);
    }
  };

  const unbindHeader = (header: HTMLElement) => {
    const cleanup = headerCleanups.get(header);
    if (!cleanup) return;
    headerCleanups.delete(header);
    cleanup();
  };

  const bindHeader = (header: HTMLElement) => {
    if (
      headerCleanups.has(header) ||
      headerStates.has(header) ||
      header.closest('.dv-header-hidden')
    ) {
      return;
    }
    stateFor(header);
    layoutIdle(header);

    const onEnter = () => {
      const state = stateFor(header);
      cancelSettle(state);
      if (state.mode !== 'dragging') {
        header.classList.remove(SETTLING_CLASS);
      }
    };
    const onLeave = (event: PointerEvent) => {
      const next = event.relatedTarget;
      if (next instanceof Node && header.contains(next)) return;
      scheduleSettle(header);
    };
    const onPointerDown = (event: PointerEvent) => {
      if (event.button !== 0 && event.button !== 1) return;
      const target = event.target;
      if (!(target instanceof Element)) return;
      const closing =
        event.button === 1
          ? target.closest('.dv-tab')
          : target.closest('.dv-default-tab-action');
      if (!(closing instanceof HTMLElement) || !header.contains(closing))
        return;
      const tab = event.button === 1 ? closing : closing.closest('.dv-tab');
      if (!(tab instanceof HTMLElement)) return;
      freeze(header);
      const tabs = tabsOf(header);
      const state = stateFor(header);
      state.pendingClose = {
        tab,
        index: tabs.indexOf(tab),
        mouseX: localMouseX(header, event.clientX),
      };
    };

    const onPointerUp = () => {
      const state = stateFor(header);
      queueMicrotask(() => {
        if (state.pendingClose?.tab.isConnected) state.pendingClose = null;
      });
    };

    header.addEventListener('pointerenter', onEnter);
    header.addEventListener('pointerleave', onLeave);
    header.addEventListener('pointerdown', onPointerDown, true);
    header.addEventListener('pointerup', onPointerUp, true);

    const list = tabListElement(header);
    const listObserver = new MutationObserver(() => onTabsChanged(header));
    if (list) {
      listObserver.observe(list, {
        childList: true,
        subtree: true,
        attributes: true,
        attributeFilter: ['data-panel-id'],
      });
    }
    const classObserver = new MutationObserver((records) => {
      if (stateFor(header).mode !== 'idle') return;
      const selectionChanged = records.some(
        (record) =>
          record.target instanceof HTMLElement &&
          record.target.classList.contains('dv-tab')
      );
      if (selectionChanged) layoutIdle(header);
    });
    classObserver.observe(list ?? header, {
      subtree: true,
      attributes: true,
      attributeFilter: ['class'],
    });
    const resizeObserver = new ResizeObserver(() => layoutIdle(header));
    resizeObserver.observe(header);

    headerCleanups.set(header, () => {
      listObserver.disconnect();
      classObserver.disconnect();
      resizeObserver.disconnect();
      header.removeEventListener('pointerenter', onEnter);
      header.removeEventListener('pointerleave', onLeave);
      header.removeEventListener('pointerdown', onPointerDown, true);
      header.removeEventListener('pointerup', onPointerUp, true);
      const state = headerStates.get(header);
      if (state) {
        cancelSettle(state);
        headerStates.delete(header);
      }
      if (gapHeader === header) {
        clearGap(null);
      }
    });
  };

  // Never descend into panel content containers so streaming text / editor DOM
  // mutations inside `.dv-content-container` never trigger header observation.
  const isIgnoredSubtree = (el: HTMLElement): boolean =>
    el.classList.contains('dv-content-container') ||
    el.classList.contains('dv-tab') ||
    el.hasAttribute(GAP_ATTR);

  const unwatchSubtree = (removed: HTMLElement) => {
    for (const header of Array.from(headerCleanups.keys())) {
      if (
        header === removed ||
        removed.contains(header) ||
        !header.isConnected
      ) {
        unbindHeader(header);
      }
    }
    for (const [node, observer] of Array.from(structuralObservers.entries())) {
      if (node === removed || removed.contains(node) || !node.isConnected) {
        observer.disconnect();
        structuralObservers.delete(node);
      }
    }
  };

  const watchStructure = (node: HTMLElement) => {
    if (isIgnoredSubtree(node)) return;
    if (node.classList.contains('dv-tabs-and-actions-container')) {
      bindHeader(node);
      return;
    }
    if (!structuralObservers.has(node)) {
      const isGroupView = node.classList.contains('dv-groupview');
      const observer = new MutationObserver((records) => {
        for (const record of records) {
          if (
            record.type === 'attributes' &&
            record.target instanceof HTMLElement
          ) {
            const group = record.target;
            const hidden =
              group.classList.contains('dv-header-hidden') ||
              Boolean(group.closest('.dv-header-hidden'));
            for (const child of Array.from(group.children)) {
              if (
                child instanceof HTMLElement &&
                child.classList.contains('dv-tabs-and-actions-container')
              ) {
                if (hidden) {
                  unbindHeader(child);
                } else {
                  bindHeader(child);
                }
              }
            }
            continue;
          }
          for (const removed of Array.from(record.removedNodes)) {
            if (removed instanceof HTMLElement) {
              unwatchSubtree(removed);
            }
          }
          for (const added of Array.from(record.addedNodes)) {
            if (added instanceof HTMLElement) {
              watchStructure(added);
            }
          }
        }
      });
      observer.observe(
        node,
        isGroupView
          ? { childList: true, attributes: true, attributeFilter: ['class'] }
          : { childList: true }
      );
      structuralObservers.set(node, observer);
    }
    for (const child of Array.from(node.children)) {
      if (child instanceof HTMLElement) {
        watchStructure(child);
      }
    }
  };

  watchStructure(root);

  return {
    dispose: () => {
      for (const observer of structuralObservers.values()) {
        observer.disconnect();
      }
      structuralObservers.clear();
      for (const header of Array.from(headerCleanups.keys())) {
        unbindHeader(header);
      }
      headerCleanups.clear();
      clearGap(null);
    },
  };
}

const GAP_HORIZONTAL_INSET = 6;
const compressedPreviewHeaders = new WeakMap<HTMLElement, number[]>();

function holdHeaderForDrag(header: HTMLElement): void {
  const state = headerStates.get(header);
  if (!state || state.mode === 'dragging') return;
  if (state.settleTimer !== null) {
    clearTimeout(state.settleTimer);
    state.settleTimer = null;
  }
  const tabs = tabsOf(header);
  if (state.mode === 'idle' || state.widths.length !== tabs.length) {
    state.widths = readWidths(tabs);
  }
  state.mode = 'dragging';
}

function releaseHeldHeader(
  header: HTMLElement,
  sourceHeader: HTMLElement | null
): void {
  const savedPreview = compressedPreviewHeaders.get(header);
  if (savedPreview) {
    compressedPreviewHeaders.delete(header);
    const live = tabsOf(header).filter(
      (tab) => !tab.classList.contains(DRAG_SOURCE_CLASS)
    );
    if (live.length === savedPreview.length) {
      live.forEach((tab, index) => {
        const w = savedPreview[index];
        if (w !== undefined) applyWidth(tab, w);
      });
    }
  }
  if (header === sourceHeader) return;
  const state = headerStates.get(header);
  if (state?.mode === 'dragging') state.mode = 'frozen';
}

function elementsAtPoint(clientX: number, clientY: number): Element[] {
  if (typeof document.elementsFromPoint === 'function') {
    return document.elementsFromPoint(clientX, clientY);
  }
  const hit =
    typeof document.elementFromPoint === 'function'
      ? document.elementFromPoint(clientX, clientY)
      : null;
  return hit ? [hit] : [];
}

function headerFromHit(
  root: HTMLElement,
  hit: Element,
  clientX: number,
  clientY: number
): HTMLElement | null {
  if (hit.closest('[data-dockview-tab-drag-ghost="true"]')) return null;
  const header = hit.closest('.dv-tabs-and-actions-container');
  if (
    !(header instanceof HTMLElement) ||
    !root.contains(header) ||
    header.closest('.dv-header-hidden')
  ) {
    return null;
  }
  const rect = header.getBoundingClientRect();
  if (rect.width <= 0 || rect.height <= 0) return null;
  if (
    clientX < rect.left ||
    clientX > rect.right ||
    clientY < rect.top ||
    clientY > rect.bottom
  ) {
    return null;
  }
  return header;
}

/** Page-block tab strip under the pointer, including one covered by a drop overlay. */
export function tabHeaderAtPoint(
  root: HTMLElement,
  clientX: number,
  clientY: number
): HTMLElement | null {
  for (const hit of elementsAtPoint(clientX, clientY)) {
    const header = headerFromHit(root, hit, clientX, clientY);
    if (header) return header;
  }
  const fallback =
    typeof document.elementFromPoint === 'function'
      ? document.elementFromPoint(clientX, clientY)
      : null;
  return fallback ? headerFromHit(root, fallback, clientX, clientY) : null;
}

function ensureGapWidth(width: number): HTMLElement {
  if (!activeGap) {
    activeGap = document.createElement('div');
    activeGap.setAttribute(GAP_ATTR, 'true');
    activeGap.className = 'workspace-tab-drop-gap';
  }
  const visualWidth = Math.max(24, Math.round(width) - GAP_HORIZONTAL_INSET);
  activeGap.style.width = `${visualWidth}px`;
  activeGap.style.flex = '0 0 auto';
  return activeGap;
}

function placeGapAt(
  header: HTMLElement,
  width: number,
  insertBefore: HTMLElement | null,
  sourceHeader: HTMLElement | null
): void {
  const list = tabListElement(header);
  if (!list) return;
  if (gapHeader && gapHeader !== header) {
    releaseHeldHeader(gapHeader, sourceHeader);
  }
  holdHeaderForDrag(header);
  gapHeader = header;

  let effectiveGapWidth = width;
  if (header !== sourceHeader) {
    const budget = measureInnerWidth(header);
    const live = tabsOf(header).filter(
      (tab) => !tab.classList.contains(DRAG_SOURCE_CLASS)
    );
    if (budget > 0 && live.length > 0) {
      const state = headerStates.get(header);
      const baseline =
        compressedPreviewHeaders.get(header) ??
        (state && state.widths.length === live.length
          ? state.widths
          : readWidths(live));
      const baselineTotal = baseline.reduce((sum, item) => sum + item, 0);
      if (baselineTotal + width > budget) {
        if (!compressedPreviewHeaders.has(header)) {
          compressedPreviewHeaders.set(header, [...baseline]);
        }
        const fitted = steadyTabWidths(live.length + 1, budget);
        live.forEach((tab, index) => {
          const fittedWidth = fitted[index];
          if (fittedWidth !== undefined) applyWidth(tab, fittedWidth);
        });
        effectiveGapWidth = fitted[live.length] ?? width;
      }
    }
  }

  const gap = ensureGapWidth(effectiveGapWidth);
  if (insertBefore && insertBefore.parentElement === list) {
    if (gap.parentElement === list && gap.nextSibling === insertBefore) return;
    list.insertBefore(gap, insertBefore);
    return;
  }
  if (gap.parentElement === list && gap.nextSibling === null) return;
  list.appendChild(gap);
}

function placeGap(
  header: HTMLElement,
  sourceTab: HTMLElement,
  insertBefore: HTMLElement | null
): void {
  const snapshot = dragSnapshots.get(sourceTab);
  const sourceWidth = Number.parseFloat(sourceTab.dataset.tabStripWidth ?? '');
  placeGapAt(
    header,
    dropGapWidth(
      Number.isFinite(sourceWidth) && sourceWidth > 0
        ? sourceWidth
        : sourceTab.getBoundingClientRect().width
    ),
    insertBefore,
    snapshot?.header ?? null
  );
}

/** Drop gap for a drag that did not start on a tab, such as a session-list row. */
export function showExternalTabStripGap(
  root: HTMLElement,
  clientX: number,
  clientY: number,
  gapWidth: number
): { header: HTMLElement; index: number } | null {
  const header = tabHeaderAtPoint(root, clientX, clientY);
  if (!header) {
    clearGap(null);
    return null;
  }
  const tabs = tabsOf(header);
  const anchor = insertionAnchor(tabs, clientX);
  placeGapAt(header, gapWidth, anchor, null);
  return {
    header,
    index: anchor ? Math.max(0, tabs.indexOf(anchor)) : tabs.length,
  };
}

export function clearExternalTabStripGap(): void {
  clearGap(null);
}

function clearGap(sourceHeader: HTMLElement | null): void {
  if (gapHeader) releaseHeldHeader(gapHeader, sourceHeader);
  gapHeader = null;
  activeGap?.remove();
}

export function beginTabStripDrag(sourceTab: HTMLElement): void {
  const header = headerFromTab(sourceTab);
  if (!header) return;
  const tabs = tabsOf(header);
  dragSnapshots.set(sourceTab, {
    header,
    tabs,
    lefts: tabs.map((tab) => tab.getBoundingClientRect().left),
    rights: tabs.map((tab) => tab.getBoundingClientRect().right),
  });
  const state = headerStates.get(header);
  if (state) {
    if (state.settleTimer !== null) {
      clearTimeout(state.settleTimer);
      state.settleTimer = null;
    }
    if (state.mode === 'idle' || state.widths.length !== tabs.length) {
      state.widths = readWidths(tabs);
    }
    state.mode = 'dragging';
  }
  rememberTabStripDragWidth(sourceTab);
  draggedPanelId = panelIdOf(sourceTab);
  draggedPanelWidth = Number.parseFloat(sourceTab.dataset.tabStripWidth ?? '');
  rememberPanelWidth(draggedPanelId, draggedPanelWidth);
  for (const tab of tabs) {
    rememberPanelWidth(panelIdOf(tab), Number.parseFloat(tab.style.width));
  }
  sourceTab.classList.add(DRAG_SOURCE_CLASS);
}

function liveTabs(header: HTMLElement, sourceTab: HTMLElement): HTMLElement[] {
  return tabsOf(header).filter((tab) => tab !== sourceTab);
}

function insertionAnchor(
  tabs: readonly HTMLElement[],
  clientX: number
): HTMLElement | null {
  for (const tab of tabs) {
    const rect = tab.getBoundingClientRect();
    if (rect.width <= 0) continue;
    if (clientX < rect.left + rect.width / 2) return tab;
  }
  return null;
}

/**
 * Open the same drop gap on whichever page-block tab strip is under the pointer.
 * The source strip uses the geometry from drag start, because the source tab
 * has already collapsed to zero width.
 */
export function updateTabStripDragFromPointer(
  sourceTab: HTMLElement,
  header: HTMLElement,
  clientX: number
): void {
  const snapshot = dragSnapshots.get(sourceTab);
  if (snapshot?.header === header) {
    const insertAt =
      dragInsertionFromPointer(sourceTab, clientX) ?? snapshot.tabs.length;
    placeGap(header, sourceTab, snapshot.tabs[insertAt] ?? null);
    return;
  }
  placeGap(
    header,
    sourceTab,
    insertionAnchor(liveTabs(header, sourceTab), clientX)
  );
}

/**
 * Tab that should receive the drop, plus the x that lands in its left half.
 * Header drops insert at that tab's index. The void after the last tab appends.
 */
export function tabStripDropTarget(
  sourceTab: HTMLElement,
  header: HTMLElement,
  clientX: number
): HTMLElement | null {
  const snapshot = dragSnapshots.get(sourceTab);
  if (snapshot?.header === header)
    return sameStripDropElement(sourceTab, clientX);

  const tabs = liveTabs(header, sourceTab);
  const anchor = insertionAnchor(tabs, clientX);
  if (anchor) return anchor;
  return (
    header.querySelector<HTMLElement>(':scope > .dv-void-container') ??
    tabs[tabs.length - 1] ??
    null
  );
}

export function rememberTabStripDragWidth(sourceTab: HTMLElement): void {
  const width = Number.parseFloat(sourceTab.style.width);
  sourceTab.dataset.tabStripWidth = String(
    Number.isFinite(width) && width > 0
      ? width
      : sourceTab.getBoundingClientRect().width || TAB_STRIP_DEFAULT_WIDTH
  );
}

export function pauseTabStripDragGap(sourceTab: HTMLElement): void {
  clearGap(headerFromTab(sourceTab));
}

export function endTabStripDrag(sourceTab: HTMLElement): void {
  dragSnapshots.delete(sourceTab);
  const header = headerFromTab(sourceTab);
  sourceTab.classList.remove(DRAG_SOURCE_CLASS);
  clearGap(header);
  if (!header) return;
  const state = headerStates.get(header);
  if (!state) return;
  state.mode = 'frozen';
  const tabs = tabsOf(header);
  if (state.widths.length === tabs.length) {
    applyWidths(tabs, state.widths);
  }
  if (!header.matches(':hover')) {
    state.settleTimer = setTimeout(() => {
      state.settleTimer = null;
      if (!header.isConnected) return;
      state.mode = 'idle';
      state.pendingClose = null;
      header.classList.add(SETTLING_CLASS);
      const fresh = tabsOf(header);
      const widths = steadyTabWidths(fresh.length, measureInnerWidth(header));
      state.widths = widths;
      applyWidths(fresh, widths);
      if (state.settlingClassTimer !== null) {
        clearTimeout(state.settlingClassTimer);
      }
      state.settlingClassTimer = setTimeout(() => {
        state.settlingClassTimer = null;
        header.classList.remove(SETTLING_CLASS);
      }, 180);
    }, TAB_STRIP_SETTLE_MS);
  }
}
