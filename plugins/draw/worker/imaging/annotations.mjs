const VALID_KINDS = new Set(['rect', 'brush', 'pin']);
const DEFAULT_BRUSH_RADIUS = 0.03;
const EPSILON = 1e-6;

function roundCoord(value) {
  return Math.round(value * 1_000_000) / 1_000_000;
}

function isFiniteNumber(value) {
  return typeof value === 'number' && Number.isFinite(value);
}

function pct(value) {
  return `${Math.round(value * 100)}%`;
}

/**
 * Compute a normalized bounding box `{ x, y, w, h }` in `[0, 1]` for any annotation kind.
 *
 * @param {{
 *   kind: 'rect' | 'brush' | 'pin',
 *   rect?: { x: number, y: number, w: number, h: number },
 *   brushPath?: readonly [number, number][],
 *   brushRadius?: number,
 *   point?: { x: number, y: number },
 * }} annotation
 * @returns {{ x: number, y: number, w: number, h: number } | null}
 */
export function annotationBoundingBox(annotation) {
  if (!annotation || typeof annotation !== 'object') return null;

  if (annotation.kind === 'rect' && annotation.rect) {
    return {
      x: annotation.rect.x,
      y: annotation.rect.y,
      w: annotation.rect.w,
      h: annotation.rect.h,
    };
  }

  if (annotation.kind === 'brush' && Array.isArray(annotation.brushPath) && annotation.brushPath.length > 0) {
    const r = isFiniteNumber(annotation.brushRadius) ? annotation.brushRadius : DEFAULT_BRUSH_RADIUS;
    let minX = 1;
    let minY = 1;
    let maxX = 0;
    let maxY = 0;
    for (const pt of annotation.brushPath) {
      if (!Array.isArray(pt) || pt.length < 2) continue;
      if (pt[0] < minX) minX = pt[0];
      if (pt[1] < minY) minY = pt[1];
      if (pt[0] > maxX) maxX = pt[0];
      if (pt[1] > maxY) maxY = pt[1];
    }
    const x0 = Math.max(0, minX - r);
    const y0 = Math.max(0, minY - r);
    const x1 = Math.min(1, maxX + r);
    const y1 = Math.min(1, maxY + r);
    return {
      x: roundCoord(x0),
      y: roundCoord(y0),
      w: roundCoord(Math.max(0, x1 - x0)),
      h: roundCoord(Math.max(0, y1 - y0)),
    };
  }

  if (annotation.kind === 'pin' && annotation.point) {
    return {
      x: annotation.point.x,
      y: annotation.point.y,
      w: 0,
      h: 0,
    };
  }

  return null;
}

/**
 * Validate and normalize `NormalizedAnnotation[]` (`rect`, `brush`, `pin`) with exhaustive
 * non-fail-fast error reporting across all items and fields.
 *
 * @param {unknown} items
 * @param {{ allowEmptyNote?: boolean }} [options]
 * @returns {{
 *   valid: boolean,
 *   annotations: Array<{
 *     index: number,
 *     kind: 'rect' | 'brush' | 'pin',
 *     rect?: { x: number, y: number, w: number, h: number },
 *     brushPath?: [number, number][],
 *     brushRadius?: number,
 *     point?: { x: number, y: number },
 *     note: string,
 *   }>,
 *   errors: Array<{ index: number, field: string, code: string, message: string }>,
 * }}
 */
export function validateAnnotations(items, options = {}) {
  const allowEmptyNote = Boolean(options.allowEmptyNote);
  const errors = [];
  const normalized = [];

  if (!Array.isArray(items)) {
    errors.push({
      index: -1,
      field: 'annotations',
      code: 'NOT_ARRAY',
      message: 'Annotations payload must be an array',
    });
    return { valid: false, annotations: [], errors };
  }

  const seenIndices = new Set();

  for (let i = 0; i < items.length; i += 1) {
    const raw = items[i];
    const itemErrorsStart = errors.length;

    if (!raw || typeof raw !== 'object' || Array.isArray(raw)) {
      errors.push({
        index: i,
        field: 'item',
        code: 'INVALID_ITEM',
        message: `Annotation at position ${i} must be an object`,
      });
      continue;
    }

    // 1. Validate 1-based index
    let resolvedIndex = i + 1;
    if (raw.index !== undefined) {
      if (!Number.isInteger(raw.index) || raw.index < 1) {
        errors.push({
          index: i,
          field: 'index',
          code: 'INVALID_INDEX',
          message: `Annotation index must be an integer >= 1 (got ${String(raw.index)})`,
        });
      } else {
        resolvedIndex = raw.index;
      }
    }

    if (seenIndices.has(resolvedIndex)) {
      errors.push({
        index: i,
        field: 'index',
        code: 'DUPLICATE_INDEX',
        message: `Duplicate annotation index #${resolvedIndex}`,
      });
    } else {
      seenIndices.add(resolvedIndex);
    }

    // 2. Validate kind
    const kind = raw.kind;
    if (typeof kind !== 'string' || !VALID_KINDS.has(kind)) {
      errors.push({
        index: i,
        field: 'kind',
        code: 'INVALID_KIND',
        message: `Annotation kind must be one of "rect", "brush", or "pin" (got ${String(kind)})`,
      });
    }

    // 3. Validate note
    let note = '';
    if (typeof raw.note !== 'string') {
      if (!allowEmptyNote) {
        errors.push({
          index: i,
          field: 'note',
          code: 'INVALID_NOTE',
          message: 'Annotation note must be a string',
        });
      }
    } else {
      note = raw.note.trim();
      if (!allowEmptyNote && note.length === 0) {
        errors.push({
          index: i,
          field: 'note',
          code: 'EMPTY_NOTE',
          message: `Annotation #${resolvedIndex} note must be non-empty`,
        });
      }
    }

    // 4. Validate geometry per kind (exhaustively check all sub-fields)
    let normalizedGeometry = null;

    if (kind === 'rect') {
      const rect = raw.rect;
      if (!rect || typeof rect !== 'object') {
        errors.push({
          index: i,
          field: 'rect',
          code: 'MISSING_RECT',
          message: `Annotation #${resolvedIndex} (rect) requires a rect object { x, y, w, h }`,
        });
      } else {
        const { x, y, w, h } = rect;
        if (!isFiniteNumber(x) || x < 0 || x > 1) {
          errors.push({
            index: i,
            field: 'rect.x',
            code: 'OUT_OF_RANGE',
            message: `rect.x must be a finite number in [0, 1] (got ${String(x)})`,
          });
        }
        if (!isFiniteNumber(y) || y < 0 || y > 1) {
          errors.push({
            index: i,
            field: 'rect.y',
            code: 'OUT_OF_RANGE',
            message: `rect.y must be a finite number in [0, 1] (got ${String(y)})`,
          });
        }
        if (!isFiniteNumber(w) || w <= 0 || w > 1) {
          errors.push({
            index: i,
            field: 'rect.w',
            code: 'OUT_OF_RANGE',
            message: `rect.w must be a finite number in (0, 1] (got ${String(w)})`,
          });
        }
        if (!isFiniteNumber(h) || h <= 0 || h > 1) {
          errors.push({
            index: i,
            field: 'rect.h',
            code: 'OUT_OF_RANGE',
            message: `rect.h must be a finite number in (0, 1] (got ${String(h)})`,
          });
        }
        if (isFiniteNumber(x) && isFiniteNumber(w) && x + w > 1 + EPSILON) {
          errors.push({
            index: i,
            field: 'rect.w',
            code: 'EXCEEDS_BOUNDS',
            message: `rect.x + rect.w must not exceed 1 (got ${x + w})`,
          });
        }
        if (isFiniteNumber(y) && isFiniteNumber(h) && y + h > 1 + EPSILON) {
          errors.push({
            index: i,
            field: 'rect.h',
            code: 'EXCEEDS_BOUNDS',
            message: `rect.y + rect.h must not exceed 1 (got ${y + h})`,
          });
        }
        if (errors.length === itemErrorsStart) {
          normalizedGeometry = {
            rect: {
              x: roundCoord(Math.min(1, Math.max(0, x))),
              y: roundCoord(Math.min(1, Math.max(0, y))),
              w: roundCoord(Math.min(1 - x, w)),
              h: roundCoord(Math.min(1 - y, h)),
            },
          };
        }
      }
    } else if (kind === 'brush') {
      const pathPts = raw.brushPath;
      const radius = raw.brushRadius === undefined ? DEFAULT_BRUSH_RADIUS : raw.brushRadius;
      const normalizedPath = [];

      if (!Array.isArray(pathPts) || pathPts.length === 0) {
        errors.push({
          index: i,
          field: 'brushPath',
          code: 'MISSING_BRUSH_PATH',
          message: `Annotation #${resolvedIndex} (brush) requires a non-empty brushPath array`,
        });
      } else {
        for (let p = 0; p < pathPts.length; p += 1) {
          const pt = pathPts[p];
          let px;
          let py;
          if (Array.isArray(pt) && pt.length >= 2) {
            px = pt[0];
            py = pt[1];
          } else if (pt && typeof pt === 'object') {
            px = pt.x;
            py = pt.y;
          }
          if (!isFiniteNumber(px) || px < 0 || px > 1 || !isFiniteNumber(py) || py < 0 || py > 1) {
            errors.push({
              index: i,
              field: `brushPath[${p}]`,
              code: 'INVALID_POINT',
              message: `brushPath[${p}] coordinates must be finite numbers in [0, 1]`,
            });
          } else {
            normalizedPath.push([roundCoord(px), roundCoord(py)]);
          }
        }
      }

      if (!isFiniteNumber(radius) || radius <= 0 || radius > 0.5) {
        errors.push({
          index: i,
          field: 'brushRadius',
          code: 'OUT_OF_RANGE',
          message: `brushRadius must be a finite number in (0, 0.5] (got ${String(radius)})`,
        });
      }

      if (errors.length === itemErrorsStart) {
        normalizedGeometry = {
          brushPath: normalizedPath,
          brushRadius: roundCoord(radius),
        };
      }
    } else if (kind === 'pin') {
      const pt = raw.point;
      if (!pt || typeof pt !== 'object') {
        errors.push({
          index: i,
          field: 'point',
          code: 'MISSING_POINT',
          message: `Annotation #${resolvedIndex} (pin) requires a point object { x, y }`,
        });
      } else {
        const { x, y } = pt;
        if (!isFiniteNumber(x) || x < 0 || x > 1) {
          errors.push({
            index: i,
            field: 'point.x',
            code: 'OUT_OF_RANGE',
            message: `point.x must be a finite number in [0, 1] (got ${String(x)})`,
          });
        }
        if (!isFiniteNumber(y) || y < 0 || y > 1) {
          errors.push({
            index: i,
            field: 'point.y',
            code: 'OUT_OF_RANGE',
            message: `point.y must be a finite number in [0, 1] (got ${String(y)})`,
          });
        }
        if (errors.length === itemErrorsStart) {
          normalizedGeometry = {
            point: {
              x: roundCoord(x),
              y: roundCoord(y),
            },
          };
        }
      }
    }

    if (errors.length === itemErrorsStart && normalizedGeometry) {
      normalized.push({
        index: resolvedIndex,
        kind,
        ...normalizedGeometry,
        note,
      });
    }
  }

  normalized.sort((a, b) => a.index - b.index);

  return {
    valid: errors.length === 0,
    annotations: normalized,
    errors,
  };
}

/**
 * Format a single normalized annotation's spatial description.
 *
 * @param {ReturnType<typeof validateAnnotations>['annotations'][number]} ann
 * @returns {string}
 */
function describeRegion(ann) {
  if (ann.kind === 'rect' && ann.rect) {
    return `框选区域 (${pct(ann.rect.x)}, ${pct(ann.rect.y)} · ${pct(ann.rect.w)}×${pct(ann.rect.h)})`;
  }
  if (ann.kind === 'brush') {
    const box = annotationBoundingBox(ann);
    if (box) {
      return `涂抹蒙版 (${pct(box.x)}, ${pct(box.y)} · ${pct(box.w)}×${pct(box.h)})`;
    }
    return '涂抹蒙版区域';
  }
  if (ann.kind === 'pin' && ann.point) {
    return `标记点 (${pct(ann.point.x)}, ${pct(ann.point.y)})`;
  }
  return '指定区域';
}

/**
 * Generate a numbered human-readable list and a structured prompt fragment
 * for multimodal and mask-based local image editing models.
 *
 * @param {readonly unknown[]} items
 * @returns {{
 *   count: number,
 *   lines: string[],
 *   summaryText: string,
 *   promptFragment: string,
 *   annotations: ReturnType<typeof validateAnnotations>['annotations'],
 *   errors: ReturnType<typeof validateAnnotations>['errors'],
 * }}
 */
export function summarizeAnnotations(items) {
  const { annotations, errors } = validateAnnotations(items, { allowEmptyNote: true });
  const lines = annotations.map((ann) => {
    const region = describeRegion(ann);
    const instruction = ann.note || '按上下文指令局部修改此区域';
    return `#${ann.index} [${region}] ${instruction}`;
  });

  const summaryText = lines.join('\n');

  const promptFragment =
    annotations.length === 0
      ? ''
      : [
          '【局部标注修改指令】',
          ...lines,
          '【严格一致性约束】仅针对上述编号标注区域执行精确修改；输出成图不得保留任何红框、涂抹高亮或数字编号，未标注区域保持像素级一致。',
        ].join('\n');

  return {
    count: annotations.length,
    lines,
    summaryText,
    promptFragment,
    annotations,
    errors,
  };
}
