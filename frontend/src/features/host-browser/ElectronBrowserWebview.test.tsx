import { StrictMode } from 'react';
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const invokeMock = vi.fn();
const ipcEventListeners = new Map<string, Set<(payload: unknown) => void>>();
const runtimeState = { isElectron: true };

vi.mock('@/lib/desktopShell', () => ({
  getDesktopShell: () => ({
    invoke: invokeMock,
    events: {
      listen: async (event: string, handler: (payload: unknown) => void) => {
        let set = ipcEventListeners.get(event);
        if (!set) {
          set = new Set();
          ipcEventListeners.set(event, set);
        }
        set.add(handler);
        return () => {
          set?.delete(handler);
        };
      },
    },
  }),
  hasElectronDesktopRuntime: () => runtimeState.isElectron,
}));

function emitDesktopEvent(event: string, payload: unknown): void {
  for (const handler of ipcEventListeners.get(event) ?? []) {
    handler(payload);
  }
}

import { ElectronBrowserHost } from './ElectronBrowserHost';
import {
  ELECTRON_BROWSER_WAKE_TAB_EVENT,
  ElectronBrowserWebview,
  electronPartitionForProfile,
} from './ElectronBrowserWebview';
import {
  MAX_WEBVIEW_CRASH_RECOVERIES,
  WEBVIEW_POINTER_DOWN_CHANNEL,
} from './HostedElectronBrowserWebview';
import {
  resetBrowserChromeForTests,
  recordAgentActivity,
} from './browserChromeStore';
import { closeBrowserTabOnce } from './browserPanelLifetime';
import {
  notifyCanvasBrowserViewportChange,
  resetElectronBrowserSurfaceStoreForTests,
  setBrowserOverlayDragging,
  setCanvasBrowserInteracting,
  setElectronBrowserTabKeepAwake,
  unregisterElectronBrowserTab,
  wakeElectronBrowserTab,
} from './electronBrowserSurfaceStore';
import { BrowserSurfaceViewport } from './panel/BrowserSurfaceViewport';
import { BrowserToolbar } from './panel/BrowserToolbar';

interface MockWebviewElement extends HTMLElement {
  getWebContentsId?: () => number;
  canGoBack?: () => boolean;
  getURL?: () => string;
  isCurrentlyAudible?: () => boolean;
}

const activeSpies: Array<{ mockRestore: () => void }> = [];

function mockRect(
  element: Element,
  rect: { left: number; top: number; width: number; height: number }
): void {
  const domRect = {
    x: rect.left,
    y: rect.top,
    left: rect.left,
    top: rect.top,
    right: rect.left + rect.width,
    bottom: rect.top + rect.height,
    width: rect.width,
    height: rect.height,
    toJSON: () => ({}),
  } as DOMRect;
  activeSpies.push(
    vi.spyOn(element, 'getBoundingClientRect').mockReturnValue(domRect)
  );
}

describe('ElectronBrowserWebview', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    invokeMock.mockReset();
    invokeMock.mockResolvedValue({ ok: true });
    ipcEventListeners.clear();
    runtimeState.isElectron = true;
    resetBrowserChromeForTests();
    resetElectronBrowserSurfaceStoreForTests();
  });

  afterEach(() => {
    cleanup();
    while (activeSpies.length > 0) {
      activeSpies.pop()?.mockRestore();
    }
    ipcEventListeners.clear();
    runtimeState.isElectron = true;
    resetBrowserChromeForTests();
    resetElectronBrowserSurfaceStoreForTests();
    vi.useRealTimers();
  });

  it('maps persistent and ephemeral profiles to isolated webview partitions', () => {
    expect(electronPartitionForProfile('default', 'tab-1')).toBe(
      'persist:dimo-browser-default'
    );
    expect(electronPartitionForProfile('Work Account', 'tab-1')).toBe(
      'persist:dimo-browser-work-account'
    );
    expect(electronPartitionForProfile('ephemeral', 'tab-9')).toBe(
      'dimo-browser-ephemeral-tab-9'
    );
  });

  it('attaches webContentsId on dom-ready and detaches on unmount (standalone fallback)', () => {
    const onHistory = vi.fn();
    const { unmount } = render(
      <ElectronBrowserWebview
        tabId="tab-1"
        url="https://example.com"
        profileId="default"
        surfaceHost="dockview"
        panelVisible={true}
        onHistoryAvailabilityChange={onHistory}
      />
    );

    const webview = screen.getByTestId(
      'electron-browser-webview'
    ) as MockWebviewElement;
    expect(webview.getAttribute('partition')).toBe(
      'persist:dimo-browser-default'
    );
    expect(webview.getAttribute('src')).toBe('https://example.com');
    expect(webview.style.display).toBe('flex');

    webview.getWebContentsId = () => 77;
    webview.canGoBack = () => true;
    webview.getURL = () => 'https://example.com/loaded';

    act(() => {
      webview.dispatchEvent(new Event('dom-ready'));
    });

    expect(invokeMock).toHaveBeenCalledWith('electron_browser_attach', {
      tabId: 'tab-1',
      webContentsId: 77,
      profileId: 'default',
      url: 'https://example.com/loaded',
    });
    expect(onHistory).toHaveBeenCalledWith(true);

    unmount();

    expect(invokeMock).toHaveBeenCalledWith('electron_browser_detach', {
      tabId: 'tab-1',
      webContentsId: 77,
    });
  });

  it('recovers a refused canvas guest attach on the next dom-ready', async () => {
    invokeMock.mockResolvedValueOnce({ ok: false });
    render(
      <ElectronBrowserWebview
        tabId="retry"
        url="https://example.com"
        profileId="default"
        surfaceHost="canvas"
        panelVisible
      />
    );
    const guest = screen.getByTestId(
      'electron-browser-webview'
    ) as MockWebviewElement;
    guest.getWebContentsId = () => 94;
    await act(async () => {
      guest.dispatchEvent(new Event('did-attach'));
    });
    await act(async () => {
      guest.dispatchEvent(new Event('dom-ready'));
    });
    expect(
      invokeMock.mock.calls.filter(
        ([name]) => name === 'electron_browser_attach'
      )
    ).toHaveLength(2);
  });

  it('binds a replacement guest when the kept-alive canvas is revealed', async () => {
    const canvas = (visible: boolean) => (
      <ElectronBrowserWebview
        tabId="kept-alive"
        url="https://example.com"
        profileId="default"
        surfaceHost="canvas"
        panelVisible={visible}
      />
    );
    const { rerender } = render(canvas(true));
    const guest = screen.getByTestId(
      'electron-browser-webview'
    ) as MockWebviewElement;
    guest.getWebContentsId = () => 101;
    await act(async () => {
      guest.dispatchEvent(new Event('did-attach'));
    });
    rerender(canvas(false));
    expect(guest.style.pointerEvents).toBe('none');
    guest.getWebContentsId = () => 102;
    rerender(canvas(true));
    expect(guest.style.pointerEvents).toBe('auto');
    expect(invokeMock).toHaveBeenCalledWith(
      'electron_browser_attach',
      expect.objectContaining({ tabId: 'kept-alive', webContentsId: 102 })
    );
    expect(invokeMock).not.toHaveBeenCalledWith(
      'electron_browser_detach',
      expect.anything()
    );
  });

  it('attaches eagerly on did-attach without duplicating attach on dom-ready', () => {
    render(
      <>
        <ElectronBrowserHost />
        <ElectronBrowserWebview
          tabId="tab-eager"
          url="https://eager.example.com"
          profileId="default"
          surfaceHost="dockview"
          panelVisible={true}
        />
      </>
    );

    const webview = screen.getByTestId(
      'electron-browser-webview'
    ) as MockWebviewElement;
    webview.getWebContentsId = () => 91;
    webview.getURL = () => 'https://eager.example.com';

    act(() => {
      webview.dispatchEvent(new Event('did-attach'));
      webview.dispatchEvent(new Event('dom-ready'));
    });

    const attachCalls = invokeMock.mock.calls.filter(
      ([cmd]) => cmd === 'electron_browser_attach'
    );
    expect(attachCalls).toHaveLength(1);
    expect(attachCalls[0][1]).toMatchObject({
      tabId: 'tab-eager',
      webContentsId: 91,
      url: 'https://eager.example.com',
    });
  });

  it('preserves the exact root webview DOM node across Dockview slot remounts and unmounts on tab close', async () => {
    const dispatchMock = vi.fn().mockResolvedValue({ ok: true });
    const { rerender } = render(
      <>
        <ElectronBrowserHost />
        <div data-testid="dock-slot-a">
          <ElectronBrowserWebview
            tabId="tab-persist"
            url="https://persist.example.com"
            profileId="default"
            surfaceHost="dockview"
            panelVisible={true}
          />
        </div>
      </>
    );

    const initialWebview = screen.getByTestId(
      'electron-browser-webview'
    ) as MockWebviewElement;
    initialWebview.getWebContentsId = () => 55;
    act(() => {
      initialWebview.dispatchEvent(new Event('did-attach'));
    });

    // Simulate Dockview splitting/reparenting where the panel slot unmounts and remounts.
    rerender(
      <>
        <ElectronBrowserHost />
        <div data-testid="dock-slot-empty" />
      </>
    );

    const stillMounted = screen.getByTestId('electron-browser-webview');
    expect(stillMounted).toBe(initialWebview);
    const wrapperHidden = screen.getByTestId('electron-browser-host-wrapper');
    expect(wrapperHidden.getAttribute('data-visible')).toBe('false');
    expect(
      invokeMock.mock.calls.filter(([cmd]) => cmd === 'electron_browser_detach')
    ).toHaveLength(0);

    // Remount the slot in a different container; the same <webview> is reused without reload.
    rerender(
      <>
        <ElectronBrowserHost />
        <div data-testid="dock-slot-b">
          <ElectronBrowserWebview
            tabId="tab-persist"
            url="https://persist.example.com"
            profileId="default"
            surfaceHost="dockview"
            panelVisible={true}
          />
        </div>
      </>
    );

    expect(screen.getByTestId('electron-browser-webview')).toBe(initialWebview);

    // Closing the tab via closeBrowserTabOnce unregisters and detaches the root webview.
    act(() => {
      void closeBrowserTabOnce(dispatchMock, 'tab-persist');
    });

    expect(screen.queryByTestId('electron-browser-webview')).toBeNull();
    expect(dispatchMock).toHaveBeenCalledWith('tab.close', {
      tabId: 'tab-persist',
    });
    expect(invokeMock).toHaveBeenCalledWith('electron_browser_detach', {
      tabId: 'tab-persist',
      webContentsId: 55,
    });
  });

  it('recovers from render-process-gone crashes up to MAX_WEBVIEW_CRASH_RECOVERIES and ignores clean-exit', () => {
    render(
      <>
        <ElectronBrowserHost />
        <ElectronBrowserWebview
          tabId="tab-crash"
          url="https://initial.example.com"
          profileId="default"
          surfaceHost="dockview"
          panelVisible={true}
        />
      </>
    );

    const firstWebview = screen.getByTestId(
      'electron-browser-webview'
    ) as MockWebviewElement;
    firstWebview.getURL = () => 'https://after-nav.example.com';
    act(() => {
      firstWebview.dispatchEvent(new Event('did-navigate'));
    });

    // clean-exit should not trigger recovery
    act(() => {
      const cleanExit = new Event('render-process-gone') as Event & {
        reason?: string;
      };
      cleanExit.reason = 'clean-exit';
      firstWebview.dispatchEvent(cleanExit);
    });
    expect(
      screen
        .getByTestId('electron-browser-webview')
        .getAttribute('data-generation')
    ).toBe('0');

    // Crashes increment generation and remount at last navigated URL
    for (let i = 1; i <= MAX_WEBVIEW_CRASH_RECOVERIES; i += 1) {
      const current = screen.getByTestId('electron-browser-webview');
      act(() => {
        const crashed = new Event('render-process-gone') as Event & {
          reason?: string;
        };
        crashed.reason = 'crashed';
        current.dispatchEvent(crashed);
      });
      const recovered = screen.getByTestId('electron-browser-webview');
      expect(recovered.getAttribute('data-generation')).toBe(String(i));
      expect(recovered.getAttribute('src')).toBe(
        'https://after-nav.example.com'
      );
    }

    // Beyond MAX_WEBVIEW_CRASH_RECOVERIES, no further remount occurs
    const capped = screen.getByTestId('electron-browser-webview');
    act(() => {
      const crashed = new Event('render-process-gone') as Event & {
        reason?: string;
      };
      crashed.reason = 'crashed';
      capped.dispatchEvent(crashed);
    });
    expect(
      screen
        .getByTestId('electron-browser-webview')
        .getAttribute('data-generation')
    ).toBe(String(MAX_WEBVIEW_CRASH_RECOVERIES));
  });

  it('renders canvas browser webviews inline inside the node DOM instead of app-root overlay so HUD and cards stack natively', () => {
    render(
      <>
        <ElectronBrowserHost />
        <div data-testid="workspace-canvas-stage" className="react-flow">
          <div
            data-testid="browser-node"
            className="react-flow__node"
            style={{ zIndex: 1 }}
          >
            <ElectronBrowserWebview
              tabId="tab-canvas-inline"
              url="https://github.com/"
              profileId="default"
              surfaceHost="canvas"
              panelVisible={true}
              surfaceZIndex={1}
              backgroundColor="#14171f"
            />
          </div>
          <div data-viewport-position="bottom-right">
            <div className="pointer-events-auto" data-testid="canvas-minimap" />
          </div>
        </div>
      </>
    );

    const slot = screen.getByTestId('electron-browser-surface-slot');
    const webview = screen.getByTestId('electron-browser-webview');

    // Webview lives directly inside the canvas node slot (never duplicated in ElectronBrowserHost)
    expect(slot.contains(webview)).toBe(true);
    expect(screen.queryByTestId('electron-browser-host-wrapper')).toBeNull();
    expect(
      screen.queryByTestId('electron-browser-occlusion-snapshot')
    ).toBeNull();
    expect(webview.style.width).toBe('100%');
    expect(webview.style.height).toBe('100%');
    expect(webview.style.visibility).toBe('visible');
    expect(webview.style.pointerEvents).toBe('auto');

    // During canvas pan/drag or overlay drag, pointer-events disable cleanly and recover immediately
    act(() => {
      setCanvasBrowserInteracting(true);
    });
    expect(webview.style.pointerEvents).toBe('none');

    act(() => {
      setCanvasBrowserInteracting(false);
    });
    expect(webview.style.pointerEvents).toBe('auto');

    act(() => {
      setBrowserOverlayDragging(true);
    });
    expect(webview.style.pointerEvents).toBe('none');

    act(() => {
      setBrowserOverlayDragging(false);
    });
    expect(webview.style.pointerEvents).toBe('auto');

    act(() => {
      unregisterElectronBrowserTab('tab-canvas-inline');
    });
  });

  it('bubbles guest pointerdown ipc-message from an inline canvas webview to the node ancestor and notifies onSurfacePointerDown', () => {
    const onParentPointerDown = vi.fn();
    const onSurfacePointerDown = vi.fn();

    render(
      <>
        <ElectronBrowserHost />
        <div onPointerDownCapture={onParentPointerDown}>
          <ElectronBrowserWebview
            tabId="tab-pointer"
            url="https://pointer.example.com"
            profileId="default"
            surfaceHost="canvas"
            panelVisible={true}
            onSurfacePointerDown={onSurfacePointerDown}
          />
        </div>
      </>
    );

    const webview = screen.getByTestId('electron-browser-webview');
    act(() => {
      const ipcEvent = new Event('ipc-message') as Event & {
        channel?: string;
        args?: unknown[];
      };
      ipcEvent.channel = WEBVIEW_POINTER_DOWN_CHANNEL;
      ipcEvent.args = [{ button: 0 }];
      webview.dispatchEvent(ipcEvent);
    });

    expect(onParentPointerDown).toHaveBeenCalledTimes(1);
    expect(onSurfacePointerDown).toHaveBeenCalledTimes(1);
  });

  it('hibernates canvas cards only when truly offscreen outside the stage viewport and wakes on click', async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === 'electron_browser_capture_thumbnail') {
        return { mime: 'image/jpeg', data: 'ZmFrZQ==' };
      }
      return { ok: true };
    });

    render(
      <>
        <ElectronBrowserHost />
        <div data-testid="workspace-canvas-stage" className="react-flow">
          <ElectronBrowserWebview
            tabId="tab-canvas"
            url="https://canvas.example.com"
            profileId="default"
            surfaceHost="canvas"
            panelVisible={true}
            canHibernate={true}
            hibernateDelayMs={500}
          />
        </div>
      </>
    );

    const stage = screen.getByTestId('workspace-canvas-stage');
    const slot = screen.getByTestId('electron-browser-surface-slot');
    mockRect(stage, { left: 0, top: 0, width: 1000, height: 800 });
    mockRect(slot, { left: 100, top: 100, width: 400, height: 300 });

    act(() => {
      window.dispatchEvent(new Event('resize'));
    });

    // While inside the viewport, advancing timers must NOT hibernate.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(screen.getByTestId('electron-browser-webview')).toBeTruthy();
    expect(screen.queryByTestId('electron-browser-hibernated')).toBeNull();

    // Pan card completely offscreen beyond the 120px hibernation margin.
    mockRect(slot, { left: 1600, top: 100, width: 400, height: 300 });
    act(() => {
      window.dispatchEvent(new Event('resize'));
    });

    await act(async () => {
      await vi.advanceTimersByTimeAsync(500);
    });

    const hibernated = screen.getByTestId('electron-browser-hibernated');
    expect(hibernated).toBeTruthy();
    expect(screen.queryByTestId('electron-browser-webview')).toBeNull();

    const img = hibernated.querySelector('img');
    expect(img?.getAttribute('src')).toBe('data:image/jpeg;base64,ZmFrZQ==');

    // Clicking the hibernated card wakes the webview back up at the saved URL.
    fireEvent.click(hibernated);
    const woken = screen.getByTestId('electron-browser-webview');
    expect(woken.getAttribute('src')).toBe('https://canvas.example.com');
  });

  it('hibernates hidden idle dockview tabs after threshold, preserves metadata, and restores URL on focus', async () => {
    const { rerender } = render(
      <>
        <ElectronBrowserHost />
        <ElectronBrowserWebview
          tabId="tab-dock-idle"
          url="https://dock.example.com/docs"
          title="Example Docs"
          favicon="https://dock.example.com/favicon.ico"
          profileId="default"
          surfaceHost="dockview"
          panelVisible={false}
          canHibernate={true}
          hibernateDelayMs={500}
        />
      </>
    );

    // Before threshold elapses, live webview remains mounted.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(400);
    });
    expect(screen.getByTestId('electron-browser-webview')).toBeTruthy();
    expect(screen.queryByTestId('electron-browser-hibernated')).toBeNull();

    // Once idle threshold elapses, webview unmounts and lightweight placeholder preserves metadata.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(150);
    });
    const placeholder = screen.getByTestId('electron-browser-hibernated');
    expect(placeholder).toBeTruthy();
    expect(placeholder.getAttribute('data-hibernated-url')).toBe(
      'https://dock.example.com/docs'
    );
    expect(placeholder.textContent).toContain('Example Docs');
    expect(placeholder.textContent).toContain('https://dock.example.com/docs');
    expect(placeholder.querySelector('img')?.getAttribute('src')).toBe(
      'https://dock.example.com/favicon.ico'
    );
    expect(screen.queryByTestId('electron-browser-webview')).toBeNull();

    // Focusing the Dockview tab (panelVisible -> true) instantly restores the webview at the preserved URL.
    rerender(
      <>
        <ElectronBrowserHost />
        <ElectronBrowserWebview
          tabId="tab-dock-idle"
          url="https://dock.example.com/docs"
          title="Example Docs"
          favicon="https://dock.example.com/favicon.ico"
          profileId="default"
          surfaceHost="dockview"
          panelVisible={true}
          canHibernate={true}
          hibernateDelayMs={500}
        />
      </>
    );

    const restored = screen.getByTestId('electron-browser-webview');
    expect(restored.getAttribute('src')).toBe('https://dock.example.com/docs');
    expect(screen.queryByTestId('electron-browser-hibernated')).toBeNull();
  });

  it('never hibernates audible dockview tabs via media-started-playing or isCurrentlyAudible()', async () => {
    render(
      <>
        <ElectronBrowserHost />
        <ElectronBrowserWebview
          tabId="tab-dock-audio"
          url="https://music.example.com"
          profileId="default"
          surfaceHost="dockview"
          panelVisible={false}
          canHibernate={true}
          hibernateDelayMs={300}
        />
      </>
    );

    const webview = screen.getByTestId(
      'electron-browser-webview'
    ) as MockWebviewElement;
    let audible = true;
    webview.isCurrentlyAudible = () => audible;

    act(() => {
      webview.dispatchEvent(new Event('media-started-playing'));
    });

    await act(async () => {
      await vi.advanceTimersByTimeAsync(2_000);
    });
    expect(screen.getByTestId('electron-browser-webview')).toBeTruthy();
    expect(screen.queryByTestId('electron-browser-hibernated')).toBeNull();

    // Once media pauses and audio stops, tab hibernates after idle delay.
    audible = false;
    act(() => {
      webview.dispatchEvent(new Event('media-paused'));
    });

    await act(async () => {
      await vi.advanceTimersByTimeAsync(400);
    });
    expect(screen.getByTestId('electron-browser-hibernated')).toBeTruthy();
    expect(screen.queryByTestId('electron-browser-webview')).toBeNull();
  });

  it('never hibernates keep-awake pinned tabs and respects interaction grace window', async () => {
    const { rerender } = render(
      <>
        <ElectronBrowserHost />
        <ElectronBrowserWebview
          tabId="tab-dock-pinned"
          url="https://form.example.com"
          profileId="default"
          surfaceHost="dockview"
          panelVisible={false}
          canHibernate={true}
          hibernateDelayMs={200}
          interactionGraceMs={800}
        />
      </>
    );

    act(() => {
      setElectronBrowserTabKeepAwake('tab-dock-pinned', true);
    });

    await act(async () => {
      await vi.advanceTimersByTimeAsync(2_000);
    });
    expect(screen.getByTestId('electron-browser-webview')).toBeTruthy();
    expect(screen.queryByTestId('electron-browser-hibernated')).toBeNull();

    // Unpinning while simulating a recent interaction waits for the interaction grace window.
    const webview = screen.getByTestId('electron-browser-webview');
    act(() => {
      const ipcEvent = new Event('ipc-message') as Event & {
        channel?: string;
      };
      ipcEvent.channel = WEBVIEW_POINTER_DOWN_CHANNEL;
      webview.dispatchEvent(ipcEvent);
      setElectronBrowserTabKeepAwake('tab-dock-pinned', false);
    });

    await act(async () => {
      await vi.advanceTimersByTimeAsync(400);
    });
    // Past hibernateDelayMs (200ms), but still inside interactionGraceMs (800ms) -> stays awake.
    expect(screen.getByTestId('electron-browser-webview')).toBeTruthy();
    expect(screen.queryByTestId('electron-browser-hibernated')).toBeNull();

    await act(async () => {
      await vi.advanceTimersByTimeAsync(500);
    });
    // Now past grace window -> hibernates cleanly.
    expect(screen.getByTestId('electron-browser-hibernated')).toBeTruthy();

    // Clicking the Keep awake toggle on the placeholder wakes and pins the tab.
    fireEvent.click(screen.getByTestId('electron-browser-keep-awake-toggle'));
    expect(screen.getByTestId('electron-browser-webview')).toBeTruthy();

    rerender(
      <>
        <ElectronBrowserHost />
        <ElectronBrowserWebview
          tabId="tab-dock-pinned"
          url="https://form.example.com"
          profileId="default"
          surfaceHost="dockview"
          panelVisible={false}
          canHibernate={true}
          hibernateDelayMs={200}
          interactionGraceMs={800}
        />
      </>
    );
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2_000);
    });
    expect(screen.getByTestId('electron-browser-webview')).toBeTruthy();
  });

  it('renders ElectronBrowserHost with display: contents for Dockview tabs', () => {
    render(
      <>
        <ElectronBrowserHost />
        <ElectronBrowserWebview
          tabId="tab-stacking"
          url="https://stacking.example.com"
          profileId="default"
          surfaceHost="dockview"
          panelVisible={true}
        />
      </>
    );

    const host = screen.getByTestId('electron-browser-host');
    expect(host.style.display).toBe('contents');
    expect(host.style.zIndex).toBe('');
    expect(
      screen.getByTestId('electron-browser-host-wrapper')
    ).toBeInTheDocument();
  });

  it('keeps unattached Dockview webview paintable offscreen on Windows until did-attach fires', async () => {
    const platformDescriptor = Object.getOwnPropertyDescriptor(
      navigator,
      'platform'
    );
    const uaDescriptor = Object.getOwnPropertyDescriptor(
      navigator,
      'userAgent'
    );
    Object.defineProperty(navigator, 'platform', {
      configurable: true,
      value: 'Win32',
    });
    Object.defineProperty(navigator, 'userAgent', {
      configurable: true,
      value: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64)',
    });

    try {
      render(
        <>
          <ElectronBrowserHost />
          <ElectronBrowserWebview
            tabId="tab-win-hidden"
            url="https://github.com/"
            profileId="default"
            surfaceHost="dockview"
            panelVisible={false}
          />
        </>
      );

      const wrapper = screen.getByTestId('electron-browser-host-wrapper');
      const webview = screen.getByTestId(
        'electron-browser-webview'
      ) as MockWebviewElement;
      expect(wrapper.getAttribute('data-visible')).toBe('false');
      expect(wrapper.style.visibility).toBe('visible');

      webview.getWebContentsId = () => 303;
      webview.getURL = () => 'https://github.com/';

      await act(async () => {
        webview.dispatchEvent(new Event('did-attach'));
        await Promise.resolve();
      });

      expect(wrapper.style.visibility).toBe('hidden');
    } finally {
      if (platformDescriptor) {
        Object.defineProperty(navigator, 'platform', platformDescriptor);
      }
      if (uaDescriptor) {
        Object.defineProperty(navigator, 'userAgent', uaDescriptor);
      }
    }
  });

  it('does not send an unscoped electron_browser_detach before did-attach under React.StrictMode', () => {
    render(
      <StrictMode>
        <ElectronBrowserHost />
        <ElectronBrowserWebview
          tabId="tab-strict-attach"
          url="https://github.com/"
          profileId="default"
          surfaceHost="canvas"
          panelVisible={true}
        />
      </StrictMode>
    );

    const webview = screen.getByTestId(
      'electron-browser-webview'
    ) as MockWebviewElement;
    webview.getWebContentsId = () => 404;
    webview.getURL = () => 'https://github.com/';

    act(() => {
      webview.dispatchEvent(new Event('did-attach'));
    });

    const detachCalls = invokeMock.mock.calls.filter(
      ([cmd]) => cmd === 'electron_browser_detach'
    );
    expect(detachCalls).toHaveLength(0);

    const attachCalls = invokeMock.mock.calls.filter(
      ([cmd]) => cmd === 'electron_browser_attach'
    );
    expect(attachCalls).toHaveLength(1);
    expect(attachCalls[0][1]).toMatchObject({
      tabId: 'tab-strict-attach',
      webContentsId: 404,
    });
  });

  it('auto-wakes hibernated tabs on electron-browser-wake-tab MCP IPC and honors agent activity grace window', async () => {
    render(
      <>
        <ElectronBrowserHost />
        <ElectronBrowserWebview
          tabId="tab-mcp-wake"
          url="https://agent.example.com"
          profileId="default"
          surfaceHost="dockview"
          panelVisible={false}
          canHibernate={true}
          hibernateDelayMs={200}
          agentActivityGraceMs={900}
        />
      </>
    );

    // Flush async events.listen registration
    await act(async () => {
      await Promise.resolve();
      await vi.advanceTimersByTimeAsync(250);
    });
    expect(screen.getByTestId('electron-browser-hibernated')).toBeTruthy();
    expect(screen.queryByTestId('electron-browser-webview')).toBeNull();

    // Main process emits electron-browser-wake-tab for this tab -> wakes immediately.
    await act(async () => {
      emitDesktopEvent(ELECTRON_BROWSER_WAKE_TAB_EVENT, {
        tabId: 'tab-mcp-wake',
      });
    });
    expect(screen.getByTestId('electron-browser-webview')).toBeTruthy();
    expect(screen.queryByTestId('electron-browser-hibernated')).toBeNull();

    // Stays awake during agentActivityGraceMs (900ms), even past hibernateDelayMs (200ms).
    await act(async () => {
      await vi.advanceTimersByTimeAsync(500);
    });
    expect(screen.getByTestId('electron-browser-webview')).toBeTruthy();

    // Recording agent activity extends grace window further.
    act(() => {
      recordAgentActivity('tab-mcp-wake', 'click', 'done', Date.now());
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(500);
    });
    expect(screen.getByTestId('electron-browser-webview')).toBeTruthy();

    // Once agent activity grace window elapses cleanly, tab can hibernate again.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(500);
    });
    expect(screen.getByTestId('electron-browser-hibernated')).toBeTruthy();
  });

  it('wakes a hibernated tab immediately on programmatic URL change or toolbar wake signal', async () => {
    const { rerender } = render(
      <>
        <ElectronBrowserHost />
        <ElectronBrowserWebview
          tabId="tab-prog-wake"
          url="https://first.example.com"
          profileId="default"
          surfaceHost="dockview"
          panelVisible={false}
          canHibernate={true}
          hibernateDelayMs={200}
          interactionGraceMs={100}
        />
      </>
    );

    await act(async () => {
      await vi.advanceTimersByTimeAsync(250);
    });
    expect(screen.getByTestId('electron-browser-hibernated')).toBeTruthy();

    // Programmatic URL prop update wakes immediately and loads the new URL.
    rerender(
      <>
        <ElectronBrowserHost />
        <ElectronBrowserWebview
          tabId="tab-prog-wake"
          url="https://second.example.com"
          profileId="default"
          surfaceHost="dockview"
          panelVisible={false}
          canHibernate={true}
          hibernateDelayMs={200}
          interactionGraceMs={100}
        />
      </>
    );
    expect(screen.queryByTestId('electron-browser-hibernated')).toBeNull();
    expect(
      screen.getByTestId('electron-browser-webview').getAttribute('src')
    ).toBe('https://second.example.com');

    // Let it hibernate again, then trigger toolbar reload/navigate wake.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(250);
    });
    expect(screen.getByTestId('electron-browser-hibernated')).toBeTruthy();

    act(() => {
      wakeElectronBrowserTab('tab-prog-wake', { reason: 'user' });
    });
    expect(screen.queryByTestId('electron-browser-hibernated')).toBeNull();
    expect(screen.getByTestId('electron-browser-webview')).toBeTruthy();
  });

  it('auto-wakes a hibernated Canvas browser card when panned back into the stage viewport', async () => {
    const rafSpy = vi
      .spyOn(window, 'requestAnimationFrame')
      .mockImplementation((cb) => {
        cb(0);
        return 1;
      });
    activeSpies.push(rafSpy);

    render(
      <>
        <ElectronBrowserHost />
        <div data-testid="workspace-canvas-stage" className="react-flow">
          <ElectronBrowserWebview
            tabId="tab-canvas-panback"
            url="https://panback.example.com"
            profileId="default"
            surfaceHost="canvas"
            panelVisible={true}
            canHibernate={true}
            hibernateDelayMs={300}
          />
        </div>
      </>
    );

    const stage = screen.getByTestId('workspace-canvas-stage');
    const slot = screen.getByTestId('electron-browser-surface-slot');
    mockRect(stage, { left: 0, top: 0, width: 1000, height: 800 });
    mockRect(slot, { left: 1800, top: 100, width: 400, height: 300 });

    act(() => {
      notifyCanvasBrowserViewportChange(1);
    });

    await act(async () => {
      await vi.advanceTimersByTimeAsync(350);
    });
    expect(screen.getByTestId('electron-browser-hibernated')).toBeTruthy();
    expect(screen.queryByTestId('electron-browser-webview')).toBeNull();

    // Pan card back into viewport -> auto-wakes without clicking.
    mockRect(slot, { left: 120, top: 120, width: 400, height: 300 });
    act(() => {
      notifyCanvasBrowserViewportChange(1);
    });

    expect(screen.queryByTestId('electron-browser-hibernated')).toBeNull();
    expect(
      screen.getByTestId('electron-browser-webview').getAttribute('src')
    ).toBe('https://panback.example.com');
  });

  it('allows hibernation on default Control-granted tabs in BrowserSurfaceViewport and hides Keep Awake toggle outside Electron', async () => {
    const hostRef = { current: null };
    render(
      <>
        <ElectronBrowserHost />
        <BrowserSurfaceViewport
          hostRef={hostRef}
          error={null}
          tab={{
            tabId: 'tab-control-grant',
            url: 'https://granted.example.com',
            title: 'Granted Tab',
            grant: { level: 'control' },
          }}
          currentUrl="https://granted.example.com"
          isElectronSurface={true}
          activeProfileId="default"
          surfaceHost="dockview"
          panelVisible={false}
          picking={false}
          frozen={null}
          onReloadOrRetry={vi.fn()}
          onHistoryAvailabilityChange={vi.fn()}
          onSurfacePointerDown={vi.fn()}
        />
      </>
    );

    // Default Control grant must NOT permanently block idle hibernation.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10 * 60_000 + 100);
    });
    expect(screen.getByTestId('electron-browser-hibernated')).toBeTruthy();

    // Non-Electron toolbar hides the Electron-only Keep Awake toggle.
    runtimeState.isElectron = false;
    const noopRef = { current: null };
    const boolRef = { current: false };
    render(
      <BrowserToolbar
        tab={{
          tabId: 'tab-web',
          url: 'https://web.example.com',
          title: 'Web',
        }}
        canGoBack={false}
        loading={false}
        retryUrl={null}
        address="https://web.example.com"
        currentUrl="https://web.example.com"
        devtoolsEnabled={false}
        picking={false}
        suggestions={[]}
        suggestOpen={false}
        suggestIndex={0}
        matchingCredentials={[]}
        fillingCredentialId={null}
        bookmarks={[]}
        addressFieldRef={noopRef}
        addressFocusedRef={boolRef}
        addressDirtyRef={boolRef}
        onBack={vi.fn()}
        onForward={vi.fn()}
        onStopLoading={vi.fn()}
        onReloadOrRetry={vi.fn()}
        onAddressChange={vi.fn()}
        onSuggestOpenChange={vi.fn()}
        onSuggestIndexChange={vi.fn()}
        onNavigate={vi.fn()}
        onChooseSuggestion={vi.fn()}
        onGoToUrl={vi.fn()}
        onFillCredential={vi.fn()}
        onAddBookmarkCurrent={vi.fn()}
        onRemoveBookmark={vi.fn()}
        onCaptureScreenshot={vi.fn()}
        onOpenDevtools={vi.fn()}
        onTogglePick={vi.fn()}
        onShareGrant={vi.fn()}
      />
    );
    expect(screen.queryByTestId('browser-toolbar-keep-awake')).toBeNull();
  });
});
