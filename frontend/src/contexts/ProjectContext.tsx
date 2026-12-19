import {
  createContext,
  useContext,
  ReactNode,
  useMemo,
  useEffect,
  useLayoutEffect,
  useRef,
} from 'react';
import { useLocation } from 'react-router-dom';
import type { Project } from 'shared/types';
import { useProjects } from '@/hooks/useProjects';
import { APP_NAME } from '@/lib/branding';
import { useFileTreeStore } from '@/stores/useFileTreeStore';
import { useLayoutStore } from '@/stores/useLayoutStore';
import { getProjectScopeKey } from '@/lib/projectScope';

interface ProjectContextValue {
  projectId: string | undefined;
  project: Project | undefined;
  projectsById: Record<string, Project>;
  isLoading: boolean;
  error: Error | null;
  isError: boolean;
}

const ProjectContext = createContext<ProjectContextValue | null>(null);

interface ProjectProviderProps {
  children: ReactNode;
}

export function ProjectProvider({ children }: ProjectProviderProps) {
  const location = useLocation();
  const setCurrentLayoutProject = useLayoutStore(
    (state) => state.setCurrentProject
  );

  // Extract projectId from current route path
  const projectId = useMemo(() => {
    const match = location.pathname.match(/^\/local-projects\/([^/]+)/);
    return match ? match[1] : undefined;
  }, [location.pathname]);
  const layoutProjectKey = getProjectScopeKey(projectId);

  const { projectsById, isLoading, error } = useProjects();
  const project = projectId ? projectsById[projectId] : undefined;
  const projectRootPath = project?.root_path?.trim() || null;
  const prevLayoutProjectKeyRef = useRef<string>(
    useLayoutStore.getState().currentProjectKey
  );

  const value = useMemo(
    () => ({
      projectId,
      project,
      projectsById,
      isLoading,
      error,
      isError: !!error,
    }),
    [projectId, project, projectsById, isLoading, error]
  );

  // Centralized page title management
  useEffect(() => {
    if (project) {
      document.title = `${project.name} | ${APP_NAME}`;
    } else {
      document.title = APP_NAME;
    }
  }, [project]);

  // Swap the persisted Dockview snapshot before paint and keep the shared
  // file-tree root scoped to the active project so switching projects never
  // leaves a hidden or unmounted file tree pointing at the previous project.
  useLayoutEffect(() => {
    const projectChanged = prevLayoutProjectKeyRef.current !== layoutProjectKey;
    prevLayoutProjectKeyRef.current = layoutProjectKey;

    if (projectChanged) {
      useFileTreeStore.setState({
        rootPath: projectRootPath,
        selectedFilePath: null,
        diffFilePath: null,
        revealTarget: null,
      });
    } else if (projectRootPath && !useFileTreeStore.getState().rootPath) {
      useFileTreeStore.getState().setRootPath(projectRootPath);
    }

    setCurrentLayoutProject(layoutProjectKey);
  }, [layoutProjectKey, projectRootPath, setCurrentLayoutProject]);

  return (
    <ProjectContext.Provider value={value}>{children}</ProjectContext.Provider>
  );
}

export function ProjectLayoutScope({ children }: { children: ReactNode }) {
  const { projectId } = useProject();
  const layoutProjectKey = getProjectScopeKey(projectId);
  const currentLayoutProject = useLayoutStore(
    (state) => state.currentProjectKey
  );

  if (currentLayoutProject !== layoutProjectKey) {
    return null;
  }

  return children;
}

export function useOptionalProject(): ProjectContextValue | null {
  return useContext(ProjectContext);
}

export function useProject(): ProjectContextValue {
  const context = useOptionalProject();
  if (!context) {
    throw new Error('useProject must be used within a ProjectProvider');
  }
  return context;
}
