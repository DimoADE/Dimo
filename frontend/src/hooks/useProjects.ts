import { useCallback, useMemo } from 'react';
import { useQuery } from '@tanstack/react-query';
import { usePatchStream } from './useHostPatchStream';
import type { Project } from 'shared/types';
import { dateTimestamp } from '@/utils/date';
import { listedImportedProjects } from '@/lib/importedProject';
import { useBackendTransport } from '@/lib/transport';

type ProjectsState = {
  projects: Record<string, Project>;
};

export interface UseProjectsResult {
  projects: Project[];
  projectsById: Record<string, Project>;
  isLoading: boolean;
  isConnected: boolean;
  error: Error | null;
}

export function useProjects(): UseProjectsResult {
  const transport = useBackendTransport();
  const useSnapshot =
    transport.environment === 'web' ||
    (transport.environment === 'remote-desktop' && !transport.subscribe);
  const initialData = useCallback((): ProjectsState => ({ projects: {} }), []);

  const { data, isConnected, isInitialized, isRetrying, retryCount, error } =
    usePatchStream<ProjectsState>({
      subscribeCommand: 'subscribe_projects_stream',
      eventChannel: 'projects-stream',
      initialData,
      enabled: !useSnapshot,
      shared: true,
    });
  const remoteProjects = useQuery({
    queryKey: ['projects', transport.environment],
    queryFn: async () => {
      const value = await transport.call('get_projects');
      return Array.isArray(value) ? (value as Project[]) : [];
    },
    enabled: useSnapshot,
  });

  const projectsById = useMemo(() => {
    const source = useSnapshot
      ? Object.fromEntries(
          (remoteProjects.data ?? []).map((project) => [project.id, project])
        )
      : (data?.projects ?? {});
    return Object.fromEntries(
      listedImportedProjects(Object.values(source)).map((project) => [
        project.id,
        project,
      ])
    );
  }, [data, useSnapshot, remoteProjects.data]);

  const projects = useMemo(() => {
    return Object.values(projectsById).sort(
      (a, b) => dateTimestamp(b.created_at) - dateTimestamp(a.created_at)
    );
  }, [projectsById]);

  const projectsData = useSnapshot ? remoteProjects.data : data;
  const waitingForInitialRetry =
    !isInitialized && isRetrying && retryCount <= 2;
  const errorObj = useMemo(
    () =>
      useSnapshot
        ? remoteProjects.error instanceof Error
          ? remoteProjects.error
          : null
        : error && !waitingForInitialRetry
          ? new Error(error)
          : null,
    [error, useSnapshot, remoteProjects.error, waitingForInitialRetry]
  );

  return {
    projects: projectsData ? projects : [],
    projectsById,
    isLoading: useSnapshot
      ? remoteProjects.isLoading
      : (!error || waitingForInitialRetry) &&
        (data === undefined || !isInitialized),
    isConnected: useSnapshot ? remoteProjects.isSuccess : isConnected,
    error: errorObj,
  };
}
