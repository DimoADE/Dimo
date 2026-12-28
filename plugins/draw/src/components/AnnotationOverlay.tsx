import React, { useCallback, useEffect, useRef, useState } from 'react';
import type { AnnotationPayload, GalleryItem, NormalizedAnnotation } from '../types';
import { SendIcon, TrashIcon } from './Icons';

type AnnoTool = 'rect' | 'brush' | 'pin';
type BrushSizeKey = 'S' | 'M' | 'L';

const BRUSH_RATIO_BY_SIZE: Record<BrushSizeKey, number> = {
  S: 0.018,
  M: 0.032,
  L: 0.055,
};

interface DraftItem {
  id: string;
  kind: AnnoTool;
  rect?: { x: number; y: number; w: number; h: number };
  brushPath?: [number, number][];
  brushRadius?: number;
  point?: { x: number; y: number };
  note: string;
}

export interface AnnotationOverlayProps {
  image: GalleryItem;
  imageUrl: string;
  initialAnnotations?: NormalizedAnnotation[];
  onClose: () => void;
  onSendAnnotations: (payload: AnnotationPayload) => void;
}

function clamp01(value: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.min(1, Math.max(0, value));
}

function round6(value: number): number {
  return Math.round(value * 1_000_000) / 1_000_000;
}

function drawPinBadge(ctx: CanvasRenderingContext2D, x: number, y: number, num: number, scale = 1) {
  const radius = 10 * scale;
  ctx.save();
  ctx.beginPath();
  ctx.arc(x, y, radius, 0, Math.PI * 2);
  ctx.fillStyle = '#f51818';
  ctx.fill();
  ctx.strokeStyle = '#ffffff';
  ctx.lineWidth = 1.8 * scale;
  ctx.stroke();
  ctx.fillStyle = '#ffffff';
  ctx.font = `600 ${Math.round(11 * scale)}px -apple-system, BlinkMacSystemFont, sans-serif`;
  ctx.textAlign = 'center';
  ctx.textBaseline = 'middle';
  ctx.fillText(String(num), x, y + 0.5 * scale);
  ctx.restore();
}

function renderAnnotationGraphic(
  ctx: CanvasRenderingContext2D,
  item: Omit<DraftItem, 'id' | 'note'>,
  width: number,
  height: number,
  num: number | null,
  pinScale = 1,
) {
  ctx.save();
  if (item.kind === 'rect' && item.rect) {
    const rx = item.rect.x * width;
    const ry = item.rect.y * height;
    const rw = item.rect.w * width;
    const rh = item.rect.h * height;
    ctx.fillStyle = 'rgba(245, 24, 24, 0.14)';
    ctx.strokeStyle = '#f51818';
    ctx.lineWidth = Math.max(2, 2 * pinScale);
    ctx.fillRect(rx, ry, rw, rh);
    ctx.strokeRect(rx, ry, rw, rh);
    if (num !== null) drawPinBadge(ctx, rx, ry, num, pinScale);
  } else if (item.kind === 'brush' && item.brushPath && item.brushPath.length > 0) {
    const brushPx = Math.max(6, (item.brushRadius ?? BRUSH_RATIO_BY_SIZE.M) * width * 2);
    ctx.strokeStyle = 'rgba(242, 174, 73, 0.56)';
    ctx.lineWidth = brushPx;
    ctx.lineCap = 'round';
    ctx.lineJoin = 'round';
    ctx.beginPath();
    ctx.moveTo(item.brushPath[0][0] * width, item.brushPath[0][1] * height);
    for (let i = 1; i < item.brushPath.length; i += 1) {
      ctx.lineTo(item.brushPath[i][0] * width, item.brushPath[i][1] * height);
    }
    if (item.brushPath.length === 1) {
      ctx.lineTo(item.brushPath[0][0] * width + 0.5, item.brushPath[0][1] * height + 0.5);
    }
    ctx.stroke();
    if (num !== null) {
      drawPinBadge(
        ctx,
        item.brushPath[0][0] * width,
        item.brushPath[0][1] * height,
        num,
        pinScale,
      );
    }
  } else if (item.kind === 'pin' && item.point && num !== null) {
    drawPinBadge(ctx, item.point.x * width, item.point.y * height, num, pinScale);
  }
  ctx.restore();
}

function hydrateInitial(initial?: NormalizedAnnotation[]): DraftItem[] {
  if (!initial || initial.length === 0) return [];
  return initial.map((ann, idx) => ({
    id: `ann_init_${idx}_${ann.index}`,
    kind: ann.kind,
    rect: ann.rect ? { ...ann.rect } : undefined,
    brushPath: ann.brushPath ? ann.brushPath.map((p) => [p[0], p[1]] as [number, number]) : undefined,
    brushRadius: ann.brushRadius,
    point: ann.point ? { ...ann.point } : undefined,
    note: ann.note || '',
  }));
}

export function AnnotationOverlay({
  image,
  imageUrl,
  initialAnnotations,
  onClose,
  onSendAnnotations,
}: AnnotationOverlayProps) {
  const [tool, setTool] = useState<AnnoTool>('rect');
  const [brushSize, setBrushSize] = useState<BrushSizeKey>('M');
  const [items, setItems] = useState<DraftItem[]>(() => hydrateInitial(initialAnnotations));
  const [canvasDims, setCanvasDims] = useState<{ w: number; h: number }>({
    w: image.width > 0 ? image.width : 960,
    h: image.height > 0 ? image.height : 600,
  });

  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const imgRef = useRef<HTMLImageElement | null>(null);
  const drawingRef = useRef<{
    active: boolean;
    start: [number, number];
    brushPts: [number, number][];
    preview: Omit<DraftItem, 'id' | 'note'> | null;
  }>({
    active: false,
    start: [0, 0],
    brushPts: [],
    preview: null,
  });

  const redraw = useCallback(
    (preview: Omit<DraftItem, 'id' | 'note'> | null = null) => {
      const cv = canvasRef.current;
      if (!cv) return;
      const ctx = cv.getContext('2d');
      if (!ctx) return;
      ctx.clearRect(0, 0, cv.width, cv.height);
      const scale = Math.max(1, cv.width / 640);
      items.forEach((item, idx) => {
        renderAnnotationGraphic(ctx, item, cv.width, cv.height, idx + 1, scale);
      });
      if (preview) {
        renderAnnotationGraphic(ctx, preview, cv.width, cv.height, null, scale);
      }
    },
    [items],
  );

  useEffect(() => {
    redraw(drawingRef.current.preview);
  }, [redraw, canvasDims]);

  const toNormalized = (e: React.PointerEvent<HTMLCanvasElement>): [number, number] => {
    const cv = canvasRef.current;
    if (!cv) return [0, 0];
    const rect = cv.getBoundingClientRect();
    const nx = rect.width > 0 ? (e.clientX - rect.left) / rect.width : 0;
    const ny = rect.height > 0 ? (e.clientY - rect.top) / rect.height : 0;
    return [clamp01(nx), clamp01(ny)];
  };

  const handlePointerDown = (e: React.PointerEvent<HTMLCanvasElement>) => {
    if (e.button !== 0) return;
    const pt = toNormalized(e);
    if (tool === 'pin') {
      setItems((prev) => [
        ...prev,
        {
          id: `ann_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 6)}`,
          kind: 'pin',
          point: { x: round6(pt[0]), y: round6(pt[1]) },
          note: '',
        },
      ]);
      return;
    }

    drawingRef.current = {
      active: true,
      start: pt,
      brushPts: [pt],
      preview:
        tool === 'brush'
          ? { kind: 'brush', brushPath: [pt], brushRadius: BRUSH_RATIO_BY_SIZE[brushSize] }
          : null,
    };
    e.currentTarget.setPointerCapture(e.pointerId);
    redraw(drawingRef.current.preview);
  };

  const handlePointerMove = (e: React.PointerEvent<HTMLCanvasElement>) => {
    if (!drawingRef.current.active) return;
    const pt = toNormalized(e);
    if (tool === 'rect') {
      const [sx, sy] = drawingRef.current.start;
      const preview: Omit<DraftItem, 'id' | 'note'> = {
        kind: 'rect',
        rect: {
          x: Math.min(sx, pt[0]),
          y: Math.min(sy, pt[1]),
          w: Math.abs(pt[0] - sx),
          h: Math.abs(pt[1] - sy),
        },
      };
      drawingRef.current.preview = preview;
      redraw(preview);
    } else if (tool === 'brush') {
      drawingRef.current.brushPts.push(pt);
      const preview: Omit<DraftItem, 'id' | 'note'> = {
        kind: 'brush',
        brushPath: drawingRef.current.brushPts,
        brushRadius: BRUSH_RATIO_BY_SIZE[brushSize],
      };
      drawingRef.current.preview = preview;
      redraw(preview);
    }
  };

  const handlePointerUp = (e: React.PointerEvent<HTMLCanvasElement>) => {
    if (!drawingRef.current.active) return;
    drawingRef.current.active = false;
    const pt = toNormalized(e);
    const id = `ann_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 6)}`;

    if (tool === 'rect') {
      const [sx, sy] = drawingRef.current.start;
      const x = clamp01(Math.min(sx, pt[0]));
      const y = clamp01(Math.min(sy, pt[1]));
      const w = clamp01(Math.min(1 - x, Math.abs(pt[0] - sx)));
      const h = clamp01(Math.min(1 - y, Math.abs(pt[1] - sy)));
      if (w >= 0.015 && h >= 0.015) {
        setItems((prev) => [
          ...prev,
          {
            id,
            kind: 'rect',
            rect: { x: round6(x), y: round6(y), w: round6(w), h: round6(h) },
            note: '',
          },
        ]);
      }
    } else if (tool === 'brush') {
      const pts = drawingRef.current.brushPts.map(
        ([px, py]) => [round6(clamp01(px)), round6(clamp01(py))] as [number, number],
      );
      if (pts.length > 0) {
        setItems((prev) => [
          ...prev,
          {
            id,
            kind: 'brush',
            brushPath: pts,
            brushRadius: BRUSH_RATIO_BY_SIZE[brushSize],
            note: '',
          },
        ]);
      }
    }

    drawingRef.current.preview = null;
    redraw(null);
  };

  const handleUndo = () => {
    setItems((prev) => prev.slice(0, -1));
  };

  const handleClear = () => {
    setItems([]);
  };

  const handleNoteChange = (id: string, note: string) => {
    setItems((prev) => prev.map((it) => (it.id === id ? { ...it, note } : it)));
  };

  const handleRemoveItem = (id: string) => {
    setItems((prev) => prev.filter((it) => it.id !== id));
  };

  const handleSend = () => {
    if (items.length === 0) return;

    const imgEl = imgRef.current;
    const natW = imgEl?.naturalWidth || canvasDims.w || 1024;
    const natH = imgEl?.naturalHeight || canvasDims.h || 640;
    const maxEdge = 1536;
    const ratio = Math.min(1, maxEdge / Math.max(natW, natH));
    const outW = Math.max(64, Math.round(natW * ratio));
    const outH = Math.max(64, Math.round(natH * ratio));

    const normalized: NormalizedAnnotation[] = items.map((item, idx) => {
      const defaultNote =
        item.kind === 'brush'
          ? '涂抹区域局部重绘'
          : item.kind === 'pin'
            ? '调整标记点局部细节'
            : '框选区域局部精修';
      const base: NormalizedAnnotation = {
        index: idx + 1,
        kind: item.kind,
        note: item.note.trim() || defaultNote,
      };
      if (item.kind === 'rect' && item.rect) {
        base.rect = {
          x: round6(clamp01(item.rect.x)),
          y: round6(clamp01(item.rect.y)),
          w: round6(Math.max(0.001, Math.min(1 - item.rect.x, item.rect.w))),
          h: round6(Math.max(0.001, Math.min(1 - item.rect.y, item.rect.h))),
        };
      } else if (item.kind === 'brush' && item.brushPath) {
        base.brushPath = item.brushPath;
        base.brushRadius = item.brushRadius ?? BRUSH_RATIO_BY_SIZE.M;
      } else if (item.kind === 'pin' && item.point) {
        base.point = item.point;
      }
      return base;
    });

    // 1. Offscreen binary mask PNG (#FFFFFF on annotated regions over #000000)
    const maskCanvas = document.createElement('canvas');
    maskCanvas.width = outW;
    maskCanvas.height = outH;
    const maskCtx = maskCanvas.getContext('2d');
    if (maskCtx) {
      maskCtx.fillStyle = '#000000';
      maskCtx.fillRect(0, 0, outW, outH);
      maskCtx.fillStyle = '#ffffff';
      maskCtx.strokeStyle = '#ffffff';
      maskCtx.lineCap = 'round';
      maskCtx.lineJoin = 'round';
      for (const ann of normalized) {
        if (ann.kind === 'rect' && ann.rect) {
          maskCtx.fillRect(
            ann.rect.x * outW,
            ann.rect.y * outH,
            ann.rect.w * outW,
            ann.rect.h * outH,
          );
        } else if (ann.kind === 'brush' && ann.brushPath && ann.brushPath.length > 0) {
          maskCtx.lineWidth = Math.max(8, (ann.brushRadius ?? BRUSH_RATIO_BY_SIZE.M) * outW * 2);
          maskCtx.beginPath();
          maskCtx.moveTo(ann.brushPath[0][0] * outW, ann.brushPath[0][1] * outH);
          for (let i = 1; i < ann.brushPath.length; i += 1) {
            maskCtx.lineTo(ann.brushPath[i][0] * outW, ann.brushPath[i][1] * outH);
          }
          if (ann.brushPath.length === 1) {
            maskCtx.lineTo(ann.brushPath[0][0] * outW + 0.5, ann.brushPath[0][1] * outH + 0.5);
          }
          maskCtx.stroke();
        } else if (ann.kind === 'pin' && ann.point) {
          const pinMaskRadius = Math.max(20, Math.round(outW * 0.04));
          maskCtx.beginPath();
          maskCtx.arc(ann.point.x * outW, ann.point.y * outH, pinMaskRadius, 0, Math.PI * 2);
          maskCtx.fill();
        }
      }
    }
    const maskDataUrl = maskCanvas.toDataURL('image/png');

    // 2. Offscreen composited preview PNG (original image + crisp numbered annotations)
    const previewCanvas = document.createElement('canvas');
    previewCanvas.width = outW;
    previewCanvas.height = outH;
    const previewCtx = previewCanvas.getContext('2d');
    if (previewCtx) {
      previewCtx.fillStyle = '#111111';
      previewCtx.fillRect(0, 0, outW, outH);
      if (imgEl && imgEl.complete && imgEl.naturalWidth > 0) {
        try {
          previewCtx.drawImage(imgEl, 0, 0, outW, outH);
        } catch {
          // Cross-origin fallback handled cleanly without crashing export
        }
      }
      const pinScale = Math.max(1, outW / 560);
      normalized.forEach((ann) => {
        renderAnnotationGraphic(previewCtx, ann, outW, outH, ann.index, pinScale);
      });
    }
    let annotatedPreviewDataUrl = '';
    try {
      annotatedPreviewDataUrl = previewCanvas.toDataURL('image/png');
    } catch {
      annotatedPreviewDataUrl = imageUrl;
    }

    onSendAnnotations({
      sourceImageId: image.id,
      sourceTitle: image.title,
      maskDataUrl,
      annotatedPreviewDataUrl,
      annotations: normalized,
    });
  };

  return (
    <div
      className="dimo-draw-anno-overlay"
      role="dialog"
      aria-label={`标注修改 ${image.title}`}
      onPointerDown={(e) => e.stopPropagation()}
      onWheel={(e) => e.stopPropagation()}
    >
      <div className="dimo-draw-anno-topbar">
        <div className="dimo-draw-toolbar-group" style={{ minWidth: 0 }}>
          <button
            type="button"
            className="dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-sm"
            onClick={onClose}
          >
            ← 返回画布
          </button>
          <span
            style={{
              fontSize: 12,
              fontWeight: 600,
              whiteSpace: 'nowrap',
              overflow: 'hidden',
              textOverflow: 'ellipsis',
            }}
          >
            标注修改 · {image.title}
          </span>
        </div>

        <div className="dimo-draw-toolbar-group">
          <div className="dimo-draw-seg-control" role="tablist" aria-label="标注工具">
            <button
              type="button"
              className={`dimo-draw-seg-item ${tool === 'rect' ? 'active' : ''}`}
              onClick={() => setTool('rect')}
            >
              画框
            </button>
            <button
              type="button"
              className={`dimo-draw-seg-item ${tool === 'brush' ? 'active' : ''}`}
              onClick={() => setTool('brush')}
            >
              涂抹蒙版
            </button>
            <button
              type="button"
              className={`dimo-draw-seg-item ${tool === 'pin' ? 'active' : ''}`}
              onClick={() => setTool('pin')}
            >
              点选标记
            </button>
          </div>

          {tool === 'brush' ? (
            <div className="dimo-draw-seg-control" aria-label="笔刷粗细">
              {(['S', 'M', 'L'] as const).map((sz) => (
                <button
                  key={sz}
                  type="button"
                  className={`dimo-draw-seg-item ${brushSize === sz ? 'active' : ''}`}
                  onClick={() => setBrushSize(sz)}
                >
                  {sz}
                </button>
              ))}
            </div>
          ) : null}
        </div>

        <div className="dimo-draw-toolbar-group">
          <button
            type="button"
            className="dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-sm"
            disabled={items.length === 0}
            onClick={handleUndo}
          >
            撤销
          </button>
          <button
            type="button"
            className="dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-sm"
            disabled={items.length === 0}
            onClick={handleClear}
          >
            清空
          </button>
          <button
            type="button"
            className="dimo-draw-btn dimo-draw-btn-primary dimo-draw-btn-sm"
            disabled={items.length === 0}
            onClick={handleSend}
          >
            一键发送到会话
            <SendIcon size={12} />
          </button>
        </div>
      </div>

      <div className="dimo-draw-anno-workspace">
        <div className="dimo-draw-anno-stage-wrap">
          <div className="dimo-draw-anno-stage">
            <img
              ref={imgRef}
              src={imageUrl}
              alt={image.title}
              crossOrigin="anonymous"
              onLoad={(e) => {
                const el = e.currentTarget;
                if (el.naturalWidth > 0 && el.naturalHeight > 0) {
                  setCanvasDims({ w: el.naturalWidth, h: el.naturalHeight });
                }
              }}
            />
            <canvas
              ref={canvasRef}
              className="dimo-draw-anno-canvas"
              width={canvasDims.w}
              height={canvasDims.h}
              onPointerDown={handlePointerDown}
              onPointerMove={handlePointerMove}
              onPointerUp={handlePointerUp}
              onPointerCancel={handlePointerUp}
            />
          </div>
        </div>

        <aside className="dimo-draw-anno-side">
          <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
            <span style={{ fontSize: 12, fontWeight: 600 }}>文字批注列表</span>
            <span className="dimo-draw-badge dimo-draw-tnum">{items.length} 处</span>
          </div>
          <div style={{ fontSize: 11, color: 'var(--draw-text-muted)' }}>
            在左侧画面拖拽画框、涂抹或点选，每处自动编号并填写修改意见。
          </div>

          <div className="dimo-draw-anno-list">
            {items.length > 0 ? (
              items.map((item, idx) => (
                <div key={item.id} className="dimo-draw-anno-card">
                  <div className="dimo-draw-anno-card-head">
                    <span style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}>
                      <span className="dimo-draw-anno-num">{idx + 1}</span>
                      <span>
                        {item.kind === 'rect'
                          ? '画框区域'
                          : item.kind === 'brush'
                            ? '涂抹蒙版'
                            : '点选位置'}
                      </span>
                    </span>
                    <button
                      type="button"
                      className="dimo-draw-btn dimo-draw-btn-ghost dimo-draw-btn-xs"
                      aria-label={`删除标注 #${idx + 1}`}
                      onClick={() => handleRemoveItem(item.id)}
                    >
                      <TrashIcon size={12} />
                    </button>
                  </div>
                  <input
                    type="text"
                    className="dimo-draw-anno-input"
                    value={item.note}
                    placeholder="输入此区域的修改批注…"
                    onChange={(e) => handleNoteChange(item.id, e.target.value)}
                  />
                </div>
              ))
            ) : (
              <div
                style={{
                  fontSize: 12,
                  color: 'var(--draw-text-subtle)',
                  textAlign: 'center',
                  padding: '24px 8px',
                }}
              >
                在左侧画面拖拽画框、涂抹蒙版或点选标记添加批注
              </div>
            )}
          </div>

          <button
            type="button"
            className="dimo-draw-btn dimo-draw-btn-primary"
            style={{ width: '100%' }}
            disabled={items.length === 0}
            onClick={handleSend}
          >
            一键发送到会话修改
          </button>
        </aside>
      </div>
    </div>
  );
}
