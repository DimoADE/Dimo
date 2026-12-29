import {
  memo,
  useCallback,
  useRef,
  useSyncExternalStore,
  type CSSProperties,
  type ReactNode,
} from 'react';
import { ViewportPortal } from '@xyflow/react';
import { Map as MapIcon, Wand2 } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { CollaborationCreateOverlay } from '@/features/collaboration/CollaborationCreateOverlay';
import { cn } from '@/lib/utils';
import { isGroupNode, type CanvasDropHint } from '../canvasGrouping';
import type { AlignmentGuide, SessionCanvasNode } from '../canvasModel';
import type {
  CanvasCollapseGhost,
  CanvasMorphStore,
} from '../canvasMorphStore';
import type { OpenCanvasPanelRequest } from '../canvasWorkspaceBridge';
import { SessionCanvasDock } from '../SessionCanvasDock';
import { SessionCanvasHistoryDock } from '../SessionCanvasHistoryDock';
import type { CanvasImportMode } from './types';
import type { CanvasAlignGuidesStore } from './useCanvasDragAndFlowNodes';

const EMPTY_ALIGN_GUIDES: readonly AlignmentGuide[] = [];
const NOOP_ALIGN_GUIDES_STORE: CanvasAlignGuidesStore = {
  getSnapshot: () => EMPTY_ALIGN_GUIDES,
  subscribe: () => () => {},
};
const EMPTY_COLLAPSE_GHOSTS: readonly CanvasCollapseGhost[] = [];
const NOOP_GHOSTS_SUBSCRIBE = () => () => {};

interface CanvasMorphGhostsPortalProps {
  morphStore?: CanvasMorphStore;
}

export const CanvasMorphGhostsPortal = memo(function CanvasMorphGhostsPortal({
  morphStore,
}: CanvasMorphGhostsPortalProps) {
  const subscribe = useCallback(
    (onChange: () => void) =>
      morphStore
        ? morphStore.subscribeGhosts(onChange)
        : NOOP_GHOSTS_SUBSCRIBE(),
    [morphStore]
  );
  const getSnapshot = useCallback(
    () => morphStore?.getGhosts() ?? EMPTY_COLLAPSE_GHOSTS,
    [morphStore]
  );
  const ghosts = useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
  if (ghosts.length === 0) return null;

  return (
    <ViewportPortal>
      {ghosts.map((ghost) => {
        const sx =
          ghost.from.width > 0
            ? Math.max(0.12, Math.min(1, ghost.to.width / ghost.from.width))
            : 0.2;
        const sy =
          ghost.from.height > 0
            ? Math.max(0.08, Math.min(1, ghost.to.height / ghost.from.height))
            : 0.1;
        return (
          <div
            key={`${ghost.id}-${ghost.token}`}
            aria-hidden="true"
            data-testid="canvas-morph-collapse-ghost"
            className="canvas-morph-ghost flex flex-col"
            style={
              {
                width: ghost.from.width,
                height: ghost.from.height,
                '--canvas-ghost-from-x': `${ghost.from.x}px`,
                '--canvas-ghost-from-y': `${ghost.from.y}px`,
                '--canvas-ghost-to-x': `${ghost.to.x}px`,
                '--canvas-ghost-to-y': `${ghost.to.y}px`,
                '--canvas-ghost-sx': String(sx),
                '--canvas-ghost-sy': String(sy),
                ...(ghost.slotHue
                  ? { backgroundColor: `hsl(${ghost.slotHue} / 0.14)` }
                  : {}),
              } as CSSProperties
            }
          >
            <div className="h-8 shrink-0" />
            <div className="min-h-0 flex-1 rounded-t-xl bg-background" />
          </div>
        );
      })}
    </ViewportPortal>
  );
});

interface CanvasAlignGuidesPortalProps {
  alignGuides?: readonly AlignmentGuide[];
  alignGuidesStore?: CanvasAlignGuidesStore;
  zoom?: number;
  zoomRef?: { readonly current: number };
}

export const CanvasAlignGuidesPortal = memo(function CanvasAlignGuidesPortal({
  alignGuides,
  alignGuidesStore,
  zoom,
  zoomRef,
}: CanvasAlignGuidesPortalProps) {
  const store = alignGuidesStore ?? NOOP_ALIGN_GUIDES_STORE;
  const storeGuides = useSyncExternalStore(
    store.subscribe,
    store.getSnapshot,
    store.getSnapshot
  );
  const activeGuides = alignGuidesStore
    ? storeGuides
    : (alignGuides ?? EMPTY_ALIGN_GUIDES);
  if (activeGuides.length === 0) return null;
  const activeZoom = zoomRef ? zoomRef.current : (zoom ?? 1);
  const hair = 1 / Math.max(activeZoom, 0.01);
  return (
    <ViewportPortal>
      {activeGuides.map((guide) => (
        <div
          key={`${guide.axis}-${guide.at}-${guide.from}`}
          className="pointer-events-none absolute bg-primary/70"
          style={
            guide.axis === 'x'
              ? {
                  transform: `translate(${guide.at}px, ${guide.from}px)`,
                  width: hair,
                  height: guide.to - guide.from,
                }
              : {
                  transform: `translate(${guide.from}px, ${guide.at}px)`,
                  width: guide.to - guide.from,
                  height: hair,
                }
          }
        />
      ))}
    </ViewportPortal>
  );
});

interface CanvasMergeDropHintPortalProps {
  dropHint: CanvasDropHint | null;
}

export function CanvasMergeDropHintPortal({
  dropHint,
}: CanvasMergeDropHintPortalProps) {
  const { t } = useTranslation(['tasks', 'common']);
  if (dropHint?.type !== 'merge') return null;
  return (
    <ViewportPortal>
      <div
        className="canvas-board-units pointer-events-none absolute flex items-start justify-center rounded-xl border-2 border-dashed border-primary/70 bg-primary/5"
        style={{
          transform: `translate(${dropHint.rect.x}px, ${dropHint.rect.y}px)`,
          width: dropHint.rect.width,
          height: dropHint.rect.height,
        }}
      >
        <span className="mt-1 rounded-full bg-primary px-2 py-0.5 text-xs font-medium text-primary-foreground">
          {t('hubCanvas.mergeIntoGroup')}
        </span>
      </div>
    </ViewportPortal>
  );
}

export interface CanvasDockControlsProps {
  orientation: 'horizontal' | 'vertical';
  menuSide: 'top' | 'left' | 'right';
  canUndo: boolean;
  canRedo: boolean;
  onUndo: () => void;
  onRedo: () => void;
  selectedCount: number;
  selectedExpanded: boolean;
  selectedNodes: readonly SessionCanvasNode[];
  onCollapseGroup: (groupId: string) => void;
  onCreateGroup: () => void;
  onCreateSession?: () => void;
  onCreateSessionWithExecutor?: (executor: string) => void;
  onCreatePanelNode: (options: OpenCanvasPanelRequest) => void;
  onSelectImportMode: (mode: Exclude<CanvasImportMode, null>) => void;
  onFitView: () => void;
  onAutoArrange: () => void;
  onExpandSelection: () => void;
  onCollapseSelection: () => void;
  onDeleteSelection: () => void;
}

export const CanvasDockControls = memo(function CanvasDockControls({
  orientation,
  menuSide,
  canUndo,
  canRedo,
  onUndo,
  onRedo,
  selectedCount,
  selectedExpanded,
  selectedNodes,
  onCollapseGroup,
  onCreateGroup,
  onCreateSession,
  onCreateSessionWithExecutor,
  onCreatePanelNode,
  onSelectImportMode,
  onFitView,
  onAutoArrange,
  onExpandSelection,
  onCollapseSelection,
  onDeleteSelection,
}: CanvasDockControlsProps) {
  const singleGroup =
    selectedNodes.length === 1 && isGroupNode(selectedNodes[0])
      ? selectedNodes[0]
      : null;

  const selectedNodesRef = useRef(selectedNodes);
  selectedNodesRef.current = selectedNodes;

  const handleToggleGroupCollapse = useCallback(() => {
    const group = selectedNodesRef.current.find(isGroupNode);
    if (group) onCollapseGroup(group.id);
  }, [onCollapseGroup]);

  const handleCreateSession = useCallback(() => {
    onCreateSession?.();
  }, [onCreateSession]);

  const handleImportByProject = useCallback(() => {
    onSelectImportMode('project');
  }, [onSelectImportMode]);

  const handleImportByRecent = useCallback(() => {
    onSelectImportMode('recent');
  }, [onSelectImportMode]);

  const handleImportByAgent = useCallback(() => {
    onSelectImportMode('agent');
  }, [onSelectImportMode]);

  return (
    <>
      <SessionCanvasHistoryDock
        canUndo={canUndo}
        canRedo={canRedo}
        onUndo={onUndo}
        onRedo={onRedo}
        orientation={orientation}
      />
      <SessionCanvasDock
        selectedCount={selectedCount}
        selectedExpanded={selectedExpanded}
        orientation={orientation}
        menuSide={menuSide}
        selectedGroupCollapsed={singleGroup?.collapsed === true}
        selectedIsGroup={singleGroup != null}
        onToggleGroupCollapse={handleToggleGroupCollapse}
        onCreateGroup={onCreateGroup}
        onCreateSession={handleCreateSession}
        onCreateSessionWithExecutor={onCreateSessionWithExecutor}
        onCreatePanelNode={onCreatePanelNode}
        onImportByProject={handleImportByProject}
        onImportByRecent={handleImportByRecent}
        onImportByAgent={handleImportByAgent}
        onFitView={onFitView}
        onAutoArrange={onAutoArrange}
        onExpandSelection={onExpandSelection}
        onCollapseSelection={onCollapseSelection}
        onDeleteSelection={onDeleteSelection}
      />
    </>
  );
});

interface CanvasSideDockOverlayProps
  extends Omit<CanvasDockControlsProps, 'orientation' | 'menuSide'> {
  dockPosition: 'left' | 'right';
  hideSessionList: boolean;
  listVisible: boolean;
  listWidth: number;
}

export const CanvasSideDockOverlay = memo(function CanvasSideDockOverlay({
  dockPosition,
  hideSessionList,
  listVisible,
  listWidth,
  ...dockProps
}: CanvasSideDockOverlayProps) {
  return (
    <div
      data-canvas-export-skip=""
      data-dock-position={dockPosition}
      className="pointer-events-none absolute inset-y-0 z-20 flex items-center"
      style={
        dockPosition === 'left'
          ? {
              left:
                !hideSessionList && listVisible
                  ? `calc(0.75rem + ${listWidth}px + 0.75rem)`
                  : '0.75rem',
            }
          : { right: '0.75rem' }
      }
    >
      <div
        className="pointer-events-auto flex flex-col items-center gap-2"
        onPointerDown={(event) => event.stopPropagation()}
        onMouseDown={(event) => event.stopPropagation()}
      >
        <CanvasDockControls
          {...dockProps}
          orientation="vertical"
          menuSide={dockPosition === 'left' ? 'right' : 'left'}
        />
      </div>
    </div>
  );
});

interface CanvasCreationPanelHostProps {
  setCreationHost: (element: HTMLDivElement | null) => void;
  hideSessionList: boolean;
  listVisible: boolean;
  listWidth: number;
  createPanel: ReactNode;
}

export function CanvasCreationPanelHost({
  setCreationHost,
  hideSessionList,
  listVisible,
  listWidth,
  createPanel,
}: CanvasCreationPanelHostProps) {
  return (
    <div
      data-testid="canvas-creation-panel"
      ref={setCreationHost}
      className="pointer-events-none absolute inset-y-3 right-3 z-30 flex items-center"
      style={{
        left:
          !hideSessionList && listVisible
            ? `calc(0.75rem + ${listWidth}px + 0.75rem)`
            : '0.75rem',
      }}
    >
      <CollaborationCreateOverlay
        surface="canvas"
        fallback={
          createPanel ? (
            <div className="pointer-events-auto max-h-full">{createPanel}</div>
          ) : null
        }
      />
    </div>
  );
}

interface CanvasEmptyStateProps {
  onImportRecent: () => void;
}

export function CanvasEmptyState({ onImportRecent }: CanvasEmptyStateProps) {
  const { t } = useTranslation(['tasks', 'common']);
  return (
    <div className="pointer-events-none absolute inset-0 z-10 flex flex-col items-center justify-center gap-3 p-8 text-center">
      <MapIcon
        className="size-10 text-muted-foreground/40"
        aria-hidden="true"
      />
      <div className="flex flex-col gap-1">
        <p className="text-sm font-medium">{t('hubCanvas.empty')}</p>
        <p className="max-w-sm text-xs text-muted-foreground">
          {t('hubCanvas.emptyHint')}
        </p>
      </div>
      <button
        type="button"
        className={cn(
          'pointer-events-auto inline-flex items-center gap-1.5 rounded-full bg-primary px-3.5 py-1.5 text-xs font-medium text-primary-foreground transition-opacity hover:opacity-90'
        )}
        onClick={onImportRecent}
      >
        <Wand2 className="size-3.5" />
        {t('hubCanvas.importRecent')}
      </button>
    </div>
  );
}
