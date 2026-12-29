import {
  memo,
  useCallback,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
} from 'react';
import {
  NodeResizer,
  type Node,
  type NodeProps,
  type NodeResizerProps,
} from '@xyflow/react';
import { Minimize2, X } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { SessionMonitorCard } from '@/components/kanban/session-hub/SessionMonitorCard';
import { confirmCloseWorkspacePanel } from '@/components/panels/previewPanelDirty';
import {
  WorkspaceTabIcon,
  type WorkspaceTabParams,
} from '@/components/layout/panels/WorkspaceDockviewTab';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from '@/components/ui/tooltip';
import { resolveBuiltinPanelTitle } from '@/lib/builtinPanelTitles';
import { cn } from '@/lib/utils';
import { PANEL_IDS } from '@/stores/useLayoutStore';
import { CanvasNodeHandles } from './CanvasNodeHandles';
import { CanvasNodeSurfaceContext } from './CanvasNodeSurfaceContext';
import { CanvasPanelHeaderSlotContext } from './CanvasPanelHeaderSlotContext';
import { CanvasPanelNodeBody } from './CanvasPanelNodeBody';
import {
  DETAIL_MIN_HEIGHT,
  DETAIL_MIN_WIDTH,
  DRAG_HANDLE_CLASS,
} from './canvasModel';
import { useCanvasNodeMorph } from './canvasMorphStore';
import { useCanvasSession, useSessionCanvasView } from './CanvasViewContext';
import { setPendingCanvasParentNode } from './canvasWorkspaceBridge';
import { useCanvasNodeContextMenu } from './useCanvasNodeContextMenu';

export interface SessionCanvasDetailData {
  sessionId: string;
  instanceId?: string;
  offscreen?: boolean;
  contentHidden?: boolean;
  slotIndex?: number | null;
  panelId?: string;
  panelComponent?: string;
  panelTitle?: string;
  panelParams?: Record<string, unknown>;
  [key: string]: unknown;
}

export type SessionCanvasDetailFlowNode = Node<
  SessionCanvasDetailData,
  'sessionDetail'
>;

interface SessionCanvasDetailNodeContentProps
  extends NodeProps<SessionCanvasDetailFlowNode> {
  hasFocusWithin: boolean;
  focusRootRef: (node: HTMLDivElement | null) => void;
}

function SessionCanvasDetailNodeContent({
  data,
  selected,
  zIndex,
  hasFocusWithin,
  focusRootRef,
}: SessionCanvasDetailNodeContentProps) {
  const { t } = useTranslation(['tasks', 'common', 'panels']);
  const [headerSlotEl, setHeaderSlotEl] = useState<HTMLDivElement | null>(null);
  const {
    morphStore,
    sessionsReady,
    collapseCard,
    removeCard,
    previewResize,
    resizeCard,
  } = useSessionCanvasView();
  const instanceId =
    data.instanceId ?? data.sessionId ?? data.panelId ?? 'detail';
  const morph = useCanvasNodeMorph(morphStore, instanceId);
  const expandMorphStyle = useMemo<CSSProperties | undefined>(
    () =>
      morph?.kind === 'expand'
        ? ({
            '--canvas-morph-dx': `${morph.dx}px`,
            '--canvas-morph-dy': `${morph.dy}px`,
            '--canvas-morph-sx': String(morph.sx),
            '--canvas-morph-sy': String(morph.sy),
          } as CSSProperties)
        : undefined,
    [morph]
  );
  const isExpandingMorph = morph?.kind === 'expand';
  const surfaceInfo = useMemo(
    () => ({ instanceId, zIndex }),
    [instanceId, zIndex]
  );
  const session = useCanvasSession(data.sessionId);
  const { openContextMenu, contextMenuElement } = useCanvasNodeContextMenu({
    instanceId,
    sessionId:
      data.sessionId ||
      (typeof data.panelParams?.sessionId === 'string'
        ? data.panelParams.sessionId
        : null),
    workspaceId:
      session?.workspace?.id ??
      (typeof data.panelParams?.workspaceId === 'string'
        ? data.panelParams.workspaceId
        : null),
    panelId: data.panelId ?? null,
    panelComponent: data.panelComponent ?? null,
    panelTitle: data.panelTitle ?? null,
    panelParams: data.panelParams,
  });
  const handleResize = useCallback<NonNullable<NodeResizerProps['onResize']>>(
    (_event, params) => {
      previewResize(instanceId, params);
    },
    [instanceId, previewResize]
  );
  const handleResizeEnd = useCallback<
    NonNullable<NodeResizerProps['onResizeEnd']>
  >(
    (_event, params) => {
      resizeCard(instanceId, params);
    },
    [instanceId, resizeCard]
  );
  const handleCollapseCard = useCallback(() => {
    collapseCard(instanceId);
  }, [collapseCard, instanceId]);
  const handleRemoveCard = useCallback(() => {
    if (
      data.panelComponent &&
      !confirmCloseWorkspacePanel(
        data.panelId || instanceId,
        data.panelComponent
      )
    ) {
      return;
    }
    removeCard(instanceId);
  }, [data.panelComponent, data.panelId, instanceId, removeCard]);
  const handlePanelPointerDownCapture = useCallback(() => {
    setPendingCanvasParentNode(instanceId, 4000);
  }, [instanceId]);
  const handleSessionPointerDownCapture = useCallback(() => {
    setPendingCanvasParentNode(instanceId, 1500);
  }, [instanceId]);
  const isProtected = Boolean(selected) || hasFocusWithin;
  const isContentHidden = Boolean(data.contentHidden && !isProtected);

  if (data.panelComponent) {
    const isCollaborationSpacePanel =
      data.panelComponent === PANEL_IDS.COLLABORATION_SPACE;
    const resolvedTitle = resolveBuiltinPanelTitle(
      data.panelId ?? data.panelComponent,
      data.panelTitle ?? data.panelComponent,
      t
    );
    const collapseLabel = t('hubCanvas.collapsePanelCard');
    const removeLabel = t('hubCanvas.removeCard');

    return (
      <div
        ref={focusRootRef}
        className="group/canvas-node canvas-board-units relative h-full w-full cursor-auto select-text"
        data-canvas-node-id={instanceId}
        data-canvas-content-hidden={isContentHidden ? 'true' : undefined}
        data-testid={`canvas-panel-window-${data.panelComponent}`}
        onPointerDownCapture={handlePanelPointerDownCapture}
      >
        <CanvasNodeHandles instanceId={instanceId} />
        <NodeResizer
          isVisible={selected}
          autoScale={false}
          minWidth={DETAIL_MIN_WIDTH}
          minHeight={DETAIL_MIN_HEIGHT}
          lineClassName="canvas-node-resize-line"
          handleClassName="canvas-node-resize-handle"
          onResize={handleResize}
          onResizeEnd={handleResizeEnd}
        />
        <div
          className={cn(
            'canvas-session-window flex h-full min-h-0 w-full flex-col overflow-hidden rounded-xl border bg-[var(--surface-card-strong)] transition-colors',
            selected && 'is-selected',
            isExpandingMorph && 'canvas-morph-expanding'
          )}
          style={expandMorphStyle}
        >
          <div
            data-testid="canvas-node-header"
            className={cn(
              'flex shrink-0 items-center justify-between gap-2 px-2.5',
              isCollaborationSpacePanel ? 'min-h-9 py-1' : 'h-8',
              `${DRAG_HANDLE_CLASS} cursor-grab active:cursor-grabbing`
            )}
            onContextMenu={openContextMenu}
            onDoubleClick={(event) => {
              if ((event.target as HTMLElement | null)?.closest('.nodrag')) {
                return;
              }
              event.stopPropagation();
              handleCollapseCard();
            }}
          >
            {isCollaborationSpacePanel ? (
              <div
                ref={setHeaderSlotEl}
                data-testid="canvas-space-header-slot"
                className="flex min-w-0 flex-1 items-center overflow-hidden"
              />
            ) : (
              <div className="flex min-w-0 flex-1 items-center gap-1.5">
                <WorkspaceTabIcon
                  className="h-3.5 w-3.5"
                  component={data.panelComponent}
                  params={(data.panelParams ?? {}) as WorkspaceTabParams}
                />
                <Badge
                  variant="secondary"
                  className="h-5 min-w-0 max-w-full shrink rounded-lg border-transparent bg-[var(--surface-control)] px-2 text-xs font-semibold text-[var(--text-strong)] hover:bg-[var(--surface-control)]"
                  title={resolvedTitle}
                >
                  <span className="truncate">{resolvedTitle}</span>
                </Badge>
              </div>
            )}
            <div className="flex shrink-0 items-center gap-1">
              <Tooltip>
                <TooltipTrigger asChild>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    className="nodrag nopan h-6 w-6 bg-transparent shadow-none hover:bg-transparent"
                    aria-label={collapseLabel}
                    onClick={(event) => {
                      event.stopPropagation();
                      handleCollapseCard();
                    }}
                    onDoubleClick={(event) => event.stopPropagation()}
                  >
                    <Minimize2 className="h-3.5 w-3.5" strokeWidth={2.25} />
                  </Button>
                </TooltipTrigger>
                <TooltipContent>{collapseLabel}</TooltipContent>
              </Tooltip>

              <Tooltip>
                <TooltipTrigger asChild>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    className="nodrag nopan h-6 w-6 rounded-full text-muted-foreground hover:bg-background/40 hover:text-foreground"
                    aria-label={removeLabel}
                    onClick={(event) => {
                      event.stopPropagation();
                      handleRemoveCard();
                    }}
                    onDoubleClick={(event) => event.stopPropagation()}
                  >
                    <X className="h-3.5 w-3.5" />
                  </Button>
                </TooltipTrigger>
                <TooltipContent>{removeLabel}</TooltipContent>
              </Tooltip>
            </div>
          </div>

          <div
            data-testid="canvas-panel-body-wrapper"
            className="nowheel nopan canvas-session-thread min-h-0 flex-1 w-full overflow-hidden rounded-t-xl bg-background"
          >
            <CanvasNodeSurfaceContext.Provider value={surfaceInfo}>
              <CanvasPanelHeaderSlotContext.Provider
                value={isCollaborationSpacePanel ? headerSlotEl : null}
              >
                <CanvasPanelNodeBody
                  instanceId={instanceId}
                  panelId={data.panelId ?? instanceId}
                  panelComponent={data.panelComponent}
                  panelTitle={resolvedTitle}
                  panelParams={data.panelParams}
                  selected={selected}
                />
              </CanvasPanelHeaderSlotContext.Provider>
            </CanvasNodeSurfaceContext.Provider>
          </div>
        </div>
        {contextMenuElement}
      </div>
    );
  }

  if (!session) {
    if (!sessionsReady) {
      return (
        <div className="h-full w-full rounded-lg bg-[var(--surface-control)]" />
      );
    }
    return null;
  }

  const slotIndex = typeof data.slotIndex === 'number' ? data.slotIndex : null;

  return (
    <div
      ref={focusRootRef}
      className="group/canvas-node canvas-board-units relative h-full w-full cursor-auto select-text"
      data-canvas-node-id={instanceId}
      data-canvas-content-hidden={isContentHidden ? 'true' : undefined}
      onPointerDownCapture={handleSessionPointerDownCapture}
    >
      <CanvasNodeHandles instanceId={instanceId} />
      <NodeResizer
        isVisible={selected}
        autoScale={false}
        minWidth={DETAIL_MIN_WIDTH}
        minHeight={DETAIL_MIN_HEIGHT}
        lineClassName="canvas-node-resize-line"
        handleClassName="canvas-node-resize-handle"
        onResize={handleResize}
        onResizeEnd={handleResizeEnd}
      />
      <div
        className={cn(
          'h-full w-full',
          isExpandingMorph && 'canvas-morph-expanding'
        )}
        style={expandMorphStyle}
      >
        <SessionMonitorCard
          session={session}
          variant="canvas"
          selected={selected}
          slotIndex={slotIndex}
          onCollapse={handleCollapseCard}
          onClose={handleRemoveCard}
          onHeaderContextMenu={openContextMenu}
        />
      </div>
      {contextMenuElement}
    </div>
  );
}

export const SessionCanvasDetailNode = memo(
  function SessionCanvasDetailNode(
    props: NodeProps<SessionCanvasDetailFlowNode>
  ) {
    const [hasFocusWithin, setHasFocusWithin] = useState(false);
    const focusCleanupRef = useRef<(() => void) | null>(null);
    // Native capture-phase DOM listeners follow the DOM tree so focus inside
    // portaled conversation composers is tracked reliably.
    const registerFocusRoot = useCallback((node: HTMLDivElement | null) => {
      focusCleanupRef.current?.();
      focusCleanupRef.current = null;
      if (!node) {
        return;
      }

      const active = document.activeElement;
      if (active && node.contains(active)) {
        setHasFocusWithin((prev) => (prev ? prev : true));
      }

      const handleFocusCapture = () => {
        setHasFocusWithin((prev) => (prev ? prev : true));
      };
      const handleBlurCapture = (event: FocusEvent) => {
        const nextTarget = event.relatedTarget as globalThis.Node | null;
        if (nextTarget && node.contains(nextTarget)) {
          return;
        }
        setHasFocusWithin((prev) => (prev ? false : prev));
      };

      node.addEventListener('focus', handleFocusCapture, true);
      node.addEventListener('blur', handleBlurCapture, true);
      focusCleanupRef.current = () => {
        node.removeEventListener('focus', handleFocusCapture, true);
        node.removeEventListener('blur', handleBlurCapture, true);
      };
    }, []);
    const instanceId =
      props.data.instanceId ??
      props.data.sessionId ??
      props.data.panelId ??
      'detail';
    if (props.data.offscreen && !props.selected && !hasFocusWithin) {
      return (
        <div
          className="canvas-board-units canvas-session-window h-full w-full rounded-xl border border-border/50 bg-[var(--surface-card-strong)]"
          data-canvas-node-id={instanceId}
          data-canvas-offscreen="true"
        />
      );
    }
    return (
      <SessionCanvasDetailNodeContent
        {...props}
        hasFocusWithin={hasFocusWithin}
        focusRootRef={registerFocusRoot}
      />
    );
  },
  (previous, next) =>
    previous.data.sessionId === next.data.sessionId &&
    previous.data.instanceId === next.data.instanceId &&
    previous.data.offscreen === next.data.offscreen &&
    previous.data.contentHidden === next.data.contentHidden &&
    previous.data.slotIndex === next.data.slotIndex &&
    previous.data.panelId === next.data.panelId &&
    previous.data.panelComponent === next.data.panelComponent &&
    previous.data.panelTitle === next.data.panelTitle &&
    previous.data.panelParams === next.data.panelParams &&
    previous.selected === next.selected &&
    previous.zIndex === next.zIndex
);
