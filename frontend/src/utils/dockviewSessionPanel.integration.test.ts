import { beforeAll, describe, expect, it, vi } from 'vitest';
import { createDockview, type DockviewApi } from 'dockview-core';
import {
  attachDockviewWorkspaceListeners,
  registerDockviewOverlayDropGuard,
  type DropTargetZone,
} from '@/components/layout/ideLayoutDockviewListeners';
import {
  closeEmptyTabBarGroups,
  ensureDockviewSessionPanel,
} from '@/components/layout/ideLayoutGroupNormalization';
import { DEFAULT_LAYOUT_ARRANGEMENT } from '@/lib/layoutArrangement';
import { PANEL_IDS, useLayoutStore } from '@/stores/useLayoutStore';
import { setSessionDockVisible } from './dockviewEditorGroup';
import { syncDockviewGroupRegistry } from './dockviewHelpers';
import {
  activatePanelWithoutDetaching,
  addSessionPanelWithoutStealingFocus,
  getLiveDockviewApi,
  isDockviewApiDisposed,
  revealSessionPanelWithoutStealingFocus,
} from './dockviewSessionPanel';

class ResizeObserverStub {
  observe() {}
  unobserve() {}
  disconnect() {}
}

beforeAll(() => {
  (globalThis as { ResizeObserver?: unknown }).ResizeObserver ??=
    ResizeObserverStub;
});

function createApi(width = 1600): DockviewApi {
  const container = document.createElement('div');
  document.body.appendChild(container);
  const api = createDockview(container, {
    createComponent: () => ({
      element: document.createElement('div'),
      init: () => {},
      dispose: () => {},
    }),
  });
  api.layout(width, 800, true);
  return api;
}

function buildWelcomeAndSessionGroup(api: DockviewApi) {
  const welcome = api.addPanel({
    id: PANEL_IDS.WELCOME,
    component: PANEL_IDS.WELCOME,
    title: 'Welcome',
  });
  (welcome.group as { id: string }).id = 'group-editor-1';

  const session = api.addGroup({
    id: 'group-right',
    referencePanel: welcome,
    direction: 'right',
    hideHeader: true,
    initialWidth: 434,
  });
  syncDockviewGroupRegistry(api);

  return { welcome, session };
}

describe('revealSessionPanelWithoutStealingFocus', () => {
  it('shows a session panel that was added inactive without stealing editor focus', () => {
    const api = createApi();
    const { welcome, session } = buildWelcomeAndSessionGroup(api);

    const panel = api.addPanel({
      id: PANEL_IDS.AI_CHAT,
      component: PANEL_IDS.AI_CHAT,
      title: 'Sessions',
      position: {
        referenceGroup: session,
        direction: 'within',
      },
      inactive: true,
    });

    expect(session.activePanel).toBeUndefined();
    expect(session.element.contains(panel.view.content.element)).toBe(false);

    welcome.api.setActive();
    revealSessionPanelWithoutStealingFocus(panel);

    expect(session.activePanel?.id).toBe(PANEL_IDS.AI_CHAT);
    expect(api.activePanel?.id).toBe(welcome.id);
    expect(session.element.contains(panel.view.content.element)).toBe(true);

    api.dispose();
  });

  it('does not detach/reattach or blur an already active mounted session panel', () => {
    const api = createApi();
    const { session } = buildWelcomeAndSessionGroup(api);

    const panel = api.addPanel({
      id: `${PANEL_IDS.AI_CHAT}:session-a`,
      component: PANEL_IDS.AI_CHAT,
      title: 'Session A',
      position: {
        referenceGroup: session,
        direction: 'within',
      },
    });
    const input = document.createElement('input');
    const scroller = document.createElement('div');
    scroller.scrollTop = 420;
    panel.view.content.element.appendChild(input);
    panel.view.content.element.appendChild(scroller);
    input.focus();

    const parentEl = panel.view.content.element.parentElement;
    expect(parentEl).not.toBeNull();
    const removeChildSpy = vi.spyOn(parentEl!, 'removeChild');
    const appendChildSpy = vi.spyOn(parentEl!, 'appendChild');

    revealSessionPanelWithoutStealingFocus(panel);

    expect(removeChildSpy).not.toHaveBeenCalled();
    expect(appendChildSpy).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(input);
    expect(scroller.scrollTop).toBe(420);

    removeChildSpy.mockRestore();
    appendChildSpy.mockRestore();
    api.dispose();
  });

  it('keeps an already visible session panel mounted', () => {
    const api = createApi();
    const { welcome, session } = buildWelcomeAndSessionGroup(api);

    const panel = api.addPanel({
      id: PANEL_IDS.AI_CHAT,
      component: PANEL_IDS.AI_CHAT,
      title: 'Sessions',
      position: {
        referenceGroup: session,
        direction: 'within',
      },
    });
    welcome.api.setActive();

    revealSessionPanelWithoutStealingFocus(panel);

    expect(session.activePanel?.id).toBe(PANEL_IDS.AI_CHAT);
    expect(api.activePanel?.id).toBe(welcome.id);
    expect(session.element.contains(panel.view.content.element)).toBe(true);

    api.dispose();
  });

  it('does not throw "invalid location" when called on a disposed Dockview instance', () => {
    const api = createApi();
    const { session } = buildWelcomeAndSessionGroup(api);
    const panel = addSessionPanelWithoutStealingFocus(api, session);

    expect(isDockviewApiDisposed(api)).toBe(false);
    expect(getLiveDockviewApi(api)).toBe(api);

    api.dispose();

    expect(isDockviewApiDisposed(api)).toBe(true);
    expect(getLiveDockviewApi(api)).toBeNull();
    // Raw Dockview leaves `model.panels` populated after emptying `_tabs` on
    // dispose, causing direct `openPanel` to throw `Error("invalid location")`.
    expect(() =>
      panel.group.model.openPanel(panel, { skipSetGroupActive: true })
    ).toThrow('invalid location');

    expect(() => revealSessionPanelWithoutStealingFocus(panel)).not.toThrow();
    expect(() => ensureDockviewSessionPanel(api)).not.toThrow();
    expect(ensureDockviewSessionPanel(api)).toBeUndefined();
  });
});

describe('addSessionPanelWithoutStealingFocus', () => {
  it('creates the missing session panel and mounts it without stealing editor focus', () => {
    const api = createApi();
    const { welcome, session } = buildWelcomeAndSessionGroup(api);
    welcome.api.setActive();

    const panel = addSessionPanelWithoutStealingFocus(api, session);

    expect(panel.id).toBe(PANEL_IDS.AI_CHAT);
    expect(session.activePanel?.id).toBe(PANEL_IDS.AI_CHAT);
    expect(api.activePanel?.id).toBe(welcome.id);
    expect(session.element.contains(panel.view.content.element)).toBe(true);

    api.dispose();
  });
});

describe('empty tab bar prevention', () => {
  it('populates group-right with Sessions instead of leaving an empty group when session tabs live in Zone B', () => {
    const api = createApi();
    const { welcome, session } = buildWelcomeAndSessionGroup(api);
    session.api.setVisible(false);
    api.addPanel({
      id: `${PANEL_IDS.AI_CHAT}:master`,
      component: PANEL_IDS.AI_CHAT,
      title: 'Master',
      position: { referenceGroup: welcome.group, direction: 'within' },
    });

    const ensured = ensureDockviewSessionPanel(api);
    expect(ensured).toBe(session);
    expect(session.panels.map((p) => p.id)).toEqual([PANEL_IDS.AI_CHAT]);

    setSessionDockVisible(api, DEFAULT_LAYOUT_ARRANGEMENT, true);
    expect(
      api.groups.filter((g) => g.api.isVisible && g.panels.length === 0)
    ).toHaveLength(0);

    api.dispose();
  });

  it('never shows an empty session group when setSessionDockVisible(..., true) is called or ai-chat is already in Zone B', () => {
    const api = createApi();
    const { welcome, session } = buildWelcomeAndSessionGroup(api);
    session.api.setVisible(false);

    setSessionDockVisible(api, DEFAULT_LAYOUT_ARRANGEMENT, true);
    expect(session.api.isVisible).toBe(false);

    api.addPanel({
      id: PANEL_IDS.AI_CHAT,
      component: PANEL_IDS.AI_CHAT,
      title: 'Sessions',
      position: { referenceGroup: welcome.group, direction: 'within' },
    });

    const ensured = ensureDockviewSessionPanel(api);
    expect(ensured).toBeUndefined();
    expect(session.panels).toHaveLength(0);
    expect(session.api.isVisible).toBe(false);

    api.dispose();
  });

  it('closes Zone C when its last session tab is closed while another session tab exists in Zone B', () => {
    useLayoutStore.getState().resetLayout();
    useLayoutStore.getState().setRightPanelVisible(true);
    const api = createApi();
    const lastDropTargetZoneRef: { current: DropTargetZone } = {
      current: null,
    };
    const cleanup = attachDockviewWorkspaceListeners(api, {
      apiRef: { current: api },
      dockviewRootEl: null,
      isResettingRef: { current: false },
      isCollapsedRef: { current: false },
      lastDropTargetZoneRef,
      layoutChangeTimerRef: { current: null },
      lastSelfHealAtRef: { current: 0 },
      registerDndGuard: (dockApi) =>
        registerDockviewOverlayDropGuard(dockApi, lastDropTargetZoneRef),
      applyArrangement: vi.fn(),
      setSerializedLayout: vi.fn(),
      setRightPanelWidth: vi.fn(),
    });

    const { welcome, session } = buildWelcomeAndSessionGroup(api);
    api.addPanel({
      id: `${PANEL_IDS.AI_CHAT}:master`,
      component: PANEL_IDS.AI_CHAT,
      title: 'Master',
      position: { referenceGroup: welcome.group, direction: 'within' },
    });
    const rightSessionPanel = api.addPanel({
      id: `${PANEL_IDS.AI_CHAT}:side`,
      component: PANEL_IDS.AI_CHAT,
      title: 'Side Session',
      position: { referenceGroup: session, direction: 'within' },
    });

    api.removePanel(rightSessionPanel);

    expect(useLayoutStore.getState().isRightPanelVisible).toBe(false);
    expect(session.api.isVisible).toBe(false);
    expect(
      api.groups.filter((g) => g.api.isVisible && g.panels.length === 0)
    ).toHaveLength(0);

    cleanup();
    api.dispose();
  });

  it('closes Zone C instead of recreating a visible empty group when dragging its last tab into Zone B', () => {
    useLayoutStore.getState().resetLayout();
    useLayoutStore.getState().setRightPanelVisible(true);
    const api = createApi();
    const lastDropTargetZoneRef: { current: DropTargetZone } = {
      current: null,
    };
    const cleanup = attachDockviewWorkspaceListeners(api, {
      apiRef: { current: api },
      dockviewRootEl: null,
      isResettingRef: { current: false },
      isCollapsedRef: { current: false },
      lastDropTargetZoneRef,
      layoutChangeTimerRef: { current: null },
      lastSelfHealAtRef: { current: 0 },
      registerDndGuard: (dockApi) =>
        registerDockviewOverlayDropGuard(dockApi, lastDropTargetZoneRef),
      applyArrangement: vi.fn(),
      setSerializedLayout: vi.fn(),
      setRightPanelWidth: vi.fn(),
    });

    const { welcome, session } = buildWelcomeAndSessionGroup(api);
    const rightSessionPanel = api.addPanel({
      id: `${PANEL_IDS.AI_CHAT}:side`,
      component: PANEL_IDS.AI_CHAT,
      title: 'Side Session',
      position: { referenceGroup: session, direction: 'within' },
    });

    const host = (
      api as unknown as {
        component: {
          moveGroupOrPanel: (options: {
            from: { groupId: string; panelId: string };
            to: { group: typeof welcome.group; position: 'center' };
          }) => void;
        };
      }
    ).component;
    host.moveGroupOrPanel({
      from: { groupId: session.id, panelId: rightSessionPanel.id },
      to: { group: welcome.group, position: 'center' },
    });

    expect(useLayoutStore.getState().isRightPanelVisible).toBe(false);
    expect(rightSessionPanel.group).toBe(welcome.group);
    expect(
      api.groups.filter((g) => g.api.isVisible && g.panels.length === 0)
    ).toHaveLength(0);

    cleanup();
    api.dispose();
  });

  it('keeps the last editor tab in the session group without opening Welcome', () => {
    useLayoutStore.getState().resetLayout();
    useLayoutStore.getState().setRightPanelVisible(true);
    const api = createApi();
    const preview = api.addPanel({ id: 'preview:a.ts', component: 'preview' });
    (preview.group as { id: string }).id = 'group-editor-1';
    const session = api.addGroup({
      id: 'group-right',
      direction: 'right',
      referencePanel: preview,
    });
    api.addPanel({
      id: 'ai-chat:1',
      component: 'ai-chat',
      position: { referenceGroup: session, direction: 'within' },
    });
    syncDockviewGroupRegistry(api);
    const cleanup = attachDockviewWorkspaceListeners(api, {
      apiRef: { current: api },
      dockviewRootEl: null,
      isResettingRef: { current: false },
      isCollapsedRef: { current: false },
      lastDropTargetZoneRef: { current: null },
      layoutChangeTimerRef: { current: null },
      lastSelfHealAtRef: { current: 0 },
      registerDndGuard: () => ({ dispose: vi.fn() }),
      applyArrangement: vi.fn(),
      setSerializedLayout: vi.fn(),
      setRightPanelWidth: vi.fn(),
    });
    preview.api.moveTo({ group: session, position: 'center' });
    expect(preview.group).toBe(session);
    expect(api.getPanel('welcome')).toBeUndefined();
    cleanup();
    api.dispose();
  });

  it('removes redundant empty split groups via closeEmptyTabBarGroups', () => {
    useLayoutStore.getState().resetLayout();
    useLayoutStore.getState().setRightPanelVisible(true);
    const api = createApi();
    const { welcome, session } = buildWelcomeAndSessionGroup(api);
    const extraEmptyEditor = api.addGroup({
      id: 'group-editor-2',
      referencePanel: welcome,
      direction: 'right',
    });
    syncDockviewGroupRegistry(api);
    expect(extraEmptyEditor.panels).toHaveLength(0);
    expect(extraEmptyEditor.api.isVisible).toBe(true);

    closeEmptyTabBarGroups(api);

    expect(api.getGroup('group-editor-2')).toBeUndefined();
    expect(session.api.isVisible).toBe(false);
    expect(useLayoutStore.getState().isRightPanelVisible).toBe(false);
    expect(
      api.groups.filter((g) => g.api.isVisible && g.panels.length === 0)
    ).toHaveLength(0);

    api.dispose();
  });

  it('closes remembered background browser tabs when Dockview removes the panel, but preserves them during layout resets', async () => {
    const backendTransport = await import('@/lib/backendTransport');
    const backendSpy = vi
      .spyOn(backendTransport, 'backendCall')
      .mockResolvedValue({ ok: true });
    const lifetime = await import(
      '@/features/host-browser/browserPanelLifetime'
    );
    lifetime.clearAllBrowserSurfaces();

    useLayoutStore.getState().resetLayout();
    const projectKey = useLayoutStore.getState().currentProjectKey;
    const api = createApi();
    const isResettingRef = { current: false };
    const lastDropTargetZoneRef: { current: DropTargetZone } = {
      current: null,
    };
    const cleanup = attachDockviewWorkspaceListeners(api, {
      apiRef: { current: api },
      dockviewRootEl: null,
      isResettingRef,
      isCollapsedRef: { current: false },
      lastDropTargetZoneRef,
      layoutChangeTimerRef: { current: null },
      lastSelfHealAtRef: { current: 0 },
      registerDndGuard: (dockApi) =>
        registerDockviewOverlayDropGuard(dockApi, lastDropTargetZoneRef),
      applyArrangement: vi.fn(),
      setSerializedLayout: vi.fn(),
      setRightPanelWidth: vi.fn(),
    });

    const { welcome } = buildWelcomeAndSessionGroup(api);
    const resetBrowserId = 'plugin:dimo.browser/browser:reset-keep';
    const resetPanel = api.addPanel({
      id: resetBrowserId,
      component: 'plugin-panel',
      title: 'Keep On Reset',
      position: { referenceGroup: welcome.group, direction: 'within' },
    });
    const resetKey = lifetime.browserPanelSurfaceKey(
      projectKey,
      resetBrowserId,
      'dockview'
    );
    lifetime.rememberBrowserSurface(
      resetKey,
      { tabId: 'tab-reset-keep', url: 'https://example.com/keep' },
      'dimo.browser'
    );

    isResettingRef.current = true;
    api.removePanel(resetPanel);
    isResettingRef.current = false;

    expect(backendSpy).not.toHaveBeenCalled();
    expect(lifetime.recallBrowserSurface(resetKey)?.tabId).toBe(
      'tab-reset-keep'
    );

    const closedBrowserId = 'plugin:dimo.browser/browser:bg-close';
    const closedPanel = api.addPanel({
      id: closedBrowserId,
      component: 'plugin-panel',
      title: 'Background Browser',
      position: { referenceGroup: welcome.group, direction: 'within' },
    });
    const closedKey = lifetime.browserPanelSurfaceKey(
      projectKey,
      closedBrowserId,
      'dockview'
    );
    lifetime.rememberBrowserSurface(
      closedKey,
      { tabId: 'tab-bg-close', url: 'https://example.com/bg' },
      'dimo.browser'
    );

    api.removePanel(closedPanel);

    expect(backendSpy).toHaveBeenCalledWith('browser.dispatch', {
      operation: 'tab.close',
      input: { tabId: 'tab-bg-close' },
    });
    expect(lifetime.recallBrowserSurface(closedKey)).toBeUndefined();

    backendSpy.mockRestore();
    lifetime.clearAllBrowserSurfaces();
    cleanup();
    api.dispose();
  });

  it.each(['immediate', 'debounce', 'idle', 'late'])(
    'keeps recent tabs in their original project on %s detach',
    async (phase) => {
      const { setCurrentProject, setSerializedLayout } =
        useLayoutStore.getState();
      setCurrentProject('project-a');
      vi.useFakeTimers();
      vi.stubGlobal(
        'requestIdleCallback',
        vi.fn(() => 42)
      );
      vi.stubGlobal('cancelIdleCallback', vi.fn());
      try {
        useLayoutStore.getState().resetLayout();
        const api = createApi();
        const { welcome } = buildWelcomeAndSessionGroup(api);
        setSerializedLayout(api.toJSON());
        const lastDropTargetZoneRef: { current: DropTargetZone } = {
          current: null,
        };
        const cleanup = attachDockviewWorkspaceListeners(api, {
          apiRef: { current: api },
          dockviewRootEl: null,
          isResettingRef: { current: false },
          isCollapsedRef: { current: false },
          lastDropTargetZoneRef,
          layoutChangeTimerRef: { current: null },
          lastSelfHealAtRef: { current: 0 },
          registerDndGuard: (dockApi) =>
            registerDockviewOverlayDropGuard(dockApi, lastDropTargetZoneRef),
          applyArrangement: vi.fn(),
          setSerializedLayout,
          setRightPanelWidth: vi.fn(),
        });

        api.addPanel({
          id: 'preview:recent.ts',
          component: 'preview',
          title: 'recent.ts',
          position: { referenceGroup: welcome.group, direction: 'within' },
        });
        if (phase !== 'immediate') await Promise.resolve();
        if (phase === 'idle') {
          await vi.advanceTimersByTimeAsync(550);
          expect(requestIdleCallback).toHaveBeenCalled();
        }
        if (phase === 'late') setCurrentProject('project-b');
        cleanup();
        api.dispose();
        setCurrentProject('project-b');
        expect(useLayoutStore.getState().serializedLayout).toBeNull();
        setCurrentProject('project-a');
        const restored = createApi();
        restored.fromJSON(useLayoutStore.getState().serializedLayout!);
        expect(restored.getPanel('preview:recent.ts')).toBeDefined();
        restored.dispose();
      } finally {
        vi.useRealTimers();
        vi.unstubAllGlobals();
      }
    }
  );

  it('preserves the active session tab in a populated session group instead of snapping back to the first session tab', () => {
    const api = createApi();
    const { session } = buildWelcomeAndSessionGroup(api);

    const panelA = api.addPanel({
      id: `${PANEL_IDS.AI_CHAT}:session-a`,
      component: PANEL_IDS.AI_CHAT,
      title: 'Session A',
      position: {
        referenceGroup: session,
        direction: 'within',
      },
    });
    const panelNew = api.addPanel({
      id: `${PANEL_IDS.AI_CHAT}:session-new`,
      component: PANEL_IDS.AI_CHAT,
      title: 'New Session',
      position: {
        referenceGroup: session,
        direction: 'within',
      },
    });
    panelNew.api.setActive();
    expect(session.activePanel?.id).toBe(panelNew.id);

    const input = document.createElement('input');
    panelNew.view.content.element.appendChild(input);
    input.focus();

    const ensured = ensureDockviewSessionPanel(api);

    expect(ensured).toBe(session);
    expect(session.activePanel?.id).toBe(panelNew.id);
    expect(session.activePanel?.id).not.toBe(panelA.id);
    expect(document.activeElement).toBe(input);

    api.dispose();
  });

  it('does not trigger destructive applyArrangement self-heal when only panel titles or parameters change', async () => {
    vi.useFakeTimers();
    try {
      useLayoutStore.getState().resetLayout();
      const api = createApi();
      // Deliberately place the session group to the LEFT of the editor group so
      // arrangement checks would mismatch DEFAULT_LAYOUT_ARRANGEMENT.
      const panelA = api.addPanel({
        id: `${PANEL_IDS.AI_CHAT}:session-a`,
        component: PANEL_IDS.AI_CHAT,
        title: 'Session A',
      });
      (panelA.group as { id: string }).id = 'group-right';
      const welcome = api.addPanel({
        id: PANEL_IDS.WELCOME,
        component: PANEL_IDS.WELCOME,
        title: 'Welcome',
        position: { referenceGroup: panelA.group, direction: 'right' },
      });
      (welcome.group as { id: string }).id = 'group-editor-1';
      syncDockviewGroupRegistry(api);

      const applyArrangement = vi.fn();
      const setSerializedLayout = vi.fn();
      const lastDropTargetZoneRef: { current: DropTargetZone } = {
        current: null,
      };
      const cleanup = attachDockviewWorkspaceListeners(api, {
        apiRef: { current: api },
        dockviewRootEl: null,
        isResettingRef: { current: false },
        isCollapsedRef: { current: false },
        lastDropTargetZoneRef,
        layoutChangeTimerRef: { current: null },
        lastSelfHealAtRef: { current: 0 },
        registerDndGuard: (dockApi) =>
          registerDockviewOverlayDropGuard(dockApi, lastDropTargetZoneRef),
        applyArrangement,
        setSerializedLayout,
        setRightPanelWidth: vi.fn(),
      });

      panelA.api.setTitle('Session A (Updated Title)');
      panelA.api.updateParameters({
        sessionId: 'session-a',
        workspaceId: 'ws-a',
      });
      await Promise.resolve();
      await vi.advanceTimersByTimeAsync(1500);

      expect(applyArrangement).not.toHaveBeenCalled();
      expect(setSerializedLayout).toHaveBeenCalled();

      cleanup();
      api.dispose();
    } finally {
      vi.useRealTimers();
    }
  });

  it('activates an already-mounted active panel in split groups without detaching DOM, blurring focus, or resetting scrollTop', () => {
    const api = createApi();
    const panelA = api.addPanel({
      id: `${PANEL_IDS.AI_CHAT}:session-a`,
      component: PANEL_IDS.AI_CHAT,
      title: 'Session A',
    });
    const panelB = api.addPanel({
      id: `${PANEL_IDS.AI_CHAT}:session-b`,
      component: PANEL_IDS.AI_CHAT,
      title: 'Session B',
      position: {
        referenceGroup: panelA.group,
        direction: 'right',
      },
    });

    const input = document.createElement('input');
    const scroller = document.createElement('div');
    scroller.scrollTop = 420;
    panelA.view.content.element.appendChild(input);
    panelA.view.content.element.appendChild(scroller);

    const parentEl = panelA.view.content.element.parentElement;
    expect(parentEl).not.toBeNull();

    // Case 1: Group B is currently active while user focuses directly into Group A's composer.
    expect(api.activeGroup).toBe(panelB.group);
    input.focus();
    expect(document.activeElement).toBe(input);

    const removeChildSpy = vi.spyOn(parentEl!, 'removeChild');
    const appendChildSpy = vi.spyOn(parentEl!, 'appendChild');

    activatePanelWithoutDetaching(panelA, api);

    expect(api.activeGroup).toBe(panelA.group);
    expect(removeChildSpy).not.toHaveBeenCalled();
    expect(appendChildSpy).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(input);
    expect(scroller.scrollTop).toBe(420);

    // Case 2: Group A is already active and sync echoes activation again.
    activatePanelWithoutDetaching(panelA, api);

    expect(removeChildSpy).not.toHaveBeenCalled();
    expect(appendChildSpy).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(input);
    expect(scroller.scrollTop).toBe(420);

    removeChildSpy.mockRestore();
    appendChildSpy.mockRestore();
    api.dispose();
  });
});
