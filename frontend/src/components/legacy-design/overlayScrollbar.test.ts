import { describe, expect, it, vi } from 'vitest';
import {
  EDGE_INSET,
  THUMB_PX,
  attachOverlayScrollbars,
  findScroller,
  thumbGeometry,
} from './scrollbarOverlay';

const flushFrame = () =>
  new Promise<void>((resolve) => {
    window.requestAnimationFrame(() => resolve());
  });

describe('thumbGeometry', () => {
  it('returns null when the content fits', () => {
    expect(
      thumbGeometry({
        clientSize: 100,
        scrollSize: 100,
        scrollOffset: 0,
        trackSize: 100,
        minThumb: 24,
      })
    ).toBeNull();
  });

  it('places a thumb along the overflow without growing the track', () => {
    const geo = thumbGeometry({
      clientSize: 100,
      scrollSize: 400,
      scrollOffset: 150,
      trackSize: 100,
      minThumb: 24,
    });

    expect(geo).toEqual({ size: 25, offset: 37.5 });
  });
});

describe('overlay scrollbar host', () => {
  it('ignores scrollbars that already paint their own indicator', () => {
    const editor = document.createElement('div');
    editor.className = 'monaco-editor';
    const scroller = document.createElement('div');
    scroller.style.overflowY = 'auto';
    Object.defineProperty(scroller, 'clientHeight', { value: 40 });
    Object.defineProperty(scroller, 'scrollHeight', { value: 200 });
    editor.append(scroller);
    document.body.append(editor);

    expect(findScroller(scroller, 'y')).toBeNull();
    editor.remove();
  });

  it('shows a thumb on scroll without narrowing the scroller', () => {
    const vertical = document.createElement('div');
    const horizontal = document.createElement('div');
    document.body.append(vertical, horizontal);
    const detach = attachOverlayScrollbars(document, {
      vertical,
      horizontal,
    });
    const scroller = document.createElement('div');
    scroller.style.overflowY = 'auto';
    scroller.style.overflowX = 'hidden';
    document.body.append(scroller);
    Object.defineProperty(scroller, 'clientWidth', { value: 200 });
    Object.defineProperty(scroller, 'clientHeight', { value: 100 });
    Object.defineProperty(scroller, 'scrollWidth', { value: 200 });
    Object.defineProperty(scroller, 'scrollHeight', { value: 400 });
    Object.defineProperty(scroller, 'scrollTop', {
      value: 0,
      writable: true,
    });
    scroller.getBoundingClientRect = () =>
      ({
        top: 10,
        left: 20,
        right: 220,
        bottom: 110,
        width: 200,
        height: 100,
        x: 20,
        y: 10,
        toJSON: () => ({}),
      }) as DOMRect;
    scroller.getClientRects = () =>
      ({
        length: 1,
        0: scroller.getBoundingClientRect(),
        item: () => scroller.getBoundingClientRect(),
      }) as unknown as DOMRectList;

    scroller.dispatchEvent(new Event('scroll', { bubbles: true }));

    expect(scroller.clientWidth).toBe(200);
    expect(vertical.classList.contains('is-visible')).toBe(true);
    expect(vertical.style.width).toBe(`${THUMB_PX}px`);
    expect(vertical.style.left).toBe(`${220 - THUMB_PX - EDGE_INSET}px`);
    detach();
    vertical.remove();
    horizontal.remove();
    scroller.remove();
  });

  it('hides the thumb immediately when the pointer moves to another panel', async () => {
    const vertical = document.createElement('div');
    const horizontal = document.createElement('div');
    document.body.append(vertical, horizontal);
    const detach = attachOverlayScrollbars(document, {
      vertical,
      horizontal,
    });
    const scroller = document.createElement('div');
    scroller.style.overflowY = 'auto';
    document.body.append(scroller);
    Object.defineProperty(scroller, 'clientHeight', { value: 100 });
    Object.defineProperty(scroller, 'scrollHeight', { value: 400 });
    Object.defineProperty(scroller, 'clientWidth', { value: 200 });
    Object.defineProperty(scroller, 'scrollWidth', { value: 200 });
    scroller.getBoundingClientRect = () =>
      ({
        top: 0,
        left: 0,
        right: 200,
        bottom: 100,
        width: 200,
        height: 100,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      }) as DOMRect;
    scroller.getClientRects = () =>
      ({
        length: 1,
        item: () => scroller.getBoundingClientRect(),
      }) as unknown as DOMRectList;

    scroller.dispatchEvent(new Event('scroll', { bubbles: true }));
    expect(vertical.classList.contains('is-visible')).toBe(true);

    const otherPanel = document.createElement('button');
    document.body.append(otherPanel);
    otherPanel.dispatchEvent(new Event('pointerover', { bubbles: true }));
    await flushFrame();

    expect(vertical.classList.contains('is-visible')).toBe(false);
    detach();
    vertical.remove();
    horizontal.remove();
    scroller.remove();
    otherPanel.remove();
  });

  it('clips nested scroller thumb to clipping ancestor bounds and hides when scrolled out', () => {
    const vertical = document.createElement('div');
    const horizontal = document.createElement('div');
    document.body.append(vertical, horizontal);
    const detach = attachOverlayScrollbars(document, {
      vertical,
      horizontal,
    });

    const ancestor = document.createElement('div');
    ancestor.style.overflowY = 'auto';
    ancestor.style.overflowX = 'hidden';
    ancestor.getBoundingClientRect = () =>
      ({
        top: 60,
        left: 10,
        right: 310,
        bottom: 460,
        width: 300,
        height: 400,
        x: 10,
        y: 60,
        toJSON: () => ({}),
      }) as DOMRect;

    const scroller = document.createElement('div');
    scroller.style.overflowY = 'auto';
    Object.defineProperty(scroller, 'clientWidth', { value: 260 });
    Object.defineProperty(scroller, 'clientHeight', { value: 900 });
    Object.defineProperty(scroller, 'scrollWidth', { value: 260 });
    Object.defineProperty(scroller, 'scrollHeight', { value: 2400 });
    Object.defineProperty(scroller, 'scrollTop', {
      value: 1500,
      writable: true,
    });
    let scrollerRect = {
      top: -100,
      left: 20,
      right: 280,
      bottom: 800,
      width: 260,
      height: 900,
      x: 20,
      y: -100,
      toJSON: () => ({}),
    } as DOMRect;
    scroller.getBoundingClientRect = () => scrollerRect;
    scroller.getClientRects = () =>
      ({
        length: 1,
        0: scrollerRect,
        item: () => scrollerRect,
      }) as unknown as DOMRectList;

    ancestor.append(scroller);
    document.body.append(ancestor);

    scroller.dispatchEvent(new Event('scroll', { bubbles: true }));
    expect(vertical.classList.contains('is-visible')).toBe(true);
    const top = parseFloat(vertical.style.top);
    const height = parseFloat(vertical.style.height);
    expect(top).toBeGreaterThanOrEqual(60);
    expect(top + height).toBeLessThanOrEqual(460.5);

    // Move scroller completely above the clipped ancestor viewport -> thumb must hide
    scrollerRect = {
      ...scrollerRect,
      top: -950,
      bottom: 50,
    };
    ancestor.dispatchEvent(new Event('scroll', { bubbles: true }));
    expect(vertical.classList.contains('is-visible')).toBe(false);

    detach();
    vertical.remove();
    horizontal.remove();
    ancestor.remove();
  });

  it('tracks a nested horizontal scroller independently from its outer vertical scroller', async () => {
    const vertical = document.createElement('div');
    const horizontal = document.createElement('div');
    document.body.append(vertical, horizontal);
    const detach = attachOverlayScrollbars(document, {
      vertical,
      horizontal,
    });

    const outer = document.createElement('div');
    outer.style.overflowY = 'auto';
    outer.style.overflowX = 'hidden';
    Object.defineProperty(outer, 'clientWidth', { value: 400 });
    Object.defineProperty(outer, 'clientHeight', { value: 300 });
    Object.defineProperty(outer, 'scrollWidth', { value: 400 });
    Object.defineProperty(outer, 'scrollHeight', { value: 1200 });
    Object.defineProperty(outer, 'scrollTop', { value: 0, writable: true });
    outer.getBoundingClientRect = () =>
      ({
        top: 0,
        left: 0,
        right: 400,
        bottom: 300,
        width: 400,
        height: 300,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      }) as DOMRect;
    outer.getClientRects = () =>
      ({
        length: 1,
        0: outer.getBoundingClientRect(),
        item: () => outer.getBoundingClientRect(),
      }) as unknown as DOMRectList;

    const inner = document.createElement('div');
    inner.style.overflowX = 'auto';
    inner.style.overflowY = 'hidden';
    Object.defineProperty(inner, 'clientWidth', { value: 360 });
    Object.defineProperty(inner, 'clientHeight', { value: 120 });
    Object.defineProperty(inner, 'scrollWidth', { value: 900 });
    Object.defineProperty(inner, 'scrollHeight', { value: 120 });
    Object.defineProperty(inner, 'scrollLeft', { value: 0, writable: true });
    inner.getBoundingClientRect = () =>
      ({
        top: 40,
        left: 20,
        right: 380,
        bottom: 160,
        width: 360,
        height: 120,
        x: 20,
        y: 40,
        toJSON: () => ({}),
      }) as DOMRect;
    inner.getClientRects = () =>
      ({
        length: 1,
        0: inner.getBoundingClientRect(),
        item: () => inner.getBoundingClientRect(),
      }) as unknown as DOMRectList;

    outer.append(inner);
    document.body.append(outer);

    inner.dispatchEvent(new Event('pointerover', { bubbles: true }));
    await flushFrame();

    expect(vertical.classList.contains('is-visible')).toBe(true);
    expect(horizontal.classList.contains('is-visible')).toBe(true);
    expect(parseFloat(horizontal.style.top)).toBe(160 - THUMB_PX - EDGE_INSET);

    detach();
    vertical.remove();
    horizontal.remove();
    outer.remove();
  });

  it('skips only the horizontal overlay thumb when data-overlay-scrollbar-x="off" is set', () => {
    const outer = document.createElement('div');
    outer.style.overflowY = 'auto';
    outer.style.overflowX = 'hidden';
    Object.defineProperty(outer, 'clientWidth', { value: 400 });
    Object.defineProperty(outer, 'clientHeight', { value: 300 });
    Object.defineProperty(outer, 'scrollWidth', { value: 400 });
    Object.defineProperty(outer, 'scrollHeight', { value: 1000 });

    const tableScroll = document.createElement('div');
    tableScroll.dataset.overlayScrollbarX = 'off';
    tableScroll.style.overflowX = 'auto';
    tableScroll.style.overflowY = 'hidden';
    Object.defineProperty(tableScroll, 'clientWidth', { value: 360 });
    Object.defineProperty(tableScroll, 'clientHeight', { value: 120 });
    Object.defineProperty(tableScroll, 'scrollWidth', { value: 900 });
    Object.defineProperty(tableScroll, 'scrollHeight', { value: 120 });

    const cell = document.createElement('span');
    tableScroll.append(cell);
    outer.append(tableScroll);
    document.body.append(outer);

    expect(findScroller(cell, 'x')).toBeNull();
    expect(findScroller(cell, 'y')).toBe(outer);

    outer.remove();
  });

  it('skips hidden-scrollbar nested conversation regions and falls through to the outer conversation scroller', () => {
    const outer = document.createElement('div');
    outer.dataset.panel = 'conversation-logs';
    outer.style.overflowY = 'auto';
    outer.style.overflowX = 'hidden';
    Object.defineProperty(outer, 'clientWidth', { value: 600 });
    Object.defineProperty(outer, 'clientHeight', { value: 500 });
    Object.defineProperty(outer, 'scrollWidth', { value: 600 });
    Object.defineProperty(outer, 'scrollHeight', { value: 3000 });

    const makeNested = (el: HTMLElement) => {
      el.style.overflowY = 'auto';
      el.style.overflowX = 'hidden';
      Object.defineProperty(el, 'clientWidth', { value: 520 });
      Object.defineProperty(el, 'clientHeight', { value: 1800 });
      Object.defineProperty(el, 'scrollWidth', { value: 520 });
      Object.defineProperty(el, 'scrollHeight', { value: 3600 });
      const child = document.createElement('p');
      el.append(child);
      return child;
    };

    const nestedProcess = document.createElement('div');
    nestedProcess.className = 'conv-nested-scroll';
    nestedProcess.dataset.nestedScroll = '';
    const processChild = makeNested(nestedProcess);

    const thinking = document.createElement('div');
    thinking.className = 'conv-thinking-content';
    thinking.dataset.nestedScroll = '';
    const thinkingChild = makeNested(thinking);

    const astryxGroup = document.createElement('div');
    astryxGroup.className = 'astryx-chat-tool-calls';
    const astryxHeader = document.createElement('div');
    astryxHeader.setAttribute('role', 'button');
    astryxHeader.setAttribute('aria-expanded', 'true');
    const astryxBody = document.createElement('div');
    const astryxChild = makeNested(astryxBody);
    astryxGroup.append(astryxHeader, astryxBody);

    const customSkip = document.createElement('div');
    customSkip.dataset.overlayScrollbar = 'skip';
    const customSkipChild = makeNested(customSkip);

    outer.append(nestedProcess, thinking, astryxGroup, customSkip);
    document.body.append(outer);

    expect(findScroller(processChild, 'y')).toBe(outer);
    expect(findScroller(thinkingChild, 'y')).toBe(outer);
    expect(findScroller(astryxChild, 'y')).toBe(outer);
    expect(findScroller(customSkipChild, 'y')).toBe(outer);

    const navList = document.createElement('div');
    navList.className = 'conv-message-nav-list';
    const navTick = makeNested(navList);
    document.body.append(navList);

    expect(findScroller(navTick, 'y')).toBeNull();

    outer.remove();
    navList.remove();
  });

  it('does not attach a vertical thumb when a nested-scroll container scrolls, while keeping outer/child thumbs accurate', async () => {
    const vertical = document.createElement('div');
    const horizontal = document.createElement('div');
    document.body.append(vertical, horizontal);
    const detach = attachOverlayScrollbars(document, {
      vertical,
      horizontal,
    });

    const mockRect = (
      el: HTMLElement,
      getRect: () => {
        top: number;
        left: number;
        right: number;
        bottom: number;
      }
    ) => {
      const toDomRect = () => {
        const r = getRect();
        return {
          ...r,
          width: r.right - r.left,
          height: r.bottom - r.top,
          x: r.left,
          y: r.top,
          toJSON: () => ({}),
        } as DOMRect;
      };
      el.getBoundingClientRect = toDomRect;
      el.getClientRects = () =>
        ({
          length: 1,
          0: toDomRect(),
          item: () => toDomRect(),
        }) as unknown as DOMRectList;
    };

    const outer = document.createElement('div');
    outer.dataset.panel = 'conversation-logs';
    outer.style.overflowY = 'auto';
    outer.style.overflowX = 'hidden';
    Object.defineProperty(outer, 'clientWidth', { value: 600 });
    Object.defineProperty(outer, 'clientHeight', { value: 500 });
    Object.defineProperty(outer, 'scrollWidth', { value: 600 });
    Object.defineProperty(outer, 'scrollHeight', { value: 3000 });
    Object.defineProperty(outer, 'scrollTop', { value: 200, writable: true });
    mockRect(outer, () => ({ top: 0, left: 0, right: 600, bottom: 500 }));

    const nested = document.createElement('div');
    nested.className = 'conv-nested-scroll';
    nested.dataset.nestedScroll = '';
    nested.style.overflowY = 'auto';
    nested.style.overflowX = 'hidden';
    Object.defineProperty(nested, 'clientWidth', { value: 520 });
    Object.defineProperty(nested, 'clientHeight', { value: 1800 });
    Object.defineProperty(nested, 'scrollWidth', { value: 520 });
    Object.defineProperty(nested, 'scrollHeight', { value: 3600 });
    Object.defineProperty(nested, 'scrollTop', { value: 100, writable: true });
    mockRect(nested, () => ({ top: -100, left: 20, right: 540, bottom: 1700 }));

    const nestedContent = document.createElement('p');
    nested.append(nestedContent);

    let codeTop = 120;
    const codeBlock = document.createElement('pre');
    codeBlock.style.overflowX = 'auto';
    codeBlock.style.overflowY = 'hidden';
    Object.defineProperty(codeBlock, 'clientWidth', { value: 480 });
    Object.defineProperty(codeBlock, 'clientHeight', { value: 80 });
    Object.defineProperty(codeBlock, 'scrollWidth', { value: 960 });
    Object.defineProperty(codeBlock, 'scrollHeight', { value: 80 });
    Object.defineProperty(codeBlock, 'scrollLeft', {
      value: 0,
      writable: true,
    });
    mockRect(codeBlock, () => ({
      top: codeTop,
      left: 30,
      right: 510,
      bottom: codeTop + 80,
    }));
    nested.append(codeBlock);

    outer.append(nested);
    document.body.append(outer);

    // 1. Direct scroll on nested container alone must not show a thumb on it.
    nested.dispatchEvent(new Event('scroll', { bubbles: true }));
    expect(vertical.classList.contains('is-visible')).toBe(false);

    // 2. Hovering inside nested container binds vertical thumb to outer conversation pane, not nested.
    nestedContent.dispatchEvent(new Event('pointerover', { bubbles: true }));
    await flushFrame();
    expect(vertical.classList.contains('is-visible')).toBe(true);
    expect(vertical.style.left).toBe(`${600 - THUMB_PX - EDGE_INSET}px`);

    // 3. Subsequent nested scroll must keep vertical thumb on outer pane and update any active child scroller.
    codeBlock.dispatchEvent(new Event('pointerover', { bubbles: true }));
    await flushFrame();
    expect(horizontal.classList.contains('is-visible')).toBe(true);
    expect(parseFloat(horizontal.style.top)).toBe(200 - THUMB_PX - EDGE_INSET);

    codeTop = 180;
    nested.dispatchEvent(new Event('scroll', { bubbles: true }));
    expect(vertical.style.left).toBe(`${600 - THUMB_PX - EDGE_INSET}px`);
    expect(parseFloat(horizontal.style.top)).toBe(260 - THUMB_PX - EDGE_INSET);

    detach();
    vertical.remove();
    horizontal.remove();
    outer.remove();
  });

  it('coalesces pointerover bursts via rAF, short-circuits same-container hover, and caches ancestor styles on scroll', async () => {
    const vertical = document.createElement('div');
    const horizontal = document.createElement('div');
    document.body.append(vertical, horizontal);
    const detach = attachOverlayScrollbars(document, {
      vertical,
      horizontal,
    });

    const ancestor = document.createElement('div');
    ancestor.style.overflowY = 'hidden';
    ancestor.getBoundingClientRect = () =>
      ({
        top: 0,
        left: 0,
        right: 400,
        bottom: 300,
        width: 400,
        height: 300,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      }) as DOMRect;

    const scroller = document.createElement('div');
    scroller.style.overflowY = 'auto';
    scroller.style.overflowX = 'hidden';
    Object.defineProperty(scroller, 'clientWidth', { value: 400 });
    Object.defineProperty(scroller, 'clientHeight', { value: 300 });
    Object.defineProperty(scroller, 'scrollWidth', { value: 400 });
    Object.defineProperty(scroller, 'scrollHeight', { value: 1200 });
    Object.defineProperty(scroller, 'scrollTop', { value: 0, writable: true });

    const rectSpy = vi.fn(
      () =>
        ({
          top: 0,
          left: 0,
          right: 400,
          bottom: 300,
          width: 400,
          height: 300,
          x: 0,
          y: 0,
          toJSON: () => ({}),
        }) as DOMRect
    );
    scroller.getBoundingClientRect = rectSpy;
    scroller.getClientRects = () =>
      ({
        length: 1,
        0: rectSpy(),
        item: () => rectSpy(),
      }) as unknown as DOMRectList;

    const children = Array.from({ length: 10 }, () => {
      const span = document.createElement('span');
      scroller.append(span);
      return span;
    });
    ancestor.append(scroller);
    document.body.append(ancestor);

    const styleSpy = vi.spyOn(window, 'getComputedStyle');

    // Burst 10 pointerover events in the same frame: zero synchronous layout queries.
    for (const span of children) {
      span.dispatchEvent(new Event('pointerover', { bubbles: true }));
    }
    expect(rectSpy).not.toHaveBeenCalled();
    expect(styleSpy).not.toHaveBeenCalled();

    // Flushing one rAF binds the scroller once.
    await flushFrame();
    expect(vertical.classList.contains('is-visible')).toBe(true);
    const rectCallsAfterBind = rectSpy.mock.calls.length;

    // Hovering another child inside the same already-visible scroller skips place().
    children[0].dispatchEvent(new Event('pointerover', { bubbles: true }));
    await flushFrame();
    expect(rectSpy.mock.calls.length).toBe(rectCallsAfterBind);

    // Repeated scrolls reuse cached ancestor styles without re-invoking getComputedStyle.
    styleSpy.mockClear();
    scroller.scrollTop = 100;
    scroller.dispatchEvent(new Event('scroll', { bubbles: true }));
    scroller.scrollTop = 200;
    scroller.dispatchEvent(new Event('scroll', { bubbles: true }));
    expect(styleSpy).not.toHaveBeenCalled();

    styleSpy.mockRestore();
    detach();
    vertical.remove();
    horizontal.remove();
    ancestor.remove();
  });
});
