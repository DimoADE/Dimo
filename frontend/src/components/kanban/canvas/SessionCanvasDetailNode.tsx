import {
  memo,
  useCallback,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type MouseEvent,
} from 'react';
import {
  NodeResizer,
  type Node,
  type NodeProps,
  type NodeResizerProps,
} from '@xyflow/react';
import { AlertCircle, Minimize2, X } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { SessionMonitorCard } from '@/components/kanban/session-hub/SessionMonitorCard';
import {
  formatTimeAgo,
  sessionAttentionKind,
  sessionSlotHue,
} from '@/components/kanban/session-hub/utils';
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
import type { KanbanProjectSessionRecord } from '@/hooks/useKanbanProjectSessions';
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
import { useCanvasSession, useSessionCanvasView } from './CanvasViewContext';
import { setPendingCanvasParentNode } from './canvasWorkspaceBridge';
import { useCanvasNodeContextMenu } from './useCanvasNodeContextMenu';

export interface SessionCanvasDetailData {
  sessionId: string;
  instanceId?: string;
  offscreen?: boolean;
  contentHidden?: boolean;
  lowZoomLod?: boolean;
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

interface SessionCanvasLowZoomFacadeProps {
  session: KanbanProjectSessionRecord;
  slotIndex: number | null;
  onResetSize: () => void;
  onCollapse: () => void;
  onHeaderContextMenu: (event: MouseEvent<HTMLDivElement>) => void;
}

const SessionCanvasLowZoomFacade = memo(function SessionCanvasLowZoomFacade({
  session,
  slotIndex,
  onResetSize,
  onCollapse,
  onHeaderContextMenu,
}: SessionCanvasLowZoomFacadeProps) {
  const { t } = useTranslation(['tasks', 'common']);
  const attention = sessionAttentionKind(session);
  const canvasSlotHue =
    typeof slotIndex === 'number' ? sessionSlotHue(slotIndex) : null;
  const resetSizeLabel = t('hubCanvas.resetCardSize');
  const collapseLabel = t('hubCanvas.collapseCard');

  return (
    <div
      data-testid="canvas-session-low-zoom-lod"
      data-canvas-low-zoom-lod="true"
      className={cn(
        'canvas-session-window flex h-full min-h-0 w-full flex-col overflow-hidden rounded-xl border bg-[var(--surface-card-strong)] transition-colors',
        attention === 'running' && 'is-running',
        attention === 'review' && 'is-reviewing',
        canvasSlotHue && 'canvas-window-slotted'
      )}
      style={
        canvasSlotHue
          ? ({
              '--canvas-window-slot': canvasSlotHue,
              backgroundColor: `hsl(${canvasSlotHue} / 0.14)`,
            } as CSSProperties)
          : undefined
      }
    >
      <div
        data-testid="canvas-node-header"
        className={cn(
          'flex h-8 shrink-0 items-center justify-between gap-2 px-2.5',
          `${DRAG_HANDLE_CLASS} cursor-grab active:cursor-grabbing`
        )}
        onContextMenu={onHeaderContextMenu}
        onDoubleClick={(event) => {
          if ((event.target as HTMLElement | null)?.closest('.nodrag')) {
            return;
          }
          event.stopPropagation();
          onCollapse();
        }}
      >
        <div className="flex min-w-0 flex-1 items-center gap-1.5">
          <Badge
            variant="secondary"
            className="h-5 min-w-0 max-w-full shrink rounded-lg border-transparent bg-[var(--surface-control)] px-2 text-xs font-semibold text-[var(--text-strong)] hover:bg-[var(--surface-control)]"
            title={session.fullName}
          >
            <span className="truncate">{session.fullName}</span>
          </Badge>
          {session.isErrored ? (
            <span className="session-monitor-error-badge inline-flex shrink-0 items-center gap-1 rounded-full px-1.5 py-0.5 text-[10px] font-medium leading-none">
              <AlertCircle className="h-3 w-3" />
              {t('hubMonitor.failed')}
            </span>
          ) : null}
          {session.branch ? (
            <span className="truncate text-[11px] text-muted-foreground">
              {session.branch}
            </span>
          ) : null}
        </div>

        <div className="flex shrink-0 items-center gap-1">
          <span className="mr-0.5 shrink-0 text-xs text-muted-foreground">
            {formatTimeAgo(session.updatedAt)}
          </span>
          <Button
            type="button"
            variant="ghost"
            size="icon"
            className="nodrag nopan h-6 w-6 bg-transparent shadow-none hover:bg-transparent"
            aria-label={resetSizeLabel}
            title={resetSizeLabel}
            onClick={(event) => {
              event.stopPropagation();
              onResetSize();
            }}
            onDoubleClick={(event) => event.stopPropagation()}
          >
            <Minimize2 className="h-3.5 w-3.5" strokeWidth={2.25} />
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="icon"
            className="nodrag nopan h-6 w-6 rounded-full text-muted-foreground hover:bg-background/40 hover:text-foreground"
            aria-label={collapseLabel}
            title={collapseLabel}
            onClick={(event) => {
              event.stopPropagation();
              onCollapse();
            }}
            onDoubleClick={(event) => event.stopPropagation()}
          >
            <X className="h-3.5 w-3.5" />
          </Button>
        </div>
      </div>

      <div
        data-testid="canvas-session-lod-body"
        className="canvas-session-thread flex min-h-0 flex-1 w-full flex-col justify-between gap-4 overflow-hidden rounded-t-xl bg-background p-5"
      >
        <div className="flex flex-col gap-3">
          <div className="flex items-center gap-2">
            <span
              className={cn(
                'h-2.5 w-2.5 shrink-0 rounded-full',
                session.isErrored
                  ? 'bg-destructive'
                  : attention === 'running'
                    ? 'bg-emerald-500'
                    : attention === 'review'
                      ? 'bg-amber-500'
                      : 'bg-muted-foreground/45'
              )}
            />
            <span className="truncate text-sm font-medium text-foreground/85">
              {session.fullName}
            </span>
          </div>
          <div className="flex flex-col gap-2.5 opacity-60">
            <div className="h-3 w-3/4 rounded-md bg-muted" />
            <div className="h-3 w-1/2 rounded-md bg-muted" />
            <div className="h-3 w-2/3 rounded-md bg-muted" />
          </div>
        </div>
        <div className="h-10 w-full rounded-lg border border-border/40 bg-muted/30" />
      </div>
    </div>
  );
});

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
    sessionsReady,
    collapseCard,
    previewResize,
    resizeCard,
    resetCardSize,
  } = useSessionCanvasView();
  const instanceId =
    data.instanceId ?? data.sessionId ?? data.panelId ?? 'detail';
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
  const handleResetCardSize = useCallback(() => {
    resetCardSize(instanceId);
  }, [instanceId, resetCardSize]);
  const handleCollapseCard = useCallback(() => {
    collapseCard(instanceId);
  }, [collapseCard, instanceId]);
  const handlePanelPointerDownCapture = useCallback(() => {
    setPendingCanvasParentNode(instanceId, 4000);
  }, [instanceId]);
  const handleSessionPointerDownCapture = useCallback(() => {
    setPendingCanvasParentNode(instanceId, 1500);
  }, [instanceId]);
  const isProtected = Boolean(selected) || hasFocusWithin;
  const isContentHidden = Boolean(data.contentHidden && !isProtected);
  const isLowZoomLod = Boolean(data.lowZoomLod && !isProtected);

  if (data.panelComponent) {
    const isCollaborationSpacePanel =
      data.panelComponent === PANEL_IDS.COLLABORATION_SPACE;
    const resolvedTitle = resolveBuiltinPanelTitle(
      data.panelId ?? data.panelComponent,
      data.panelTitle ?? data.panelComponent,
      t
    );
    const resetSizeLabel = t('hubCanvas.resetCardSize');
    const collapseLabel = t('hubCanvas.collapseCard');

    return (
      <div
        ref={focusRootRef}
        className="group/canvas-node canvas-board-units relative h-full w-full cursor-auto select-text"
        data-canvas-node-id={instanceId}
        data-canvas-content-hidden={isContentHidden ? 'true' : undefined}
        data-canvas-low-zoom-lod={isLowZoomLod ? 'true' : undefined}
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
            selected && 'is-selected'
          )}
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
                    aria-label={resetSizeLabel}
                    onClick={(event) => {
                      event.stopPropagation();
                      handleResetCardSize();
                    }}
                    onDoubleClick={(event) => event.stopPropagation()}
                  >
                    <Minimize2 className="h-3.5 w-3.5" strokeWidth={2.25} />
                  </Button>
                </TooltipTrigger>
                <TooltipContent>{resetSizeLabel}</TooltipContent>
              </Tooltip>

              <Tooltip>
                <TooltipTrigger asChild>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    className="nodrag nopan h-6 w-6 rounded-full text-muted-foreground hover:bg-background/40 hover:text-foreground"
                    aria-label={collapseLabel}
                    onClick={(event) => {
                      event.stopPropagation();
                      handleCollapseCard();
                    }}
                    onDoubleClick={(event) => event.stopPropagation()}
                  >
                    <X className="h-3.5 w-3.5" />
                  </Button>
                </TooltipTrigger>
                <TooltipContent>{collapseLabel}</TooltipContent>
              </Tooltip>
            </div>
          </div>

          <div
            data-testid="canvas-panel-body-wrapper"
            data-canvas-content-hidden={isLowZoomLod ? 'true' : undefined}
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
      {isLowZoomLod ? (
        <SessionCanvasLowZoomFacade
          session={session}
          slotIndex={slotIndex}
          onResetSize={handleResetCardSize}
          onCollapse={handleCollapseCard}
          onHeaderContextMenu={openContextMenu}
        />
      ) : (
        <SessionMonitorCard
          session={session}
          variant="canvas"
          selected={selected}
          slotIndex={slotIndex}
          onZoom={handleResetCardSize}
          onClose={handleCollapseCard}
          onHeaderContextMenu={openContextMenu}
        />
      )}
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
    previous.data.lowZoomLod === next.data.lowZoomLod &&
    previous.data.slotIndex === next.data.slotIndex &&
    previous.data.panelId === next.data.panelId &&
    previous.data.panelComponent === next.data.panelComponent &&
    previous.data.panelTitle === next.data.panelTitle &&
    previous.data.panelParams === next.data.panelParams &&
    previous.selected === next.selected &&
    previous.zIndex === next.zIndex
);
