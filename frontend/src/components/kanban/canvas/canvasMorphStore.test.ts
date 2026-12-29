import { afterEach, describe, expect, it, vi } from 'vitest';
import { createCanvasMorphStore } from './canvasMorphStore';

describe('canvasMorphStore', () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it('records FLIP expand parameters and auto-clears after animation duration', () => {
    vi.useFakeTimers();
    const store = createCanvasMorphStore();
    const listener = vi.fn();
    store.subscribeNode('node-1', listener);

    store.recordExpand(
      'node-1',
      { x: 100, y: 80, width: 196, height: 72 },
      { x: 320, y: 40, width: 960, height: 720 }
    );

    expect(listener).toHaveBeenCalledTimes(1);
    const morph = store.getNodeMorph('node-1');
    expect(morph).toMatchObject({
      kind: 'expand',
      dx: -220,
      dy: 40,
    });
    expect(morph?.kind === 'expand' && morph.sx).toBeCloseTo(196 / 960, 4);
    expect(morph?.kind === 'expand' && morph.sy).toBeCloseTo(72 / 720, 4);

    vi.advanceTimersByTime(300);
    expect(store.getNodeMorph('node-1')).toBeNull();
    expect(listener).toHaveBeenCalledTimes(2);
  });

  it('records collapse ghost + landing morph and clears both cleanly', () => {
    vi.useFakeTimers();
    const store = createCanvasMorphStore();
    const nodeListener = vi.fn();
    const ghostListener = vi.fn();
    store.subscribeNode('node-1', nodeListener);
    store.subscribeGhosts(ghostListener);

    store.recordCollapse({
      ghostId: 'node-1',
      targetInstanceId: 'node-1',
      from: { x: 100, y: 100, width: 960, height: 720 },
      to: { x: 100, y: 100, width: 196, height: 72 },
      slotHue: 'var(--session-slot-2)',
    });

    expect(ghostListener).toHaveBeenCalledTimes(1);
    expect(store.getGhosts()).toHaveLength(1);
    expect(store.getGhosts()[0]).toMatchObject({
      id: 'node-1',
      slotHue: 'var(--session-slot-2)',
    });
    expect(store.getNodeMorph('node-1')).toMatchObject({
      kind: 'collapse-land',
    });

    vi.advanceTimersByTime(260);
    expect(store.getGhosts()).toHaveLength(0);
    expect(store.getNodeMorph('node-1')).toBeNull();
  });

  it('skips morph animations when prefers-reduced-motion is enabled', () => {
    vi.spyOn(window, 'matchMedia').mockReturnValue({
      matches: true,
    } as MediaQueryList);
    const store = createCanvasMorphStore();

    store.recordExpand(
      'node-1',
      { x: 0, y: 0, width: 196, height: 72 },
      { x: 0, y: 0, width: 960, height: 720 }
    );
    store.recordCollapse({
      ghostId: 'node-1',
      targetInstanceId: 'node-1',
      from: { x: 0, y: 0, width: 960, height: 720 },
      to: { x: 0, y: 0, width: 196, height: 72 },
    });

    expect(store.getNodeMorph('node-1')).toBeNull();
    expect(store.getGhosts()).toHaveLength(0);
  });
});
