export const THUMB_PX = 6;
export const EDGE_INSET = 0;
const MIN_THUMB = 24;
const HIDE_DELAY_MS = 700;
const STYLE_CACHE_TTL_MS = 250;

const SKIP =
  '.monaco-editor, .monaco-scrollable-element, .dv-tabs-and-actions-container, .dv-scrollable, .composer-at-reference-tabs, [data-overlay-scrollbar="off"]';
// Containers that hide their own scrollbar via CSS (e.g. max-height: 100lh
// nested message-stream regions or the right-gutter nav list) must never bind
// an overlay thumb, while still letting pointer events fall through to an
// outer scrollable ancestor such as [data-panel="conversation-logs"].
const SKIP_SELF =
  '[data-overlay-scrollbar="skip"], [data-nested-scroll], .conv-nested-scroll, .conv-thinking-content, .astryx-chat-tool-calls [role="button"][aria-expanded="true"] + div, .conv-message-nav-list';
const SKIP_X = '[data-overlay-scrollbar-x="off"]';

const SCROLLABLE_OVERFLOW = new Set(['auto', 'scroll', 'overlay']);
const CLIPPING_OVERFLOW = new Set([
  'hidden',
  'clip',
  'auto',
  'scroll',
  'overlay',
]);

type CachedElementStyle = {
  epoch: number;
  time: number;
  scrollableY: boolean;
  scrollableX: boolean;
  clipX: boolean;
  clipY: boolean;
  visible: boolean;
};

type ClippingAncestor = {
  el: Element;
  clipX: boolean;
  clipY: boolean;
};

type CachedClippingChain = {
  epoch: number;
  time: number;
  ancestors: ClippingAncestor[];
};

export function thumbGeometry(input: {
  clientSize: number;
  scrollSize: number;
  scrollOffset: number;
  trackSize: number;
  minThumb: number;
}): { size: number; offset: number } | null {
  const overflow = input.scrollSize - input.clientSize;
  if (overflow <= 1 || input.trackSize <= 1) return null;
  const size = Math.min(
    input.trackSize,
    Math.max(
      input.minThumb,
      (input.clientSize / input.scrollSize) * input.trackSize
    )
  );
  const travel = Math.max(0, input.trackSize - size);
  const offset = Math.min(
    travel,
    Math.max(0, (input.scrollOffset / overflow) * travel)
  );
  return { size, offset };
}

function readStyleSnapshot(
  el: Element
): Omit<CachedElementStyle, 'epoch' | 'time'> {
  const style = getComputedStyle(el);
  return {
    scrollableY: SCROLLABLE_OVERFLOW.has(style.overflowY),
    scrollableX: SCROLLABLE_OVERFLOW.has(style.overflowX),
    clipX: CLIPPING_OVERFLOW.has(style.overflowX),
    clipY: CLIPPING_OVERFLOW.has(style.overflowY),
    visible: style.visibility !== 'hidden' && style.visibility !== 'collapse',
  };
}

function canScrollStateless(el: HTMLElement, axis: 'x' | 'y'): boolean {
  const style = getComputedStyle(el);
  const overflow = axis === 'y' ? style.overflowY : style.overflowX;
  if (!SCROLLABLE_OVERFLOW.has(overflow)) {
    return false;
  }
  if (axis === 'y') return el.scrollHeight - el.clientHeight > 1;
  return el.scrollWidth - el.clientWidth > 1;
}

export function findScroller(
  target: EventTarget | null,
  axis: 'x' | 'y'
): HTMLElement | null {
  if (!(target instanceof Element) || target.closest(SKIP)) return null;
  if (axis === 'x' && target.closest(SKIP_X)) return null;
  let node: Element | null = target;
  while (node) {
    if (
      node instanceof HTMLElement &&
      !node.matches(SKIP_SELF) &&
      canScrollStateless(node, axis)
    ) {
      return node;
    }
    node = node.parentElement;
  }
  return null;
}

type RectBounds = {
  left: number;
  top: number;
  right: number;
  bottom: number;
};

type ThumbPlacement = {
  visible: boolean;
  top?: number;
  left?: number;
  width?: number;
  height?: number;
};

type CachedThumbStyle = {
  visible: boolean;
  top: string;
  left: string;
  width: string;
  height: string;
};

function computeThumbPlacement(
  scroller: HTMLElement,
  rect: DOMRect,
  clip: RectBounds,
  axis: 'x' | 'y'
): ThumbPlacement {
  if (clip.bottom - clip.top <= 1 || clip.right - clip.left <= 1) {
    return { visible: false };
  }
  if (
    axis === 'y' &&
    (rect.right <= clip.left + THUMB_PX || rect.left >= clip.right)
  ) {
    return { visible: false };
  }
  if (
    axis === 'x' &&
    (rect.bottom <= clip.top + THUMB_PX || rect.top >= clip.bottom)
  ) {
    return { visible: false };
  }
  const start = axis === 'y' ? clip.top : clip.left;
  const end = axis === 'y' ? clip.bottom : clip.right;
  const geo = thumbGeometry({
    clientSize: axis === 'y' ? scroller.clientHeight : scroller.clientWidth,
    scrollSize: axis === 'y' ? scroller.scrollHeight : scroller.scrollWidth,
    scrollOffset: axis === 'y' ? scroller.scrollTop : scroller.scrollLeft,
    trackSize: end - start,
    minThumb: MIN_THUMB,
  });
  if (!geo) {
    return { visible: false };
  }
  if (axis === 'y') {
    const rightEdge = Math.min(rect.right, clip.right);
    return {
      visible: true,
      top: start + geo.offset,
      left: rightEdge - THUMB_PX - EDGE_INSET,
      width: THUMB_PX,
      height: geo.size,
    };
  }
  const bottomEdge = Math.min(rect.bottom, clip.bottom);
  return {
    visible: true,
    left: start + geo.offset,
    top: bottomEdge - THUMB_PX - EDGE_INSET,
    height: THUMB_PX,
    width: geo.size,
  };
}

function applyThumbPlacement(
  thumb: HTMLElement,
  placement: ThumbPlacement,
  cache: CachedThumbStyle
): boolean {
  if (!placement.visible) {
    if (cache.visible) {
      thumb.classList.remove('is-visible');
      cache.visible = false;
    }
    return false;
  }
  const top = `${placement.top}px`;
  const left = `${placement.left}px`;
  const width = `${placement.width}px`;
  const height = `${placement.height}px`;
  if (cache.top !== top) {
    thumb.style.top = top;
    cache.top = top;
  }
  if (cache.left !== left) {
    thumb.style.left = left;
    cache.left = left;
  }
  if (cache.width !== width) {
    thumb.style.width = width;
    cache.width = width;
  }
  if (cache.height !== height) {
    thumb.style.height = height;
    cache.height = height;
  }
  if (!cache.visible) {
    thumb.classList.add('is-visible');
    cache.visible = true;
  }
  return true;
}

export function attachOverlayScrollbars(
  root: Document,
  thumbs: { vertical: HTMLElement; horizontal: HTMLElement }
): () => void {
  let activeVertical: HTMLElement | null = null;
  let activeHorizontal: HTMLElement | null = null;
  let pointerInside = false;
  let dragging: 'x' | 'y' | null = null;
  let hideTimer = 0;
  let frame = 0;
  let pointerFrame = 0;
  let pendingPointerTarget: EventTarget | null = null;
  let hasPendingPointer = false;
  let lastPointerTarget: EventTarget | null = null;
  let styleEpoch = 1;

  const styleCache = new WeakMap<Element, CachedElementStyle>();
  const clippingCache = new WeakMap<HTMLElement, CachedClippingChain>();

  const verticalCache: CachedThumbStyle = {
    visible: thumbs.vertical.classList.contains('is-visible'),
    top: '',
    left: '',
    width: '',
    height: '',
  };
  const horizontalCache: CachedThumbStyle = {
    visible: thumbs.horizontal.classList.contains('is-visible'),
    top: '',
    left: '',
    width: '',
    height: '',
  };

  const invalidateCaches = () => {
    styleEpoch += 1;
  };

  const getCachedStyle = (el: Element, now: number): CachedElementStyle => {
    const cached = styleCache.get(el);
    if (
      cached &&
      cached.epoch === styleEpoch &&
      now - cached.time < STYLE_CACHE_TTL_MS
    ) {
      return cached;
    }
    const next: CachedElementStyle = {
      epoch: styleEpoch,
      time: now,
      ...readStyleSnapshot(el),
    };
    styleCache.set(el, next);
    return next;
  };

  const isShownScroller = (el: HTMLElement, now: number): boolean => {
    if (!el.isConnected || el.getClientRects().length === 0) return false;
    return getCachedStyle(el, now).visible;
  };

  const canScrollCached = (
    el: HTMLElement,
    axis: 'x' | 'y',
    now: number
  ): boolean => {
    const meta = getCachedStyle(el, now);
    if (axis === 'y') {
      return meta.scrollableY && el.scrollHeight - el.clientHeight > 1;
    }
    return meta.scrollableX && el.scrollWidth - el.clientWidth > 1;
  };

  const findScrollersSinglePass = (
    target: EventTarget | null
  ): { vertical: HTMLElement | null; horizontal: HTMLElement | null } => {
    if (!(target instanceof Element) || target.closest(SKIP)) {
      return { vertical: null, horizontal: null };
    }
    const skipX = Boolean(target.closest(SKIP_X));
    const now = performance.now();
    let vertical: HTMLElement | null = null;
    let horizontal: HTMLElement | null = null;

    let node: Element | null = target;
    while (node && (vertical === null || (!skipX && horizontal === null))) {
      if (node instanceof HTMLElement && !node.matches(SKIP_SELF)) {
        const meta = getCachedStyle(node, now);
        if (
          vertical === null &&
          meta.scrollableY &&
          node.scrollHeight - node.clientHeight > 1
        ) {
          vertical = node;
        }
        if (
          !skipX &&
          horizontal === null &&
          meta.scrollableX &&
          node.scrollWidth - node.clientWidth > 1
        ) {
          horizontal = node;
        }
      }
      node = node.parentElement;
    }

    return { vertical, horizontal };
  };

  const getClippingAncestors = (
    scroller: HTMLElement,
    now: number
  ): ClippingAncestor[] => {
    const cached = clippingCache.get(scroller);
    if (
      cached &&
      cached.epoch === styleEpoch &&
      now - cached.time < STYLE_CACHE_TTL_MS
    ) {
      return cached.ancestors;
    }
    const ancestors: ClippingAncestor[] = [];
    let parent: Element | null = scroller.parentElement;
    while (parent && parent !== document.documentElement) {
      const meta = getCachedStyle(parent, now);
      if (meta.clipX || meta.clipY) {
        ancestors.push({ el: parent, clipX: meta.clipX, clipY: meta.clipY });
      }
      parent = parent.parentElement;
    }
    clippingCache.set(scroller, {
      epoch: styleEpoch,
      time: now,
      ancestors,
    });
    return ancestors;
  };

  const clippedBounds = (
    scroller: HTMLElement,
    rect: DOMRect,
    now: number
  ): RectBounds => {
    let left = Math.max(rect.left, 0);
    let top = Math.max(rect.top, 0);
    let right = Math.min(rect.right, window.innerWidth);
    let bottom = Math.min(rect.bottom, window.innerHeight);

    const ancestors = getClippingAncestors(scroller, now);
    for (let i = 0; i < ancestors.length; i += 1) {
      const { el, clipX, clipY } = ancestors[i];
      const pRect = el.getBoundingClientRect();
      if (clipX) {
        left = Math.max(left, pRect.left);
        right = Math.min(right, pRect.right);
      }
      if (clipY) {
        top = Math.max(top, pRect.top);
        bottom = Math.min(bottom, pRect.bottom);
      }
    }

    return { left, top, right, bottom };
  };

  const hideAxis = (axis: 'x' | 'y') => {
    const thumb = axis === 'y' ? thumbs.vertical : thumbs.horizontal;
    const cache = axis === 'y' ? verticalCache : horizontalCache;
    if (cache.visible) {
      thumb.classList.remove('is-visible');
      cache.visible = false;
    }
  };

  const hideNow = () => {
    window.clearTimeout(hideTimer);
    hideAxis('y');
    hideAxis('x');
  };

  const scheduleHide = () => {
    window.clearTimeout(hideTimer);
    if (dragging || pointerInside) return;
    hideTimer = window.setTimeout(() => {
      if (dragging || pointerInside) return;
      hideNow();
    }, HIDE_DELAY_MS);
  };

  const reconnectObservers = () => {
    observer.disconnect();
    resizeObserver.disconnect();
    const targets: HTMLElement[] = [];
    if (activeVertical) targets.push(activeVertical);
    if (activeHorizontal && activeHorizontal !== activeVertical) {
      targets.push(activeHorizontal);
    }
    for (const scroller of targets) {
      observer.observe(scroller, {
        childList: true,
        subtree: true,
      });
      resizeObserver.observe(scroller);
    }
  };

  const releaseAxis = (axis: 'x' | 'y') => {
    if (axis === 'y') activeVertical = null;
    else activeHorizontal = null;
    hideAxis(axis);
    if (!activeVertical && !activeHorizontal) {
      pointerInside = false;
    }
    reconnectObservers();
  };

  const place = () => {
    const now = performance.now();
    if (activeVertical && !isShownScroller(activeVertical, now)) {
      releaseAxis('y');
    }
    if (activeHorizontal && !isShownScroller(activeHorizontal, now)) {
      releaseAxis('x');
    }

    // Read all layout geometry before mutating either thumb style to avoid forced reflows.
    const sameScroller =
      activeVertical !== null && activeVertical === activeHorizontal;
    const sharedRect = sameScroller
      ? activeVertical!.getBoundingClientRect()
      : null;
    const sharedClip =
      sameScroller && sharedRect
        ? clippedBounds(activeVertical!, sharedRect, now)
        : null;

    const verticalRect =
      sharedRect ??
      (activeVertical ? activeVertical.getBoundingClientRect() : null);
    const verticalPlacement: ThumbPlacement =
      activeVertical && verticalRect
        ? computeThumbPlacement(
            activeVertical,
            verticalRect,
            sharedClip ?? clippedBounds(activeVertical, verticalRect, now),
            'y'
          )
        : { visible: false };

    const horizontalRect =
      sharedRect ??
      (activeHorizontal ? activeHorizontal.getBoundingClientRect() : null);
    const horizontalPlacement: ThumbPlacement =
      activeHorizontal && horizontalRect
        ? computeThumbPlacement(
            activeHorizontal,
            horizontalRect,
            sharedClip ?? clippedBounds(activeHorizontal, horizontalRect, now),
            'x'
          )
        : { visible: false };

    const vertical = applyThumbPlacement(
      thumbs.vertical,
      verticalPlacement,
      verticalCache
    );
    const horizontal = applyThumbPlacement(
      thumbs.horizontal,
      horizontalPlacement,
      horizontalCache
    );
    if (!vertical && !horizontal) scheduleHide();
  };

  const schedulePlace = () => {
    if (frame !== 0) return;
    frame = window.requestAnimationFrame(() => {
      frame = 0;
      if (activeVertical || activeHorizontal) place();
    });
  };

  const observer = new MutationObserver(() => {
    invalidateCaches();
    if (
      (activeVertical || activeHorizontal) &&
      (dragging !== null || verticalCache.visible || horizontalCache.visible)
    ) {
      schedulePlace();
    }
  });
  const resizeObserver = new ResizeObserver(() => {
    invalidateCaches();
    if (!activeVertical && !activeHorizontal) return;
    schedulePlace();
  });

  const watch = (
    nextVertical: HTMLElement | null,
    nextHorizontal: HTMLElement | null,
    options?: { skipPlaceIfUnchanged?: boolean }
  ) => {
    const changed =
      nextVertical !== activeVertical || nextHorizontal !== activeHorizontal;
    activeVertical = nextVertical;
    activeHorizontal = nextHorizontal;
    if (changed) {
      reconnectObservers();
    }
    if (!activeVertical && !activeHorizontal) {
      hideNow();
      return;
    }
    if (
      options?.skipPlaceIfUnchanged &&
      !changed &&
      (!activeVertical || verticalCache.visible) &&
      (!activeHorizontal || horizontalCache.visible)
    ) {
      window.clearTimeout(hideTimer);
      return;
    }
    place();
  };

  const syncFrom = (target: EventTarget | null, inside: boolean) => {
    if (
      target instanceof Element &&
      target.closest('.overlay-scrollbar-thumb')
    ) {
      return;
    }
    const { vertical: nextVertical, horizontal: nextHorizontal } =
      findScrollersSinglePass(target);
    pointerInside =
      inside && (nextVertical !== null || nextHorizontal !== null);
    watch(nextVertical, nextHorizontal, { skipPlaceIfUnchanged: true });
  };

  const onPointer = (event: Event) => {
    const target = event.target;
    if (target === lastPointerTarget) return;
    lastPointerTarget = target;
    pendingPointerTarget = target;
    hasPendingPointer = true;

    if (pointerFrame !== 0) return;
    if (typeof window.requestAnimationFrame !== 'function') {
      const nextTarget = pendingPointerTarget;
      pendingPointerTarget = null;
      hasPendingPointer = false;
      syncFrom(nextTarget, true);
      return;
    }
    pointerFrame = window.requestAnimationFrame(() => {
      pointerFrame = 0;
      if (!hasPendingPointer) return;
      const nextTarget = pendingPointerTarget;
      pendingPointerTarget = null;
      hasPendingPointer = false;
      syncFrom(nextTarget, true);
    });
  };

  const onScroll = (event: Event) => {
    const target = event.target;
    if (
      !(target instanceof HTMLElement) ||
      target.closest(SKIP) ||
      target.matches(SKIP_SELF)
    ) {
      if (
        target instanceof Element &&
        ((activeVertical && target.contains(activeVertical)) ||
          (activeHorizontal && target.contains(activeHorizontal)))
      ) {
        place();
      }
      return;
    }

    const now = performance.now();
    const scrollableY = canScrollCached(target, 'y', now);
    const scrollableX =
      !target.closest(SKIP_X) && canScrollCached(target, 'x', now);
    if (!scrollableY && !scrollableX) {
      if (
        (activeVertical && target.contains(activeVertical)) ||
        (activeHorizontal && target.contains(activeHorizontal))
      ) {
        place();
      }
      return;
    }

    const nextVertical = scrollableY ? target : activeVertical;
    const nextHorizontal = scrollableX ? target : activeHorizontal;
    watch(nextVertical, nextHorizontal);
    if (!pointerInside) scheduleHide();
  };

  const onWindowResize = () => {
    invalidateCaches();
    if (activeVertical || activeHorizontal) schedulePlace();
  };

  const bindDrag = (thumb: HTMLElement, axis: 'x' | 'y') => {
    let startPointer = 0;
    let startScroll = 0;
    let travel = 1;
    let overflow = 0;
    const getActive = () => (axis === 'y' ? activeVertical : activeHorizontal);
    const onDown = (event: PointerEvent) => {
      const scroller = getActive();
      if (!scroller || event.button !== 0) return;
      dragging = axis;
      thumb.classList.add('is-dragging');
      startPointer = axis === 'y' ? event.clientY : event.clientX;
      startScroll = axis === 'y' ? scroller.scrollTop : scroller.scrollLeft;
      const client =
        axis === 'y' ? scroller.clientHeight : scroller.clientWidth;
      const scroll =
        axis === 'y' ? scroller.scrollHeight : scroller.scrollWidth;
      const now = performance.now();
      const clip = clippedBounds(
        scroller,
        scroller.getBoundingClientRect(),
        now
      );
      const visibleTrack = Math.max(
        1,
        axis === 'y' ? clip.bottom - clip.top : clip.right - clip.left
      );
      const thumbSize = axis === 'y' ? thumb.offsetHeight : thumb.offsetWidth;
      travel = Math.max(1, visibleTrack - thumbSize);
      overflow = Math.max(1, scroll - client);
      thumb.setPointerCapture?.(event.pointerId);
      event.preventDefault();
      event.stopPropagation();
    };
    const onMove = (event: PointerEvent) => {
      const scroller = getActive();
      if (dragging !== axis || !scroller) return;
      const pointer = axis === 'y' ? event.clientY : event.clientX;
      const delta = ((pointer - startPointer) / travel) * overflow;
      if (axis === 'y') scroller.scrollTop = startScroll + delta;
      else scroller.scrollLeft = startScroll + delta;
      event.preventDefault();
    };
    const onUp = () => {
      if (dragging !== axis) return;
      dragging = null;
      thumb.classList.remove('is-dragging');
      if (!pointerInside) scheduleHide();
    };
    thumb.addEventListener('pointerdown', onDown);
    thumb.addEventListener('pointermove', onMove);
    thumb.addEventListener('pointerup', onUp);
    thumb.addEventListener('pointercancel', onUp);
    return () => {
      thumb.removeEventListener('pointerdown', onDown);
      thumb.removeEventListener('pointermove', onMove);
      thumb.removeEventListener('pointerup', onUp);
      thumb.removeEventListener('pointercancel', onUp);
    };
  };

  const unbindVertical = bindDrag(thumbs.vertical, 'y');
  const unbindHorizontal = bindDrag(thumbs.horizontal, 'x');
  const onPointerDown = () => {
    window.requestAnimationFrame(() => {
      const now = performance.now();
      if (activeVertical && !isShownScroller(activeVertical, now)) {
        releaseAxis('y');
      }
      if (activeHorizontal && !isShownScroller(activeHorizontal, now)) {
        releaseAxis('x');
      }
    });
  };
  root.addEventListener('pointerover', onPointer, {
    capture: true,
    passive: true,
  });
  root.addEventListener('pointerdown', onPointerDown, {
    capture: true,
    passive: true,
  });
  root.addEventListener('scroll', onScroll, { capture: true, passive: true });
  window.addEventListener('resize', onWindowResize, { passive: true });

  return () => {
    window.clearTimeout(hideTimer);
    window.cancelAnimationFrame(frame);
    window.cancelAnimationFrame(pointerFrame);
    pendingPointerTarget = null;
    hasPendingPointer = false;
    lastPointerTarget = null;
    observer.disconnect();
    resizeObserver.disconnect();
    root.removeEventListener('pointerover', onPointer, true);
    root.removeEventListener('pointerdown', onPointerDown, true);
    root.removeEventListener('scroll', onScroll, true);
    window.removeEventListener('resize', onWindowResize);
    unbindVertical();
    unbindHorizontal();
  };
}
