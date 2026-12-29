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

const MIN_ZOOM = 0.1;
const MAX_ZOOM = 2.0;
const NODE_WIDTH = 316;
const NODE_HEIGHT = 236;
const GRID_COL_STEP = 356;
const GRID_ROW_STEP = 266;
const RIGHT_PAN_SLOP_PX = 3;
const MARQUEE_SLOP_PX = 3;

function isMacPlatform(): boolean {
  if (typeof navigator === 'undefined') return false;
  return /mac|iphone|ipad|ipod/i.test(navigator.platform || navigator.userAgent || '');
}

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
  const [spacePressed, setSpacePressed] = useState(false);
  const [draggingNodeId, setDraggingNodeId] = useState<string | null>(null);
  const [marqueeRect, setMarqueeRect] = useState<{
    left: number;
    top: number;
    width: number;
    height: number;
  } | null>(null);

  const canvasRef = useRef<HTMLDivElement | null>(null);
  const viewportRef = useRef<CanvasViewport>(viewport);
  const nodesRef = useRef<CanvasImageNode[]>(nodes);
  const selectedIdsRef = useRef<Set<string>>(selectedIds);
  const spacePressedRef = useRef(false);
  const suppressContextMenuRef = useRef(false);
  const persistTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pulseTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const panStateRef = useRef<{
    active: boolean;
    button: number;
    pointerId: number | null;
    captured: boolean;
    startX: number;
    startY: number;
    origVx: number;
    origVy: number;
    moved: boolean;
  }>({
    active: false,
    button: 2,
    pointerId: null,
    captured: false,
    startX: 0,
    startY: 0,
    origVx: 0,
    origVy: 0,
    moved: false,
  });

  const dragNodeRef = useRef<{
    active: boolean;
    nodeId: string;
    imageId: string;
    startX: number;
    startY: number;
    origPositions: Map<string, { x: number; y: number }>;
    moved: boolean;
  }>({
    active: false,
    nodeId: '',
    imageId: '',
    startX: 0,
    startY: 0,
    origPositions: new Map(),
    moved: false,
  });

  const marqueeStateRef = useRef<{
    active: boolean;
    pointerId: number | null;
    startX: number;
    startY: number;
    additive: boolean;
    baseSelected: Set<string>;
    moved: boolean;
  }>({
    active: false,
    pointerId: null,
    startX: 0,
    startY: 0,
    additive: false,
    baseSelected: new Set(),
    moved: false,
  });

  viewportRef.current = viewport;
  nodesRef.current = nodes;
  selectedIdsRef.current = selectedIds;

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

  // Keyboard helpers aligned with Workspace Canvas: Escape clears selection, Space enables optional left-drag pan
  useEffect(() => {
    const isEditable = (target: EventTarget | null) =>
      target instanceof HTMLElement &&
      Boolean(target.closest('input, textarea, select, [contenteditable="true"]'));

    const onKeyDown = (e: KeyboardEvent) => {
      if (isEditable(e.target)) return;
      if (e.code === 'Space' && !e.repeat) {
        spacePressedRef.current = true;
        setSpacePressed(true);
      } else if (e.key === 'Escape') {
        setSelectedIds(new Set());
        setBatchSelectMode(false);
      }
    };
    const onKeyUp = (e: KeyboardEvent) => {
      if (e.code === 'Space') {
        spacePressedRef.current = false;
        setSpacePressed(false);
      }
    };
    const onBlur = () => {
      spacePressedRef.current = false;
      setSpacePressed(false);
    };
    window.addEventListener('keydown', onKeyDown);
    window.addEventListener('keyup', onKeyUp);
    window.addEventListener('blur', onBlur);
    return () => {
      window.removeEventListener('keydown', onKeyDown);
      window.removeEventListener('keyup', onKeyUp);
      window.removeEventListener('blur', onBlur);
    };
  }, []);

  // Native non-passive wheel listener matching Dimo Workspace Canvas:
  // Ctrl/Cmd + wheel (and trackpad pinch) zooms around cursor; plain wheel/scroll pans canvas.
  useEffect(() => {
    const el = canvasRef.current;
    if (!el) return;
    const mac = isMacPlatform();
    const onWheel = (e: WheelEvent) => {
      const target = e.target as HTMLElement | null;
      if (target?.closest('.dimo-draw-anno-overlay, .dimo-draw-compare-float')) return;
      e.preventDefault();

      const current = viewportRef.current;
      if (e.ctrlKey || e.metaKey) {
        const rect = el.getBoundingClientRect();
        const mx = e.clientX - rect.left;
        const my = e.clientY - rect.top;
        const modeScale = e.deltaMode === 1 ? 0.05 : e.deltaMode ? 1 : 0.002;
        const pinchBoost = e.ctrlKey && mac ? 10 : 1;
        const wheelDelta = -e.deltaY * modeScale * pinchBoost;
        const nextZoom = clampZoom(current.zoom * Math.pow(2, wheelDelta));
        const nextVp: CanvasViewport = {
          x: Math.round(mx - ((mx - current.x) / current.zoom) * nextZoom),
          y: Math.round(my - ((my - current.y) / current.zoom) * nextZoom),
          zoom: nextZoom,
        };
        setViewport(nextVp);
        schedulePersist({ viewport: nextVp });
      } else {
        const dx = e.shiftKey && e.deltaX === 0 ? e.deltaY : e.deltaX;
        const dy = e.shiftKey && e.deltaX === 0 ? 0 : e.deltaY;
        const nextVp: CanvasViewport = {
          ...current,
          x: Math.round(current.x - dx),
          y: Math.round(current.y - dy),
        };
        setViewport(nextVp);
        schedulePersist({ viewport: nextVp });
      }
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

  // Window-level right-drag pan completion so dragging outside the canvas always finishes cleanly
  useEffect(() => {
    const finishRightPan = (e: PointerEvent) => {
      const p = panStateRef.current;
      if (!p.active || p.button !== 2) return;
      if (p.pointerId !== null && e.pointerId !== p.pointerId) return;
      const moved = p.moved;
      p.active = false;
      p.captured = false;
      p.pointerId = null;
      if (moved) {
        suppressContextMenuRef.current = true;
        window.setTimeout(() => {
          suppressContextMenuRef.current = false;
        }, 120);
        setIsPanning(false);
        schedulePersist({ viewport: viewportRef.current });
      }
    };
    window.addEventListener('pointerup', finishRightPan, true);
    window.addEventListener('pointercancel', finishRightPan, true);
    return () => {
      window.removeEventListener('pointerup', finishRightPan, true);
      window.removeEventListener('pointercancel', finishRightPan, true);
    };
  }, [schedulePersist]);

  const handlePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    const target = e.target as HTMLElement | null;
    if (
      target?.closest(
        '.dimo-draw-dock, .dimo-draw-hud-tl, .dimo-draw-compare-float, .dimo-draw-anno-overlay, button, input, textarea, [role="menu"]',
      )
    ) {
      return;
    }

    // 1. Right-button drag (everywhere on board, matching Dimo Workspace Canvas) or Space + Left-drag -> Pan
    if (e.button === 2 || (e.button === 0 && spacePressedRef.current)) {
      if (e.button === 0) e.preventDefault();
      panStateRef.current = {
        active: true,
        button: e.button,
        pointerId: e.pointerId,
        captured: false,
        startX: e.clientX,
        startY: e.clientY,
        origVx: viewportRef.current.x,
        origVy: viewportRef.current.y,
        moved: false,
      };
      if (e.button === 0) {
        setIsPanning(true);
        panStateRef.current.captured = true;
        try {
          e.currentTarget.setPointerCapture(e.pointerId);
        } catch {
          // Ignore capture failures
        }
      }
      return;
    }

    if (e.button !== 0) return;

    // 2. Left-button on image card -> Drag card (or multi-selected group) / click select
    const nodeEl = target?.closest<HTMLElement>('[data-draw-node-id]');
    if (nodeEl) {
      const nodeId = nodeEl.dataset.drawNodeId || '';
      const found = nodesRef.current.find((n) => n.nodeId === nodeId);
      if (!found) return;
      const origPositions = new Map<string, { x: number; y: number }>();
      const inSelection = selectedIdsRef.current.has(found.imageId);
      if (inSelection && selectedIdsRef.current.size > 1) {
        for (const n of nodesRef.current) {
          if (selectedIdsRef.current.has(n.imageId)) {
            origPositions.set(n.nodeId, { x: n.x, y: n.y });
          }
        }
      } else {
        origPositions.set(found.nodeId, { x: found.x, y: found.y });
      }
      dragNodeRef.current = {
        active: true,
        nodeId: found.nodeId,
        imageId: found.imageId,
        startX: e.clientX,
        startY: e.clientY,
        origPositions,
        moved: false,
      };
      setDraggingNodeId(found.nodeId);
      e.currentTarget.setPointerCapture(e.pointerId);
      return;
    }

    // 3. Left-button on empty canvas -> Marquee box selection (matching Dimo Workspace Canvas `selectionOnDrag`)
    const rect = e.currentTarget.getBoundingClientRect();
    const sx = e.clientX - rect.left;
    const sy = e.clientY - rect.top;
    marqueeStateRef.current = {
      active: true,
      pointerId: e.pointerId,
      startX: sx,
      startY: sy,
      additive: e.ctrlKey || e.metaKey || e.shiftKey,
      baseSelected: new Set(selectedIdsRef.current),
      moved: false,
    };
    e.currentTarget.setPointerCapture(e.pointerId);
  };

  const handlePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    // 1. Panning (right-drag or Space+left-drag)
    if (panStateRef.current.active) {
      const p = panStateRef.current;
      // If right button was released outside window, stop panning cleanly
      if (p.button === 2 && (e.buttons & 2) === 0) {
        p.active = false;
        if (p.moved) {
          setIsPanning(false);
          schedulePersist({ viewport: viewportRef.current });
        }
        return;
      }
      const dx = e.clientX - p.startX;
      const dy = e.clientY - p.startY;
      if (!p.moved) {
        if (Math.hypot(dx, dy) <= RIGHT_PAN_SLOP_PX) return;
        p.moved = true;
        setIsPanning(true);
        if (!p.captured) {
          p.captured = true;
          try {
            e.currentTarget.setPointerCapture(e.pointerId);
          } catch {
            // Ignore capture errors
          }
        }
      }
      e.preventDefault();
      setViewport((prev) => ({
        ...prev,
        x: Math.round(p.origVx + dx),
        y: Math.round(p.origVy + dy),
      }));
      return;
    }

    // 2. Node dragging (single or multi-selected group)
    if (dragNodeRef.current.active) {
      const d = dragNodeRef.current;
      const z = viewportRef.current.zoom;
      const dx = (e.clientX - d.startX) / z;
      const dy = (e.clientY - d.startY) / z;
      if (Math.abs(dx) > 3 || Math.abs(dy) > 3) {
        d.moved = true;
      }
      setNodes((prev) =>
        prev.map((n) => {
          const orig = d.origPositions.get(n.nodeId);
          if (!orig) return n;
          return { ...n, x: Math.round(orig.x + dx), y: Math.round(orig.y + dy) };
        }),
      );
      return;
    }

    // 3. Marquee box selection on empty canvas
    if (marqueeStateRef.current.active) {
      const m = marqueeStateRef.current;
      const rect = e.currentTarget.getBoundingClientRect();
      const cx = e.clientX - rect.left;
      const cy = e.clientY - rect.top;
      if (!m.moved && Math.hypot(cx - m.startX, cy - m.startY) <= MARQUEE_SLOP_PX) {
        return;
      }
      m.moved = true;
      const left = Math.min(m.startX, cx);
      const top = Math.min(m.startY, cy);
      const width = Math.abs(cx - m.startX);
      const height = Math.abs(cy - m.startY);
      setMarqueeRect({ left, top, width, height });

      const vp = viewportRef.current;
      const wx1 = (left - vp.x) / vp.zoom;
      const wy1 = (top - vp.y) / vp.zoom;
      const wx2 = (left + width - vp.x) / vp.zoom;
      const wy2 = (top + height - vp.y) / vp.zoom;

      const nextSelected = m.additive ? new Set(m.baseSelected) : new Set<string>();
      for (const n of nodesRef.current) {
        if (n.hidden) continue;
        const item = galleryById[n.imageId];
        if (!item) continue;
        if (filter === 'starred' && !item.starred) continue;
        const nw = n.width || NODE_WIDTH;
        const nh =
          item.width > 0 && item.height > 0
            ? Math.round(nw * (item.height / item.width))
            : n.height || NODE_HEIGHT;
        const overlaps = n.x < wx2 && n.x + nw > wx1 && n.y < wy2 && n.y + nh > wy1;
        if (overlaps) nextSelected.add(n.imageId);
      }
      setSelectedIds(nextSelected);
    }
  };

  const handlePointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    if (panStateRef.current.active) {
      const p = panStateRef.current;
      const moved = p.moved;
      p.active = false;
      p.captured = false;
      p.pointerId = null;
      if (moved) {
        if (p.button === 2) {
          suppressContextMenuRef.current = true;
          window.setTimeout(() => {
            suppressContextMenuRef.current = false;
          }, 120);
        }
        setIsPanning(false);
        schedulePersist({ viewport: viewportRef.current });
      }
    }

    if (dragNodeRef.current.active) {
      const d = dragNodeRef.current;
      dragNodeRef.current.active = false;
      setDraggingNodeId(null);
      if (d.moved) {
        schedulePersist({ nodes: nodesRef.current }, true);
      } else if (e.ctrlKey || e.metaKey || e.shiftKey || batchSelectMode) {
        toggleSelect(d.imageId);
      } else {
        setSelectedIds(new Set([d.imageId]));
      }
    }

    if (marqueeStateRef.current.active) {
      const m = marqueeStateRef.current;
      marqueeStateRef.current.active = false;
      setMarqueeRect(null);
      if (!m.moved && !m.additive) {
        setSelectedIds(new Set());
      }
    }
  };

  const handleCanvasContextMenu = (e: React.MouseEvent<HTMLElement>) => {
    // Suppress native browser menu on empty canvas and after right-drag pan
    e.preventDefault();
    if (suppressContextMenuRef.current) {
      e.stopPropagation();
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
      className={`dimo-draw-canvas ${isPanning ? 'panning' : ''} ${spacePressed ? 'space-pan' : ''} ${batchSelectMode ? 'batch-mode' : ''}`}
      onPointerDown={handlePointerDown}
      onPointerMove={handlePointerMove}
      onPointerUp={handlePointerUp}
      onPointerCancel={handlePointerUp}
      onContextMenu={handleCanvasContextMenu}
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
              : '在右侧输入画面描述，生成的图片将平铺于此；右键拖动画布、左键框选、Ctrl+滚轮缩放'}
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
              onDoubleClick={(e) => {
                e.stopPropagation();
                onOpenAnnotator(item.id);
              }}
              onContextMenu={(e) => {
                e.preventDefault();
                e.stopPropagation();
                if (suppressContextMenuRef.current) return;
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
                    <AnnotateIcon size={10} />
                    标注修改
                  </button>
                  <button
                    type="button"
                    className="dimo-draw-overlay-pill dimo-draw-overlay-pill-icon"
                    aria-label={item.starred ? '取消收藏' : '收藏'}
                    onClick={() => onToggleStar(item.id)}
                  >
                    <StarIcon size={10} filled={item.starred} />
                  </button>
                </div>
              </div>
            </article>
          );
        })}
      </div>

      {/* Left-Drag Marquee Selection Rectangle (Matching Dimo Workspace Canvas) */}
      {marqueeRect ? (
        <div
          className="dimo-draw-marquee"
          aria-hidden="true"
          style={{
            left: `${marqueeRect.left}px`,
            top: `${marqueeRect.top}px`,
            width: `${marqueeRect.width}px`,
            height: `${marqueeRect.height}px`,
          }}
        />
      ) : null}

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
