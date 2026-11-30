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
  const container = header.querySelector(':scope > .dv-scrollable, :scope > .dv-tabs');
  const list =
    container?.querySelector(':scope > .dv-tabs-container') ??
    header.querySelector('.dv-tabs-container');
  if (!list) return [];
  return Array.from(list.querySelectorAll(':scope > .dv-tab'));
}

function tabListElement(header: HTMLElement): HTMLElement | null {
  return tabsOf(header)[0]?.parentElement ?? null;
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

function selectedIndex(tabs: readonly HTMLElement[]): number {
  const index = tabs.findIndex((tab) => tab.classList.contains('dv-active-tab'));
  return index < 0 ? 0 : index;
}

function readWidths(tabs: readonly HTMLElement[]): number[] {
  return tabs.map((tab) => {
    const inline = Number.parseFloat(tab.style.width);
    if (Number.isFinite(inline) && inline > 0) return inline;
    const measured = tab.getBoundingClientRect().width;
    return measured > 0 ? measured : TAB_STRIP_DEFAULT_WIDTH;
  });
}

function applyWidths(tabs: readonly HTMLElement[], widths: readonly number[]): void {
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
  const insertAt = dragInsertionFromPointer(sourceTab, clientX) ?? snapshot.tabs.length;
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
  const left = list?.getBoundingClientRect().left ?? header.getBoundingClientRect().left;
  return clientX - left;
}

/**
 * Owns resting widths, the close-preview freeze, and the in-strip drop gap
 * for every tab header under `root`.
 */
export function installTabStripLayout(root: HTMLElement): { dispose: () => void } {
  const headers = new Set<HTMLElement>();
  const observers: Array<{ disconnect: () => void }> = [];

  const stateFor = (header: HTMLElement): HeaderState => {
    const existing = headerStates.get(header);
    if (existing) return existing;
    const created: HeaderState = {
      mode: 'idle',
      widths: [],
      budget: -1,
      settleTimer: null,
      pendingClose: null,
    };
    headerStates.set(header, created);
    headers.add(header);
    return created;
  };

  const cancelSettle = (state: HeaderState) => {
    if (state.settleTimer !== null) {
      clearTimeout(state.settleTimer);
      state.settleTimer = null;
    }
  };

  const layoutIdle = (header: HTMLElement) => {
    const state = stateFor(header);
    if (state.mode !== 'idle') return;
    const tabs = tabsOf(header);
    const budget = measureInnerWidth(header);
    const widths = steadyTabWidths(tabs.length, budget, selectedIndex(tabs));
    const unchanged =
      state.budget === budget &&
      widths.length === state.widths.length &&
      widths.every((width, index) => Math.round(width) === Math.round(state.widths[index] ?? -1));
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
    window.setTimeout(() => header.classList.remove(SETTLING_CLASS), 180);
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

  const bindHeader = (header: HTMLElement) => {
    if (headerStates.has(header) || header.closest('.dv-header-hidden')) return;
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
      if (!(closing instanceof HTMLElement) || !header.contains(closing)) return;
      const tab =
        event.button === 1
          ? closing
          : closing.closest('.dv-tab');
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
    classObserver.observe(header, {
      subtree: true,
      attributes: true,
      attributeFilter: ['class'],
    });
    const resizeObserver = new ResizeObserver(() => layoutIdle(header));
    resizeObserver.observe(header);

    observers.push(listObserver, classObserver, resizeObserver);
    observers.push({
      disconnect: () => {
        header.removeEventListener('pointerenter', onEnter);
        header.removeEventListener('pointerleave', onLeave);
        header.removeEventListener('pointerdown', onPointerDown, true);
        header.removeEventListener('pointerup', onPointerUp, true);
        const state = headerStates.get(header);
        if (state) cancelSettle(state);
      },
    });
  };

  const scan = () => {
    root
      .querySelectorAll<HTMLElement>('.dv-tabs-and-actions-container')
      .forEach(bindHeader);
  };
  scan();
  const rootObserver = new MutationObserver(scan);
  rootObserver.observe(root, { childList: true, subtree: true });
  observers.push(rootObserver);

  return {
    dispose: () => {
      observers.forEach((observer) => observer.disconnect());
      observers.length = 0;
      headers.forEach((header) => {
        const state = headerStates.get(header);
        if (state?.settleTimer !== null && state) clearTimeout(state.settleTimer);
        headerStates.delete(header);
      });
      headers.clear();
      root.querySelectorAll(`[${GAP_ATTR}]`).forEach((node) => node.remove());
    },
  };
}

function gapElement(header: HTMLElement): HTMLElement | null {
  const found = header.querySelector(`[${GAP_ATTR}]`);
  return found instanceof HTMLElement ? found : null;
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

export function updateTabStripDragFromPointer(
  sourceTab: HTMLElement,
  clientX: number
): void {
  const snapshot = dragSnapshots.get(sourceTab);
  if (!snapshot) return;
  const insertAt = dragInsertionFromPointer(sourceTab, clientX) ?? snapshot.tabs.length;
  const anchor = snapshot.tabs[insertAt] ?? null;
  const list = sourceTab.parentElement;
  const gap = list?.querySelector(`[${GAP_ATTR}]`);
  if (gap && gap.parentElement === list && gap.nextSibling === anchor) return;
  updateTabStripDragGap(sourceTab, anchor);
}

export function updateTabStripDragGap(
  sourceTab: HTMLElement,
  insertBefore: HTMLElement | null
): void {
  const header = headerFromTab(sourceTab);
  const list = sourceTab.parentElement;
  if (!header || !list) return;
  const sourceWidth = Number.parseFloat(sourceTab.dataset.tabStripWidth ?? '');
  const width = dropGapWidth(
    Number.isFinite(sourceWidth) && sourceWidth > 0
      ? sourceWidth
      : sourceTab.getBoundingClientRect().width
  );
  let gap = gapElement(header);
  if (!gap) {
    gap = document.createElement('div');
    gap.setAttribute(GAP_ATTR, 'true');
    gap.className = 'workspace-tab-drop-gap';
  }
  gap.style.width = `${Math.round(width)}px`;
  gap.style.flex = '0 0 auto';
  if (insertBefore && insertBefore.parentElement === list) {
    list.insertBefore(gap, insertBefore);
  } else {
    list.appendChild(gap);
  }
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
  headerFromTab(sourceTab)?.querySelector(`[${GAP_ATTR}]`)?.remove();
}

export function endTabStripDrag(sourceTab: HTMLElement): void {
  dragSnapshots.delete(sourceTab);
  const header = headerFromTab(sourceTab);
  sourceTab.classList.remove(DRAG_SOURCE_CLASS);
  header?.querySelector(`[${GAP_ATTR}]`)?.remove();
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
      state.mode = 'idle';
      state.pendingClose = null;
      header.classList.add(SETTLING_CLASS);
      const fresh = tabsOf(header);
      const widths = steadyTabWidths(
        fresh.length,
        measureInnerWidth(header),
        selectedIndex(fresh)
      );
      state.widths = widths;
      applyWidths(fresh, widths);
      window.setTimeout(() => header.classList.remove(SETTLING_CLASS), 180);
    }, TAB_STRIP_SETTLE_MS);
  }
}
