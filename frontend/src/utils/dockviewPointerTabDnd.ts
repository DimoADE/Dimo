import { getPanelData } from 'dockview-core';
import {
  beginTabStripDrag,
  endTabStripDrag,
  installTabStripLayout,
  pauseTabStripDragGap,
  restoreTabStripWidths,
  tabHeaderAtPoint,
  tabStripDropTarget,
  updateTabStripDragFromPointer,
} from './tabStripController';

interface PendingTabPointer {
  pointerId: number;
  tabElement: HTMLElement;
  startX: number;
  startY: number;
  lastX: number;
  lastY: number;
  holdTimer: number | null;
}

interface ResolvedDropTarget {
  dropzone: HTMLElement;
  clientX: number;
  clientY: number;
}

const DRAG_START_DISTANCE_PX = 4;
const DRAG_LONG_PRESS_MS = 220;
const CLICK_SUPPRESSION_MS = 250;

function isInteractiveTabControl(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return false;
  return Boolean(
    target.closest(
      '.dv-default-tab-action, button, [role="button"], input, textarea, select'
    )
  );
}

function createSyntheticDragEvent(
  type: string,
  clientX: number,
  clientY: number,
  bubbles = true
): DragEvent {
  let event: DragEvent;
  if (typeof DragEvent === 'function') {
    event = new DragEvent(type, {
      bubbles,
      cancelable: true,
      clientX,
      clientY,
    });
  } else {
    event = new MouseEvent(type, {
      bubbles,
      cancelable: true,
      clientX,
      clientY,
    }) as unknown as DragEvent;
  }

  if (event.clientX !== clientX) {
    Object.defineProperty(event, 'clientX', { value: clientX });
  }
  if (event.clientY !== clientY) {
    Object.defineProperty(event, 'clientY', { value: clientY });
  }
  return event;
}

const GHOST_CURSOR_OFFSET_PX = 10;
const GHOST_VIEWPORT_MARGIN_PX = 8;
const DEFAULT_GHOST_WIDTH_PX = 168;
const DEFAULT_GHOST_HEIGHT_PX = 32;

function clamp(value: number, min: number, max: number): number {
  if (max < min) return min;
  return Math.min(Math.max(value, min), max);
}

function updateTabDragGhostPosition(
  ghost: HTMLElement | null,
  clientX: number,
  clientY: number
): void {
  if (!ghost) return;
  const width =
    Number.parseFloat(ghost.style.width) ||
    ghost.offsetWidth ||
    DEFAULT_GHOST_WIDTH_PX;
  const height =
    Number.parseFloat(ghost.style.height) ||
    ghost.offsetHeight ||
    DEFAULT_GHOST_HEIGHT_PX;
  const viewportWidth = window.innerWidth;
  const viewportHeight = window.innerHeight;
  const rawLeft = Math.round(clientX + GHOST_CURSOR_OFFSET_PX);
  const rawTop = Math.round(clientY + GHOST_CURSOR_OFFSET_PX);
  const left =
    viewportWidth > width + GHOST_VIEWPORT_MARGIN_PX * 2
      ? clamp(
          rawLeft,
          GHOST_VIEWPORT_MARGIN_PX,
          viewportWidth - width - GHOST_VIEWPORT_MARGIN_PX
        )
      : rawLeft;
  const top =
    viewportHeight > height + GHOST_VIEWPORT_MARGIN_PX * 2
      ? clamp(
          rawTop,
          GHOST_VIEWPORT_MARGIN_PX,
          viewportHeight - height - GHOST_VIEWPORT_MARGIN_PX
        )
      : rawTop;
  ghost.style.left = `${Math.round(left)}px`;
  ghost.style.top = `${Math.round(top)}px`;
}

function createTabDragGhost(
  tabElement: HTMLElement,
  clientX: number,
  clientY: number
): HTMLElement {
  const rect = tabElement.getBoundingClientRect();
  const inlineWidth = Number.parseFloat(tabElement.style.width);
  const ghostWidth = Math.round(
    rect.width > 0
      ? rect.width
      : Number.isFinite(inlineWidth) && inlineWidth > 0
        ? inlineWidth
        : DEFAULT_GHOST_WIDTH_PX
  );
  const ghostHeight = Math.round(
    rect.height > 0 ? rect.height : DEFAULT_GHOST_HEIGHT_PX
  );

  const ghost = tabElement.cloneNode(true) as HTMLElement;
  ghost.removeAttribute('style');
  ghost.removeAttribute('draggable');
  ghost.classList.remove(
    'workspace-tab-drag-source',
    'dv-active-tab',
    'dv-inactive-tab'
  );
  ghost.classList.add('workspace-tab-drag-ghost');
  ghost.setAttribute('data-dockview-tab-drag-ghost', 'true');
  ghost.style.position = 'fixed';
  ghost.style.width = `${ghostWidth}px`;
  ghost.style.height = `${ghostHeight}px`;
  ghost.style.pointerEvents = 'none';
  ghost.style.zIndex = '100000';

  (tabElement.closest('.legacy-design') ?? document.body).appendChild(ghost);
  updateTabDragGhostPosition(ghost, clientX, clientY);
  return ghost;
}

function eventBubbles(dropzone: HTMLElement): boolean {
  return !dropzone.closest('.dv-tabs-and-actions-container');
}

function resolveDropTargetAtPoint(
  rootElement: HTMLElement,
  clientX: number,
  clientY: number,
  fallbackTarget?: EventTarget | null
): ResolvedDropTarget | null {
  const fromPoint =
    typeof document.elementFromPoint === 'function'
      ? document.elementFromPoint(clientX, clientY)
      : null;
  const hit =
    fromPoint ?? (fallbackTarget instanceof Element ? fallbackTarget : null);

  if (!hit || !rootElement.contains(hit)) {
    return null;
  }

  const tab = hit.closest('.dv-tab');
  if (
    tab instanceof HTMLElement &&
    rootElement.contains(tab) &&
    !tab.closest('.dv-tabs-overflow-container')
  ) {
    return {
      dropzone: tab,
      clientX,
      clientY,
    };
  }

  const header = hit.closest('.dv-tabs-and-actions-container');
  if (
    header instanceof HTMLElement &&
    rootElement.contains(header) &&
    !header.closest('.dv-header-hidden')
  ) {
    const tabs = Array.from(
      header.querySelectorAll<HTMLElement>('.dv-tabs-container > .dv-tab')
    );

    if (hit.closest('.dv-tabs-container, .dv-scrollable') && tabs.length > 0) {
      for (const candidate of tabs) {
        const rect = candidate.getBoundingClientRect();
        if (
          rect.width > 0 &&
          clientX >= rect.left - 6 &&
          clientX <= rect.right + 6
        ) {
          return {
            dropzone: candidate,
            clientX: clamp(clientX, rect.left + 1, rect.right - 1),
            clientY: rect.height > 0 ? rect.top + rect.height / 2 : clientY,
          };
        }
      }
    }

    const voidContainer = header.querySelector<HTMLElement>(
      ':scope > .dv-void-container'
    );
    if (voidContainer) {
      const rect = voidContainer.getBoundingClientRect();
      if (rect.width > 0 && rect.height > 0) {
        return {
          dropzone: voidContainer,
          clientX: rect.left + rect.width / 2,
          clientY: rect.top + rect.height / 2,
        };
      }
      if (tabs.length > 0) {
        const lastTab = tabs[tabs.length - 1];
        const lastRect = lastTab.getBoundingClientRect();
        if (lastRect.width > 0 && lastRect.height > 0) {
          return {
            dropzone: voidContainer,
            clientX,
            clientY,
          };
        }
      }
      return {
        dropzone: voidContainer,
        clientX,
        clientY,
      };
    }
  }

  const dropTargetOverlay = hit.closest(
    '.dv-drop-target-anchor, .dv-drop-target-dropzone'
  );
  if (
    dropTargetOverlay instanceof HTMLElement &&
    rootElement.contains(dropTargetOverlay)
  ) {
    return {
      dropzone: dropTargetOverlay,
      clientX,
      clientY,
    };
  }

  const renderOverlay = hit.closest('.dv-render-overlay');
  if (
    renderOverlay instanceof HTMLElement &&
    rootElement.contains(renderOverlay)
  ) {
    return {
      dropzone: renderOverlay,
      clientX,
      clientY,
    };
  }

  const contentContainer = hit.closest('.dv-content-container');
  if (
    contentContainer instanceof HTMLElement &&
    rootElement.contains(contentContainer)
  ) {
    return {
      dropzone: contentContainer,
      clientX,
      clientY,
    };
  }

  return null;
}

/**
 * Bridges Dockview tab drag-and-drop onto pointer events so Windows WebView2
 * (`wry`'s native `DragDropController`, which sets `DROPEFFECT_NONE` / `no-drop`
 * for non-file HTML5 drags) never hijacks internal tab drags, while keeping
 * Dockview's own `LocalSelectionTransfer` and `Droptarget` pipeline intact.
 */
export function installDockviewPointerTabDnd(rootElement: HTMLElement): {
  dispose: () => void;
} {
  let pending: PendingTabPointer | null = null;
  let activeSourceTab: HTMLElement | null = null;
  let currentDropzone: HTMLElement | null = null;
  let lastResolved: ResolvedDropTarget | null = null;
  let ghostElement: HTMLElement | null = null;
  let previousBodyCursor = '';
  let isDispatchingSyntheticDragStart = false;
  let isReplayingTabActivation = false;
  let suppressClickUntil = 0;

  const clearPending = () => {
    if (pending?.holdTimer !== null && pending?.holdTimer !== undefined) {
      window.clearTimeout(pending.holdTimer);
    }
    pending = null;
  };

  const replayTabActivation = (
    tabElement: HTMLElement,
    clientX: number,
    clientY: number
  ) => {
    if (!tabElement.isConnected) return;
    isReplayingTabActivation = true;
    try {
      const activationEvent =
        typeof PointerEvent === 'function'
          ? new PointerEvent('pointerdown', {
              bubbles: true,
              cancelable: true,
              button: 0,
              buttons: 1,
              clientX,
              clientY,
            })
          : new MouseEvent('pointerdown', {
              bubbles: true,
              cancelable: true,
              button: 0,
              buttons: 1,
              clientX,
              clientY,
            });
      tabElement.dispatchEvent(activationEvent);
    } finally {
      isReplayingTabActivation = false;
    }
  };

  const clearCurrentDropzone = (clientX: number, clientY: number) => {
    if (currentDropzone) {
      const target = currentDropzone;
      currentDropzone = null;
      lastResolved = null;
      target.dispatchEvent(
        createSyntheticDragEvent('dragleave', clientX, clientY)
      );
    }
  };

  const updateHoveredDropTarget = (
    clientX: number,
    clientY: number,
    fallbackTarget?: EventTarget | null
  ) => {
    const tabHeader = activeSourceTab
      ? tabHeaderAtPoint(rootElement, clientX, clientY)
      : null;
    if (activeSourceTab && tabHeader) {
      updateTabStripDragFromPointer(activeSourceTab, tabHeader, clientX);
      clearCurrentDropzone(clientX, clientY);
      return;
    }
    if (activeSourceTab) pauseTabStripDragGap(activeSourceTab);

    const resolved = resolveDropTargetAtPoint(
      rootElement,
      clientX,
      clientY,
      fallbackTarget
    );

    if (resolved?.dropzone !== currentDropzone) {
      clearCurrentDropzone(clientX, clientY);
      if (resolved) {
        currentDropzone = resolved.dropzone;
        currentDropzone.dispatchEvent(
          createSyntheticDragEvent(
            'dragenter',
            resolved.clientX,
            resolved.clientY,
            eventBubbles(resolved.dropzone)
          )
        );
      }
    }

    if (resolved && currentDropzone) {
      lastResolved = resolved;
      currentDropzone.dispatchEvent(
        createSyntheticDragEvent(
          'dragover',
          resolved.clientX,
          resolved.clientY,
          eventBubbles(resolved.dropzone)
        )
      );
    }
  };

  const endActiveDragSession = (
    clientX: number,
    clientY: number,
    commitDrop: boolean,
    fallbackTarget?: EventTarget | null
  ) => {
    const sourceTab = activeSourceTab;
    const sourceHeader = sourceTab?.closest('.dv-tabs-and-actions-container');
    const dropHeader =
      commitDrop && sourceTab
        ? tabHeaderAtPoint(rootElement, clientX, clientY)
        : null;
    const reorderTarget =
      sourceTab && dropHeader
        ? tabStripDropTarget(sourceTab, dropHeader, clientX)
        : null;
    if (sourceTab) endTabStripDrag(sourceTab);
    activeSourceTab = null;
    clearPending();

    window.removeEventListener('pointermove', handleWindowPointerMove, true);
    window.removeEventListener('pointerup', handleWindowPointerUp, true);
    window.removeEventListener(
      'pointercancel',
      handleWindowPointerCancel,
      true
    );
    window.removeEventListener('keydown', handleWindowKeyDown, true);
    window.removeEventListener('blur', handleWindowBlur);

    if (ghostElement) {
      ghostElement.remove();
      ghostElement = null;
    }

    // Restore draggable attribute so Dockview's native drag pipeline works
    // again for the next drag interaction.
    if (sourceTab && sourceTab.getAttribute('draggable') === 'false') {
      sourceTab.setAttribute('draggable', 'true');
    }

    document.body.style.cursor = previousBodyCursor;

    if (reorderTarget) {
      const rect = reorderTarget.getBoundingClientRect();
      const dropX = rect.width > 0 ? rect.left + rect.width * 0.25 : clientX;
      const dropY = rect.height > 0 ? rect.top + rect.height / 2 : clientY;
      reorderTarget.dispatchEvent(
        createSyntheticDragEvent('dragover', dropX, dropY, false)
      );
      reorderTarget.dispatchEvent(
        createSyntheticDragEvent('drop', dropX, dropY, false)
      );
      if (sourceHeader instanceof HTMLElement) {
        restoreTabStripWidths(sourceHeader);
        requestAnimationFrame(() => restoreTabStripWidths(sourceHeader));
      }
    } else if (commitDrop) {
      updateHoveredDropTarget(clientX, clientY, fallbackTarget);
      if (currentDropzone && lastResolved) {
        const dropTarget = currentDropzone;
        const dropX = lastResolved.clientX;
        const dropY = lastResolved.clientY;
        currentDropzone = null;
        lastResolved = null;
        dropTarget.dispatchEvent(
          createSyntheticDragEvent(
            'drop',
            dropX,
            dropY,
            eventBubbles(dropTarget)
          )
        );
      }
    } else {
      clearCurrentDropzone(clientX, clientY);
    }

    clearCurrentDropzone(clientX, clientY);

    if (sourceTab) {
      sourceTab.dispatchEvent(
        createSyntheticDragEvent('dragend', clientX, clientY)
      );
    }
  };

  const beginActiveDragSession = (
    tabElement: HTMLElement,
    clientX: number,
    clientY: number
  ) => {
    if (activeSourceTab) return;
    if (pending?.holdTimer !== null && pending?.holdTimer !== undefined) {
      window.clearTimeout(pending.holdTimer);
      pending.holdTimer = null;
    }
    activeSourceTab = tabElement;
    previousBodyCursor = document.body.style.cursor;
    document.body.style.cursor = 'grabbing';

    // Strip draggable so the browser does not fire its own native dragstart
    // on top of our synthetic one — WebView2/Windows would otherwise set a
    // no-drop cursor before we can cancel via preventDefault().
    if (tabElement.hasAttribute('draggable')) {
      tabElement.setAttribute('draggable', 'false');
    }

    // Snapshot the floating ghost before beginTabStripDrag collapses the
    // source tab to zero width via .workspace-tab-drag-source.
    ghostElement = createTabDragGhost(tabElement, clientX, clientY);
    beginTabStripDrag(tabElement);

    window.addEventListener('pointermove', handleWindowPointerMove, true);
    window.addEventListener('pointerup', handleWindowPointerUp, true);
    window.addEventListener('pointercancel', handleWindowPointerCancel, true);
    window.addEventListener('keydown', handleWindowKeyDown, true);
    window.addEventListener('blur', handleWindowBlur);

    updateHoveredDropTarget(clientX, clientY, tabElement);
  };

  const startDragFromPending = (clientX: number, clientY: number) => {
    const current = pending;
    if (!current || activeSourceTab) return;
    if (current.holdTimer !== null) {
      window.clearTimeout(current.holdTimer);
      current.holdTimer = null;
    }
    const tabElement = current.tabElement;
    if (!tabElement.isConnected) {
      clearPending();
      return;
    }
    isDispatchingSyntheticDragStart = true;
    try {
      tabElement.dispatchEvent(
        createSyntheticDragEvent('dragstart', clientX, clientY)
      );
    } finally {
      isDispatchingSyntheticDragStart = false;
    }
  };

  const handleWindowPointerMove = (event: PointerEvent) => {
    if (activeSourceTab) {
      event.preventDefault();
      updateTabDragGhostPosition(ghostElement, event.clientX, event.clientY);
      updateHoveredDropTarget(event.clientX, event.clientY, event.target);
      return;
    }

    if (!pending || event.pointerId !== pending.pointerId) return;
    if ((event.buttons & 1) === 0) {
      clearPending();
      window.removeEventListener('pointermove', handleWindowPointerMove, true);
      window.removeEventListener('pointerup', handleWindowPointerUp, true);
      window.removeEventListener(
        'pointercancel',
        handleWindowPointerCancel,
        true
      );
      window.removeEventListener('blur', handleWindowBlur);
      return;
    }

    pending.lastX = event.clientX;
    pending.lastY = event.clientY;
    const dx = event.clientX - pending.startX;
    const dy = event.clientY - pending.startY;
    if (Math.hypot(dx, dy) < DRAG_START_DISTANCE_PX) {
      return;
    }

    startDragFromPending(event.clientX, event.clientY);
  };

  const handleWindowPointerUp = (event: PointerEvent) => {
    if (activeSourceTab) {
      event.preventDefault();
      suppressClickUntil = Date.now() + CLICK_SUPPRESSION_MS;
      endActiveDragSession(event.clientX, event.clientY, true, event.target);
      return;
    }
    const clicked = pending;
    clearPending();
    window.removeEventListener('pointermove', handleWindowPointerMove, true);
    window.removeEventListener('pointerup', handleWindowPointerUp, true);
    window.removeEventListener(
      'pointercancel',
      handleWindowPointerCancel,
      true
    );
    window.removeEventListener('blur', handleWindowBlur);

    if (
      clicked &&
      event.pointerId === clicked.pointerId &&
      event.button === 0
    ) {
      replayTabActivation(clicked.tabElement, event.clientX, event.clientY);
    }
  };

  const handleWindowPointerCancel = (event: PointerEvent) => {
    if (activeSourceTab) {
      endActiveDragSession(event.clientX, event.clientY, false, event.target);
      return;
    }
    clearPending();
    window.removeEventListener('pointermove', handleWindowPointerMove, true);
    window.removeEventListener('pointerup', handleWindowPointerUp, true);
    window.removeEventListener(
      'pointercancel',
      handleWindowPointerCancel,
      true
    );
    window.removeEventListener('blur', handleWindowBlur);
  };

  const handleWindowKeyDown = (event: KeyboardEvent) => {
    if (event.key === 'Escape' && activeSourceTab) {
      event.preventDefault();
      endActiveDragSession(0, 0, false);
    }
  };

  const handleWindowBlur = () => {
    if (activeSourceTab) {
      endActiveDragSession(0, 0, false);
      return;
    }
    clearPending();
    window.removeEventListener('pointermove', handleWindowPointerMove, true);
    window.removeEventListener('pointerup', handleWindowPointerUp, true);
    window.removeEventListener(
      'pointercancel',
      handleWindowPointerCancel,
      true
    );
    window.removeEventListener('blur', handleWindowBlur);
  };

  const handleRootPointerDown = (event: PointerEvent) => {
    if (isReplayingTabActivation) {
      return;
    }
    if (event.button !== 0 || event.shiftKey || event.defaultPrevented) {
      return;
    }
    if (isInteractiveTabControl(event.target)) {
      return;
    }
    const target = event.target instanceof Element ? event.target : null;
    const tabElement = target?.closest('.dv-tab');
    if (
      !(tabElement instanceof HTMLElement) ||
      !rootElement.contains(tabElement) ||
      tabElement.closest('.dv-tabs-overflow-container')
    ) {
      return;
    }

    if (activeSourceTab) {
      endActiveDragSession(event.clientX, event.clientY, false);
    }

    // Prevent Dockview from immediately activating/opening the tab on
    // pointerdown. A quick release activates the tab; holding or dragging
    // initiates drag-and-drop without switching away from the active tab.
    event.preventDefault();

    clearPending();
    pending = {
      pointerId: event.pointerId,
      tabElement,
      startX: event.clientX,
      startY: event.clientY,
      lastX: event.clientX,
      lastY: event.clientY,
      holdTimer: window.setTimeout(() => {
        if (!pending || pending.tabElement !== tabElement) return;
        startDragFromPending(pending.lastX, pending.lastY);
      }, DRAG_LONG_PRESS_MS),
    };

    window.addEventListener('pointermove', handleWindowPointerMove, true);
    window.addEventListener('pointerup', handleWindowPointerUp, true);
    window.addEventListener('pointercancel', handleWindowPointerCancel, true);
    window.addEventListener('blur', handleWindowBlur);
  };

  const handleRootClickCapture = (event: MouseEvent) => {
    if (Date.now() >= suppressClickUntil) {
      return;
    }
    const target = event.target instanceof Element ? event.target : null;
    if (!target?.closest('.dv-tab')) {
      return;
    }
    event.preventDefault();
    event.stopPropagation();
  };

  // Chromium records the draggable candidate on mousedown, so even after our
  // pointermove handler dispatches a synthetic dragstart and sets
  // draggable="false", the browser still fires a trusted native dragstart.
  // If that second dragstart reaches Dockview's TabDragHandler, its
  // `this.dataDisposable.value = this.getData(event)` evaluates getData() first
  // and then disposes the previous disposable, wiping LocalSelectionTransfer,
  // showing the native ghost image, and firing pointercancel to kill our drag.
  // Intercept and cancel any duplicate native dragstart in capture phase before
  // TabDragHandler can see it.
  const handleRootDragStartCapture = (event: DragEvent) => {
    if (isDispatchingSyntheticDragStart || !activeSourceTab) {
      return;
    }
    event.preventDefault();
    event.stopPropagation();
  };

  const handleRootDragStart = (event: DragEvent) => {
    const target = event.target instanceof Element ? event.target : null;
    const tabElement = target?.closest('.dv-tab');
    if (
      !(tabElement instanceof HTMLElement) ||
      !rootElement.contains(tabElement) ||
      tabElement.closest('.dv-tabs-overflow-container')
    ) {
      return;
    }

    // Synthetic dragstart dispatched by our own pointer-move / long-press
    // handler: always cancel the native drag and bridge to our ghost-based
    // system. The native WebView2 OLE DoDragDrop would otherwise set a no-drop
    // cursor on Windows.
    if (isDispatchingSyntheticDragStart) {
      if (!getPanelData()) {
        return;
      }
      event.preventDefault();
      const startX = event.clientX || pending?.lastX || pending?.startX || 0;
      const startY = event.clientY || pending?.lastY || pending?.startY || 0;
      beginActiveDragSession(tabElement, startX, startY);
      return;
    }

    // For native dragstart events we still need to verify that Dockview's
    // TabDragHandler has populated LocalSelectionTransfer with a PanelTransfer
    // before bridging — otherwise the drop payload would be empty.
    const shouldBridgeWithPointer =
      pending?.tabElement === tabElement || event.isTrusted;
    if (!shouldBridgeWithPointer) {
      return;
    }

    const panelData = getPanelData();
    if (!panelData) {
      return;
    }

    // Prevent WebView2's native OLE DoDragDrop loop (which wry turns into a
    // prohibited no-drop cursor on Windows) AFTER Dockview's TabDragHandler
    // has already populated LocalSelectionTransfer.
    event.preventDefault();

    const startX = event.clientX || pending?.lastX || pending?.startX || 0;
    const startY = event.clientY || pending?.lastY || pending?.startY || 0;
    beginActiveDragSession(tabElement, startX, startY);
  };

  rootElement.addEventListener('pointerdown', handleRootPointerDown, true);
  rootElement.addEventListener('click', handleRootClickCapture, true);
  rootElement.addEventListener('dragstart', handleRootDragStartCapture, true);
  rootElement.addEventListener('dragstart', handleRootDragStart, false);
  const tabStripLayout = installTabStripLayout(rootElement);

  return {
    dispose: () => {
      tabStripLayout.dispose();
      if (activeSourceTab) {
        endActiveDragSession(0, 0, false);
      }
      clearPending();
      window.removeEventListener('pointermove', handleWindowPointerMove, true);
      window.removeEventListener('pointerup', handleWindowPointerUp, true);
      window.removeEventListener(
        'pointercancel',
        handleWindowPointerCancel,
        true
      );
      window.removeEventListener('keydown', handleWindowKeyDown, true);
      window.removeEventListener('blur', handleWindowBlur);
      rootElement.removeEventListener(
        'pointerdown',
        handleRootPointerDown,
        true
      );
      rootElement.removeEventListener('click', handleRootClickCapture, true);
      rootElement.removeEventListener(
        'dragstart',
        handleRootDragStartCapture,
        true
      );
      rootElement.removeEventListener('dragstart', handleRootDragStart, false);
    },
  };
}
