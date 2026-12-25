import { useRef, useEffect } from 'react';

/**
 * Returns a debounced version of the callback that delays invocation
 * until after `delay` milliseconds have elapsed since the last call.
 * Also returns a cancel function to clear any pending invocation.
 */
export function useDebouncedCallback<Args extends unknown[]>(
  callback: (...args: Args) => void,
  delay: number
): {
  debounced: (...args: Args) => void;
  cancel: () => void;
  flush: () => void;
} {
  const timeoutRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pendingArgsRef = useRef<Args | null>(null);
  const callbackRef = useRef(callback);
  const delayRef = useRef(delay);

  // Keep callback ref up to date
  useEffect(() => {
    callbackRef.current = callback;
  }, [callback]);

  // Keep delay ref up to date: the stable debounced closure below captured the
  // first render's `delay`, so without this a changed delay never takes effect.
  useEffect(() => {
    delayRef.current = delay;
  }, [delay]);

  // Cleanup on unmount
  useEffect(() => {
    return () => {
      if (timeoutRef.current) {
        clearTimeout(timeoutRef.current);
        timeoutRef.current = null;
      }
      pendingArgsRef.current = null;
    };
  }, []);

  // Return stable function reference
  const debouncedRef = useRef((...args: Args) => {
    if (timeoutRef.current) {
      clearTimeout(timeoutRef.current);
    }
    pendingArgsRef.current = args;
    timeoutRef.current = setTimeout(() => {
      timeoutRef.current = null;
      const latestArgs = pendingArgsRef.current;
      pendingArgsRef.current = null;
      if (latestArgs) {
        callbackRef.current(...latestArgs);
      }
    }, delayRef.current);
  });

  // Cancel function to clear pending timeout
  const cancelRef = useRef(() => {
    if (timeoutRef.current) {
      clearTimeout(timeoutRef.current);
      timeoutRef.current = null;
    }
    pendingArgsRef.current = null;
  });

  // Flush pending invocation immediately when leaving a view or switching target
  const flushRef = useRef(() => {
    if (!timeoutRef.current || !pendingArgsRef.current) return;
    clearTimeout(timeoutRef.current);
    timeoutRef.current = null;
    const latestArgs = pendingArgsRef.current;
    pendingArgsRef.current = null;
    callbackRef.current(...latestArgs);
  });

  return {
    debounced: debouncedRef.current,
    cancel: cancelRef.current,
    flush: flushRef.current,
  };
}
