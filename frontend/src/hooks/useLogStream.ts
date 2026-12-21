import { useEffect, useState, useRef } from 'react';
import type { PatchType } from 'shared/types';
import { getBackendTransport } from '@/lib/transport/transportRegistry';
import type { RemoteEvent } from '@/lib/transport/backendTransport';
import { STREAM_RECONNECT_EVENT_KIND } from '@/lib/transport/webTransportSupport';
import { randomUUID } from '@/utils/randomUUID';

type LogEntry = Extract<PatchType, { type: 'STDOUT' } | { type: 'STDERR' }>;

interface UseLogStreamResult {
  logs: LogEntry[];
  error: string | null;
}

// Host log stream event payload shape (matches Rust LogMsg enum with serde default tagging)
type HostLogMsg =
  | { Stdout: string }
  | { Stderr: string }
  | { JsonPatch: Array<{ value?: PatchType }> }
  | 'Ready'
  | 'Finished';

// Cap retained log entries so a long-running process can't grow the array (and
// its per-append copy cost) without bound; keep the most recent N.
const MAX_LOG_ENTRIES = 5000;

function appendCappedLogs(prev: LogEntry[], next: LogEntry[]): LogEntry[] {
  const merged = [...prev, ...next];
  return merged.length > MAX_LOG_ENTRIES
    ? merged.slice(merged.length - MAX_LOG_ENTRIES)
    : merged;
}

export const useLogStream = (processId: string): UseLogStreamResult => {
  const [logs, setLogs] = useState<LogEntry[]>([]);
  const [error, setError] = useState<string | null>(null);
  const currentProcessIdRef = useRef<string>(processId);

  useEffect(() => {
    if (!processId) {
      return;
    }

    currentProcessIdRef.current = processId;
    setLogs([]);
    setError(null);

    let cancelled = false;
    let iterator: AsyncIterator<RemoteEvent> | undefined;
    let pendingEntries: LogEntry[] = [];
    let flushFrame: number | null = null;

    const flushPending = () => {
      flushFrame = null;
      if (cancelled || currentProcessIdRef.current !== processId) {
        pendingEntries = [];
        return;
      }
      if (pendingEntries.length === 0) return;
      const batch = pendingEntries;
      pendingEntries = [];
      setLogs((prev) => appendCappedLogs(prev, batch));
    };

    const enqueueEntries = (entries: LogEntry[]) => {
      if (entries.length === 0) return;
      pendingEntries.push(...entries);
      if (pendingEntries.length > MAX_LOG_ENTRIES) {
        pendingEntries = pendingEntries.slice(
          pendingEntries.length - MAX_LOG_ENTRIES
        );
      }
      if (flushFrame == null) {
        if (typeof requestAnimationFrame === 'function') {
          flushFrame = requestAnimationFrame(flushPending);
        } else {
          flushPending();
        }
      }
    };

    const applyMessage = (raw: unknown) => {
      if (cancelled || currentProcessIdRef.current !== processId) return;
      const msg = raw as HostLogMsg;
      try {
        if (typeof msg === 'object' && msg !== null && 'Stdout' in msg) {
          enqueueEntries([{ type: 'STDOUT', content: msg.Stdout }]);
          return;
        }

        if (typeof msg === 'object' && msg !== null && 'Stderr' in msg) {
          enqueueEntries([{ type: 'STDERR', content: msg.Stderr }]);
          return;
        }

        if (typeof msg === 'object' && msg !== null && 'JsonPatch' in msg) {
          const patches = msg.JsonPatch;
          const newEntries: LogEntry[] = [];
          for (const patch of patches) {
            const value = patch?.value;
            if (!value || !value.type) continue;
            if (value.type === 'STDOUT' || value.type === 'STDERR') {
              newEntries.push({
                type: value.type,
                content: value.content,
              });
            }
          }
          enqueueEntries(newEntries);
          return;
        }

        if (msg === 'Finished') {
          if (
            flushFrame != null &&
            typeof cancelAnimationFrame === 'function'
          ) {
            cancelAnimationFrame(flushFrame);
          }
          flushPending();
        }
      } catch (err) {
        console.error('Failed to process log stream event:', err);
      }
    };

    let retryTimer: ReturnType<typeof setTimeout> | null = null;

    const setup = async () => {
      const transport = getBackendTransport();
      if (!transport.subscribe) {
        setError('patch stream subscribe_log_stream is not available');
        return;
      }
      let retryAttempt = 0;
      let finished = false;
      while (!cancelled && !finished) {
        try {
          const subscription = transport.subscribe({
            subscription_id: randomUUID(),
            resource: 'patch_stream',
            stream: 'log',
            args: { processId },
          });
          iterator = subscription[Symbol.asyncIterator]();
          if (cancelled) {
            void iterator.return?.();
            return;
          }
          setError(null);
          while (!cancelled) {
            const next = await iterator.next();
            if (next.done || cancelled) break;
            retryAttempt = 0;
            const event = next.value as RemoteEvent;
            if (event.kind === STREAM_RECONNECT_EVENT_KIND) {
              setLogs([]);
              continue;
            }
            const payload = event.payload;
            applyMessage(payload);
            if (payload === 'Finished') {
              finished = true;
              break;
            }
          }
        } catch (err) {
          if (cancelled) break;
          const retryable =
            typeof err === 'object' &&
            err !== null &&
            'retryable' in err &&
            Boolean((err as { retryable?: unknown }).retryable);
          if (!retryable) {
            console.error('Failed to subscribe to log stream:', err);
            setError(err instanceof Error ? err.message : 'Failed to connect');
            break;
          }
        } finally {
          void iterator?.return?.();
          iterator = undefined;
        }
        if (cancelled || finished) break;
        const delayMs = Math.min(2000, 150 * 2 ** retryAttempt);
        retryAttempt += 1;
        await new Promise<void>((resolve) => {
          retryTimer = setTimeout(() => {
            retryTimer = null;
            resolve();
          }, delayMs);
        });
        if (!cancelled) {
          setLogs([]);
        }
      }
    };

    void setup();

    return () => {
      cancelled = true;
      if (retryTimer !== null) {
        clearTimeout(retryTimer);
        retryTimer = null;
      }
      if (flushFrame != null && typeof cancelAnimationFrame === 'function') {
        cancelAnimationFrame(flushFrame);
        flushFrame = null;
      }
      pendingEntries = [];
      void iterator?.return?.();
    };
  }, [processId]);

  return { logs, error };
};
