import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { CanvasImageNode, CanvasViewport, DrawingRecord, GalleryItem } from '../types';
import {
  AnnotateIcon,
  BatchCheckIcon,
  CheckIcon,
  CompareIcon,
  FitIcon,
  GridIcon,
  StarIcon,
  ZoomInIcon,
  ZoomOutIcon,
} from './Icons';

const MIN_ZOOM = 0.4;
const MAX_ZOOM = 2.0;
const NODE_WIDTH = 316;
const NODE_HEIGHT = 236;
const GRID_COL_STEP = 356;
const GRID_ROW_STEP = 266;

export interface InfiniteCanvasProps {
  record: DrawingRecord;
  galleryById: Record<string, GalleryItem>;
  resolveImageUrl: (item: GalleryItem) => string;
  focusImageId?: string | null;
  focusTrigger?: number;
  onSnapshotChange: (
    patch: Partial<Pick<DrawingRecord, 'viewport' | 'nodes' | 'canvasFilter'>>,
  ) => void;
  onOpenAnnotator: (imageId: string) => void;
  onToggleStar: (imageId: string) => void;
  onOpenContextMenu: (e: React.MouseEvent, imageId: string) => void;
  onBatchAction: (action: 'batch-edit' | 'upscale' | 'export', imageIds: string[]) => void;
  children?: React.ReactNode;
}

function clampZoom(z: number): number {
  return Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, Math.round(z * 1000) / 1000));
}

export function InfiniteCanvas({
  record,
  galleryById,
  resolveImageUrl,
  focusImageId,
  focusTrigger = 0,
  onSnapshotChange,
  onOpenAnnotator,
  onToggleStar,
  onOpenContextMenu,
  onBatchAction,
  children,
}: InfiniteCanvasProps) {
  const [viewport, setViewport] = useState<CanvasViewport>(record.viewport);
  const [nodes, setNodes] = useState<CanvasImageNode[]>(record.nodes);
  const [filter, setFilter] = useState<'all' | 'starred'>(record.canvasFilter ?? 'all');
  const [batchSelectMode, setBatchSelectMode] = useState(false);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(() => new Set());
  const [compareOpen, setCompareOpen] = useState(false);
  const [compareSplit, setCompareSplit] = useState(50);
  const [highlightId, setHighlightId] = useState<string | null>(null);
  const [isPanning, setIsPanning] = useState(false);
  const [draggingNodeId, setDraggingNodeId] = useState<string | null>(null);

  const canvasRef = useRef<HTMLDivElement | null>(null);
  const viewportRef = useRef<CanvasViewport>(viewport);
  const nodesRef = useRef<CanvasImageNode[]>(nodes);
  const persistTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pulseTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const panStateRef = useRef<{
    active: boolean;
    startX: number;
    startY: number;
    origVx: number;
    origVy: number;
  }>({ active: false, startX: 0, startY: 0, origVx: 0, origVy: 0 });

  const dragNodeRef = useRef<{
    active: boolean;
    nodeId: string;
    imageId: string;
    startX: number;
    startY: number;
    origX: number;
    origY: number;
    moved: boolean;
  }>({
    active: false,
    nodeId: '',
    imageId: '',
    startX: 0,
    startY: 0,
    origX: 0,
    origY: 0,
    moved: false,
  });

  viewportRef.current = viewport;
  nodesRef.current = nodes;

  // Sync local state when switching records or receiving new server nodes
  useEffect(() => {
    setViewport(record.viewport);
    setNodes(record.nodes);
    setFilter(record.canvasFilter ?? 'all');
    setSelectedIds(new Set());
    setBatchSelectMode(false);
    setCompareOpen(false);
  }, [record.id]);

  useEffect(() => {
    if (!dragNodeRef.current.active) {
      setNodes(record.nodes);
    }
  }, [record.nodes]);

  useEffect(() => {
    setFilter(record.canvasFilter ?? 'all');
  }, [record.canvasFilter]);

  useEffect(() => {
    return () => {
      if (persistTimerRef.current) clearTimeout(persistTimerRef.current);
      if (pulseTimerRef.current) clearTimeout(pulseTimerRef.current);
    };
  }, []);

  const schedulePersist = useCallback(
    (patch: Partial<Pick<DrawingRecord, 'viewport' | 'nodes' | 'canvasFilter'>>, immediate = false) => {
      if (persistTimerRef.current) clearTimeout(persistTimerRef.current);
      if (immediate) {
        onSnapshotChange(patch);
        return;
      }
      persistTimerRef.current = setTimeout(() => {
        onSnapshotChange(patch);
      }, 320);
    },
    [onSnapshotChange],
  );

  const visibleNodes = useMemo(() => {
    return nodes.filter((node) => {
      if (node.hidden) return false;
      const item = galleryById[node.imageId];
      if (!item) return false;
      if (filter === 'starred') return item.starred;
      return true;
    });
  }, [nodes, galleryById, filter]);

  const comparePair = useMemo((): [GalleryItem, GalleryItem] | null => {
    const selectedItems = Array.from(selectedIds)
      .map((id) => galleryById[id])
      .filter((x): x is GalleryItem => Boolean(x));
    if (selectedItems.length >= 2) {
      return [selectedItems[0], selectedItems[1]];
    }
    const ordered = visibleNodes
      .map((n) => galleryById[n.imageId])
      .filter((x): x is GalleryItem => Boolean(x));
    if (ordered.length >= 2) {
      return [ordered[ordered.length - 2], ordered[ordered.length - 1]];
    }
    return null;
  }, [selectedIds, visibleNodes, galleryById]);

  const panToNode = useCallback(
    (imageId: string) => {
      const target = nodesRef.current.find((n) => n.imageId === imageId);
      const container = canvasRef.current;
      if (!target || !container) return;
      const rect = container.getBoundingClientRect();
      const z = viewportRef.current.zoom;
      const w = target.width || NODE_WIDTH;
      const h = target.height || NODE_HEIGHT;
      const nextVp: CanvasViewport = {
        x: Math.round(rect.width / 2 - (target.x + w / 2) * z),
        y: Math.round(rect.height / 2 - (target.y + h / 2) * z),
        zoom: z,
      };
      setViewport(nextVp);
      schedulePersist({ viewport: nextVp });

      setHighlightId(imageId);
      if (pulseTimerRef.current) clearTimeout(pulseTimerRef.current);
      pulseTimerRef.current = setTimeout(() => setHighlightId(null), 1400);
    },
    [schedulePersist],
  );

  useEffect(() => {
    if (!focusImageId) return;
    panToNode(focusImageId);
  }, [focusImageId, focusTrigger, panToNode]);

  // Native non-passive wheel listener for smooth zoom-around-cursor
  useEffect(() => {
    const el = canvasRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      const target = e.target as HTMLElement | null;
      if (target?.closest('.dimo-draw-anno-overlay, .dimo-draw-compare-float')) return;
      e.preventDefault();

      const rect = el.getBoundingClientRect();
      const mx = e.clientX - rect.left;
      const my = e.clientY - rect.top;
      const current = viewportRef.current;
      const factor = e.deltaY < 0 ? 1.09 : 0.92;
      const nextZoom = clampZoom(current.zoom * factor);
      const nextVp: CanvasViewport = {
        x: Math.round(mx - ((mx - current.x) / current.zoom) * nextZoom),
        y: Math.round(my - ((my - current.y) / current.zoom) * nextZoom),
        zoom: nextZoom,
      };
      setViewport(nextVp);
      schedulePersist({ viewport: nextVp });
    };
    el.addEventListener('wheel', onWheel, { passive: false });
    return () => el.removeEventListener('wheel', onWheel);
  }, [schedulePersist]);

  const toggleSelect = (imageId: string) => {
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (next.has(imageId)) next.delete(imageId);
      else next.add(imageId);
      return next;
    });
  };

  const handlePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    const target = e.target as HTMLElement | null;
    if (
      target?.closest(
        '.dimo-draw-dock, .dimo-draw-hud-tl, .dimo-draw-compare-float, .dimo-draw-anno-overlay, button',
      )
    ) {
      return;
    }

    const nodeEl = target?.closest<HTMLElement>('[data-draw-node-id]');
    if (nodeEl) {
      const nodeId = nodeEl.dataset.drawNodeId || '';
      const found = nodesRef.current.find((n) => n.nodeId === nodeId);
      if (!found) return;
      dragNodeRef.current = {
        active: true,
        nodeId: found.nodeId,
        imageId: found.imageId,
        startX: e.clientX,
        startY: e.clientY,
        origX: found.x,
        origY: found.y,
        moved: false,
      };
      setDraggingNodeId(found.nodeId);
      e.currentTarget.setPointerCapture(e.pointerId);
      return;
    }

    panStateRef.current = {
      active: true,
      startX: e.clientX,
      startY: e.clientY,
      origVx: viewportRef.current.x,
      origVy: viewportRef.current.y,
    };
    setIsPanning(true);
    e.currentTarget.setPointerCapture(e.pointerId);
  };

  const handlePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    if (dragNodeRef.current.active) {
      const d = dragNodeRef.current;
      const z = viewportRef.current.zoom;
      const dx = (e.clientX - d.startX) / z;
      const dy = (e.clientY - d.startY) / z;
      if (Math.abs(dx) > 3 || Math.abs(dy) > 3) {
        d.moved = true;
      }
      const nextX = Math.round(d.origX + dx);
      const nextY = Math.round(d.origY + dy);
      setNodes((prev) =>
        prev.map((n) => (n.nodeId === d.nodeId ? { ...n, x: nextX, y: nextY } : n)),
      );
      return;
    }

    if (panStateRef.current.active) {
      const p = panStateRef.current;
      setViewport((prev) => ({
        ...prev,
        x: Math.round(p.origVx + (e.clientX - p.startX)),
        y: Math.round(p.origVy + (e.clientY - p.startY)),
      }));
    }
  };

  const handlePointerUp = () => {
    if (dragNodeRef.current.active) {
      const d = dragNodeRef.current;
      dragNodeRef.current.active = false;
      setDraggingNodeId(null);
      if (d.moved) {
        schedulePersist({ nodes: nodesRef.current }, true);
      } else if (batchSelectMode) {
        toggleSelect(d.imageId);
      } else {
        onOpenAnnotator(d.imageId);
      }
    }

    if (panStateRef.current.active) {
      panStateRef.current.active = false;
      setIsPanning(false);
      schedulePersist({ viewport: viewportRef.current });
    }
  };

  const zoomBy = (delta: number) => {
    const el = canvasRef.current;
    const current = viewportRef.current;
    const nextZoom = clampZoom(current.zoom + delta);
    if (!el) {
      const nextVp = { ...current, zoom: nextZoom };
      setViewport(nextVp);
      schedulePersist({ viewport: nextVp });
      return;
    }
    const rect = el.getBoundingClientRect();
    const cx = rect.width / 2;
    const cy = rect.height / 2;
    const nextVp: CanvasViewport = {
      x: Math.round(cx - ((cx - current.x) / current.zoom) * nextZoom),
      y: Math.round(cy - ((cy - current.y) / current.zoom) * nextZoom),
      zoom: nextZoom,
    };
    setViewport(nextVp);
    schedulePersist({ viewport: nextVp });
  };

  const resetZoom = () => {
    const nextVp: CanvasViewport = { ...viewportRef.current, zoom: 1 };
    setViewport(nextVp);
    schedulePersist({ viewport: nextVp });
  };

  const fitView = useCallback(
    (targetNodes: CanvasImageNode[] = visibleNodes) => {
      const el = canvasRef.current;
      if (!el || targetNodes.length === 0) return;
      const rect = el.getBoundingClientRect();
      const minX = Math.min(...targetNodes.map((n) => n.x));
      const minY = Math.min(...targetNodes.map((n) => n.y));
      const maxX = Math.max(...targetNodes.map((n) => n.x + (n.width || NODE_WIDTH)));
      const maxY = Math.max(...targetNodes.map((n) => n.y + (n.height || NODE_HEIGHT)));
      const bw = Math.max(NODE_WIDTH, maxX - minX);
      const bh = Math.max(NODE_HEIGHT, maxY - minY);
      const zoom = clampZoom(
        Math.min(1.1, Math.min((rect.width - 100) / bw, (rect.height - 150) / bh)),
      );
      const nextVp: CanvasViewport = {
        x: Math.round((rect.width - bw * zoom) / 2 - minX * zoom),
        y: Math.round((rect.height - bh * zoom) / 2 - minY * zoom),
        zoom,
      };
      setViewport(nextVp);
      schedulePersist({ viewport: nextVp });
    },
    [visibleNodes, schedulePersist],
  );

  const autoArrange = () => {
    const arranged = nodesRef.current.map((n, idx) => ({
      ...n,
      x: (idx % 2) * GRID_COL_STEP,
      y: Math.floor(idx / 2) * GRID_ROW_STEP,
    }));
    setNodes(arranged);
    schedulePersist({ nodes: arranged }, true);
    fitView(arranged);
  };

  const handleFilterChange = (nextFilter: 'all' | 'starred') => {
    setFilter(nextFilter);
    schedulePersist({ canvasFilter: nextFilter }, true);
  };

  const handleClearSelection = () => {
    setSelectedIds(new Set());
    setBatchSelectMode(false);
  };

  const dotGap = Math.max(16, 28 * viewport.zoom);
  const dotRadius = Math.max(0.65, Math.min(1.6, 0.9 * viewport.zoom));
  const dotOffsetX = ((viewport.x % dotGap) + dotGap) % dotGap;
  const dotOffsetY = ((viewport.y % dotGap) + dotGap) % dotGap;
  const selectedList = Array.from(selectedIds);
  const showBatchDock = selectedList.length > 0;

  return (
    <section
      ref={canvasRef}
      className={`dimo-draw-canvas ${isPanning ? 'panning' : ''} ${batchSelectMode ? 'batch-mode' : ''}`}
      onPointerDown={handlePointerDown}
      onPointerMove={handlePointerMove}
      onPointerUp={handlePointerUp}
      onPointerCancel={handlePointerUp}
      aria-label="无限画布"
    >
      {/* Zoom-synced SVG dot grid matching Dimo Workspace CanvasDotBackground */}
      <svg className="dimo-draw-canvas-dots" aria-hidden="true">
        <defs>
          <pattern
            id="dimo-draw-dot-pattern"
            x={dotOffsetX}
            y={dotOffsetY}
            width={dotGap}
            height={dotGap}
            patternUnits="userSpaceOnUse"
          >
            <circle cx={dotGap / 2} cy={dotGap / 2} r={dotRadius} />
          </pattern>
        </defs>
        <rect width="100%" height="100%" fill="url(#dimo-draw-dot-pattern)" />
      </svg>

      {/* Minimal Floating Top-Left HUD Pill (NO CLI tab, NO top bar, NO divider) */}
      <div className="dimo-draw-hud-tl">
        <div className="dimo-draw-hud-pill">
          <span
            className="dimo-draw-tnum"
            style={{ fontWeight: 600, color: 'var(--draw-text-strong)' }}
          >
            {visibleNodes.length} 张
          </span>
          <button
            type="button"
            className={`dimo-draw-hud-filter ${filter === 'all' ? 'active' : ''}`}
            onClick={() => handleFilterChange('all')}
          >
            全部
          </button>
          <button
            type="button"
            className={`dimo-draw-hud-filter ${filter === 'starred' ? 'active' : ''}`}
            onClick={() => handleFilterChange('starred')}
          >
            已收藏
          </button>
        </div>
      </div>

      {/* Empty Canvas Prompt */}
      {visibleNodes.length === 0 ? (
        <div className="dimo-draw-canvas-empty">
          <div style={{ fontWeight: 500, color: 'var(--draw-text-strong)' }}>
            {filter === 'starred' ? '暂无已收藏图片' : '无限画布已就绪'}
          </div>
          <div>
            {filter === 'starred'
              ? '可切换回「全部」查看本记录所有生成产物'
              : '在右侧输入画面描述，生成的图片将平铺于此，支持自由拖拽、缩放与局部标注'}
          </div>
        </div>
      ) : null}

      {/* Infinite World Layer */}
      <div
        className="dimo-draw-canvas-world"
        style={{
          transform: `translate3d(${viewport.x}px, ${viewport.y}px, 0) scale(${viewport.zoom})`,
        }}
      >
        {visibleNodes.map((node) => {
          const item = galleryById[node.imageId];
          if (!item) return null;
          const selected = selectedIds.has(item.id);
          const isHighlight = highlightId === item.id;
          const isDragging = draggingNodeId === node.nodeId;
          const imgUrl = resolveImageUrl(item);
          return (
            <article
              key={node.nodeId}
              data-draw-node-id={node.nodeId}
              data-image-id={item.id}
              className={`dimo-draw-node ${selected ? 'selected' : ''} ${isHighlight ? 'highlight-pulse' : ''} ${isDragging ? 'dragging' : ''}`}
              style={{
                left: `${node.x}px`,
                top: `${node.y}px`,
                width: `${node.width || NODE_WIDTH}px`,
              }}
              onContextMenu={(e) => {
                e.preventDefault();
                e.stopPropagation();
                onOpenContextMenu(e, item.id);
              }}
            >
              <div className="dimo-draw-node-media">
                {imgUrl ? <img src={imgUrl} alt={item.title} draggable={false} /> : null}
                <button
                  type="button"
                  className="dimo-draw-node-check"
                  aria-label={selected ? `取消选中 ${item.title}` : `选中 ${item.title}`}
                  onClick={(e) => {
                    e.stopPropagation();
                    toggleSelect(item.id);
                  }}
                >
                  {selected ? <CheckIcon size={12} /> : null}
                </button>
                <div
                  className="dimo-draw-node-actions"
                  onClick={(e) => e.stopPropagation()}
                >
                  <button
                    type="button"
                    className="dimo-draw-overlay-pill"
                    onClick={() => onOpenAnnotator(item.id)}
                  >
                    <AnnotateIcon size={12} />
                    标注修改
                  </button>
                  <button
                    type="button"
                    className="dimo-draw-overlay-pill"
                    aria-label={item.starred ? '取消收藏' : '收藏'}
                    onClick={() => onToggleStar(item.id)}
                  >
                    <StarIcon size={12} filled={item.starred} />
                  </button>
                </div>
              </div>
              <div className="dimo-draw-node-foot">
                <div className="dimo-draw-tile-title">{item.title}</div>
                <div className="dimo-draw-tile-meta dimo-draw-tnum">
                  <span>
                    {item.ratio}
                    {item.provenance?.resolution ? ` · ${item.provenance.resolution}` : ''}
                  </span>
                </div>
              </div>
            </article>
          );
        })}
      </div>

      {/* Floating Before/After Split Compare Overlay */}
      {compareOpen ? (
        <div
          className="dimo-draw-compare-float"
          role="dialog"
          aria-label="版本卷帘对比"
          onPointerDown={(e) => e.stopPropagation()}
        >
          <div className="dimo-draw-compare-head">
            <span style={{ minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
              <strong>版本卷帘对比</strong>{' '}
              <span style={{ color: 'var(--draw-text-muted)' }}>
                {comparePair
                  ? `${comparePair[0].title} ↔ ${comparePair[1].title}`
                  : '画布至少需要 2 张图片（或勾选 2 张）'}
              </span>
            </span>
            <button
              type="button"
              className="dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-xs"
              onClick={() => setCompareOpen(false)}
            >
              关闭
            </button>
          </div>
          {comparePair ? (
            <div className="dimo-draw-compare-box">
              <img
                src={resolveImageUrl(comparePair[0])}
                alt={comparePair[0].title}
                className="dimo-draw-compare-img"
              />
              <div
                className="dimo-draw-compare-after"
                style={{ clipPath: `inset(0 0 0 ${compareSplit}%)` }}
              >
                <img
                  src={resolveImageUrl(comparePair[1])}
                  alt={comparePair[1].title}
                  className="dimo-draw-compare-img"
                />
              </div>
              <div className="dimo-draw-compare-line" style={{ left: `${compareSplit}%` }} />
              <input
                type="range"
                className="dimo-draw-compare-range"
                min={5}
                max={95}
                value={compareSplit}
                aria-label="对比分割位置"
                onChange={(e) => setCompareSplit(Number(e.target.value))}
              />
            </div>
          ) : null}
        </div>
      ) : null}

      {/* Floating Bottom Capsule Dock (SessionCanvasDock aesthetic) */}
      <div className="dimo-draw-dock" onPointerDown={(e) => e.stopPropagation()}>
        {!showBatchDock ? (
          <>
            <button
              type="button"
              className="dimo-draw-dock-btn dimo-draw-dock-icon"
              title="缩小"
              aria-label="缩小"
              onClick={() => zoomBy(-0.15)}
            >
              <ZoomOutIcon size={14} />
            </button>
            <button
              type="button"
              className="dimo-draw-dock-btn dimo-draw-tnum"
              title="重置为 100%"
              onClick={resetZoom}
            >
              {Math.round(viewport.zoom * 100)}%
            </button>
            <button
              type="button"
              className="dimo-draw-dock-btn dimo-draw-dock-icon"
              title="放大"
              aria-label="放大"
              onClick={() => zoomBy(0.15)}
            >
              <ZoomInIcon size={14} />
            </button>
            <span className="dimo-draw-dock-sep" />
            <button
              type="button"
              className="dimo-draw-dock-btn"
              title="适应全部图片"
              onClick={() => fitView()}
            >
              <FitIcon size={13} />
              适应视图
            </button>
            <button
              type="button"
              className="dimo-draw-dock-btn"
              title="自动网格整理画布"
              onClick={autoArrange}
            >
              <GridIcon size={13} />
              自动整理
            </button>
            <span className="dimo-draw-dock-sep" />
            <button
              type="button"
              className={`dimo-draw-dock-btn ${compareOpen ? 'active' : ''}`}
              title="对比两张图片"
              onClick={() => setCompareOpen((v) => !v)}
            >
              <CompareIcon size={13} />
              对比
            </button>
            <button
              type="button"
              className={`dimo-draw-dock-btn ${batchSelectMode ? 'active' : ''}`}
              title="多选画布图片批量操作"
              onClick={() => {
                setBatchSelectMode((prev) => {
                  if (prev) setSelectedIds(new Set());
                  return !prev;
                });
              }}
            >
              <BatchCheckIcon size={13} />
              批量改图
            </button>
          </>
        ) : (
          <>
            <span
              className="dimo-draw-tnum"
              style={{ fontSize: 12, fontWeight: 600, padding: '0 8px' }}
            >
              已选 {selectedList.length} 张
            </span>
            <button
              type="button"
              className="dimo-draw-btn dimo-draw-btn-primary dimo-draw-btn-sm"
              style={{ borderRadius: 9999 }}
              onClick={() => {
                onBatchAction('batch-edit', selectedList);
                handleClearSelection();
              }}
            >
              装入附件 Drawer 改图
            </button>
            <button
              type="button"
              className="dimo-draw-dock-btn"
              onClick={() => {
                onBatchAction('upscale', selectedList);
                handleClearSelection();
              }}
            >
              4K 放大
            </button>
            <button
              type="button"
              className="dimo-draw-dock-btn"
              onClick={() => {
                onBatchAction('export', selectedList);
                handleClearSelection();
              }}
            >
              导出到工作区
            </button>
            <button
              type="button"
              className="dimo-draw-dock-btn"
              onClick={handleClearSelection}
            >
              取消
            </button>
          </>
        )}
      </div>

      {/* Mounted overlays (e.g. AnnotationOverlay inside right canvas) */}
      {children}
    </section>
  );
}
