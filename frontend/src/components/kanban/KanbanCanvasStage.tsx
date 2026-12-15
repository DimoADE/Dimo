import {
  Suspense,
  lazy,
  useCallback,
  useRef,
  type MutableRefObject,
  type ReactNode,
  type RefObject,
} from 'react';
import type {
  BundlePreflightIssue,
  ExecutorConfigs,
  ExecutorProfileId,
  Session,
} from 'shared/types';
import type { RepoBranchConfig } from '@/hooks';
import type { LinkedWorktreeOption } from '@/components/sessions/useLinkedWorktreeSelection';
import { TooltipProvider } from '@/components/ui/tooltip';
import type { KanbanProjectSessionRecord } from '@/hooks/useKanbanProjectSessions';
import { setKanbanCanvasListVisible } from '@/lib/kanbanCanvasListVisible';
import {
  findWorkspaceBranchOption,
  type WorkspaceBranchOption,
} from '@/lib/workspaceBranchOptions';
import type {
  SessionControlsPreset,
  SessionCreationMode,
} from '@/components/sessions/SessionCreationForm';
import type { SessionCanvasApi } from './canvas/SessionCanvasView';
import { consumeCanvasParentNodeId } from './canvas/canvasWorkspaceBridge';
import type { QueryClient } from '@tanstack/react-query';
import { sessionsApi } from '@/lib/api';
import { IssuePulseDispatchPopover } from './IssuePulseDispatchPopover';
import {
  ARCHIVED_SESSION_STATUS,
  getCanCreateKanbanSession,
} from './session-hub/utils';

export function KanbanPulseDispatchSlot(props: {
  projectId: string | undefined;
  activeWorktreeId: string | null | undefined;
  projectName: string | null;
  branchName: string | null;
  isPulseDeckOpen: boolean;
  boardStyle: string;
  queryClient: QueryClient;
  placeCreatedSession: (params: { sessionId: string; workspaceId: string }) => void;
  rememberCreatedCanvasSession: (created: Session) => void;
  onTogglePulseDeck: () => void;
}) {
  const {
    projectId,
    activeWorktreeId,
    projectName,
    branchName,
    isPulseDeckOpen,
    boardStyle,
    queryClient,
    placeCreatedSession,
    rememberCreatedCanvasSession,
    onTogglePulseDeck,
  } = props;
  return (
    <IssuePulseDispatchPopover
      compactIconOnly
      projectId={projectId}
      workspaceId={activeWorktreeId}
      sessionId={null}
      sessionTitle={projectName}
      branchName={branchName}
      isPulseDeckOpen={isPulseDeckOpen}
      onCreateTicketSession={async ({ prompt, agentId }) => {
        if (!projectId) return null;
        const created = await sessionsApi.createProject({
          project_id: projectId,
          workspace_id: activeWorktreeId ?? null,
          executor: agentId.toUpperCase().replace(/-/g, '_'),
          name: prompt.slice(0, 60),
          initial_prompt: prompt,
        });
        await Promise.all([
          queryClient.invalidateQueries({
            queryKey: ['workspaceSessions', created.workspace_id],
          }),
          queryClient.invalidateQueries({
            queryKey: ['kanbanProjectWorkspaces', projectId],
          }),
        ]);
        placeCreatedSession({
          sessionId: created.id,
          workspaceId: created.workspace_id,
        });
        if (boardStyle === 'canvas') rememberCreatedCanvasSession(created);
        return created.id;
      }}
      onOpenPulseDeck={onTogglePulseDeck}
    />
  );
}

const LazyCanvasCreateSessionPanel = lazy(() =>
  import('./canvas/CanvasCreateSessionPanel').then((module) => ({
    default: module.CanvasCreateSessionPanel,
  }))
);
const LazySessionCanvasView = lazy(() =>
  import('./canvas/SessionCanvasView').then((module) => ({
    default: module.SessionCanvasView,
  }))
);
const LazyPulseDeckView = lazy(() =>
  import('./PulseDeckView').then((module) => ({
    default: module.PulseDeckView,
  }))
);

export interface KanbanCanvasStageProps {
  hubRootRef: RefObject<HTMLDivElement | null>;
  isPulseDeckOpen: boolean;
  workspaceStage: boolean;
  sidebarElement: ReactNode;
  projectId: string | undefined;
  project: { name?: string | null; is_git?: boolean } | null | undefined;
  sessionsForCanvas: KanbanProjectSessionRecord[];
  sessionsResolved: boolean;
  sessionListWidth: number;
  isCreatePopoverVisible: boolean;
  createMode: SessionCreationMode;
  defaultCreateMode: SessionCreationMode;
  setUserCreateMode: (mode: SessionCreationMode) => void;
  clearLinkedWorktreePreflightIssues: () => void;
  workspaceBranchOptions: WorkspaceBranchOption[];
  createWorkspaceValue: string;
  defaultWorkspaceValue: string;
  updateCreateWorkspaceValue: (value: string) => void;
  profiles: ExecutorConfigs['executors'] | null;
  selectedExecutorProfile: ExecutorProfileId | null;
  updateSelectedExecutorProfile: (profile: ExecutorProfileId | null) => void;
  repoBranchConfigs: RepoBranchConfig[];
  setRepoBranch: (repoId: string, branch: string) => void;
  isLoadingRepoBranches: boolean;
  linkedWorktreeItems: LinkedWorktreeOption[];
  toggleLinkedWorktree: (projectId: string) => void;
  toggleAllLinkedWorktrees: () => void;
  setLinkedWorktreeBaseBranch: (projectId: string, branch: string) => void;
  linkedWorktreeIssues: BundlePreflightIssue[];
  isLoadingLinkedWorktrees: boolean;
  canCreateSession: boolean;
  createSessionMutation: { isPending: boolean; error: unknown };
  isPreflightingLinkedWorktrees: boolean;
  projectRepos: readonly unknown[];
  handleSubmitCreateSession: (
    input?: { includeUncommitted?: boolean },
    overrides?: {
      workspaceValue: string;
      executorProfile: ExecutorProfileId;
      mode: SessionCreationMode;
    }
  ) => Promise<unknown>;
  handleCreatePopoverOpenChange: (open: boolean) => void;
  sessionControlsPresetRef: MutableRefObject<SessionControlsPreset | null>;
  renameListedSession: (
    session: KanbanProjectSessionRecord,
    name: string | null
  ) => Promise<void>;
  handleSessionStatusChange: (
    session: KanbanProjectSessionRecord,
    nextStatus: KanbanProjectSessionRecord['status']
  ) => Promise<boolean>;
  handleDeleteSession: (session: KanbanProjectSessionRecord) => Promise<void>;
  canvasApiRef: MutableRefObject<SessionCanvasApi | null>;
  setCanvasWindowSessionIds: (ids: string[]) => void;
  replaceRightSession: (session: {
    sessionId: string;
    workspaceId: string;
  }) => void;
  pendingCreateParentNodeIdRef: MutableRefObject<string | null>;
}

export function KanbanCanvasStage(props: KanbanCanvasStageProps) {
  const {
    hubRootRef,
    isPulseDeckOpen,
    workspaceStage,
    sidebarElement,
    projectId,
    project,
    sessionsForCanvas,
    sessionsResolved,
    sessionListWidth,
    isCreatePopoverVisible,
    createMode,
    defaultCreateMode,
    setUserCreateMode,
    clearLinkedWorktreePreflightIssues,
    workspaceBranchOptions,
    createWorkspaceValue,
    defaultWorkspaceValue,
    updateCreateWorkspaceValue,
    profiles,
    selectedExecutorProfile,
    updateSelectedExecutorProfile,
    repoBranchConfigs,
    setRepoBranch,
    isLoadingRepoBranches,
    linkedWorktreeItems,
    toggleLinkedWorktree,
    toggleAllLinkedWorktrees,
    setLinkedWorktreeBaseBranch,
    linkedWorktreeIssues,
    isLoadingLinkedWorktrees,
    canCreateSession,
    createSessionMutation,
    isPreflightingLinkedWorktrees,
    projectRepos,
    handleSubmitCreateSession,
    handleCreatePopoverOpenChange,
    sessionControlsPresetRef,
    renameListedSession,
    handleSessionStatusChange,
    handleDeleteSession,
    canvasApiRef,
    setCanvasWindowSessionIds,
    replaceRightSession,
    pendingCreateParentNodeIdRef,
  } = props;

  const handleArchiveSession = useCallback(
    async (session: KanbanProjectSessionRecord) => {
      const archived = await handleSessionStatusChange(
        session,
        ARCHIVED_SESSION_STATUS
      );
      if (archived) canvasApiRef.current?.removeSession(session.id);
    },
    [canvasApiRef, handleSessionStatusChange]
  );

  const handleApiReady = useCallback(
    (api: SessionCanvasApi) => {
      canvasApiRef.current = api;
    },
    [canvasApiRef]
  );

  const handleCreateSession = useCallback(() => {
    pendingCreateParentNodeIdRef.current = consumeCanvasParentNodeId();
    if (!workspaceStage) setKanbanCanvasListVisible(true);
    handleCreatePopoverOpenChange(true);
  }, [
    handleCreatePopoverOpenChange,
    pendingCreateParentNodeIdRef,
    workspaceStage,
  ]);

  const createWithExecutorStateRef = useRef({
    workspaceStage,
    createSessionMutationIsPending: createSessionMutation.isPending,
    isLoadingLinkedWorktrees,
    defaultCreateMode,
    isCreatePopoverVisible,
    workspaceBranchOptions,
    defaultWorkspaceValue,
    isGitProject: Boolean(project?.is_git),
    projectRepoCount: projectRepos.length,
    repoBranchConfigs,
    handleCreatePopoverOpenChange,
    updateSelectedExecutorProfile,
    handleSubmitCreateSession,
    pendingCreateParentNodeIdRef,
  });
  createWithExecutorStateRef.current = {
    workspaceStage,
    createSessionMutationIsPending: createSessionMutation.isPending,
    isLoadingLinkedWorktrees,
    defaultCreateMode,
    isCreatePopoverVisible,
    workspaceBranchOptions,
    defaultWorkspaceValue,
    isGitProject: Boolean(project?.is_git),
    projectRepoCount: projectRepos.length,
    repoBranchConfigs,
    handleCreatePopoverOpenChange,
    updateSelectedExecutorProfile,
    handleSubmitCreateSession,
    pendingCreateParentNodeIdRef,
  };

  const handleCreateSessionWithExecutor = useCallback(
    (executorName: string) => {
      const state = createWithExecutorStateRef.current;
      if (state.createSessionMutationIsPending) return;
      state.pendingCreateParentNodeIdRef.current =
        consumeCanvasParentNodeId();
      if (!state.workspaceStage) setKanbanCanvasListVisible(true);
      state.handleCreatePopoverOpenChange(true);
      const executorProfile: ExecutorProfileId = {
        executor:
          executorName as NonNullable<ExecutorProfileId>['executor'],
        variant: null,
      };
      state.updateSelectedExecutorProfile(executorProfile);
      if (
        getCanCreateKanbanSession({
          executorProfile,
          isPending: state.createSessionMutationIsPending,
          isLoadingLinkedWorktrees:
            state.isLoadingLinkedWorktrees ||
            (state.defaultCreateMode === 'new_workspace' &&
              !state.isCreatePopoverVisible),
          mode: state.defaultCreateMode,
          selectedWorkspaceOption: findWorkspaceBranchOption(
            state.workspaceBranchOptions,
            state.defaultWorkspaceValue
          ),
          projectRepoCount: state.isGitProject ? state.projectRepoCount : 0,
          repoBranchConfigs: state.repoBranchConfigs,
        })
      ) {
        void state.handleSubmitCreateSession(undefined, {
          workspaceValue: state.defaultWorkspaceValue,
          executorProfile,
          mode: state.defaultCreateMode,
        });
      }
    },
    []
  );

    return (
      <TooltipProvider delayDuration={120}>
        <div
          ref={hubRootRef}
          className="session-hub-shell relative h-full w-full min-h-0 min-w-0"
        >
          {isPulseDeckOpen ? (
            <div className="flex h-full min-h-0 w-full">
              {workspaceStage ? null : sidebarElement}
              <Suspense fallback={null}>
                <LazyPulseDeckView
                  projectId={projectId}
                  className="min-w-0 flex-1"
                />
              </Suspense>
            </div>
          ) : (
            <Suspense fallback={null}>
              <LazySessionCanvasView
                projectId={projectId ?? ''}
                sessions={sessionsForCanvas}
                sessionsReady={sessionsResolved}
                listWidth={sessionListWidth}
                projectName={project?.name ?? ''}
                list={sidebarElement}
                createPanel={
                  isCreatePopoverVisible ? (
                    <Suspense fallback={null}>
                      <LazyCanvasCreateSessionPanel
                        isGitProject={Boolean(project?.is_git)}
                        createMode={createMode}
                        onCreateModeChange={(nextMode) => {
                          setUserCreateMode(nextMode);
                          clearLinkedWorktreePreflightIssues();
                        }}
                        workspaceBranchOptions={workspaceBranchOptions}
                        createWorkspaceValue={createWorkspaceValue}
                        onCreateWorkspaceValueChange={
                          updateCreateWorkspaceValue
                        }
                        profiles={profiles}
                        selectedExecutorProfile={selectedExecutorProfile}
                        onSelectedExecutorProfileChange={
                          updateSelectedExecutorProfile
                        }
                        repoBranchConfigs={repoBranchConfigs}
                        onRepoBranchChange={(repoId, branch) => {
                          setRepoBranch(repoId, branch);
                          clearLinkedWorktreePreflightIssues();
                        }}
                        isLoadingRepoBranches={isLoadingRepoBranches}
                        linkedWorktreeItems={linkedWorktreeItems}
                        onToggleLinkedWorktree={toggleLinkedWorktree}
                        onToggleAllLinkedWorktrees={toggleAllLinkedWorktrees}
                        onLinkedWorktreeBranchChange={
                          setLinkedWorktreeBaseBranch
                        }
                        linkedWorktreeIssues={linkedWorktreeIssues}
                        canCreateSession={canCreateSession}
                        isCreatePending={
                          createSessionMutation.isPending ||
                          isPreflightingLinkedWorktrees
                        }
                        createError={createSessionMutation.error}
                        onSubmit={(input) => {
                          void handleSubmitCreateSession(input);
                        }}
                        onClose={() => handleCreatePopoverOpenChange(false)}
                        onSessionControlsPresetChange={(preset) => {
                          sessionControlsPresetRef.current = preset;
                        }}
                      />
                    </Suspense>
                  ) : null
                }
                onRenameSession={renameListedSession}
                onArchiveSession={handleArchiveSession}
                onDeleteSession={handleDeleteSession}
                onApiReady={handleApiReady}
                onWindowSessionIdsChange={setCanvasWindowSessionIds}
                onSelectedSessionChange={replaceRightSession}
                hideSessionList={workspaceStage}
                registerWorkspaceController={workspaceStage}
                onCreateSession={handleCreateSession}
                onCreateSessionWithExecutor={handleCreateSessionWithExecutor}
              />
            </Suspense>
          )}
        </div>
      </TooltipProvider>
    );
}
