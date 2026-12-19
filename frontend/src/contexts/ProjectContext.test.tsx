import { render, screen } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import type { SerializedDockview } from 'dockview-core';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { ProjectLayoutScope, ProjectProvider } from '@/contexts/ProjectContext';
import { useFileTreeStore } from '@/stores/useFileTreeStore';
import { useLayoutStore } from '@/stores/useLayoutStore';

const projectsMock = vi.hoisted(() => ({
  projects: [] as Array<{ id: string; name: string; root_path?: string }>,
  projectsById: {} as Record<
    string,
    { id: string; name: string; root_path?: string }
  >,
}));

vi.mock('@/hooks/useProjects', () => ({
  useProjects: () => ({
    projects: projectsMock.projects,
    projectsById: projectsMock.projectsById,
    isLoading: false,
    isConnected: true,
    error: null,
  }),
}));

interface LayoutObservation {
  projectKey: string;
  hasSerializedLayout: boolean;
}

function LayoutScopeProbe({
  observations,
}: {
  observations: LayoutObservation[];
}) {
  const projectKey = useLayoutStore((state) => state.currentProjectKey);
  const serializedLayout = useLayoutStore((state) => state.serializedLayout);

  observations.push({
    projectKey,
    hasSerializedLayout: serializedLayout !== null,
  });

  return <div data-testid="layout-project-key">{projectKey}</div>;
}

describe('ProjectProvider layout scope', () => {
  beforeEach(() => {
    window.localStorage.clear();
    projectsMock.projects = [];
    projectsMock.projectsById = {};
    useFileTreeStore.setState({
      rootPath: null,
      selectedFilePath: null,
      diffFilePath: null,
      revealTarget: null,
    });
    useLayoutStore.getState().setCurrentProject('previous-project');
    useLayoutStore.getState().resetLayout();
    useLayoutStore.getState().setSerializedLayout({} as SerializedDockview);
  });

  it('keeps chrome mounted while the dockview scope waits for the new project layout', async () => {
    const observations: LayoutObservation[] = [];

    render(
      <MemoryRouter initialEntries={['/local-projects/new-project/sessions']}>
        <ProjectProvider>
          <div data-testid="status-chrome">status</div>
          <ProjectLayoutScope>
            <LayoutScopeProbe observations={observations} />
          </ProjectLayoutScope>
        </ProjectProvider>
      </MemoryRouter>
    );

    expect(screen.getByTestId('status-chrome')).toHaveTextContent('status');
    expect(await screen.findByTestId('layout-project-key')).toHaveTextContent(
      'new-project'
    );
    expect(observations).toEqual([
      {
        projectKey: 'new-project',
        hasSerializedLayout: false,
      },
    ]);
  });

  it('clears and resyncs useFileTreeStore.rootPath immediately when switching projects even without a mounted file tree', async () => {
    const projectA = {
      id: 'project-a',
      name: 'Project A',
      root_path: 'D:/projects/project-a',
    };
    const projectB = {
      id: 'project-b',
      name: 'Project B',
      root_path: 'D:/projects/project-b',
    };
    projectsMock.projects = [projectA, projectB];
    projectsMock.projectsById = {
      'project-a': projectA,
      'project-b': projectB,
    };

    useLayoutStore.getState().setCurrentProject('project-a');
    useFileTreeStore.setState({
      rootPath: 'D:/projects/project-a',
      selectedFilePath: 'D:/projects/project-a/index.html',
      diffFilePath: 'D:/projects/project-a/index.html',
    });

    render(
      <MemoryRouter initialEntries={['/local-projects/project-b/sessions']}>
        <ProjectProvider>
          <div data-testid="project-b-view">B</div>
        </ProjectProvider>
      </MemoryRouter>
    );

    expect(screen.getByTestId('project-b-view')).toBeInTheDocument();
    expect(useFileTreeStore.getState().rootPath).toBe('D:/projects/project-b');
    expect(useFileTreeStore.getState().selectedFilePath).toBeNull();
    expect(useFileTreeStore.getState().diffFilePath).toBeNull();
  });
});
