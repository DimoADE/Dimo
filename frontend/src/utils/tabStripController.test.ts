import { afterEach, describe, expect, it, vi } from 'vitest';
import { installTabStripLayout } from './tabStripController';

function createDockviewGroup(panelIds: string[]): {
  groupView: HTMLDivElement;
  header: HTMLDivElement;
  content: HTMLDivElement;
} {
  const groupView = document.createElement('div');
  groupView.className = 'dv-groupview';

  const header = document.createElement('div');
  header.className = 'dv-tabs-and-actions-container';
  Object.defineProperty(header, 'clientWidth', {
    configurable: true,
    value: 600,
  });

  const scrollable = document.createElement('div');
  scrollable.className = 'dv-scrollable';

  const tabsContainer = document.createElement('div');
  tabsContainer.className = 'dv-tabs-container';

  for (const id of panelIds) {
    const tab = document.createElement('div');
    tab.className = 'dv-tab';
    tab.dataset.panelId = id;
    tabsContainer.appendChild(tab);
  }

  scrollable.appendChild(tabsContainer);
  header.appendChild(scrollable);

  const content = document.createElement('div');
  content.className = 'dv-content-container';

  groupView.appendChild(header);
  groupView.appendChild(content);

  return { groupView, header, content };
}

async function flushMicrotasks(): Promise<void> {
  await Promise.resolve();
  await Promise.resolve();
}

describe('tabStripController installTabStripLayout', () => {
  afterEach(() => {
    document.body.innerHTML = '';
    vi.restoreAllMocks();
  });

  it('ignores streaming DOM mutations inside .dv-content-container without full-tree querySelectorAll', async () => {
    const root = document.createElement('div');
    root.className = 'dockview-theme-ayu';
    const viewContainer = document.createElement('div');
    viewContainer.className = 'dv-view-container';
    const { groupView, header, content } = createDockviewGroup(['p1', 'p2']);
    viewContainer.appendChild(groupView);
    root.appendChild(viewContainer);
    document.body.appendChild(root);

    const layout = installTabStripLayout(root);
    const tabs = header.querySelectorAll<HTMLElement>('.dv-tab');
    expect(tabs[0]?.style.width).toMatch(/px$/);

    const querySpy = vi.spyOn(root, 'querySelectorAll');

    for (let i = 0; i < 25; i += 1) {
      const token = document.createElement('span');
      token.textContent = `chunk-${i}`;
      content.appendChild(token);
    }
    await flushMicrotasks();

    expect(querySpy).not.toHaveBeenCalled();

    layout.dispose();
  });

  it('tears down observers and event listeners when a Dockview group is removed', async () => {
    const disconnectSpies: Array<ReturnType<typeof vi.fn>> = [];
    const OriginalResizeObserver = global.ResizeObserver;
    const resizeDisconnectSpies: Array<ReturnType<typeof vi.fn>> = [];

    global.ResizeObserver = vi.fn().mockImplementation(() => {
      const disconnect = vi.fn();
      resizeDisconnectSpies.push(disconnect);
      return {
        observe: vi.fn(),
        unobserve: vi.fn(),
        disconnect,
      };
    });

    const NativeMutationObserver = global.MutationObserver;
    class TrackingMutationObserver extends NativeMutationObserver {
      constructor(callback: MutationCallback) {
        super(callback);
        const origDisconnect = this.disconnect.bind(this);
        const spy = vi.fn(() => origDisconnect());
        disconnectSpies.push(spy);
        this.disconnect = spy;
      }
    }
    global.MutationObserver =
      TrackingMutationObserver as unknown as typeof MutationObserver;

    try {
      const root = document.createElement('div');
      const viewContainer = document.createElement('div');
      viewContainer.className = 'dv-view-container';
      root.appendChild(viewContainer);
      document.body.appendChild(root);

      const layout = installTabStripLayout(root);

      const { groupView, header } = createDockviewGroup(['p1']);
      const removeListenerSpy = vi.spyOn(header, 'removeEventListener');

      viewContainer.appendChild(groupView);
      await flushMicrotasks();

      expect(resizeDisconnectSpies.length).toBe(1);
      expect(resizeDisconnectSpies[0]).not.toHaveBeenCalled();

      const observersBeforeRemove = disconnectSpies.length;
      viewContainer.removeChild(groupView);
      await flushMicrotasks();

      // Header's ResizeObserver and pointer listeners are cleaned up immediately.
      expect(resizeDisconnectSpies[0]).toHaveBeenCalledTimes(1);
      expect(removeListenerSpy).toHaveBeenCalledWith(
        'pointerenter',
        expect.any(Function)
      );
      expect(removeListenerSpy).toHaveBeenCalledWith(
        'pointerleave',
        expect.any(Function)
      );
      expect(removeListenerSpy).toHaveBeenCalledWith(
        'pointerdown',
        expect.any(Function),
        true
      );
      expect(removeListenerSpy).toHaveBeenCalledWith(
        'pointerup',
        expect.any(Function),
        true
      );

      // The 2 header MutationObservers (list + class) and group structural observer were disconnected.
      const disconnectedCount = disconnectSpies
        .slice(0, observersBeforeRemove)
        .filter((spy) => spy.mock.calls.length > 0).length;
      expect(disconnectedCount).toBeGreaterThanOrEqual(3);

      layout.dispose();
    } finally {
      global.ResizeObserver = OriginalResizeObserver;
      global.MutationObserver = NativeMutationObserver;
    }
  });

  it('binds and unbinds tab headers when .dv-header-hidden is dynamically removed and re-added on .dv-groupview', async () => {
    const OriginalResizeObserver = global.ResizeObserver;
    global.ResizeObserver = vi.fn().mockImplementation(() => ({
      observe: vi.fn(),
      unobserve: vi.fn(),
      disconnect: vi.fn(),
    }));
    try {
      const root = document.createElement('div');
      const viewContainer = document.createElement('div');
      viewContainer.className = 'dv-view-container';
      const { groupView, header } = createDockviewGroup(['p1', 'p2']);
      groupView.classList.add('dv-header-hidden');
      viewContainer.appendChild(groupView);
      root.appendChild(viewContainer);
      document.body.appendChild(root);

      const removeListenerSpy = vi.spyOn(header, 'removeEventListener');
      const layout = installTabStripLayout(root);

      // Initially hidden -> tabs do not receive strip layout widths.
      const tabs = header.querySelectorAll<HTMLElement>('.dv-tab');
      expect(tabs[0]?.style.width).toBe('');

      // Dynamically removing .dv-header-hidden binds the header and lays out widths.
      groupView.classList.remove('dv-header-hidden');
      await flushMicrotasks();
      expect(tabs[0]?.style.width).toMatch(/px$/);
      expect(tabs[1]?.style.width).toMatch(/px$/);

      // Dynamically re-adding .dv-header-hidden cleanly unbinds the header.
      groupView.classList.add('dv-header-hidden');
      await flushMicrotasks();
      expect(removeListenerSpy).toHaveBeenCalledWith(
        'pointerenter',
        expect.any(Function)
      );

      layout.dispose();
    } finally {
      global.ResizeObserver = OriginalResizeObserver;
    }
  });
});
