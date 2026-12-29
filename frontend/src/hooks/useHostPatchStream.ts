import {
  useCallback,
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
} from 'react';
import type { Operation } from 'rfc6902';
import { cloneAndApplyUpsertPatch } from '@/utils/jsonPatch';
import {
  fallbackDesktopTransport,
  getBackendTransport,
} from '@/lib/transport/transportRegistry';
import { useBackendTransport } from '@/lib/transport/BackendTransportProvider';
import type {
  BackendTransport,
  RemoteEvent,
} from '@/lib/transport/backendTransport';
import { STREAM_RECONNECT_EVENT_KIND } from '@/lib/transport/webTransport';
import { randomUUID } from '@/utils/randomUUID';
import type { JsonValue } from 'shared/types';

type HostLogMsg =
  | { JsonPatch: Operation[] }
  | 'Ready'
  | 'Finished'
  | { Stdout: string }
  | { Stderr: string }
  | { SessionId: string }
  | { MessageId: string };

const STREAM_BY_COMMAND: Record<string, string> = {
  subscribe_projects_stream: 'projects',
  subscribe_project_workspaces_stream: 'project_workspaces',
  subscribe_execution_processes_stream: 'execution_processes',
  subscribe_diff_stream: 'diff',
  subscribe_file_tree_stream: 'file_tree',
  subscribe_scratch_stream: 'scratch',
  subscribe_slash_commands_stream: 'slash_commands',
  subscribe_log_stream: 'log',
  subscribe_conversation_stream: 'conversation',
};

const SNAPSHOT_READY_COMMANDS = new Set<string>([
  'subscribe_projects_stream',
  'subscribe_project_workspaces_stream',
  'subscribe_execution_processes_stream',
  'subscribe_scratch_stream',
]);

const INITIAL_SNAPSHOT_TIMEOUT_MS = 8_000;

export interface HostPatchStreamOptions<T> {
  subscribeCommand: string;
  subscribeArgs?: Record<string, unknown>;
  eventChannel: string;
  initialData: () => T;
  enabled?: boolean;
  /**
   * Deduplicate identical `(transport, subscribeCommand, args, eventChannel)`
   * subscriptions across mounted components so late-mounting surfaces (such as
   * the Infinite Canvas) inherit the live snapshot immediately instead of
   * opening a cold duplicate WebSocket stream.
   */
  shared?: boolean;
  deduplicatePatches?: (patches: Operation[]) => Operation[];
  injectInitialEntry?: (data: T) => void;
}

export interface HostPatchStreamResult<T> {
  data: T | undefined;
  isConnected: boolean;
  isInitialized: boolean;
  isRetrying: boolean;
  retryCount: number;
  error: string | null;
  retry: () => void;
}

function asLogMsg(payload: unknown): HostLogMsg | null {
  if (payload === 'Ready' || payload === 'Finished') {
    return payload;
  }
  if (typeof payload === 'object' && payload !== null) {
    return payload as HostLogMsg;
  }
  return null;
}

function extractStreamErrorMessage(err: unknown): string {
  if (err instanceof Error && err.message) {
    return err.message;
  }
  if (typeof err === 'string' && err.length > 0) {
    return err;
  }
  if (
    typeof err === 'object' &&
    err !== null &&
    'message' in err &&
    typeof (err as { message?: unknown }).message === 'string' &&
    (err as { message: string }).message.length > 0
  ) {
    return (err as { message: string }).message;
  }
  return 'Failed to connect';
}

type PatchStreamStateSink<T> = {
  setData: (
    next: T | undefined | ((prev: T | undefined) => T | undefined)
  ) => void;
  setIsConnected: (next: boolean) => void;
  setIsInitialized: (next: boolean) => void;
  setIsRetrying: (next: boolean) => void;
  setRetryCount: (next: number) => void;
  setError: (next: string | null) => void;
};

type PatchStreamConnectionConfig<T extends object> = {
  subscribeCommand: string;
  argsKey: string;
  eventChannel: string;
  getTransport: () => BackendTransport;
  getInitialData: () => T;
  getInjectInitialEntry: () => ((data: T) => void) | undefined;
  getDeduplicatePatches: () =>
    | ((patches: Operation[]) => Operation[])
    | undefined;
};

function startPatchStreamConnection<T extends object>(
  config: PatchStreamConnectionConfig<T>,
  sink: PatchStreamStateSink<T>
): () => void {
  const { subscribeCommand, argsKey, eventChannel } = config;
  const init = config.getInitialData();
  config.getInjectInitialEntry()?.(init);
  let currentData: T | undefined = init;
  let finished = false;
  let initialized = false;
  sink.setIsRetrying(false);
  sink.setRetryCount(0);

  let cancelled = false;
  let pendingOps: Operation[] = [];
  let stagingBase: T | null = null;
  let flushScheduled = false;
  let flushFrameId: number | null = null;
  let hasReceivedReady = false;

  const cancelPendingFlushFrame = () => {
    if (flushFrameId !== null && typeof cancelAnimationFrame === 'function') {
      cancelAnimationFrame(flushFrameId);
    }
    flushFrameId = null;
  };

  const beginDoubleBufferedReset = () => {
    const fresh = config.getInitialData();
    config.getInjectInitialEntry()?.(fresh);
    stagingBase = fresh;
    pendingOps = [];
    cancelPendingFlushFrame();
    flushScheduled = false;
    hasReceivedReady = false;
    finished = false;
  };

  const flushPendingPatches = () => {
    cancelPendingFlushFrame();
    flushScheduled = false;
    if (cancelled || !pendingOps.length) {
      pendingOps = [];
      return;
    }
    const opsToApply = pendingOps;
    pendingOps = [];
    const base = stagingBase ?? currentData;
    if (!base) return;
    try {
      const dedupe = config.getDeduplicatePatches();
      const filtered = dedupe ? dedupe(opsToApply) : opsToApply;
      if (!filtered.length) return;
      const next = cloneAndApplyUpsertPatch(base, filtered);
      stagingBase = null;
      currentData = next;
      sink.setData(next);
      markInitialized();
    } catch (err) {
      console.error('Failed to process patch stream message:', err);
      sink.setError('Failed to process stream update');
    }
  };

  const markInitialized = () => {
    if (!initialized) {
      initialized = true;
      sink.setIsInitialized(true);
    }
    if (currentData !== undefined) {
      const snapshotData = currentData;
      sink.setData((prev) => (prev === undefined ? snapshotData : prev));
    }
  };

  const applyMessage = (payload: unknown) => {
    if (cancelled || finished) return;
    const msg = asLogMsg(payload);
    if (msg == null) return;
    try {
      if (typeof msg === 'object' && msg !== null && 'JsonPatch' in msg) {
        const patches: Operation[] = msg.JsonPatch;
        const dedupe = config.getDeduplicatePatches();
        const filtered = dedupe ? dedupe(patches) : patches;
        if (!filtered.length || (!currentData && !stagingBase)) {
          markInitialized();
          return;
        }
        pendingOps.push(...filtered);
        if (!flushScheduled) {
          flushScheduled = true;
          if (hasReceivedReady && typeof requestAnimationFrame === 'function') {
            flushFrameId = requestAnimationFrame(flushPendingPatches);
          } else {
            queueMicrotask(flushPendingPatches);
          }
        }
        return;
      }
      if (msg === 'Ready') {
        hasReceivedReady = true;
        flushPendingPatches();
        if (stagingBase !== null) {
          currentData = stagingBase;
          stagingBase = null;
          sink.setData(currentData);
        }
        markInitialized();
        return;
      }
      if (msg === 'Finished') {
        flushPendingPatches();
        if (stagingBase !== null) {
          currentData = stagingBase;
          stagingBase = null;
          sink.setData(currentData);
        }
        finished = true;
        markInitialized();
        sink.setIsConnected(false);
      }
    } catch (err) {
      console.error('Failed to process patch stream message:', err);
      sink.setError('Failed to process stream update');
    }
  };

  let iterator: AsyncIterator<RemoteEvent> | undefined;
  let retryTimer: ReturnType<typeof setTimeout> | undefined;
  let clearSnapshotWatchdog = () => {};
  let retryAttempts = 0;

  const scheduleReconnect = () => {
    if (cancelled || finished || retryTimer !== undefined) {
      return;
    }
    const baseDelay = Math.min(1000 * 2 ** retryAttempts, 10_000);
    const delay = Math.round(baseDelay * (0.75 + Math.random() * 0.5));
    retryAttempts += 1;
    sink.setRetryCount(retryAttempts);
    sink.setIsRetrying(true);
    retryTimer = setTimeout(() => {
      retryTimer = undefined;
      if (!cancelled && !finished) {
        sink.setIsRetrying(false);
        void setup(true);
      }
    }, delay);
  };

  const setup = async (isReconnect = false) => {
    if (cancelled || finished) {
      return;
    }
    const transport = config.getTransport();
    const stream = STREAM_BY_COMMAND[subscribeCommand];
    if (!stream || !transport.subscribe) {
      sink.setIsConnected(false);
      sink.setIsRetrying(false);
      sink.setError(`patch stream ${subscribeCommand} is not available`);
      return;
    }
    if (isReconnect) {
      if (initialized) {
        // Double-buffered reset: keep rendering previous data until the first
        // fresh snapshot patch or Ready arrives, then atomically replace.
        beginDoubleBufferedReset();
      } else {
        const nextInit = config.getInitialData();
        config.getInjectInitialEntry()?.(nextInit);
        currentData = nextInit;
        finished = false;
        initialized = false;
        pendingOps = [];
        stagingBase = null;
      }
    }
    const args = (argsKey ? JSON.parse(argsKey) : {}) as JsonValue;
    let currentIterator: AsyncIterator<RemoteEvent> | undefined;
    try {
      const subscription = transport.subscribe({
        subscription_id: randomUUID(),
        resource: 'patch_stream',
        stream,
        args,
      });
      currentIterator = subscription[Symbol.asyncIterator]();
      iterator = currentIterator;
      if (cancelled) {
        void currentIterator.return?.();
        return;
      }
      sink.setIsConnected(true);
      sink.setError(null);
      let sawMessage = false;
      let timedOutWaitingForSnapshot = false;

      const waitForNextEvent = async (): Promise<
        IteratorResult<RemoteEvent> | 'snapshot_timeout'
      > => {
        if (
          (initialized && stagingBase === null) ||
          !SNAPSHOT_READY_COMMANDS.has(subscribeCommand)
        ) {
          return currentIterator!.next();
        }
        return new Promise<IteratorResult<RemoteEvent> | 'snapshot_timeout'>(
          (resolve, reject) => {
            const timer = setTimeout(() => {
              resolve('snapshot_timeout');
            }, INITIAL_SNAPSHOT_TIMEOUT_MS);
            clearSnapshotWatchdog = () => {
              clearTimeout(timer);
            };
            currentIterator!.next().then(
              (res) => {
                clearTimeout(timer);
                resolve(res);
              },
              (err) => {
                clearTimeout(timer);
                reject(err);
              }
            );
          }
        );
      };

      while (!cancelled) {
        const next = await waitForNextEvent();
        if (next === 'snapshot_timeout') {
          timedOutWaitingForSnapshot = true;
          break;
        }
        if (next.done || cancelled) break;
        if (!sawMessage) {
          sawMessage = true;
          retryAttempts = 0;
          sink.setRetryCount(0);
          sink.setIsRetrying(false);
        }
        const event = next.value as RemoteEvent;
        if (event.kind === STREAM_RECONNECT_EVENT_KIND) {
          beginDoubleBufferedReset();
          continue;
        }
        applyMessage(event.payload);
      }
      if (!cancelled && !finished) {
        sink.setError(
          timedOutWaitingForSnapshot
            ? 'Timed out waiting for initial stream snapshot'
            : 'Stream disconnected unexpectedly'
        );
        scheduleReconnect();
      }
    } catch (err) {
      if (!cancelled) {
        console.error(`Failed to subscribe to ${eventChannel}:`, err);
        sink.setError(extractStreamErrorMessage(err));
        const retryable =
          typeof err === 'object' && err !== null && 'retryable' in err
            ? (err as { retryable?: unknown }).retryable !== false
            : true;
        if (retryable) {
          scheduleReconnect();
        } else {
          sink.setIsRetrying(false);
        }
      }
    } finally {
      clearSnapshotWatchdog();
      void currentIterator?.return?.();
      if (iterator === currentIterator) {
        iterator = undefined;
      }
      if (!cancelled) {
        sink.setIsConnected(false);
      }
    }
  };

  void setup(false);

  return () => {
    cancelled = true;
    cancelPendingFlushFrame();
    hasReceivedReady = false;
    clearSnapshotWatchdog();
    if (retryTimer !== undefined) {
      clearTimeout(retryTimer);
      retryTimer = undefined;
    }
    void iterator?.return?.();
    currentData = undefined;
    finished = false;
    initialized = false;
    sink.setData(undefined);
    sink.setIsInitialized(false);
    sink.setIsConnected(false);
    sink.setIsRetrying(false);
    sink.setRetryCount(0);
  };
}

const NOOP = () => {};
const NOOP_SUBSCRIBE = () => NOOP;

const DISABLED_PATCH_STREAM_SNAPSHOT: HostPatchStreamResult<never> = {
  data: undefined,
  isConnected: false,
  isInitialized: false,
  isRetrying: false,
  retryCount: 0,
  error: null,
  retry: NOOP,
};

type SharedPatchStreamEntry<T extends object> = {
  getSnapshot: () => HostPatchStreamResult<T>;
  subscribe: (listener: () => void) => () => void;
};

const sharedPatchStreamsByTransport = new WeakMap<
  BackendTransport,
  Map<string, SharedPatchStreamEntry<object>>
>();

function createSharedPatchStreamEntry<T extends object>(
  config: PatchStreamConnectionConfig<T>,
  onEmpty: () => void
): SharedPatchStreamEntry<T> {
  const listeners = new Set<() => void>();
  let stopConnection: (() => void) | null = null;
  let notifyQueued = false;

  const retry = () => {
    if (listeners.size === 0) return;
    if (stopConnection) {
      const stop = stopConnection;
      stopConnection = null;
      stop();
    }
    stopConnection = startPatchStreamConnection(config, sink);
  };

  let snapshot: HostPatchStreamResult<T> = {
    data: undefined,
    isConnected: false,
    isInitialized: false,
    isRetrying: false,
    retryCount: 0,
    error: null,
    retry,
  };

  const emit = () => {
    if (notifyQueued) return;
    notifyQueued = true;
    try {
      for (const listener of Array.from(listeners)) {
        listener();
      }
    } finally {
      notifyQueued = false;
    }
  };

  const update = <K extends keyof Omit<HostPatchStreamResult<T>, 'retry'>>(
    key: K,
    value: HostPatchStreamResult<T>[K]
  ) => {
    if (Object.is(snapshot[key], value)) return;
    snapshot = { ...snapshot, [key]: value };
    emit();
  };

  const sink: PatchStreamStateSink<T> = {
    setData: (next) => {
      const resolved =
        typeof next === 'function'
          ? (next as (prev: T | undefined) => T | undefined)(snapshot.data)
          : next;
      update('data', resolved);
    },
    setIsConnected: (next) => update('isConnected', next),
    setIsInitialized: (next) => update('isInitialized', next),
    setIsRetrying: (next) => update('isRetrying', next),
    setRetryCount: (next) => update('retryCount', next),
    setError: (next) => update('error', next),
  };

  return {
    getSnapshot: () => snapshot,
    subscribe: (listener) => {
      listeners.add(listener);
      if (!stopConnection) {
        stopConnection = startPatchStreamConnection(config, sink);
      }
      return () => {
        listeners.delete(listener);
        if (listeners.size === 0) {
          if (stopConnection) {
            const stop = stopConnection;
            stopConnection = null;
            stop();
          }
          onEmpty();
        }
      };
    },
  };
}

function getSharedPatchStreamSnapshot<T extends object>(
  transport: BackendTransport | null,
  sharedKey: string | null
): HostPatchStreamResult<T> {
  if (!transport || !sharedKey) {
    return DISABLED_PATCH_STREAM_SNAPSHOT as HostPatchStreamResult<T>;
  }
  const entry = sharedPatchStreamsByTransport.get(transport)?.get(sharedKey) as
    | SharedPatchStreamEntry<T>
    | undefined;
  return entry
    ? entry.getSnapshot()
    : (DISABLED_PATCH_STREAM_SNAPSHOT as HostPatchStreamResult<T>);
}

export const usePatchStream = <T extends object>(
  options: HostPatchStreamOptions<T>
): HostPatchStreamResult<T> => {
  const {
    subscribeCommand,
    subscribeArgs,
    eventChannel,
    initialData,
    enabled = true,
    shared = false,
    deduplicatePatches,
    injectInitialEntry,
  } = options;

  const [data, setData] = useState<T | undefined>(undefined);
  const [isConnected, setIsConnected] = useState(false);
  const [isInitialized, setIsInitialized] = useState(false);
  const [isRetrying, setIsRetrying] = useState(false);
  const [retryCount, setRetryCount] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const [retryNonce, setRetryNonce] = useState(0);
  const initialDataRef = useRef(initialData);
  initialDataRef.current = initialData;
  const injectInitialEntryRef = useRef(injectInitialEntry);
  injectInitialEntryRef.current = injectInitialEntry;
  const deduplicatePatchesRef = useRef(deduplicatePatches);
  deduplicatePatchesRef.current = deduplicatePatches;
  const argsKey = subscribeArgs ? JSON.stringify(subscribeArgs) : '';

  const retry = useCallback(() => {
    setRetryNonce((current) => current + 1);
  }, []);

  const contextTransport = useBackendTransport();
  const sharedKey =
    shared && enabled
      ? `${subscribeCommand}\0${argsKey}\0${eventChannel}`
      : null;
  const sharedTransport = sharedKey
    ? contextTransport !== fallbackDesktopTransport
      ? contextTransport
      : getBackendTransport()
    : null;

  const subscribeShared = useCallback(
    (listener: () => void) => {
      if (!sharedTransport || !sharedKey) {
        return NOOP_SUBSCRIBE();
      }
      let map = sharedPatchStreamsByTransport.get(sharedTransport);
      if (!map) {
        map = new Map();
        sharedPatchStreamsByTransport.set(sharedTransport, map);
      }
      let entry = map.get(sharedKey) as SharedPatchStreamEntry<T> | undefined;
      if (!entry) {
        const created = createSharedPatchStreamEntry<T>(
          {
            subscribeCommand,
            argsKey,
            eventChannel,
            getTransport: () => sharedTransport,
            getInitialData: () => initialDataRef.current(),
            getInjectInitialEntry: () => injectInitialEntryRef.current,
            getDeduplicatePatches: () => deduplicatePatchesRef.current,
          },
          () => {
            const currentMap =
              sharedPatchStreamsByTransport.get(sharedTransport);
            if (currentMap?.get(sharedKey) === created) {
              currentMap.delete(sharedKey);
            }
          }
        );
        entry = created;
        map.set(
          sharedKey,
          created as unknown as SharedPatchStreamEntry<object>
        );
      }
      return entry.subscribe(listener);
    },
    [argsKey, eventChannel, sharedKey, sharedTransport, subscribeCommand]
  );

  const getSharedSnapshot = useCallback(
    () => getSharedPatchStreamSnapshot<T>(sharedTransport, sharedKey),
    [sharedKey, sharedTransport]
  );

  const sharedSnapshot = useSyncExternalStore(
    subscribeShared,
    getSharedSnapshot,
    getSharedSnapshot
  );

  const localEnabled = enabled && !shared;

  useEffect(() => {
    if (!localEnabled) {
      setData(undefined);
      setIsConnected(false);
      setIsInitialized(false);
      setIsRetrying(false);
      setRetryCount(0);
      setError(null);
      return;
    }

    return startPatchStreamConnection<T>(
      {
        subscribeCommand,
        argsKey,
        eventChannel,
        getTransport: getBackendTransport,
        getInitialData: () => initialDataRef.current(),
        getInjectInitialEntry: () => injectInitialEntryRef.current,
        getDeduplicatePatches: () => deduplicatePatchesRef.current,
      },
      {
        setData,
        setIsConnected,
        setIsInitialized,
        setIsRetrying,
        setRetryCount,
        setError,
      }
    );
  }, [subscribeCommand, argsKey, eventChannel, localEnabled, retryNonce]);

  if (shared) {
    return sharedSnapshot;
  }

  return {
    data,
    isConnected,
    isInitialized,
    isRetrying,
    retryCount,
    error,
    retry,
  };
};
