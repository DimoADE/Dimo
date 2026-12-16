import { createRef } from 'react';
import { render } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

type Transform = [number, number, number];

let mockTransform: Transform = [0, 0, 1];
const listeners = new Set<() => void>();

vi.mock('@xyflow/react', () => ({
  useStoreApi: () => ({
    getState: () => ({ transform: mockTransform }),
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  }),
}));

import {
  CanvasDotBackground,
  type CanvasDotBackgroundHandle,
} from './CanvasDotBackground';

function setMockTransform(next: Transform) {
  mockTransform = next;
  for (const listener of listeners) {
    listener();
  }
}

describe('CanvasDotBackground', () => {
  it('pans via translate3d without React re-renders or SVG pattern mutations', () => {
    mockTransform = [0, 0, 1];
    const renderCount = vi.fn();

    function TrackedBackground() {
      renderCount();
      return (
        <CanvasDotBackground gap={24} size={1.5} className="canvas-dots" />
      );
    }

    const { container } = render(<TrackedBackground />);
    expect(renderCount).toHaveBeenCalledTimes(1);

    const svg = container.querySelector('svg.canvas-dots') as SVGSVGElement;
    const pattern = svg.querySelector('pattern') as SVGPatternElement;
    expect(svg).toBeTruthy();
    expect(pattern).toBeTruthy();
    expect(pattern.getAttribute('width')).toBe('24');
    expect(pattern.getAttribute('height')).toBe('24');

    const patternSetAttrSpy = vi.spyOn(pattern, 'setAttribute');

    setMockTransform([10, 15, 1]);
    setMockTransform([30, -5, 1]);
    setMockTransform([100, 200, 1]);

    // Zero React re-renders and zero pattern mutations on pure panning.
    expect(renderCount).toHaveBeenCalledTimes(1);
    expect(patternSetAttrSpy).not.toHaveBeenCalled();
    // 100 % 24 = 4 => 4 - 24 = -20; 200 % 24 = 8 => 8 - 24 = -16
    expect(svg.style.transform).toBe('translate3d(-20px, -16px, 0)');

    // Zooming updates the pattern imperatively, still with zero React re-renders.
    setMockTransform([100, 200, 2]);
    expect(renderCount).toHaveBeenCalledTimes(1);
    expect(pattern.getAttribute('width')).toBe('48');
    expect(pattern.getAttribute('height')).toBe('48');
    expect(svg.style.width).toBe('calc(100% + 48px)');
  });

  it('supports imperative applyTransform for zero-store-churn drag panning', () => {
    mockTransform = [0, 0, 1];
    const ref = createRef<CanvasDotBackgroundHandle>();
    const { container } = render(
      <CanvasDotBackground
        ref={ref}
        gap={24}
        size={1.5}
        className="canvas-dots"
      />
    );
    const svg = container.querySelector('svg.canvas-dots') as SVGSVGElement;
    expect(svg).toBeTruthy();

    ref.current?.applyTransform(50, -10, 1);
    // 50 % 24 = 2 => -22; (-10 % 24 + 24) % 24 = 14 => -10
    expect(svg.style.transform).toBe('translate3d(-22px, -10px, 0)');

    // Committing the exact same transform to the store on pan-end is a no-op
    // and preserves the identical translate3d offset.
    setMockTransform([50, -10, 1]);
    expect(svg.style.transform).toBe('translate3d(-22px, -10px, 0)');
  });

  it('scales fractional zoom ticks via GPU transform without thrashing SVG width/height or pattern attributes, and snaps on octave cross or settle', () => {
    mockTransform = [0, 0, 1];
    const ref = createRef<CanvasDotBackgroundHandle>();
    const { container } = render(
      <CanvasDotBackground
        ref={ref}
        gap={24}
        size={1.5}
        className="canvas-dots"
      />
    );
    const svg = container.querySelector('svg.canvas-dots') as SVGSVGElement;
    const pattern = svg.querySelector('pattern') as SVGPatternElement;
    const circle = svg.querySelector('circle') as SVGCircleElement;

    expect(svg.style.width).toBe('calc(100% + 24px)');
    expect(svg.style.height).toBe('calc(100% + 24px)');
    expect(svg.style.transformOrigin).toBe('0 0');

    const patternSetAttrSpy = vi.spyOn(pattern, 'setAttribute');
    const circleSetAttrSpy = vi.spyOn(circle, 'setAttribute');

    // Fractional zoom ticks within the [1, 2) octave use GPU scale() only.
    setMockTransform([10, 20, 1.05]);
    setMockTransform([15, 25, 1.25]);
    setMockTransform([30, -12, 1.6]);
    ref.current?.applyTransform(40, -20, 1.85, true);

    expect(patternSetAttrSpy).not.toHaveBeenCalled();
    expect(circleSetAttrSpy).not.toHaveBeenCalled();
    expect(svg.style.width).toBe('calc(100% + 24px)');
    expect(svg.style.height).toBe('calc(100% + 24px)');
    expect(svg.style.transform).toContain('translate3d(');
    expect(svg.style.transform).toContain('scale(1.85)');

    // Settling at the same zoom re-snaps the pattern cleanly to 1:1 scale.
    ref.current?.applyTransform(40, -20, 1.85, false);
    expect(pattern.getAttribute('width')).toBe(String(24 * 1.85));
    expect(svg.style.width).toBe(`calc(100% + ${Math.ceil(24 * 1.85)}px)`);
    expect(svg.style.transform).not.toContain('scale(');

    // Zooming down below the settled patternZoom re-quantizes to the floor octave (0.5)
    // so scale >= 1 always covers the full viewport.
    patternSetAttrSpy.mockClear();
    setMockTransform([0, 0, 0.75]);
    expect(pattern.getAttribute('width')).toBe('12');
    expect(svg.style.width).toBe('calc(100% + 12px)');
    expect(svg.style.transform).toContain('scale(1.5)');

    // Subsequent ticks within [0.5, 1) do zero pattern mutations.
    patternSetAttrSpy.mockClear();
    setMockTransform([12, 18, 0.6]);
    setMockTransform([24, 36, 0.9]);
    expect(patternSetAttrSpy).not.toHaveBeenCalled();
    expect(svg.style.width).toBe('calc(100% + 12px)');
  });
});
