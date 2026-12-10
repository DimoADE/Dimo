import { act, render, waitFor } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ProjectSummariesEvent } from 'shared/types';
import { useWindowProjectsStore } from '@/stores/useWindowProjectsStore';
import {
  PROJECT_SUMMARIES_EVENT_CHANNEL,
  SUBSCRIBE_PROJECT_SUMMARIES_COMMAND,
} from './useProjectSummariesStream';

const {
  backendCallMock,
  backendListenMock,
  useKanbanProjectSessionsMock,
  mockProjects,
  mockCapabilities,
} = vi.hoisted(() => ({
  backendCallMock: vi.fn(),
  backendListenMock: vi.fn(),
  useKanbanProjectSessionsMock: vi.fn(),
  mockProjects: [
    { id: 'proj-1', name: 'Alpha' },
    { id: 'proj-2', name: 'Beta' },
    { id: 'proj-3', name: 'Gamma' },
    { id: 'proj-4', name: 'Delta' },
    { id: 'proj-5', name: 'Epsilon' },
  ],
  mockCapabilities: {
    capabilities: new Set(['application.call', 'conversation.read']),
    loading: false,
    error: null,
    supports: (cap: string) =>
      cap === 'application.call' || cap === 'conversation.read',
  },
}));

vi.mock('@/lib/backendTransport', () => ({
  backendCall: backendCallMock,
  backendListen: backendListenMock,
}));

vi.mock('@/lib/transport/useBackendCapabilities', () => ({
  useBackendCapabilities: () => mockCapabilities,
}));

vi.mock('@/contexts/ProjectContext', () => ({
  useProject: () => ({ projectId: 'proj-1' }),
}));

vi.mock('@/hooks/useProjects', () => ({
  useProjects: () => ({
    projects: mockProjects,
    projectsById: Object.fromEntries(
      mockProjects.map((project) => [project.id, project])
    ),
    isLoading: false,
  }),
}));

vi.mock('@/hooks/useKanbanProjectSessions', () => ({
  useKanbanProjectSessions: useKanbanProjectSessionsMock,
}));

vi.mock('@/components/ConfigProvider', () => ({
  useUserSystem: () => ({ config: null }),
}));

vi.mock('@/hooks/useOpenProjectSession', () => ({
  useOpenProjectSession: () => vi.fn(),
}));

vi.mock('@/lib/desktopShell', () => ({
  getDesktopShell: () => ({ invoke: vi.fn().mockResolvedValue(null) }),
  hasElectronDesktopRuntime: () => false,
}));

import { ProjectWindowManager } from './ProjectWindowManager';

describe('ProjectWindowManager aggregated project_summary_stream', () => {
  const listenersByChannel = new Map<string, Array<(payload: unknown) => void>>();

  beforeEach(() => {
    vi.clearAllMocks();
    listenersByChannel.clear();
    useWindowProjectsStore.getState().resetProjectWindowState();
    useWindowProjectsStore.getState().setRailVisible(true);

    backendListenMock.mockImplementation(
      async (channel: string, handler: (payload: unknown) => void) => {
        const list = listenersByChannel.get(channel) ?? [];
        list.push(handler);
        listenersByChannel.set(channel, list);
        return () => {
          const current = listenersByChannel.get(channel);
          if (!current) return;
          listenersByChannel.set(
            channel,
            current.filter((item) => item !== handler)
          );
        };
      }
    );

    useKanbanProjectSessionsMock.mockReturnValue({
      sessions: [],
      isLoading: false,
      sessionsResolved: true,
    });
  });

  afterEach(() => {
    useWindowProjectsStore.getState().resetProjectWindowState();
  });

  it('opens exactly 1 aggregated summary stream across N=5 projects instead of N separate patch_stream subscriptions', async () => {
    backendCallMock.mockImplementation(async (command: string) => {
      if (command === SUBSCRIBE_PROJECT_SUMMARIES_COMMAND) {
        return {
          summaries: [
            {
              projectId: 'proj-1',
              runningCount: 2,
              inReviewCount: 1,
              unreadCount: 1,
              errorCount: 0,
              activeWorkspaceCount: 3,
              hasSessions: true,
            },
            {
              projectId: 'proj-2',
              runningCount: 0,
              inReviewCount: 0,
              unreadCount: 1,
              errorCount: 1,
              activeWorkspaceCount: 1,
              hasSessions: true,
            },
            {
              projectId: 'proj-3',
              runningCount: 0,
              inReviewCount: 0,
              unreadCount: 0,
              errorCount: 0,
              activeWorkspaceCount: 0,
              hasSessions: false,
            },
            {
              projectId: 'proj-4',
              runningCount: 1,
              inReviewCount: 0,
              unreadCount: 0,
              errorCount: 0,
              activeWorkspaceCount: 1,
              hasSessions: true,
            },
            {
              projectId: 'proj-5',
              runningCount: 0,
              inReviewCount: 2,
              unreadCount: 2,
              errorCount: 0,
              activeWorkspaceCount: 2,
              hasSessions: true,
            },
          ],
        };
      }
      return null;
    });

    render(
      <MemoryRouter initialEntries={['/projects/proj-1']}>
        <ProjectWindowManager />
      </MemoryRouter>
    );

    await waitFor(() => {
      const snapshots = useWindowProjectsStore.getState().projectSnapshots;
      expect(snapshots['proj-1']?.runningCount).toBe(2);
      expect(snapshots['proj-2']?.hasError).toBe(true);
      expect(snapshots['proj-4']?.runningCount).toBe(1);
    });

    // Exactly ONE aggregated summary subscription, ZERO per-project patch_stream trackers!
    const subscribeCalls = backendCallMock.mock.calls.filter(
      ([cmd]) => cmd === SUBSCRIBE_PROJECT_SUMMARIES_COMMAND
    );
    expect(subscribeCalls).toHaveLength(1);
    expect(
      listenersByChannel.get(PROJECT_SUMMARIES_EVENT_CHANNEL)
    ).toHaveLength(1);
    expect(useKanbanProjectSessionsMock).not.toHaveBeenCalled();

    // Verify incremental delta updates flow through the single channel.
    const delta: ProjectSummariesEvent = {
      kind: 'delta',
      updated: [
        {
          projectId: 'proj-3',
          runningCount: 3,
          inReviewCount: 0,
          unreadCount: 0,
          errorCount: 0,
          activeWorkspaceCount: 2,
          hasSessions: true,
        },
      ],
      removedProjectIds: [],
    };
    act(() => {
      for (const handler of listenersByChannel.get(
        PROJECT_SUMMARIES_EVENT_CHANNEL
      ) ?? []) {
        handler(delta);
      }
    });

    await waitFor(() => {
      const proj3 = useWindowProjectsStore.getState().projectSnapshots['proj-3'];
      expect(proj3?.hasRunning).toBe(true);
      expect(proj3?.runningCount).toBe(3);
      expect(proj3?.hasSessions).toBe(true);
    });
  });

  it('gracefully falls back to per-project trackers when an older server does not support subscribe_project_summaries', async () => {
    backendCallMock.mockRejectedValue(
      new Error('command subscribe_project_summaries not found')
    );

    render(
      <MemoryRouter initialEntries={['/projects/proj-1']}>
        <ProjectWindowManager />
      </MemoryRouter>
    );

    await waitFor(() => {
      const trackedIds = new Set(
        useKanbanProjectSessionsMock.mock.calls.map(([id]) => id)
      );
      expect(trackedIds.size).toBe(5);
    });
  });
});
