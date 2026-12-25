import { useCallback, useLayoutEffect, useMemo } from 'react';
import type { Workspace, WorkspaceWithStatus } from 'shared/types';
import { useBackendTransport } from '@/lib/transport/BackendTransportProvider';
import type { BackendTransport } from '@/lib/transport/backendTransport';
import {
  fallbackDesktopTransport,
  getBackendTransport,
} from '@/lib/transport/transportRegistry';
import { usePatchStream } from './useHostPatchStream';
import { dateTimestamp } from '@/utils/date';

type ProjectWorkspacesState = {
  workspaces: Record<string, WorkspaceWithStatus>;
};

const MAX_CACHED_PROJECT_WORKSPACES = 50;
const cachedProjectWorkspacesByTransport = new WeakMap<
  BackendTransport,
  Map<string, ProjectWorkspacesState>
>();

function readCachedProjectWorkspaces(
  transport: BackendTransport,
  projectId: string
): ProjectWorkspacesState | undefined {
  if (!projectId) return undefined;
  return cachedProjectWorkspacesByTransport.get(transport)?.get(projectId);
}

function writeCachedProjectWorkspaces(
  transport: BackendTransport,
  projectId: string,
  state: ProjectWorkspacesState
): void {
  if (!projectId) return;
  let cache = cachedProjectWorkspacesByTransport.get(transport);
  if (!cache) {
    cache = new Map();
    cachedProjectWorkspacesByTransport.set(transport, cache);
  }
  if (cache.has(projectId)) {
    cache.delete(projectId);
  }
  cache.set(projectId, state);
  while (cache.size > MAX_CACHED_PROJECT_WORKSPACES) {
    const oldestKey = cache.keys().next().value;
    if (oldestKey === undefined) break;
    cache.delete(oldestKey);
  }
}

export interface UseProjectWorkspacesStreamResult {
  workspaces: Workspace[];
  workspacesWithStatus: WorkspaceWithStatus[];
  workspacesById: Record<string, Workspace>;
  isLoading: boolean;
  isConnected: boolean;
  error: string | null;
}

export function useProjectWorkspacesStream(
  projectId: string
): UseProjectWorkspacesStreamResult {
  const contextTransport = useBackendTransport();
  const activeTransport =
    contextTransport !== fallbackDesktopTransport
      ? contextTransport
      : getBackendTransport();

  const subscribeArgs = useMemo(() => ({ projectId }), [projectId]);
  const initialData = useCallback(
    (): ProjectWorkspacesState => ({ workspaces: {} }),
    []
  );

  const { data, isConnected, isInitialized, error } =
    usePatchStream<ProjectWorkspacesState>({
      subscribeCommand: 'subscribe_project_workspaces_stream',
      subscribeArgs,
      eventChannel: `project-workspaces-stream:${projectId}`,
      initialData,
      enabled: !!projectId,
      shared: true,
    });

  useLayoutEffect(() => {
    if (projectId && isInitialized && data !== undefined) {
      writeCachedProjectWorkspaces(activeTransport, projectId, data);
    }
  }, [activeTransport, data, isInitialized, projectId]);

  const cachedData =
    projectId && !isInitialized
      ? readCachedProjectWorkspaces(activeTransport, projectId)
      : undefined;
  const effectiveData = isInitialized ? data : (data ?? cachedData);

  const workspacesWithStatus = useMemo(
    () =>
      Object.values(effectiveData?.workspaces ?? {}).sort(
        (left, right) =>
          dateTimestamp(right.updated_at) - dateTimestamp(left.updated_at)
      ),
    [effectiveData?.workspaces]
  );

  const workspaces = useMemo(
    () =>
      workspacesWithStatus.map(
        ({ is_running: _isRunning, is_errored: _isErrored, ...workspace }) =>
          workspace
      ),
    [workspacesWithStatus]
  );

  const workspacesById = useMemo(
    () =>
      workspaces.reduce<Record<string, Workspace>>((accumulator, workspace) => {
        accumulator[workspace.id] = workspace;
        return accumulator;
      }, {}),
    [workspaces]
  );

  return {
    workspaces,
    workspacesWithStatus,
    workspacesById,
    isLoading: !isInitialized && !error && cachedData === undefined,
    isConnected,
    error,
  };
}
