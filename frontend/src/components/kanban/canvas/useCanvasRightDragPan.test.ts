import { renderHook } from '@testing-library/react';
import { fireEvent } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { useCanvasRightDragPan } from './useCanvasRightDragPan';

function pointer(type: string, init: PointerEventInit) {
  return new PointerEvent(type, {
    bubbles: true,
    cancelable: true,
    pointerId: 1,
    ...init,
  });
}

function mountSurface() {
  const surface = document.createElement('div');
  const overlay = document.createElement('div');
  overlay.className = 'react-flow__nodesselection';
  surface.appendChild(overlay);
  document.body.appendChild(surface);
  return { surface, overlay, ref: { current: surface } };
}

function installManualRaf() {
  let nextId = 1;
  const callbacks = new Map<number, FrameRequestCallback>();
  const rafSpy = vi
    .spyOn(window, 'requestAnimationFrame')
    .mockImplementation((cb: FrameRequestCallback) => {
      const id = nextId;
      nextId += 1;
      callbacks.set(id, cb);
      return id;
    });
  const cafSpy = vi
    .spyOn(window, 'cancelAnimationFrame')
    .mockImplementation((id: number) => {
      callbacks.delete(id);
    });

  const flush = () => {
    const queued = [...callbacks.entries()];
    callbacks.clear();
    for (const [, cb] of queued) {
      cb(performance.now());
    }
  };

  return {
    rafSpy,
    cafSpy,
    flush,
    pendingCount: () => callbacks.size,
    restore: () => {
      rafSpy.mockRestore();
      cafSpy.mockRestore();
    },
  };
}

/** Mirrors Radix: wrapper has no data-state, the content element carries it. */
function mountPopover(state: 'open' | 'closed') {
  const wrapper = document.createElement('div');
  wrapper.setAttribute('data-radix-popper-content-wrapper', '');
  // jsdom has no layout, and the active-layer check ignores zero-size boxes.
  const rect = () => ({ x: 10, y: 10, width: 384, height: 240 }) as DOMRect;
  wrapper.getBoundingClientRect = rect;
  const content = document.createElement('div');
  content.setAttribute('data-radix-popover-content', '');
  content.setAttribute('data-floating-layer', 'popover');
  content.setAttribute('data-state', state);
  content.getBoundingClientRect = rect;
  wrapper.appendChild(content);
  document.body.appendChild(wrapper);
  return wrapper;
}

describe('useCanvasRightDragPan', () => {
  afterEach(() => {
    for (const layer of document.querySelectorAll(
      '[data-radix-popper-content-wrapper], [data-floating-layer="modal"]'
    )) {
      layer.remove();
    }
  });

  it.each(['canvas-card-drag-handle', 'canvas-node-context-menu'])(
    'lets a %s receive right-clicks without starting canvas pan',
    (className) => {
      const { surface, ref } = mountSurface();
      const header = document.createElement('div');
      header.className = className;
      const title = document.createElement('span');
      header.appendChild(title);
      surface.appendChild(header);
      const openMenu = vi.fn();
      const onRightPan = vi.fn();
      header.addEventListener('contextmenu', openMenu);
      renderHook(() => useCanvasRightDragPan(ref, undefined, onRightPan));

      title.dispatchEvent(pointer('pointerdown', { button: 2 }));
      window.dispatchEvent(
        pointer('pointermove', { buttons: 2, clientX: 40, clientY: 40 })
      );
      fireEvent.contextMenu(title, { button: 2 });

      expect(openMenu).toHaveBeenCalledOnce();
      expect(onRightPan).not.toHaveBeenCalled();
      surface.remove();
    }
  );

  it('lets a [data-message-context-menu="true"] message bubble open its context menu without starting canvas pan', () => {
    const { surface, ref } = mountSurface();
    const bubble = document.createElement('div');
    bubble.setAttribute('data-message-context-menu', 'true');
    const text = document.createElement('p');
    bubble.appendChild(text);
    surface.appendChild(bubble);
    const openMenu = vi.fn();
    const onRightPan = vi.fn();
    bubble.addEventListener('contextmenu', openMenu);
    renderHook(() => useCanvasRightDragPan(ref, undefined, onRightPan));

    text.dispatchEvent(pointer('pointerdown', { button: 2 }));
    fireEvent.contextMenu(text, { button: 2 });

    expect(openMenu).toHaveBeenCalledOnce();
    expect(onRightPan).not.toHaveBeenCalled();
    surface.remove();
  });

  it('blocks the browser context menu so right-button pan can run', () => {
    const { surface, ref } = mountSurface();
    renderHook(() => useCanvasRightDragPan(ref));

    const event = new MouseEvent('contextmenu', {
      bubbles: true,
      cancelable: true,
      button: 2,
    });
    fireEvent(surface, event);
    expect(event.defaultPrevented).toBe(true);
    surface.remove();
  });

  it('claims right-button pointerdown immediately so pan is not delayed by a menu', () => {
    const { surface, ref } = mountSurface();
    const pane = document.createElement('div');
    pane.className = 'react-flow__pane';
    surface.appendChild(pane);
    renderHook(() => useCanvasRightDragPan(ref));

    const event = new PointerEvent('pointerdown', {
      bubbles: true,
      cancelable: true,
      button: 2,
    });
    pane.dispatchEvent(event);
    expect(event.defaultPrevented).toBe(true);
    surface.remove();
  });

  it('leaves the right button to an open floating layer so it can dismiss itself', () => {
    const { surface, ref } = mountSurface();
    const pane = document.createElement('div');
    pane.className = 'react-flow__pane';
    surface.appendChild(pane);
    const popover = mountPopover('open');
    const onRightPan = vi.fn();
    renderHook(() => useCanvasRightDragPan(ref, undefined, onRightPan));

    const down = new PointerEvent('pointerdown', {
      bubbles: true,
      cancelable: true,
      button: 2,
    });
    const reachedDocument = vi.fn();
    document.addEventListener('pointerdown', reachedDocument);
    pane.dispatchEvent(down);
    window.dispatchEvent(
      pointer('pointermove', { buttons: 2, clientX: 40, clientY: 40 })
    );

    expect(down.defaultPrevented).toBe(false);
    expect(reachedDocument).toHaveBeenCalledOnce();
    expect(onRightPan).not.toHaveBeenCalled();
    document.removeEventListener('pointerdown', reachedDocument);
    popover.remove();
    surface.remove();
  });

  it('resumes right-button pan once the floating layer closed', () => {
    const { surface, ref } = mountSurface();
    const pane = document.createElement('div');
    pane.className = 'react-flow__pane';
    surface.appendChild(pane);
    // Radix leaves a closed popover mounted: the wrapper carries no data-state,
    // only the content does, so a raw selector would keep blocking pan.
    const popover = mountPopover('closed');
    renderHook(() => useCanvasRightDragPan(ref));

    const down = new PointerEvent('pointerdown', {
      bubbles: true,
      cancelable: true,
      button: 2,
    });
    pane.dispatchEvent(down);
    expect(down.defaultPrevented).toBe(true);
    popover.remove();
    surface.remove();
  });

  it('keeps the whole press from panning once it closed a floating layer', () => {
    const raf = installManualRaf();

    try {
      const { surface, ref } = mountSurface();
      const pane = document.createElement('div');
      pane.className = 'react-flow__pane';
      surface.appendChild(pane);
      const popover = mountPopover('open');
      const onRightPan = vi.fn();
      renderHook(() => useCanvasRightDragPan(ref, undefined, onRightPan));

      // pointerdown closes the layer; the paired mousedown then finds none.
      pane.dispatchEvent(pointer('pointerdown', { button: 2 }));
      popover.remove();
      pane.dispatchEvent(
        new MouseEvent('mousedown', {
          bubbles: true,
          cancelable: true,
          button: 2,
        })
      );
      window.dispatchEvent(
        pointer('pointermove', { buttons: 2, clientX: 60, clientY: 60 })
      );
      raf.flush();

      expect(raf.rafSpy).not.toHaveBeenCalled();
      expect(onRightPan).not.toHaveBeenCalled();
      surface.remove();
    } finally {
      raf.restore();
    }
  });

  it('pans again on the next press after a layer-closing press', () => {
    const raf = installManualRaf();

    try {
      const { surface, ref } = mountSurface();
      const pane = document.createElement('div');
      pane.className = 'react-flow__pane';
      surface.appendChild(pane);
      const popover = mountPopover('open');
      const onRightPan = vi.fn();
      renderHook(() => useCanvasRightDragPan(ref, undefined, onRightPan));

      pane.dispatchEvent(pointer('pointerdown', { button: 2 }));
      popover.remove();
      window.dispatchEvent(pointer('pointerup', { button: 2 }));

      // A fresh press with no layer open must claim the gesture again.
      pane.dispatchEvent(pointer('pointerdown', { button: 2 }));
      window.dispatchEvent(
        pointer('pointermove', { buttons: 2, clientX: 60, clientY: 60 })
      );
      raf.flush();

      expect(onRightPan).toHaveBeenCalledTimes(1);
      surface.remove();
    } finally {
      raf.restore();
    }
  });

  it('blocks canvas pan while a hide-only modal floating layer is open', () => {
    const { surface, ref } = mountSurface();
    const pane = document.createElement('div');
    pane.className = 'react-flow__pane';
    surface.appendChild(pane);
    const modal = document.createElement('div');
    modal.setAttribute('data-floating-layer', 'modal');
    modal.setAttribute('data-state', 'open');
    document.body.appendChild(modal);
    const onRightPan = vi.fn();
    renderHook(() => useCanvasRightDragPan(ref, undefined, onRightPan));

    const down = pointer('pointerdown', {
      button: 2,
      clientX: 40,
      clientY: 40,
    });
    pane.dispatchEvent(down);
    window.dispatchEvent(
      pointer('pointermove', { buttons: 2, clientX: 80, clientY: 80 })
    );

    expect(down.defaultPrevented).toBe(false);
    expect(onRightPan).not.toHaveBeenCalled();
    surface.remove();
  });

  it('does not arm suppression from a non-canvas right-click', () => {
    const raf = installManualRaf();

    try {
      const { surface, ref } = mountSurface();
      const pane = document.createElement('div');
      pane.className = 'react-flow__pane';
      surface.appendChild(pane);
      const sidebar = document.createElement('aside');
      sidebar.className = 'session-hub-sidebar';
      surface.appendChild(sidebar);
      const popover = mountPopover('open');
      const onRightPan = vi.fn();
      renderHook(() => useCanvasRightDragPan(ref, undefined, onRightPan));

      // A right press on chrome with a layer open never reaches the layer check
      // and its release never arrives; the next canvas drag must still work.
      sidebar.dispatchEvent(pointer('pointerdown', { button: 2 }));
      popover.remove();
      pane.dispatchEvent(
        pointer('pointerdown', { button: 2, clientX: 40, clientY: 40 })
      );
      window.dispatchEvent(
        pointer('pointermove', { buttons: 2, clientX: 80, clientY: 80 })
      );
      raf.flush();

      expect(onRightPan).toHaveBeenCalledTimes(1);
      surface.remove();
    } finally {
      raf.restore();
    }
  });

  it('pans on a new press when the layer-closing press never released', () => {
    const raf = installManualRaf();

    try {
      const { surface, ref } = mountSurface();
      const pane = document.createElement('div');
      pane.className = 'react-flow__pane';
      surface.appendChild(pane);
      const popover = mountPopover('open');
      const onRightPan = vi.fn();
      renderHook(() => useCanvasRightDragPan(ref, undefined, onRightPan));

      pane.dispatchEvent(pointer('pointerdown', { button: 2 }));
      popover.remove();
      // No pointerup, mouseup, or blur: the next pointerdown is a fresh press.
      pane.dispatchEvent(
        pointer('pointerdown', { button: 2, clientX: 40, clientY: 40 })
      );
      window.dispatchEvent(
        pointer('pointermove', { buttons: 2, clientX: 80, clientY: 80 })
      );
      raf.flush();

      expect(onRightPan).toHaveBeenCalledTimes(1);
      surface.remove();
    } finally {
      raf.restore();
    }
  });

  it('leaves session-list right-click free for the context menu', () => {
    const { surface, ref } = mountSurface();
    const list = document.createElement('aside');
    list.className = 'session-hub-sidebar';
    surface.appendChild(list);
    renderHook(() => useCanvasRightDragPan(ref));

    const down = new PointerEvent('pointerdown', {
      bubbles: true,
      cancelable: true,
      button: 2,
    });
    list.dispatchEvent(down);
    expect(down.defaultPrevented).toBe(false);

    const menu = new MouseEvent('contextmenu', {
      bubbles: true,
      cancelable: true,
      button: 2,
    });
    list.dispatchEvent(menu);
    expect(menu.defaultPrevented).toBe(false);
    surface.remove();
  });

  it('blocks middle-click autoscroll and selection-overlay pan', () => {
    const { surface, overlay, ref } = mountSurface();
    renderHook(() => useCanvasRightDragPan(ref));

    const event = new MouseEvent('mousedown', {
      bubbles: true,
      cancelable: true,
      button: 1,
    });
    const seenOnOverlay = vi.fn();
    overlay.addEventListener('mousedown', seenOnOverlay);
    overlay.dispatchEvent(event);
    expect(event.defaultPrevented).toBe(true);
    expect(seenOnOverlay).not.toHaveBeenCalled();
    surface.remove();
  });

  it('opens the middle-click menu after a click on the selection overlay', () => {
    const { surface, overlay, ref } = mountSurface();
    const onMiddleClick = vi.fn();
    renderHook(() => useCanvasRightDragPan(ref, onMiddleClick));

    overlay.dispatchEvent(
      new MouseEvent('mousedown', {
        bubbles: true,
        cancelable: true,
        button: 1,
        clientX: 40,
        clientY: 40,
      })
    );
    overlay.dispatchEvent(
      new MouseEvent('mouseup', {
        bubbles: true,
        cancelable: true,
        button: 1,
        clientX: 42,
        clientY: 41,
      })
    );
    expect(onMiddleClick).toHaveBeenCalledTimes(1);
    surface.remove();
  });

  it('claims the selection overlay pointer so React Flow cannot pan it', () => {
    const { surface, overlay, ref } = mountSurface();
    const onMiddleClick = vi.fn();
    const seenOnOverlay = vi.fn();
    overlay.addEventListener('pointerdown', seenOnOverlay);
    renderHook(() => useCanvasRightDragPan(ref, onMiddleClick));

    const down = new PointerEvent('pointerdown', {
      bubbles: true,
      cancelable: true,
      button: 1,
      clientX: 40,
      clientY: 40,
    });
    overlay.dispatchEvent(down);
    expect(down.defaultPrevented).toBe(true);
    expect(seenOnOverlay).not.toHaveBeenCalled();

    overlay.dispatchEvent(
      new PointerEvent('pointerup', {
        bubbles: true,
        cancelable: true,
        button: 1,
        clientX: 41,
        clientY: 40,
      })
    );
    expect(onMiddleClick).toHaveBeenCalledTimes(1);
    surface.remove();
  });

  it('does not open the menu when the middle button dragged', () => {
    const { surface, overlay, ref } = mountSurface();
    const onMiddleClick = vi.fn();
    renderHook(() => useCanvasRightDragPan(ref, onMiddleClick));

    overlay.dispatchEvent(
      new MouseEvent('mousedown', {
        bubbles: true,
        cancelable: true,
        button: 1,
        clientX: 40,
        clientY: 40,
      })
    );
    overlay.dispatchEvent(
      new MouseEvent('mouseup', {
        bubbles: true,
        cancelable: true,
        button: 1,
        clientX: 80,
        clientY: 80,
      })
    );
    expect(onMiddleClick).not.toHaveBeenCalled();
    surface.remove();
  });

  it('opens the menu from auxclick when pointerup is missing', () => {
    const { surface, overlay, ref } = mountSurface();
    const onMiddleClick = vi.fn();
    renderHook(() => useCanvasRightDragPan(ref, onMiddleClick));

    overlay.dispatchEvent(
      new MouseEvent('mousedown', {
        bubbles: true,
        cancelable: true,
        button: 1,
        clientX: 40,
        clientY: 40,
      })
    );
    overlay.dispatchEvent(
      new MouseEvent('auxclick', {
        bubbles: true,
        cancelable: true,
        button: 1,
        clientX: 41,
        clientY: 40,
      })
    );
    expect(onMiddleClick).toHaveBeenCalledTimes(1);
    surface.remove();
  });

  it('coalesces right-button pointermove deltas per animation frame once drag crosses the 3px slop', () => {
    const raf = installManualRaf();

    try {
      const { surface, ref } = mountSurface();
      const onRightPan = vi.fn();
      const onStateChange = vi.fn();
      renderHook(() =>
        useCanvasRightDragPan(ref, undefined, onRightPan, onStateChange)
      );

      surface.dispatchEvent(
        pointer('pointerdown', { button: 2, clientX: 40, clientY: 40 })
      );

      // Within 3px slop (hypot(3, 0) === 3): no pan yet
      window.dispatchEvent(
        pointer('pointermove', { buttons: 2, clientX: 43, clientY: 40 })
      );
      expect(surface.hasAttribute('data-canvas-panning')).toBe(false);
      expect(onRightPan).not.toHaveBeenCalled();
      expect(raf.rafSpy).not.toHaveBeenCalled();

      // Past 3px slop (hypot(4, 0) === 4): marks panning and coalesces moves in rAF
      window.dispatchEvent(
        pointer('pointermove', { buttons: 2, clientX: 44, clientY: 40 })
      );
      expect(surface.hasAttribute('data-canvas-panning')).toBe(true);
      expect(surface.hasAttribute('data-canvas-drag-panning')).toBe(true);
      expect(onStateChange).toHaveBeenCalledWith(true);
      expect(onRightPan).not.toHaveBeenCalled();

      // Additional moves within the same frame overwrite pending delta without scheduling extra rAFs
      window.dispatchEvent(
        pointer('pointermove', { buttons: 2, clientX: 52, clientY: 45 })
      );
      window.dispatchEvent(
        pointer('pointermove', { buttons: 2, clientX: 60, clientY: 48 })
      );
      expect(raf.rafSpy).toHaveBeenCalledTimes(1);
      expect(onRightPan).not.toHaveBeenCalled();

      raf.flush();
      expect(onRightPan).toHaveBeenCalledTimes(1);
      expect(onRightPan.mock.calls[0]?.[0]).toMatchObject({
        x: 20,
        y: 8,
      });

      // Duplicate coordinate sample after flush does not schedule another rAF
      window.dispatchEvent(
        pointer('pointermove', { buttons: 2, clientX: 60, clientY: 48 })
      );
      expect(raf.rafSpy).toHaveBeenCalledTimes(1);
      expect(onRightPan).toHaveBeenCalledTimes(1);

      // Subsequent move emits on the next rAF with same gestureId
      window.dispatchEvent(
        pointer('pointermove', { buttons: 2, clientX: 90, clientY: 52 })
      );
      raf.flush();
      expect(onRightPan).toHaveBeenCalledTimes(2);
      expect(onRightPan.mock.calls[1]?.[0]).toMatchObject({
        x: 50,
        y: 12,
      });
      expect(onRightPan.mock.calls[0]?.[0].gestureId).toBe(
        onRightPan.mock.calls[1]?.[0].gestureId
      );

      window.dispatchEvent(
        pointer('pointerup', { button: 2, clientX: 90, clientY: 52 })
      );
      expect(surface.hasAttribute('data-canvas-panning')).toBe(false);
      expect(surface.hasAttribute('data-canvas-drag-panning')).toBe(false);
      expect(onStateChange).toHaveBeenLastCalledWith(false);
      surface.remove();
    } finally {
      raf.restore();
    }
  });

  it('flushes pending rAF delta synchronously on pointerup before ending pan state', () => {
    const raf = installManualRaf();

    try {
      const { surface, ref } = mountSurface();
      const events: string[] = [];
      const onRightPan = vi.fn((delta: { x: number; y: number }) => {
        events.push(`pan:${delta.x},${delta.y}`);
      });
      const onStateChange = vi.fn((panning: boolean) => {
        events.push(`state:${panning}`);
      });
      renderHook(() =>
        useCanvasRightDragPan(ref, undefined, onRightPan, onStateChange)
      );

      surface.dispatchEvent(
        pointer('pointerdown', { button: 2, clientX: 50, clientY: 50 })
      );
      window.dispatchEvent(
        pointer('pointermove', { buttons: 2, clientX: 70, clientY: 60 })
      );
      window.dispatchEvent(
        pointer('pointermove', { buttons: 2, clientX: 95, clientY: 75 })
      );
      expect(onRightPan).not.toHaveBeenCalled();
      expect(raf.pendingCount()).toBe(1);

      // pointerup before rAF runs must flush pixel-exact final delta and cancel pending rAF
      window.dispatchEvent(
        pointer('pointerup', { button: 2, clientX: 95, clientY: 75 })
      );
      expect(raf.pendingCount()).toBe(0);
      expect(events).toEqual(['state:true', 'pan:45,25', 'state:false']);
      expect(surface.hasAttribute('data-canvas-panning')).toBe(false);
      surface.remove();
    } finally {
      raf.restore();
    }
  });

  it('ignores paired mousemove events and deduplicates identical pointermove deltas', () => {
    const raf = installManualRaf();

    try {
      const { surface, ref } = mountSurface();
      const onRightPan = vi.fn();
      renderHook(() => useCanvasRightDragPan(ref, undefined, onRightPan));

      surface.dispatchEvent(
        pointer('pointerdown', { button: 2, clientX: 100, clientY: 100 })
      );
      window.dispatchEvent(
        pointer('pointermove', { buttons: 2, clientX: 120, clientY: 100 })
      );
      // Duplicate mousemove fired by browser for same hardware sample is ignored
      window.dispatchEvent(
        new MouseEvent('mousemove', {
          bubbles: true,
          cancelable: true,
          buttons: 2,
          clientX: 125,
          clientY: 100,
        })
      );
      raf.flush();
      expect(onRightPan).toHaveBeenCalledTimes(1);
      expect(onRightPan).toHaveBeenLastCalledWith(
        expect.objectContaining({ x: 20, y: 0 })
      );

      // Multiple pointermoves within a single frame coalesce to the latest delta
      window.dispatchEvent(
        pointer('pointermove', { buttons: 2, clientX: 130, clientY: 105 })
      );
      window.dispatchEvent(
        pointer('pointermove', { buttons: 2, clientX: 130, clientY: 105 })
      );
      window.dispatchEvent(
        pointer('pointermove', { buttons: 2, clientX: 160, clientY: 115 })
      );
      raf.flush();
      expect(onRightPan).toHaveBeenCalledTimes(2);
      expect(onRightPan).toHaveBeenLastCalledWith(
        expect.objectContaining({ x: 60, y: 15 })
      );

      window.dispatchEvent(
        pointer('pointerup', { button: 2, clientX: 160, clientY: 115 })
      );
      expect(surface.hasAttribute('data-canvas-panning')).toBe(false);
      expect(onRightPan).toHaveBeenCalledTimes(2);
      surface.remove();
    } finally {
      raf.restore();
    }
  });

  it('does not pan on a short right-click', () => {
    const { surface, ref } = mountSurface();
    const onRightPan = vi.fn();
    const onMiddleClick = vi.fn();
    renderHook(() => useCanvasRightDragPan(ref, onMiddleClick, onRightPan));

    const down = pointer('pointerdown', {
      button: 2,
      clientX: 40,
      clientY: 40,
    });
    surface.dispatchEvent(down);
    expect(down.defaultPrevented).toBe(true);

    window.dispatchEvent(
      pointer('pointermove', { buttons: 2, clientX: 42, clientY: 41 })
    );
    window.dispatchEvent(
      pointer('pointerup', { button: 2, clientX: 42, clientY: 41 })
    );

    expect(onRightPan).not.toHaveBeenCalled();
    expect(onMiddleClick).not.toHaveBeenCalled();
    expect(surface.hasAttribute('data-canvas-panning')).toBe(false);
    surface.remove();
  });

  it('pans over a nopan card so right-drag follow stays identical on empty canvas and cards', () => {
    const raf = installManualRaf();

    try {
      const { surface, ref } = mountSurface();
      const onRightPan = vi.fn();
      const node = document.createElement('div');
      node.className = 'nopan';
      surface.appendChild(node);
      renderHook(() => useCanvasRightDragPan(ref, undefined, onRightPan));

      node.dispatchEvent(
        pointer('pointerdown', { button: 2, clientX: 40, clientY: 40 })
      );
      window.dispatchEvent(
        pointer('pointermove', { buttons: 2, clientX: 80, clientY: 80 })
      );
      raf.flush();

      expect(onRightPan).toHaveBeenCalledTimes(1);
      expect(onRightPan.mock.calls[0]?.[0]).toMatchObject({ x: 40, y: 40 });
      surface.remove();
    } finally {
      raf.restore();
    }
  });

  it('does not pan from a composer or other interactive control', () => {
    const { surface, ref } = mountSurface();
    const onRightPan = vi.fn();
    const input = document.createElement('textarea');
    surface.appendChild(input);
    renderHook(() => useCanvasRightDragPan(ref, undefined, onRightPan));

    input.dispatchEvent(
      pointer('pointerdown', { button: 2, clientX: 40, clientY: 40 })
    );
    window.dispatchEvent(
      pointer('pointermove', { buttons: 2, clientX: 80, clientY: 80 })
    );

    expect(onRightPan).not.toHaveBeenCalled();
    surface.remove();
  });

  it('claims the selection overlay so a right drag can pan', () => {
    const raf = installManualRaf();

    try {
      const { surface, overlay, ref } = mountSurface();
      const onRightPan = vi.fn();
      renderHook(() => useCanvasRightDragPan(ref, undefined, onRightPan));

      overlay.dispatchEvent(
        pointer('pointerdown', { button: 2, clientX: 40, clientY: 40 })
      );
      window.dispatchEvent(
        pointer('pointermove', { buttons: 2, clientX: 90, clientY: 40 })
      );
      raf.flush();

      expect(onRightPan).toHaveBeenCalledTimes(1);
      expect(onRightPan.mock.calls[0]?.[0]).toMatchObject({ x: 50, y: 0 });
      surface.remove();
    } finally {
      raf.restore();
    }
  });
});
