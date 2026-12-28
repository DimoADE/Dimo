import {
  useCallback,
  useLayoutEffect,
  useRef,
  useState,
  type RefObject,
} from 'react';

function readBorderBoxBlockSize(entry?: ResizeObserverEntry): number | null {
  if (!entry?.borderBoxSize) return null;
  const first = Array.isArray(entry.borderBoxSize)
    ? entry.borderBoxSize[0]
    : (entry.borderBoxSize as { blockSize?: number });
  const blockSize = first?.blockSize;
  return typeof blockSize === 'number' && Number.isFinite(blockSize)
    ? blockSize
    : null;
}

function measureUnscaledDockHeight(
  element: HTMLElement,
  entry?: ResizeObserverEntry
): number {
  const borderBoxHeight = readBorderBoxBlockSize(entry);
  if (borderBoxHeight !== null && borderBoxHeight > 0) {
    return Math.ceil(borderBoxHeight);
  }
  if (element.offsetHeight > 0) {
    return Math.ceil(element.offsetHeight);
  }
  const rectHeight = element.getBoundingClientRect().height;
  return Math.max(0, Math.ceil(rectHeight));
}

export function useFloatingComposerInset({
  enabled,
  onInsetChange,
  stageRef,
  cssVarName = '--conv-floating-composer-height',
}: {
  enabled: boolean;
  onInsetChange?: (height: number) => void;
  stageRef?: RefObject<HTMLElement | null>;
  cssVarName?: string;
}) {
  const [height, setHeight] = useState(0);
  const dockElementRef = useRef<HTMLDivElement | null>(null);
  const cleanupObserverRef = useRef<(() => void) | null>(null);
  const heightRef = useRef(0);
  const committedHeightRef = useRef(0);
  const onInsetChangeRef = useRef(onInsetChange);
  onInsetChangeRef.current = onInsetChange;
  const stageRefRef = useRef(stageRef);
  stageRefRef.current = stageRef;
  const hasStageTarget = stageRef !== undefined;
  const enabledRef = useRef(enabled);
  enabledRef.current = enabled;
  const cssVarNameRef = useRef(cssVarName);
  cssVarNameRef.current = cssVarName;
  const hasStageTargetRef = useRef(hasStageTarget);
  hasStageTargetRef.current = hasStageTarget;

  const applyStageCssVar = useCallback((value: number | null) => {
    const stage = stageRefRef.current?.current;
    if (!stage) return;
    if (value === null) {
      stage.style.removeProperty(cssVarNameRef.current);
    } else {
      stage.style.setProperty(cssVarNameRef.current, `${value}px`);
    }
  }, []);

  const measureDock = useCallback(
    (dockElement: HTMLDivElement, entries?: ResizeObserverEntry[]) => {
      const matchedEntry = entries?.find(
        (entry) => entry.target === dockElement
      );
      const next = measureUnscaledDockHeight(dockElement, matchedEntry);
      if (next <= 0 && heightRef.current > 0) {
        // Hidden tabs / keep-alive surfaces transiently report 0 height; keep
        // the last known inset until visible so scroll positions aren't clamped.
        if (hasStageTargetRef.current) {
          applyStageCssVar(heightRef.current);
        }
        return;
      }
      if (hasStageTargetRef.current) {
        applyStageCssVar(next);
        if (next === heightRef.current) return;
        heightRef.current = next;
        committedHeightRef.current = next;
        onInsetChangeRef.current?.(next);
        return;
      }
      if (next === heightRef.current) return;
      heightRef.current = next;
      setHeight(next);
    },
    [applyStageCssVar]
  );

  const attachObserver = useCallback(
    (dockElement: HTMLDivElement | null) => {
      cleanupObserverRef.current?.();
      cleanupObserverRef.current = null;

      if (!enabledRef.current) {
        heightRef.current = 0;
        committedHeightRef.current = 0;
        if (hasStageTargetRef.current) {
          applyStageCssVar(null);
        } else {
          setHeight(0);
        }
        return;
      }

      if (!dockElement) {
        if (hasStageTargetRef.current) {
          applyStageCssVar(heightRef.current);
        }
        return;
      }

      measureDock(dockElement);

      if (typeof ResizeObserver === 'undefined') {
        const handleResize = () => measureDock(dockElement);
        window.addEventListener('resize', handleResize, { passive: true });
        cleanupObserverRef.current = () =>
          window.removeEventListener('resize', handleResize);
        return;
      }

      const observer = new ResizeObserver((entries) => {
        measureDock(dockElement, entries);
      });
      observer.observe(dockElement);
      cleanupObserverRef.current = () => observer.disconnect();
    },
    [applyStageCssVar, measureDock]
  );

  const dockRef = useCallback(
    (node: HTMLDivElement | null) => {
      if (dockElementRef.current === node) return;
      dockElementRef.current = node;
      attachObserver(node);
    },
    [attachObserver]
  );

  useLayoutEffect(() => {
    attachObserver(dockElementRef.current);
    return () => {
      cleanupObserverRef.current?.();
      cleanupObserverRef.current = null;
    };
  }, [attachObserver, cssVarName, enabled, hasStageTarget]);

  useLayoutEffect(() => {
    if (!enabled || hasStageTarget) return;
    if (height === committedHeightRef.current) return;
    committedHeightRef.current = height;
    onInsetChangeRef.current?.(height);
  }, [enabled, hasStageTarget, height]);

  return { dockRef, height };
}
