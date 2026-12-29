import { useCallback, useEffect, useRef, useState } from 'react';
import { backendListen } from '@/lib/backendTransport';
import {
  contributionMetadata,
  usePluginHostContributions,
} from '@/hooks/usePluginHostContributions';
import {
  pluginSurfaceId,
  shouldOpenContributedPanel,
} from '@/lib/hostSurfaceIds';
import { GLOBAL_PROJECT_SCOPE, getProjectScopeKey } from '@/lib/projectScope';
import { getWorkspaceStageStyle } from '@/lib/workspaceStageStyle';
import { useBackendTransport } from '@/lib/transport';
import { useOptionalProject } from '@/contexts/ProjectContext';
import { useLayoutStore } from '@/stores/useLayoutStore';
import { resolveHostBrowserContribution } from '@/features/host-browser/hostBrowserEngine';
import { applyBrowserHostEvent } from '@/features/host-browser/browserChromeStore';
import { BROWSER_HOST_EVENT } from '@/features/host-browser/browserHostEvent';
import {
  ensureBrowserTabOpenBridge,
  setBrowserTabOpenHandler,
  type BrowserTabOpenRequest,
} from '@/features/host-browser/openBrowserTab';
import {
  getCanvasWorkspaceController,
  subscribeCanvasWorkspaceController,
} from '@/components/kanban/canvas/canvasWorkspaceBridge';
import type { DockviewCore, OpenPluginPanelOptions } from './types';

let nextCanvasPanelSeq = 0;

function projectIdFromScopeKey(projectKey: string): string | null {
  if (!projectKey || projectKey === GLOBAL_PROJECT_SCOPE) return null;
  return projectKey;
}

export function usePluginPanelActions(core: DockviewCore) {
  const { apiRef, dockviewEpoch, addPanelToActiveEditorGroup } = core;
  const currentProjectKey = useLayoutStore((state) => state.currentProjectKey);
  const projectContext = useOptionalProject();
  const projectContextRef = useRef(projectContext);
  projectContextRef.current = projectContext;
  const [canvasControllerEpoch, setCanvasControllerEpoch] = useState(0);

  const offeredPluginPanelsRef = useRef(new Set<string>());
  const pendingBrowserOpensRef = useRef<BrowserTabOpenRequest[]>([]);
  const pendingBrowserOpensByProjectRef = useRef(
    new Map<string, BrowserTabOpenRequest[]>()
  );
  const openPluginPanelRef = useRef<
    ((options: OpenPluginPanelOptions) => void) | null
  >(null);
  const pluginPanels = usePluginHostContributions('app_panel');
  const pluginPanelsRef = useRef(pluginPanels);
  pluginPanelsRef.current = pluginPanels;

  useEffect(() => {
    return subscribeCanvasWorkspaceController(() => {
      setCanvasControllerEpoch((value) => value + 1);
    });
  }, []);

  const transport = useBackendTransport();
  const canOpenWebPreview = transport.environment === 'desktop';

  const openPluginPanel = useCallback(
    (options: OpenPluginPanelOptions) => {
      const canvasController = options.projectId
        ? getCanvasWorkspaceController(options.projectId)
        : getCanvasWorkspaceController();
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
            ? `${prefix}:${Date.now().toString(36)}-${++nextCanvasPanelSeq}`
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
          ...(options.parentNodeId
            ? { parentNodeId: options.parentNodeId }
            : {}),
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
      const browserPanel = resolveHostBrowserContribution(pluginPanels);
      const metadata = contributionMetadata(browserPanel);
      const icon = typeof metadata.icon === 'string' ? metadata.icon : 'globe';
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

  const enqueueScopedBrowserOpen = useCallback(
    (targetProjectKey: string, request: BrowserTabOpenRequest) => {
      const queue =
        pendingBrowserOpensByProjectRef.current.get(targetProjectKey) ?? [];
      const nativeTabId = request.nativeTabId ?? request.tabId ?? null;
      if (nativeTabId) {
        const existingIndex = queue.findIndex(
          (item) => (item.nativeTabId ?? item.tabId ?? null) === nativeTabId
        );
        if (existingIndex !== -1) {
          queue[existingIndex] = { ...queue[existingIndex], ...request };
          pendingBrowserOpensByProjectRef.current.set(targetProjectKey, queue);
          return;
        }
      }
      queue.push(request);
      pendingBrowserOpensByProjectRef.current.set(targetProjectKey, queue);
    },
    []
  );

  const openBrowserTabRequest = useCallback(
    (request: BrowserTabOpenRequest): boolean => {
      const open = openPluginPanelRef.current;
      const nativeTabId = request.nativeTabId ?? request.tabId ?? null;
      const rawTargetProjectId = request.projectId?.trim() || null;
      const knownProjects = projectContextRef.current;
      const isHiddenOrUnknownProject =
        Boolean(rawTargetProjectId) &&
        Boolean(knownProjects) &&
        !knownProjects!.isLoading &&
        Object.keys(knownProjects!.projectsById).length > 0 &&
        !knownProjects!.projectsById[rawTargetProjectId!];
      const targetProjectId = isHiddenOrUnknownProject
        ? null
        : rawTargetProjectId;

      if (targetProjectId) {
        const targetProjectKey = getProjectScopeKey(targetProjectId);
        const activeProjectKey = useLayoutStore.getState().currentProjectKey;
        const stageStyle = getWorkspaceStageStyle();

        if (targetProjectKey !== activeProjectKey || !open) {
          enqueueScopedBrowserOpen(targetProjectKey, request);
          return false;
        }

        if (stageStyle === 'canvas') {
          const targetCanvas = getCanvasWorkspaceController(targetProjectId);
          if (!targetCanvas) {
            enqueueScopedBrowserOpen(targetProjectKey, request);
            return false;
          }
          if (nativeTabId && targetCanvas.hasNativeBrowserTab?.(nativeTabId)) {
            return true;
          }
          const parentNodeId = request.conversationId
            ? (targetCanvas.findSessionNodeId?.(request.conversationId) ?? null)
            : null;
          const browser = resolveHostBrowserContribution(
            pluginPanelsRef.current
          );
          const metadata = contributionMetadata(browser);
          open({
            title: browser.label,
            pluginId: browser.pluginId,
            contributionId: browser.id,
            icon: typeof metadata.icon === 'string' ? metadata.icon : 'globe',
            multiInstance: true,
            instance: 'new',
            requestedUrl: request.url ?? null,
            nativeTabId,
            projectId: targetProjectId,
            parentNodeId,
          });
          return true;
        }

        if (!apiRef.current) {
          enqueueScopedBrowserOpen(targetProjectKey, request);
          return false;
        }
        if (nativeTabId) {
          const existing = apiRef.current.panels.find((panel) => {
            const params = panel.params as { nativeTabId?: string | null };
            return params?.nativeTabId === nativeTabId;
          });
          if (existing) {
            existing.group.api.setVisible(true);
            existing.api.setActive();
            return true;
          }
        }
        const browser = resolveHostBrowserContribution(pluginPanelsRef.current);
        const metadata = contributionMetadata(browser);
        open({
          title: browser.label,
          pluginId: browser.pluginId,
          contributionId: browser.id,
          icon: typeof metadata.icon === 'string' ? metadata.icon : 'globe',
          multiInstance: true,
          instance: 'new',
          requestedUrl: request.url ?? null,
          nativeTabId,
          projectId: targetProjectId,
        });
        return true;
      }

      const canvasController = getCanvasWorkspaceController();
      if ((!apiRef.current && !canvasController) || !open) {
        pendingBrowserOpensRef.current.push(request);
        return false;
      }
      if (nativeTabId && canvasController?.hasNativeBrowserTab?.(nativeTabId)) {
        return true;
      }
      if (nativeTabId && apiRef.current && !canvasController) {
        const existing = apiRef.current.panels.find((panel) => {
          const params = panel.params as { nativeTabId?: string | null };
          return params?.nativeTabId === nativeTabId;
        });
        if (existing) {
          existing.group.api.setVisible(true);
          existing.api.setActive();
          return true;
        }
      }
      const parentNodeId =
        canvasController && request.conversationId
          ? (canvasController.findSessionNodeId?.(request.conversationId) ??
            null)
          : null;
      const browser = resolveHostBrowserContribution(pluginPanelsRef.current);
      const metadata = contributionMetadata(browser);
      open({
        title: browser.label,
        pluginId: browser.pluginId,
        contributionId: browser.id,
        icon: typeof metadata.icon === 'string' ? metadata.icon : 'globe',
        multiInstance: true,
        instance: 'new',
        requestedUrl: request.url ?? null,
        nativeTabId,
        ...(parentNodeId ? { parentNodeId } : {}),
      });
      return true;
    },
    [apiRef, enqueueScopedBrowserOpen]
  );

  useEffect(() => {
    if (!canOpenWebPreview) return undefined;
    const openFromEvent = (request: BrowserTabOpenRequest) => {
      openBrowserTabRequest(request);
    };
    setBrowserTabOpenHandler(openFromEvent);
    ensureBrowserTabOpenBridge();
    let disposed = false;
    let stop: (() => void) | undefined;
    void backendListen<
      Parameters<typeof applyBrowserHostEvent>[0] & {
        kind?: string;
        tabId?: string;
      }
    >(BROWSER_HOST_EVENT, (payload) => {
      applyBrowserHostEvent(payload);
      if (payload?.kind === 'tab.closed' && payload.tabId) {
        const closedId = payload.tabId;
        if (pendingBrowserOpensRef.current.length > 0) {
          pendingBrowserOpensRef.current =
            pendingBrowserOpensRef.current.filter(
              (item) => (item.nativeTabId ?? item.tabId ?? null) !== closedId
            );
        }
        for (const [key, queue] of pendingBrowserOpensByProjectRef.current) {
          const remaining = queue.filter(
            (item) => (item.nativeTabId ?? item.tabId ?? null) !== closedId
          );
          if (remaining.length === 0) {
            pendingBrowserOpensByProjectRef.current.delete(key);
          } else if (remaining.length !== queue.length) {
            pendingBrowserOpensByProjectRef.current.set(key, remaining);
          }
        }
      }
    }).then((unlisten) => {
      if (disposed) unlisten();
      else stop = unlisten;
    });
    return () => {
      disposed = true;
      stop?.();
      setBrowserTabOpenHandler(null);
    };
  }, [canOpenWebPreview, openBrowserTabRequest]);

  useEffect(() => {
    const open = openPluginPanelRef.current;
    if (!open) return;
    if (
      pendingBrowserOpensRef.current.length > 0 &&
      (apiRef.current || getCanvasWorkspaceController())
    ) {
      const queued = pendingBrowserOpensRef.current.splice(0);
      for (const request of queued) {
        openBrowserTabRequest(request);
      }
    }
    const scopedQueue =
      pendingBrowserOpensByProjectRef.current.get(currentProjectKey);
    if (!scopedQueue || scopedQueue.length === 0) return;
    const stageStyle = getWorkspaceStageStyle();
    const activeProjectId = projectIdFromScopeKey(currentProjectKey);
    const surfaceReady =
      stageStyle === 'canvas'
        ? Boolean(
            activeProjectId && getCanvasWorkspaceController(activeProjectId)
          )
        : Boolean(apiRef.current);
    if (!surfaceReady) return;
    pendingBrowserOpensByProjectRef.current.delete(currentProjectKey);
    for (const request of scopedQueue) {
      openBrowserTabRequest(request);
    }
  }, [
    apiRef,
    canvasControllerEpoch,
    currentProjectKey,
    dockviewEpoch,
    openBrowserTabRequest,
    pluginPanels,
  ]);

  return {
    openPluginPanel,
    openWebPreview,
    canOpenWebPreview,
  };
}
