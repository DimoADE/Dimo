import { useCallback, useEffect, useRef } from 'react';
import { backendListen } from '@/lib/backendTransport';
import {
  contributionMetadata,
  usePluginHostContributions,
} from '@/hooks/usePluginHostContributions';
import {
  pluginSurfaceId,
  shouldOpenContributedPanel,
} from '@/lib/hostSurfaceIds';
import { useBackendTransport } from '@/lib/transport';
import { findHostBrowserContribution } from '@/features/host-browser/hostBrowserEngine';
import { applyBrowserHostEvent } from '@/features/host-browser/browserChromeStore';
import { BROWSER_HOST_EVENT } from '@/features/host-browser/browserHostEvent';
import {
  ensureBrowserTabOpenBridge,
  setBrowserTabOpenHandler,
} from '@/features/host-browser/openBrowserTab';
import { getCanvasWorkspaceController } from '@/components/kanban/canvas/canvasWorkspaceBridge';
import type { DockviewCore, OpenPluginPanelOptions } from './types';

export function usePluginPanelActions(core: DockviewCore) {
  const { apiRef, dockviewEpoch, addPanelToActiveEditorGroup } = core;

  const offeredPluginPanelsRef = useRef(new Set<string>());
  const pendingBrowserOpensRef = useRef<
    Array<{ url?: string | null; nativeTabId?: string | null }>
  >([]);
  const openPluginPanelRef = useRef<
    ((options: OpenPluginPanelOptions) => void) | null
  >(null);
  const pluginPanels = usePluginHostContributions('app_panel');
  const pluginPanelsRef = useRef(pluginPanels);
  pluginPanelsRef.current = pluginPanels;

  const transport = useBackendTransport();
  const canOpenWebPreview = transport.environment === 'desktop';

  const openPluginPanel = useCallback(
    (options: OpenPluginPanelOptions) => {
      const canvasController = getCanvasWorkspaceController();
      const dockviewApi = apiRef.current;
      if (!dockviewApi && !canvasController) return;
      const activate = options.activate !== false;
      const prefix = pluginSurfaceId(options.pluginId, options.contributionId);
      const mode =
        options.instance ?? (options.multiInstance ? 'new' : 'focus');
      let panelId = options.panelId;
      if (!panelId) {
        if (options.multiInstance && mode === 'new') {
          let next = 1;
          while (dockviewApi?.getPanel(`${prefix}:${next}`)) next += 1;
          panelId = canvasController
            ? `${prefix}:${Date.now().toString(36)}`
            : `${prefix}:${next}`;
        } else if (options.multiInstance && mode === 'focus') {
          const matches =
            dockviewApi?.panels.filter(
              (panel) =>
                panel.id === prefix || panel.id.startsWith(`${prefix}:`)
            ) ?? [];
          panelId = matches[matches.length - 1]?.id ?? `${prefix}:1`;
        } else {
          panelId = prefix;
        }
      }
      const params = {
        pluginId: options.pluginId,
        contributionId: options.contributionId,
        icon: options.icon ?? null,
        requestedUrl: options.requestedUrl ?? null,
        nativeTabId: options.nativeTabId ?? null,
      };
      if (canvasController) {
        canvasController.openOrFocusPanel({
          id: panelId,
          component: 'plugin-panel',
          title: options.title,
          params,
        });
        return;
      }
      if (!dockviewApi) return;
      const existing = dockviewApi.getPanel(panelId);
      if (existing) {
        existing.api.setTitle(options.title);
        existing.api.updateParameters(params);
        existing.group.api.setVisible(true);
        if (activate) existing.api.setActive();
        return;
      }
      let panel = addPanelToActiveEditorGroup({
        id: panelId,
        component: 'plugin-panel',
        title: options.title,
        params,
        inactive: !activate,
      });
      if (!panel) {
        try {
          panel = dockviewApi.addPanel({
            id: panelId,
            component: 'plugin-panel',
            title: options.title,
            params,
            renderer: 'onlyWhenVisible',
          });
        } catch (error) {
          console.error('[dimo-browser] failed to add browser tab', error);
        }
      }
      if (activate) panel?.api.setActive();
    },
    [addPanelToActiveEditorGroup, apiRef]
  );
  openPluginPanelRef.current = openPluginPanel;

  const openWebPreview = useCallback(
    (url?: string | null) => {
      if (!canOpenWebPreview) return;
      const browserPanel = findHostBrowserContribution(pluginPanels);
      if (!browserPanel) return;
      const metadata = contributionMetadata(browserPanel);
      const icon = typeof metadata.icon === 'string' ? metadata.icon : null;
      openPluginPanel({
        title: browserPanel.label,
        pluginId: browserPanel.pluginId,
        contributionId: browserPanel.id,
        icon,
        multiInstance: true,
        instance: 'new',
        requestedUrl: url?.trim() || null,
      });
    },
    [canOpenWebPreview, openPluginPanel, pluginPanels]
  );

  useEffect(() => {
    const dockviewApi = apiRef.current;
    if (!dockviewApi || getCanvasWorkspaceController()) return;
    const liveIds = new Set(
      pluginPanels.map((item) => pluginSurfaceId(item.pluginId, item.id))
    );
    for (const id of [...offeredPluginPanelsRef.current]) {
      if (!liveIds.has(id)) offeredPluginPanelsRef.current.delete(id);
    }
    for (const item of pluginPanels) {
      const metadata = contributionMetadata(item);
      if (metadata.multiInstance === true) continue;
      const panelId = pluginSurfaceId(item.pluginId, item.id);
      const existing = Boolean(dockviewApi.getPanel(panelId));
      const offered = offeredPluginPanelsRef.current.has(panelId);
      if (!shouldOpenContributedPanel(existing, offered)) {
        if (existing) offeredPluginPanelsRef.current.add(panelId);
        continue;
      }
      const icon = typeof metadata.icon === 'string' ? metadata.icon : null;
      offeredPluginPanelsRef.current.add(panelId);
      openPluginPanel({
        panelId,
        title: item.label,
        pluginId: item.pluginId,
        contributionId: item.id,
        icon,
        activate: false,
      });
    }
  }, [apiRef, dockviewEpoch, openPluginPanel, pluginPanels]);

  useEffect(() => {
    if (!canOpenWebPreview) return undefined;
    const openFromEvent = (request: {
      url?: string | null;
      nativeTabId?: string | null;
    }) => {
      const canvasController = getCanvasWorkspaceController();
      if (
        (!apiRef.current && !canvasController) ||
        !openPluginPanelRef.current
      ) {
        pendingBrowserOpensRef.current.push(request);
        return;
      }
      const nativeTabId = request.nativeTabId ?? null;
      if (nativeTabId && apiRef.current && !canvasController) {
        const existing = apiRef.current.panels.find((panel) => {
          const params = panel.params as { nativeTabId?: string | null };
          return params?.nativeTabId === nativeTabId;
        });
        if (existing) {
          existing.group.api.setVisible(true);
          existing.api.setActive();
          return;
        }
      }
      const browser = findHostBrowserContribution(pluginPanelsRef.current);
      if (!browser) return;
      const metadata = contributionMetadata(browser);
      openPluginPanelRef.current({
        title: browser.label,
        pluginId: browser.pluginId,
        contributionId: browser.id,
        icon: typeof metadata.icon === 'string' ? metadata.icon : 'globe',
        multiInstance: true,
        instance: 'new',
        requestedUrl: request.url ?? null,
        nativeTabId: request.nativeTabId ?? null,
      });
    };
    setBrowserTabOpenHandler(openFromEvent);
    ensureBrowserTabOpenBridge();
    let disposed = false;
    let stop: (() => void) | undefined;
    void backendListen<{
      kind?: string;
      url?: string;
      tabId?: string;
      sourceTabId?: string;
      reason?: string;
      action?: string;
      outcome?: string;
      at?: number;
      requestId?: string;
      origin?: string | null;
      title?: string | null;
      code?: string;
      expiresAt?: number;
      state?: string;
      fileName?: string;
      path?: string | null;
    }>(BROWSER_HOST_EVENT, (payload) => {
      applyBrowserHostEvent(payload);
    }).then((unlisten) => {
      if (disposed) unlisten();
      else stop = unlisten;
    });
    return () => {
      disposed = true;
      stop?.();
      setBrowserTabOpenHandler(null);
    };
  }, [apiRef, canOpenWebPreview]);

  useEffect(() => {
    const open = openPluginPanelRef.current;
    if (!apiRef.current || !open) return;
    const queued = pendingBrowserOpensRef.current.splice(0);
    if (queued.length === 0) return;
    const browser = findHostBrowserContribution(pluginPanels);
    if (!browser) return;
    const metadata = contributionMetadata(browser);
    for (const request of queued) {
      open({
        title: browser.label,
        pluginId: browser.pluginId,
        contributionId: browser.id,
        icon: typeof metadata.icon === 'string' ? metadata.icon : 'globe',
        multiInstance: true,
        instance: 'new',
        requestedUrl: request.url ?? null,
        nativeTabId: request.nativeTabId ?? null,
      });
    }
  }, [apiRef, dockviewEpoch, pluginPanels]);

  return {
    openPluginPanel,
    openWebPreview,
  };
}
