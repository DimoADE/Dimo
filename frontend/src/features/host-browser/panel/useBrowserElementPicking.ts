import { useEffect, useRef, useState, type MutableRefObject } from 'react';
import { hasElectronDesktopRuntime } from '@/lib/desktopShell';
import { getInvokeErrorMessage } from '@/lib/errors';
import {
  attachPickedBrowserElementImage,
  setPickedBrowserElementImagePromise,
} from '../browserElementRack';
import {
  capturePickedElementImage,
  pickFingerprint,
  stagePickedElement,
} from './browserHelpers';
import type {
  BrowserDispatchFn,
  BrowserHostEvent,
  FreezePayload,
} from './types';

interface UseBrowserElementPickingOptions {
  dispatch: BrowserDispatchFn;
  dispatchRef: MutableRefObject<BrowserDispatchFn>;
  tabIdRef: MutableRefObject<string | null>;
  setError: (error: string | null) => void;
}

export function useBrowserElementPicking({
  dispatch,
  dispatchRef,
  tabIdRef,
  setError,
}: UseBrowserElementPickingOptions) {
  const [picking, setPicking] = useState(false);
  const pickingRef = useRef(false);
  const seenPickKeysRef = useRef(new Set<string>());
  const pickHandoffRef = useRef(Promise.resolve());
  const acceptPickedElementRef = useRef<
    (payload: BrowserHostEvent['payload']) => void
  >(() => {});

  const stopPicking = () => {
    pickingRef.current = false;
    setPicking(false);
    seenPickKeysRef.current.clear();
  };

  const acceptPickedElement = (payload: BrowserHostEvent['payload']) => {
    if (payload?.cancelled) {
      stopPicking();
      return;
    }
    if (!pickingRef.current) return;
    const key = pickFingerprint(payload);
    if (key) {
      if (seenPickKeysRef.current.has(key)) return;
      seenPickKeysRef.current.add(key);
    }
    const tabId = tabIdRef.current;
    const stagedId = stagePickedElement(payload, tabId);
    const imageTask = pickHandoffRef.current
      .then(() =>
        capturePickedElementImage(
          payload,
          () =>
            tabId
              ? (dispatchRef.current('surface.freeze', {
                  tabId,
                }) as Promise<FreezePayload | null>)
              : Promise.resolve(null),
          async (hidden) => {
            if (!tabId) return;
            if (!hidden && !pickingRef.current) return;
            await dispatchRef.current('pick.cloak', { tabId, hidden });
          }
        )
      )
      .then((file) => {
        if (file) {
          attachPickedBrowserElementImage(stagedId, file);
        }
        return file;
      })
      .catch(() => null);
    setPickedBrowserElementImagePromise(stagedId, imageTask);
    pickHandoffRef.current = imageTask.then(() => undefined);
  };
  acceptPickedElementRef.current = acceptPickedElement;

  const togglePick = () => {
    const tabId = tabIdRef.current;
    if (!tabId) return;
    if (pickingRef.current) {
      stopPicking();
      void dispatch('pick.cancel', { tabId });
      return;
    }
    pickingRef.current = true;
    seenPickKeysRef.current.clear();
    setPicking(true);
    void dispatch('pick.start', { tabId }).catch((cause: unknown) => {
      stopPicking();
      setError(getInvokeErrorMessage(cause));
    });
  };

  useEffect(() => {
    if (!picking) return undefined;
    // Electron main pushes `pick` events immediately via `console-message` ->
    // `useBrowserHostEvents`, so a relaxed non-overlapping fallback poll is
    // plenty there; WebUI/non-Electron relies on `pick.take` polling.
    const pollIntervalMs = hasElectronDesktopRuntime() ? 500 : 150;
    let cancelled = false;
    let timer: number | null = null;

    const scheduleNext = () => {
      if (cancelled || !pickingRef.current) return;
      timer = window.setTimeout(runPoll, pollIntervalMs);
    };

    const runPoll = () => {
      timer = null;
      if (cancelled || !pickingRef.current) return;
      const tabId = tabIdRef.current;
      if (!tabId) {
        scheduleNext();
        return;
      }
      void dispatch('pick.take', { tabId })
        .then((result) => {
          if (cancelled || !pickingRef.current) return;
          const messages = (result as { messages?: unknown[] })?.messages;
          if (!Array.isArray(messages)) return;
          for (const message of messages) {
            let parsed: {
              kind?: string;
              payload?: BrowserHostEvent['payload'];
            } | null = null;
            try {
              parsed =
                typeof message === 'string'
                  ? (JSON.parse(message) as {
                      kind?: string;
                      payload?: BrowserHostEvent['payload'];
                    })
                  : (message as {
                      kind?: string;
                      payload?: BrowserHostEvent['payload'];
                    });
            } catch {
              continue;
            }
            if (parsed?.kind !== 'pick') continue;
            acceptPickedElementRef.current(parsed.payload);
          }
        })
        .catch(() => undefined)
        .finally(() => {
          scheduleNext();
        });
    };

    scheduleNext();
    return () => {
      cancelled = true;
      if (timer !== null) {
        window.clearTimeout(timer);
        timer = null;
      }
    };
  }, [dispatch, picking, tabIdRef]);

  useEffect(() => {
    return () => {
      pickingRef.current = false;
    };
  }, []);

  return {
    picking,
    acceptPickedElement,
    togglePick,
  };
}
