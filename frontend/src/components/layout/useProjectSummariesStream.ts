import { useEffect, useRef, useState } from 'react';
import type {
  ProjectSummariesEvent,
  ProjectSummariesSnapshot,
  ProjectSummaryEntry,
} from 'shared/types';
import { backendCall, backendListen } from '@/lib/backendTransport';
import { hasElectronDesktopRuntime } from '@/lib/desktopShell';
import { getBackendTransport } from '@/lib/transport/transportRegistry';
import { useBackendCapabilities } from '@/lib/transport/useBackendCapabilities';
import { onWebTransportReconnected } from '@/lib/transport/webTransport';

export const PROJECT_SUMMARIES_EVENT_CHANNEL = 'projects-stream:summaries';
export const SUBSCRIBE_PROJECT_SUMMARIES_COMMAND =
  'subscribe_project_summaries';

const SIDECAR_RESTARTED_EVENT = 'sidecar-restarted';
const BASE_RETRY_DELAY_MS = 500;
const MAX_RETRY_DELAY_MS = 15_000;

export interface ProjectSummariesStreamState {
  summariesByProjectId: Record<string, ProjectSummaryEntry>;
  isLoading: boolean;
  isSupported: boolean;
}

const UNSUPPORTED_COMMAND_CODES = new Set([
  'unknown_command',
  'command_not_found',
  'unimplemented',
  'capability_unimplemented',
  'not_implemented',
]);

export function isUnsupportedProjectSummariesError(error: unknown): boolean {
  if (error && typeof error === 'object' && 'code' in error) {
    const code = (error as { code?: unknown }).code;
    if (
      typeof code === 'string' &&
      UNSUPPORTED_COMMAND_CODES.has(code.toLowerCase())
    ) {
      return true;
    }
  }
  const message =
    error instanceof Error
      ? error.message
      : typeof error === 'string'
        ? error
        : '';
  return /unknown\s+command|command\s+.*not\s+found|not\s+implemented|unimplemented|method\s+not\s+found/i.test(
    message
  );
}

function toSummaryMap(
  entries: readonly ProjectSummaryEntry[]
): Record<string, ProjectSummaryEntry> {
  const next: Record<string, ProjectSummaryEntry> = {};
  for (const entry of entries) {
    next[entry.projectId] = entry;
  }
  return next;
}

export function applyProjectSummariesEvent(
  current: Record<string, ProjectSummaryEntry>,
  event: ProjectSummariesEvent
): Record<string, ProjectSummaryEntry> {
  if (event.kind === 'snapshot') {
    return toSummaryMap(event.summaries);
  }
  if (event.kind === 'delta') {
    if (event.updated.length === 0 && event.removedProjectIds.length === 0) {
      return current;
    }
    const next = { ...current };
    for (const removedId of event.removedProjectIds) {
      delete next[removedId];
    }
    for (const entry of event.updated) {
      next[entry.projectId] = entry;
    }
    return next;
  }
  return current;
}

interface ReconnectableTransport {
  onReconnected?: (listener: () => void) => () => void;
}

/**
 * Opens ONE aggregated project-summary subscription (`projects-stream:summaries`
 * + `subscribe_project_summaries`) covering every project on the host, replacing
 * N-project `subscribe_project_workspaces_stream` patch_stream fanout.
 *
 * - Automatically re-subscribes and refreshes on WebSocket reconnect and
 *   Electron `sidecar-restarted`.
 * - Retries transient startup/network errors with exponential backoff instead
 *   of permanently falling back to N-project fanout.
 * - Only flips `isSupported: false` on explicit unknown-command/unsupported
 *   errors (or missing `application.call` capability).
 */
export function useProjectSummariesStream(
  enabled: boolean
): ProjectSummariesStreamState {
  const { capabilities, loading: capabilitiesLoading } =
    useBackendCapabilities();
  const [summariesByProjectId, setSummariesByProjectId] = useState<
    Record<string, ProjectSummaryEntry>
  >({});
  const [isLoading, setIsLoading] = useState(true);
  const [isSupported, setIsSupported] = useState(true);
  const hasSnapshotRef = useRef(false);

  const explicitlyUnsupportedByCaps =
    !capabilitiesLoading &&
    capabilities !== null &&
    capabilities.size > 0 &&
    !capabilities.has('application.call');

  useEffect(() => {
    if (!enabled) {
      return undefined;
    }
    if (explicitlyUnsupportedByCaps) {
      setIsSupported(false);
      setIsLoading(false);
      return undefined;
    }

    let cancelled = false;
    let unlisten: (() => void) | undefined;
    let retryTimer: ReturnType<typeof setTimeout> | null = null;
    let retryAttempt = 0;
    let runSeq = 0;
    let reconnectQueued = false;
    let permanentlyUnsupported = false;
    hasSnapshotRef.current = false;
    setIsSupported(true);
    setIsLoading(true);

    const clearRetryTimer = () => {
      if (retryTimer !== null) {
        clearTimeout(retryTimer);
        retryTimer = null;
      }
    };

    const disposeStreamListener = () => {
      unlisten?.();
      unlisten = undefined;
    };

    const scheduleRetry = () => {
      if (cancelled || permanentlyUnsupported) {
        return;
      }
      clearRetryTimer();
      const delayMs = Math.min(
        MAX_RETRY_DELAY_MS,
        BASE_RETRY_DELAY_MS * 2 ** Math.min(retryAttempt, 6)
      );
      retryAttempt += 1;
      retryTimer = setTimeout(() => {
        retryTimer = null;
        if (!cancelled && !permanentlyUnsupported) {
          void start();
        }
      }, delayMs);
    };

    const start = async () => {
      const currentSeq = ++runSeq;
      clearRetryTimer();
      disposeStreamListener();

      try {
        const dispose = await backendListen<ProjectSummariesEvent>(
          PROJECT_SUMMARIES_EVENT_CHANNEL,
          (event) => {
            if (
              cancelled ||
              currentSeq !== runSeq ||
              !event ||
              typeof event !== 'object'
            ) {
              return;
            }
            hasSnapshotRef.current = true;
            retryAttempt = 0;
            setSummariesByProjectId((current) =>
              applyProjectSummariesEvent(current, event)
            );
            setIsLoading(false);
          }
        );

        if (cancelled || currentSeq !== runSeq) {
          dispose();
          return;
        }
        unlisten = dispose;

        const snapshot = await backendCall<ProjectSummariesSnapshot>(
          SUBSCRIBE_PROJECT_SUMMARIES_COMMAND,
          {}
        );

        if (cancelled || currentSeq !== runSeq) {
          return;
        }

        if (snapshot && Array.isArray(snapshot.summaries)) {
          hasSnapshotRef.current = true;
          retryAttempt = 0;
          setIsSupported(true);
          setSummariesByProjectId(toSummaryMap(snapshot.summaries));
          setIsLoading(false);
        } else {
          // Unexpected / incompatible response from an older host -> fall back cleanly.
          permanentlyUnsupported = true;
          disposeStreamListener();
          setIsSupported(false);
          setIsLoading(false);
        }
      } catch (error) {
        if (cancelled || currentSeq !== runSeq) {
          return;
        }
        disposeStreamListener();
        if (isUnsupportedProjectSummariesError(error)) {
          permanentlyUnsupported = true;
          if (!hasSnapshotRef.current) {
            setIsSupported(false);
            setIsLoading(false);
          }
          return;
        }
        // Transient startup/network error: keep aggregated mode active and retry with backoff.
        scheduleRetry();
      }
    };

    const triggerResubscribe = (resetUnsupported = false) => {
      if (cancelled) {
        return;
      }
      if (resetUnsupported) {
        permanentlyUnsupported = false;
      } else if (permanentlyUnsupported) {
        return;
      }
      if (reconnectQueued) {
        return;
      }
      reconnectQueued = true;
      queueMicrotask(() => {
        reconnectQueued = false;
        if (cancelled || permanentlyUnsupported) {
          return;
        }
        retryAttempt = 0;
        void start();
      });
    };

    const unsubGlobalReconnect = onWebTransportReconnected(() => {
      triggerResubscribe(false);
    });

    let unsubTransportReconnect: (() => void) | undefined;
    try {
      const transport = getBackendTransport() as ReconnectableTransport;
      if (typeof transport?.onReconnected === 'function') {
        unsubTransportReconnect = transport.onReconnected(() => {
          triggerResubscribe(false);
        });
      }
    } catch {
      // Ignore if registry transport is unavailable in isolated test harnesses.
    }

    let unsubSidecarRestarted: (() => void) | undefined;
    if (
      hasElectronDesktopRuntime() &&
      typeof window !== 'undefined' &&
      typeof window.dimoDesktop?.events?.listen === 'function'
    ) {
      void window.dimoDesktop.events
        .listen(SIDECAR_RESTARTED_EVENT, () => {
          triggerResubscribe(true);
        })
        .then((dispose) => {
          if (cancelled) {
            dispose();
          } else {
            unsubSidecarRestarted = dispose;
          }
        })
        .catch(() => undefined);
    }

    void start();

    return () => {
      cancelled = true;
      runSeq += 1;
      clearRetryTimer();
      disposeStreamListener();
      unsubGlobalReconnect();
      unsubTransportReconnect?.();
      unsubSidecarRestarted?.();
    };
  }, [enabled, explicitlyUnsupportedByCaps]);

  return {
    summariesByProjectId,
    isLoading,
    isSupported: !explicitlyUnsupportedByCaps && isSupported,
  };
}
