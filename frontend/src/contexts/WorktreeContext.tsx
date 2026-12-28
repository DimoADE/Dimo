import {
  createContext,
  useContext,
  useState,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  type Context,
  type ReactNode,
} from 'react';
import { useParams } from 'react-router-dom';
import { useProject } from '@/contexts/ProjectContext';
import { getProjectScopeKey } from '@/lib/projectScope';
import { useProjectViewStateStore } from '@/stores/useProjectViewStateStore';

export interface WorktreeState {
  activeWorktreeId: string | null;
  activeTaskId: string | null;
  setActiveWorktree: (worktreeId: string | null, taskId: string | null) => void;
}

export interface WorktreeActions {
  getActiveWorktreeId: () => string | null;
  setActiveWorktree: (worktreeId: string | null, taskId: string | null) => void;
}

const GLOBAL_WORKTREE_CONTEXT_KEY = '__DIMO_WORKTREE_CONTEXT__' as const;
const GLOBAL_WORKTREE_ACTIONS_CONTEXT_KEY =
  '__DIMO_WORKTREE_ACTIONS_CONTEXT__' as const;
const globalWorktreeScope = globalThis as typeof globalThis & {
  [GLOBAL_WORKTREE_CONTEXT_KEY]?: Context<WorktreeState | null>;
  [GLOBAL_WORKTREE_ACTIONS_CONTEXT_KEY]?: Context<WorktreeActions | null>;
};

const WorktreeContext: Context<WorktreeState | null> =
  globalWorktreeScope[GLOBAL_WORKTREE_CONTEXT_KEY] ??
  (globalWorktreeScope[GLOBAL_WORKTREE_CONTEXT_KEY] =
    createContext<WorktreeState | null>(null));

const WorktreeActionsContext: Context<WorktreeActions | null> =
  globalWorktreeScope[GLOBAL_WORKTREE_ACTIONS_CONTEXT_KEY] ??
  (globalWorktreeScope[GLOBAL_WORKTREE_ACTIONS_CONTEXT_KEY] =
    createContext<WorktreeActions | null>(null));

export function WorktreeProvider({ children }: { children: ReactNode }) {
  const { workspaceId } = useParams<{ workspaceId?: string }>();
  const { projectId } = useProject();
  const projectKey = getProjectScopeKey(projectId);
  const routeWorktreeId = useMemo(() => workspaceId ?? null, [workspaceId]);
  const [worktreeState, setWorktreeState] = useState({
    projectKey,
    activeWorktreeId: routeWorktreeId,
    activeTaskId: null as string | null,
  });

  let currentWorktreeState = worktreeState;
  if (worktreeState.projectKey !== projectKey) {
    currentWorktreeState = {
      projectKey,
      activeWorktreeId: routeWorktreeId,
      activeTaskId: null,
    };
    setWorktreeState(currentWorktreeState);
  }

  const activeWorktreeId = currentWorktreeState.activeWorktreeId;
  const activeTaskId = currentWorktreeState.activeTaskId;
  const activeWorktreeIdRef = useRef<string | null>(activeWorktreeId);
  activeWorktreeIdRef.current = activeWorktreeId;

  useEffect(() => {
    setWorktreeState((current) =>
      current.projectKey === projectKey &&
      current.activeWorktreeId === routeWorktreeId
        ? current
        : {
            projectKey,
            activeWorktreeId: routeWorktreeId,
            activeTaskId: null,
          }
    );
  }, [projectKey, routeWorktreeId]);

  useEffect(() => {
    useProjectViewStateStore.getState().setWorktreeState(projectKey, {
      activeWorktreeId,
      activeTaskId,
    });
  }, [activeTaskId, activeWorktreeId, projectKey]);

  const setActiveWorktree = useCallback(
    (worktreeId: string | null, taskId: string | null) => {
      setWorktreeState((current) =>
        current.activeWorktreeId === worktreeId &&
        current.activeTaskId === taskId
          ? current
          : {
              ...current,
              activeWorktreeId: worktreeId,
              activeTaskId: taskId,
            }
      );
    },
    []
  );

  const getActiveWorktreeId = useCallback(
    () => activeWorktreeIdRef.current,
    []
  );

  const actionsValue = useMemo<WorktreeActions>(
    () => ({ getActiveWorktreeId, setActiveWorktree }),
    [getActiveWorktreeId, setActiveWorktree]
  );

  const stateValue = useMemo<WorktreeState>(
    () => ({ activeWorktreeId, activeTaskId, setActiveWorktree }),
    [activeWorktreeId, activeTaskId, setActiveWorktree]
  );

  return (
    <WorktreeActionsContext.Provider value={actionsValue}>
      <WorktreeContext.Provider value={stateValue}>
        {children}
      </WorktreeContext.Provider>
    </WorktreeActionsContext.Provider>
  );
}

export function useWorktree(): WorktreeState {
  const ctx = useContext(WorktreeContext);
  if (!ctx) throw new Error('useWorktree must be used within WorktreeProvider');
  return ctx;
}

export function useOptionalWorktree(): WorktreeState | null {
  return useContext(WorktreeContext);
}

export function useOptionalWorktreeActions(): WorktreeActions | null {
  return useContext(WorktreeActionsContext);
}
