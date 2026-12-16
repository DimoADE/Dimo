import {
  forwardRef,
  memo,
  useCallback,
  useEffect,
  useId,
  useImperativeHandle,
  useLayoutEffect,
  useRef,
} from 'react';
import { useStoreApi } from '@xyflow/react';
import { cn } from '@/lib/utils';

const useIsomorphicLayoutEffect =
  typeof window !== 'undefined' ? useLayoutEffect : useEffect;

export interface CanvasDotBackgroundProps {
  gap: number;
  size?: number;
  className?: string;
}

export interface CanvasDotBackgroundHandle {
  applyTransform: (
    x: number,
    y: number,
    zoom: number,
    isInteractive?: boolean
  ) => void;
}

function wrapTileOffset(offset: number, period: number): number {
  const mod = ((offset % period) + period) % period;
  return mod - period;
}

function quantizeOctaveZoom(zoom: number): number {
  return 2 ** Math.floor(Math.log2(zoom));
}

function sanitizeZoom(rawZoom: number): number {
  return Number.isFinite(rawZoom) && rawZoom > 0 ? rawZoom : 1;
}

/**
 * GPU-composited dot grid for React Flow canvases.
 *
 * Unlike `@xyflow/react`'s `<Background>`, this subscribes imperatively to the
 * flow store (zero React re-renders during pan/zoom). Panning translates an
 * oversized SVG layer with `translate3d`, and fractional zoom ticks scale the
 * same SVG layer on the GPU relative to a power-of-2 octave base zoom so
 * `<pattern>` / `svg.style.width` / `svg.style.height` never thrash layout at
 * 60fps. Crossing an octave boundary or passing `isInteractive === false` on
 * zoom settle re-snaps the pattern cleanly.
 */
export const CanvasDotBackground = memo(
  forwardRef<CanvasDotBackgroundHandle, CanvasDotBackgroundProps>(
    function CanvasDotBackground({ gap, size = 1.5, className }, ref) {
      const store = useStoreApi();
      const rawId = useId();
      const patternId = `canvas-dot-pattern-${rawId.replace(/[^a-zA-Z0-9_-]/g, '')}`;
      const svgRef = useRef<SVGSVGElement>(null);
      const patternRef = useRef<SVGPatternElement>(null);
      const circleRef = useRef<SVGCircleElement>(null);
      const prevTransformRef = useRef<{
        x: number;
        y: number;
        zoom: number;
      }>({ x: Number.NaN, y: Number.NaN, zoom: Number.NaN });
      const patternZoomRef = useRef<number>(Number.NaN);

      const initialTransform = store?.getState?.()?.transform ?? [0, 0, 1];
      const initialZoom = sanitizeZoom(initialTransform[2] ?? 1);
      const initialPatternZoom = quantizeOctaveZoom(initialZoom);
      const initialPatternGap = gap * initialPatternZoom || 1;
      const initialScaledGap = gap * initialZoom || 1;
      const initialPad = Math.ceil(initialPatternGap);
      const initialRadius = (size * initialPatternZoom) / 2;
      const initialModX = wrapTileOffset(
        initialTransform[0] ?? 0,
        initialScaledGap
      );
      const initialModY = wrapTileOffset(
        initialTransform[1] ?? 0,
        initialScaledGap
      );
      const initialScale = initialZoom / initialPatternZoom;
      const initialSvgTransform =
        Math.abs(initialScale - 1) < 1e-6
          ? `translate3d(${initialModX}px, ${initialModY}px, 0)`
          : `translate3d(${initialModX}px, ${initialModY}px, 0) scale(${initialScale})`;

      const applyTransformValues = useCallback(
        (tx: number, ty: number, rawZoom: number, isInteractive?: boolean) => {
          const zoom = sanitizeZoom(rawZoom);
          const prev = prevTransformRef.current;
          const currentPatternZoom = patternZoomRef.current;
          const needsSettle =
            isInteractive === false &&
            (!Number.isFinite(currentPatternZoom) ||
              Math.abs(currentPatternZoom - zoom) > 1e-6);

          if (
            !needsSettle &&
            tx === prev.x &&
            ty === prev.y &&
            zoom === prev.zoom
          ) {
            return;
          }

          prev.x = tx;
          prev.y = ty;
          prev.zoom = zoom;

          const svg = svgRef.current;
          if (!svg) return;

          let targetPatternZoom = currentPatternZoom;
          if (needsSettle) {
            targetPatternZoom = zoom;
          } else if (
            !Number.isFinite(currentPatternZoom) ||
            zoom < currentPatternZoom - 1e-9 ||
            zoom >= currentPatternZoom * 2 - 1e-9
          ) {
            targetPatternZoom = quantizeOctaveZoom(zoom);
          }

          if (targetPatternZoom !== currentPatternZoom) {
            patternZoomRef.current = targetPatternZoom;
            const patternGap = gap * targetPatternZoom || 1;
            const pad = Math.ceil(patternGap);
            const radius = (size * targetPatternZoom) / 2;
            const halfGap = patternGap / 2;
            const pattern = patternRef.current;
            if (pattern) {
              pattern.setAttribute('width', String(patternGap));
              pattern.setAttribute('height', String(patternGap));
              pattern.setAttribute(
                'patternTransform',
                `translate(-${halfGap},-${halfGap})`
              );
            }
            const circle = circleRef.current;
            if (circle) {
              const rStr = String(radius);
              circle.setAttribute('cx', rStr);
              circle.setAttribute('cy', rStr);
              circle.setAttribute('r', rStr);
            }
            svg.style.width = `calc(100% + ${pad}px)`;
            svg.style.height = `calc(100% + ${pad}px)`;
          }

          const scaledGap = gap * zoom || 1;
          const modX = wrapTileOffset(tx, scaledGap);
          const modY = wrapTileOffset(ty, scaledGap);
          const scale = zoom / patternZoomRef.current;
          svg.style.transform =
            Math.abs(scale - 1) < 1e-6
              ? `translate3d(${modX}px, ${modY}px, 0)`
              : `translate3d(${modX}px, ${modY}px, 0) scale(${scale})`;
        },
        [gap, size]
      );

      useImperativeHandle(
        ref,
        () => ({
          applyTransform: applyTransformValues,
        }),
        [applyTransformValues]
      );

      useIsomorphicLayoutEffect(() => {
        prevTransformRef.current = {
          x: Number.NaN,
          y: Number.NaN,
          zoom: Number.NaN,
        };
        patternZoomRef.current = Number.NaN;

        const applyFromStore = () => {
          const transform = store?.getState?.()?.transform;
          if (!transform) return;
          applyTransformValues(
            transform[0] ?? 0,
            transform[1] ?? 0,
            transform[2] || 1
          );
        };

        applyFromStore();
        if (typeof store?.subscribe !== 'function') return undefined;
        return store.subscribe(applyFromStore);
      }, [applyTransformValues, store]);

      return (
        <div
          data-testid="canvas-background"
          className="pointer-events-none absolute inset-0 overflow-hidden"
          style={{ zIndex: -1, contain: 'strict' }}
        >
          <svg
            ref={svgRef}
            data-testid="rf__background"
            className={cn('react-flow__background', className)}
            style={{
              position: 'absolute',
              top: 0,
              left: 0,
              width: `calc(100% + ${initialPad}px)`,
              height: `calc(100% + ${initialPad}px)`,
              transformOrigin: '0 0',
              willChange: 'transform',
              transform: initialSvgTransform,
            }}
          >
            <pattern
              ref={patternRef}
              id={patternId}
              x="0"
              y="0"
              width={initialPatternGap}
              height={initialPatternGap}
              patternUnits="userSpaceOnUse"
              patternTransform={`translate(-${initialPatternGap / 2},-${initialPatternGap / 2})`}
            >
              <circle
                ref={circleRef}
                cx={initialRadius}
                cy={initialRadius}
                r={initialRadius}
                className="react-flow__background-pattern dots"
              />
            </pattern>
            <rect
              x="0"
              y="0"
              width="100%"
              height="100%"
              fill={`url(#${patternId})`}
            />
          </svg>
        </div>
      );
    }
  )
);
