const SUMMARY_LABEL_SELECTOR = [
  ".dimo-tool-call-batch > [role='button'] > span:nth-child(2)",
  '.conv-activity-header > span',
].join(', ');

const MARQUEE_SPEED_PX_PER_SECOND = 36;
const MARQUEE_MIN_MS = 800;
const MARQUEE_MAX_MS = 8000;

const marqueeAnimations = new WeakMap<HTMLElement, Animation>();

export function summaryMarqueeDurationMs(overflowPx: number): number {
  if (overflowPx <= 1) return 0;
  const duration = (overflowPx / MARQUEE_SPEED_PX_PER_SECOND) * 1000;
  return Math.round(
    Math.min(MARQUEE_MAX_MS, Math.max(MARQUEE_MIN_MS, duration))
  );
}

export function conversationSummaryLabel(
  target: EventTarget | null
): HTMLElement | null {
  if (!(target instanceof Element)) return null;
  const batchHeader = target.closest(".dimo-tool-call-batch > [role='button']");
  if (batchHeader) {
    const label = batchHeader.querySelector(':scope > span:nth-child(2)');
    return label instanceof HTMLElement ? label : null;
  }
  const activityHeader = target.closest('.conv-activity-header');
  if (!activityHeader) return null;
  const label = activityHeader.querySelector(':scope > span');
  return label instanceof HTMLElement ? label : null;
}

let cachedMeasureCtx: CanvasRenderingContext2D | null | undefined;

function measureTextWidthWithCanvas(
  text: string,
  font: string
): number | null {
  if (cachedMeasureCtx === undefined) {
    try {
      const canvas = document.createElement('canvas');
      cachedMeasureCtx = canvas.getContext('2d');
    } catch {
      cachedMeasureCtx = null;
    }
  }
  if (!cachedMeasureCtx) return null;
  cachedMeasureCtx.font = font;
  return cachedMeasureCtx.measureText(text).width;
}

export function measureSummaryOverflow(label: HTMLElement): number {
  const text = label.textContent ?? '';
  if (text.length === 0) return 0;
  const clientWidth = label.clientWidth;
  if (clientWidth <= 0) return 0;
  const isShifted = Boolean(
    label.dataset.summaryShift && label.dataset.summaryShift !== '0px'
  );
  if (!isShifted) {
    return label.scrollWidth - clientWidth;
  }
  const view = label.ownerDocument.defaultView;
  if (!view) return 0;
  const computed = view.getComputedStyle(label);
  const measured = measureTextWidthWithCanvas(text, computed.font);
  if (measured != null && measured > 0) {
    const padding =
      Number.parseFloat(computed.paddingLeft) +
      Number.parseFloat(computed.paddingRight);
    const innerWidth = clientWidth - (Number.isFinite(padding) ? padding : 0);
    return measured - innerWidth;
  }
  return 0;
}

function prefersReducedMarquee(label: HTMLElement): boolean {
  return (
    label.ownerDocument.defaultView?.matchMedia(
      '(prefers-reduced-motion: reduce)'
    ).matches ?? false
  );
}

function shiftText(label: HTMLElement, overflowPx: number, motion: boolean) {
  const shift = overflowPx > 1 ? Math.ceil(overflowPx) : 0;
  label.classList.toggle('is-overflow', shift > 0);
  const target = shift > 0 ? `-${shift}px` : '0px';
  if (label.dataset.summaryShift === target) return;
  label.dataset.summaryShift = target;
  const current = marqueeAnimations.get(label);
  if (!motion || typeof label.animate !== 'function') {
    current?.cancel();
    marqueeAnimations.delete(label);
    label.style.textIndent = shift > 0 ? target : '';
    return;
  }
  const from = label.ownerDocument.defaultView
    ? label.ownerDocument.defaultView.getComputedStyle(label).textIndent
    : '0px';
  current?.cancel();
  if (shift === 0 && (from === '0px' || from === '0')) {
    label.style.textIndent = '';
    marqueeAnimations.delete(label);
    return;
  }
  const duration =
    shift === 0
      ? summaryMarqueeDurationMs(Math.abs(Number.parseFloat(from)) || 0)
      : summaryMarqueeDurationMs(shift);
  const animation = label.animate(
    [{ textIndent: from }, { textIndent: target }],
    {
      duration: duration || MARQUEE_MIN_MS,
      easing: 'linear',
      fill: 'forwards',
    }
  );
  marqueeAnimations.set(label, animation);
  animation.onfinish = () => {
    if (marqueeAnimations.get(label) !== animation) return;
    if (target === '0px') {
      label.style.textIndent = '';
      marqueeAnimations.delete(label);
    }
  };
}

function syncOverflowMarker(label: HTMLElement): number {
  const overflow = measureSummaryOverflow(label);
  label.classList.toggle('is-overflow', overflow > 1);
  return overflow;
}

function isRootVisible(root: HTMLElement): boolean {
  if (
    typeof document !== 'undefined' &&
    document.visibilityState === 'hidden'
  ) {
    return false;
  }
  return root.clientWidth > 0 && root.clientHeight > 0;
}

export function bindConversationSummaryMarquee(root: HTMLElement): () => void {
  const watchedLabels = new WeakSet<HTMLElement>();
  const refByLabel = new WeakMap<HTMLElement, WeakRef<HTMLElement>>();
  const labelRefs = new Set<WeakRef<HTMLElement>>();
  const pendingResizeRefs = new Set<WeakRef<HTMLElement>>();
  let active: HTMLElement | null = null;
  let resizeFrame = 0;

  const refFor = (label: HTMLElement): WeakRef<HTMLElement> => {
    let ref = refByLabel.get(label);
    if (!ref) {
      ref = new WeakRef(label);
      refByLabel.set(label, ref);
    }
    return ref;
  };

  const batchSyncOverflowMarkers = (
    labels: HTMLElement[]
  ): { activeOverflow: number | null; activeReducedMotion: boolean } => {
    if (labels.length === 0) {
      return { activeOverflow: null, activeReducedMotion: false };
    }
    // Pass 1: batch all DOM layout reads before any classList writes so the
    // browser does not force a synchronous reflow per label.
    const measurements: Array<{ label: HTMLElement; overflow: number }> = [];
    let activeOverflow: number | null = null;
    let activeReducedMotion = false;
    for (const label of labels) {
      const overflow = measureSummaryOverflow(label);
      measurements.push({ label, overflow });
      if (label === active) {
        activeOverflow = overflow;
        activeReducedMotion = prefersReducedMarquee(label);
      }
    }
    // Pass 2: apply all DOM mutations together.
    for (const { label, overflow } of measurements) {
      label.classList.toggle('is-overflow', overflow > 1);
    }
    return { activeOverflow, activeReducedMotion };
  };

  const flushPendingResizes = () => {
    resizeFrame = 0;
    if (!isRootVisible(root)) {
      pendingResizeRefs.clear();
      return;
    }
    const labels: HTMLElement[] = [];
    for (const ref of pendingResizeRefs) {
      const label = ref.deref();
      if (!label || !label.isConnected || !watchedLabels.has(label)) continue;
      labels.push(label);
    }
    pendingResizeRefs.clear();
    const { activeOverflow, activeReducedMotion } =
      batchSyncOverflowMarkers(labels);
    if (active && activeOverflow !== null) {
      shiftText(active, activeOverflow, !activeReducedMotion);
    }
  };

  const resize = new ResizeObserver((entries) => {
    if (!isRootVisible(root)) return;
    for (const entry of entries) {
      const label = entry.target;
      if (label instanceof HTMLElement && watchedLabels.has(label)) {
        pendingResizeRefs.add(refFor(label));
      }
    }
    if (pendingResizeRefs.size === 0 || resizeFrame !== 0) return;
    const view = root.ownerDocument.defaultView;
    if (!view) {
      flushPendingResizes();
      return;
    }
    resizeFrame = view.requestAnimationFrame(flushPendingResizes);
  });

  const forgetDisconnected = () => {
    for (const ref of labelRefs) {
      const label = ref.deref();
      if (!label) {
        labelRefs.delete(ref);
        pendingResizeRefs.delete(ref);
        continue;
      }
      if (label.isConnected) continue;
      labelRefs.delete(ref);
      pendingResizeRefs.delete(ref);
      watchedLabels.delete(label);
      refByLabel.delete(label);
      resize.unobserve(label);
      marqueeAnimations.get(label)?.cancel();
      marqueeAnimations.delete(label);
      if (active === label) active = null;
    }
  };

  const watch = (label: HTMLElement, deferMeasure = false): boolean => {
    if (watchedLabels.has(label)) return false;
    watchedLabels.add(label);
    labelRefs.add(refFor(label));
    resize.observe(label);
    if (!deferMeasure) {
      syncOverflowMarker(label);
    }
    return true;
  };

  const scan = () => {
    forgetDisconnected();
    if (!isRootVisible(root)) return;
    const newlyWatched: HTMLElement[] = [];
    root.querySelectorAll(SUMMARY_LABEL_SELECTOR).forEach((node) => {
      if (node instanceof HTMLElement && watch(node, true)) {
        newlyWatched.push(node);
      }
    });
    batchSyncOverflowMarkers(newlyWatched);
  };

  const play = (target: EventTarget | null) => {
    const label = conversationSummaryLabel(target);
    if (!label || !root.contains(label) || active === label) return;
    if (active) shiftText(active, 0, !prefersReducedMarquee(active));
    active = label;
    watch(label);
    const overflow = syncOverflowMarker(label);
    shiftText(label, overflow, !prefersReducedMarquee(label));
  };

  const stop = (target: EventTarget | null, next: EventTarget | null) => {
    const label = conversationSummaryLabel(target);
    if (!label || label !== active) return;
    if (conversationSummaryLabel(next) === label) return;
    shiftText(label, 0, !prefersReducedMarquee(label));
    active = null;
  };

  const onOver = (event: Event) => {
    play(event.target);
  };
  const onOut = (event: Event) => {
    const next =
      event instanceof FocusEvent || event instanceof PointerEvent
        ? event.relatedTarget
        : null;
    stop(event.target, next);
  };

  let scanFrame = 0;
  const scheduleScan = () => {
    if (scanFrame !== 0 || !isRootVisible(root)) return;
    const view = root.ownerDocument.defaultView;
    if (!view) {
      scan();
      return;
    }
    scanFrame = view.requestAnimationFrame(() => {
      scanFrame = 0;
      scan();
    });
  };

  scan();
  const mutations = new MutationObserver((records) => {
    if (!isRootVisible(root)) return;
    let shouldScan = false;
    for (const record of records) {
      if (record.type !== 'childList') continue;
      if (
        record.target instanceof HTMLElement &&
        watchedLabels.has(record.target)
      ) {
        pendingResizeRefs.add(refFor(record.target));
      }
      if (!shouldScan) {
        for (const node of record.addedNodes) {
          if (node instanceof HTMLElement) {
            shouldScan = true;
            break;
          }
        }
      }
      if (!shouldScan && record.removedNodes.length > 0 && labelRefs.size > 0) {
        shouldScan = true;
      }
    }
    if (pendingResizeRefs.size > 0 && resizeFrame === 0) {
      const view = root.ownerDocument.defaultView;
      if (view) {
        resizeFrame = view.requestAnimationFrame(flushPendingResizes);
      } else {
        flushPendingResizes();
      }
    }
    if (shouldScan) scheduleScan();
  });
  mutations.observe(root, {
    childList: true,
    subtree: true,
  });
  root.addEventListener('pointerover', onOver);
  root.addEventListener('pointerout', onOut);
  root.addEventListener('focusin', onOver);
  root.addEventListener('focusout', onOut);

  return () => {
    mutations.disconnect();
    resize.disconnect();
    pendingResizeRefs.clear();
    if (scanFrame !== 0) {
      root.ownerDocument.defaultView?.cancelAnimationFrame(scanFrame);
    }
    if (resizeFrame !== 0) {
      root.ownerDocument.defaultView?.cancelAnimationFrame(resizeFrame);
    }
    root.removeEventListener('pointerover', onOver);
    root.removeEventListener('pointerout', onOut);
    root.removeEventListener('focusin', onOver);
    root.removeEventListener('focusout', onOut);
    for (const ref of labelRefs) {
      const label = ref.deref();
      if (!label) continue;
      marqueeAnimations.get(label)?.cancel();
      marqueeAnimations.delete(label);
    }
    labelRefs.clear();
    active = null;
  };
}
