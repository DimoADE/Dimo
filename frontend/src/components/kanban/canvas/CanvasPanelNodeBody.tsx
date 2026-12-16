import { memo, useEffect, useMemo, useRef } from 'react';
import type { IDockviewPanelProps } from 'dockview-react';
import { useSurfaceVisible } from '@/contexts/SurfaceVisibilityContext';
import { panelComponents } from '@/components/layout/panels/PanelRegistry';
import { ConversationErrorBoundary } from '@/components/NormalizedConversation/ConversationErrorBoundary';
import { useSessionCanvasView } from './CanvasViewContext';

export interface CanvasPanelNodeBodyProps {
  instanceId: string;
  panelId: string;
  panelComponent: string;
  panelTitle: string;
  panelParams?: Record<string, unknown>;
  selected?: boolean;
}

function createNoopDisposable() {
  return { dispose: () => {} };
}

export const CanvasPanelNodeBody = memo(function CanvasPanelNodeBody({
  instanceId,
  panelId,
  panelComponent,
  panelTitle,
  panelParams,
  selected = false,
}: CanvasPanelNodeBodyProps) {
  const { removeCard, updatePanelNodeMeta } = useSessionCanvasView();
  const titleRef = useRef(panelTitle);
  titleRef.current = panelTitle;
  const selectedRef = useRef(selected);
  selectedRef.current = selected;
  const paramsRef = useRef(panelParams ?? {});
  paramsRef.current = panelParams ?? {};
  const removeCardRef = useRef(removeCard);
  removeCardRef.current = removeCard;
  const updateMetaRef = useRef(updatePanelNodeMeta);
  updateMetaRef.current = updatePanelNodeMeta;

  const surfaceVisible = useSurfaceVisible();
  const containerRef = useRef<HTMLDivElement>(null);
  const isVisibleRef = useRef(true);
  const visibilityListenersRef = useRef(
    new Set<(event: { isVisible: boolean }) => void>()
  );
  const titleListenersRef = useRef(
    new Set<(event: { title: string }) => void>()
  );
  const paramListenersRef = useRef(
    new Set<(params: Record<string, unknown>) => void>()
  );

  const PanelComponent = panelComponents[panelComponent];

  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;

    let intersecting = surfaceVisible;
    const syncVisibility = () => {
      const next =
        intersecting &&
        (typeof document === 'undefined' || !document.hidden) &&
        el.isConnected &&
        el.offsetParent !== null;
      if (next === isVisibleRef.current) return;
      isVisibleRef.current = next;
      for (const listener of visibilityListenersRef.current) {
        listener({ isVisible: next });
      }
    };

    syncVisibility();
    let observer: IntersectionObserver | null = null;
    if (surfaceVisible && typeof IntersectionObserver !== 'undefined') {
      observer = new IntersectionObserver(
        (entries) => {
          const latest = entries[entries.length - 1];
          if (!latest) return;
          intersecting = latest.isIntersecting;
          syncVisibility();
        },
        { threshold: 0 }
      );
      observer.observe(el);
    }

    const handleVisibilityChange = () => {
      syncVisibility();
    };
    document.addEventListener('visibilitychange', handleVisibilityChange);
    return () => {
      observer?.disconnect();
      document.removeEventListener('visibilitychange', handleVisibilityChange);
    };
  }, [PanelComponent, surfaceVisible]);

  useEffect(() => {
    for (const listener of titleListenersRef.current) {
      listener({ title: panelTitle });
    }
  }, [panelTitle]);

  useEffect(() => {
    for (const listener of paramListenersRef.current) {
      listener(panelParams ?? {});
    }
  }, [panelParams]);

  const stableApis = useMemo(() => {
    const api = {
      id: panelId || instanceId,
      component: panelComponent,
      get title() {
        return titleRef.current;
      },
      get isVisible() {
        return isVisibleRef.current;
      },
      get isActive() {
        return selectedRef.current;
      },
      group: {
        id: 'editor-group-1',
        panels: [],
      },
      close: () => {
        removeCardRef.current(instanceId);
      },
      setActive: () => {},
      setTitle: (nextTitle: string) => {
        titleRef.current = nextTitle;
        updateMetaRef.current?.(instanceId, { title: nextTitle });
        for (const listener of titleListenersRef.current) {
          listener({ title: nextTitle });
        }
      },
      updateParameters: (nextParams: Record<string, unknown>) => {
        const merged = { ...paramsRef.current, ...nextParams };
        paramsRef.current = merged;
        updateMetaRef.current?.(instanceId, { params: merged });
        for (const listener of paramListenersRef.current) {
          listener(merged);
        }
      },
      onDidVisibilityChange: (
        listener: (event: { isVisible: boolean }) => void
      ) => {
        visibilityListenersRef.current.add(listener);
        return {
          dispose: () => {
            visibilityListenersRef.current.delete(listener);
          },
        };
      },
      onDidActiveChange: () => createNoopDisposable(),
      onDidDimensionsChange: () => createNoopDisposable(),
      onDidFocusChange: () => createNoopDisposable(),
      onDidLocationChange: () => createNoopDisposable(),
      onDidGroupChange: () => createNoopDisposable(),
      onDidTitleChange: (listener: (event: { title: string }) => void) => {
        titleListenersRef.current.add(listener);
        return {
          dispose: () => {
            titleListenersRef.current.delete(listener);
          },
        };
      },
      onDidParametersChange: (
        listener: (params: Record<string, unknown>) => void
      ) => {
        paramListenersRef.current.add(listener);
        return {
          dispose: () => {
            paramListenersRef.current.delete(listener);
          },
        };
      },
    };

    const containerApi = {
      id: 'canvas-container',
      groups: [],
      panels: [],
      getPanel: () => undefined,
      getGroup: () => undefined,
      addPanel: () => undefined,
      addGroup: () => undefined,
    };

    return {
      api: api as unknown as IDockviewPanelProps['api'],
      containerApi:
        containerApi as unknown as IDockviewPanelProps['containerApi'],
    };
  }, [instanceId, panelComponent, panelId]);

  const mockDockviewProps = useMemo<IDockviewPanelProps>(
    () => ({
      api: stableApis.api,
      containerApi: stableApis.containerApi,
      params: panelParams ?? {},
    }),
    [panelParams, stableApis]
  );

  if (!PanelComponent) {
    return (
      <div
        ref={containerRef}
        className="flex h-full w-full items-center justify-center p-4 text-xs text-muted-foreground"
        data-testid={`canvas-panel-placeholder-${panelComponent}`}
      >
        {panelTitle || panelComponent}
      </div>
    );
  }

  return (
    <div
      ref={containerRef}
      className="h-full w-full overflow-hidden"
      data-testid={`canvas-panel-body-${panelComponent}`}
    >
      <ConversationErrorBoundary
        resetKey={`${instanceId}:${panelComponent}`}
        label={panelTitle || panelComponent}
      >
        <PanelComponent {...mockDockviewProps} />
      </ConversationErrorBoundary>
    </div>
  );
});
