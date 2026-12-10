import { useEffect, useRef, useState } from 'react';
import type {
  ProjectSummariesEvent,
  ProjectSummariesSnapshot,
  ProjectSummaryEntry,
} from 'shared/types';
import { backendCall, backendListen } from '@/lib/backendTransport';
import { useBackendCapabilities } from '@/lib/transport/useBackendCapabilities';

export const PROJECT_SUMMARIES_EVENT_CHANNEL = 'projects-stream:summaries';
export const SUBSCRIBE_PROJECT_SUMMARIES_COMMAND =
  'subscribe_project_summaries';

export interface ProjectSummariesStreamState {
  summariesByProjectId: Record<string, ProjectSummaryEntry>;
  isLoading: boolean;
  isSupported: boolean;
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
    if (
      event.updated.length === 0 &&
      event.removedProjectIds.length === 0
    ) {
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

/**
 * Opens ONE aggregated project-summary subscription (`projects-stream:summaries`
 * + `subscribe_project_summaries`) covering every project on the host, replacing
 * N-project `subscribe_project_workspaces_stream` patch_stream fanout.
 *
 * Gracefully reports `isSupported: false` if an older host does not implement
 * `subscribe_project_summaries` (or does not advertise `application.call`),
 * allowing callers to fall back to per-project fetches.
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
    hasSnapshotRef.current = false;
    setIsSupported(true);
    setIsLoading(true);

    const start = async () => {
      try {
        const dispose = await backendListen<ProjectSummariesEvent>(
          PROJECT_SUMMARIES_EVENT_CHANNEL,
          (event) => {
            if (cancelled || !event || typeof event !== 'object') {
              return;
            }
            hasSnapshotRef.current = true;
            setSummariesByProjectId((current) =>
              applyProjectSummariesEvent(current, event)
            );
            setIsLoading(false);
          }
        );

        if (cancelled) {
          dispose();
          return;
        }
        unlisten = dispose;

        const snapshot = await backendCall<ProjectSummariesSnapshot>(
          SUBSCRIBE_PROJECT_SUMMARIES_COMMAND,
          {}
        );

        if (cancelled) {
          return;
        }

        if (snapshot && Array.isArray(snapshot.summaries)) {
          hasSnapshotRef.current = true;
          setSummariesByProjectId(toSummaryMap(snapshot.summaries));
          setIsLoading(false);
        } else {
          // Unexpected / empty response from an incompatible server -> fallback cleanly.
          unlisten?.();
          unlisten = undefined;
          setIsSupported(false);
          setIsLoading(false);
        }
      } catch {
        if (cancelled) {
          return;
        }
        unlisten?.();
        unlisten = undefined;
        if (!hasSnapshotRef.current) {
          setIsSupported(false);
          setIsLoading(false);
        }
      }
    };

    void start();

    return () => {
      cancelled = true;
      unlisten?.();
      unlisten = undefined;
    };
  }, [enabled, explicitlyUnsupportedByCaps]);

  return {
    summariesByProjectId,
    isLoading,
    isSupported: !explicitlyUnsupportedByCaps && isSupported,
  };
}
