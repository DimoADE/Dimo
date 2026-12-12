import {
  Suspense,
  lazy,
  type MutableRefObject,
  type ReactNode,
  type RefObject,
} from 'react';
import type { ExecutorProfileId } from 'shared/types';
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
  rememberCreatedCanvasSession: (created: any) => void;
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
  profiles: any;
  selectedExecutorProfile: ExecutorProfileId | null;
  updateSelectedExecutorProfile: (profile: ExecutorProfileId | null) => void;
  repoBranchConfigs: any;
  setRepoBranch: (repoId: string, branch: string) => void;
  isLoadingRepoBranches: boolean;
  linkedWorktreeItems: any;
  toggleLinkedWorktree: any;
  toggleAllLinkedWorktrees: any;
  setLinkedWorktreeBaseBranch: any;
  linkedWorktreeIssues: any;
  isLoadingLinkedWorktrees: boolean;
  canCreateSession: boolean;
  createSessionMutation: { isPending: boolean; error: unknown };
  isPreflightingLinkedWorktrees: boolean;
  projectRepos: readonly unknown[];
  handleSubmitCreateSession: (input?: any, overrides?: any) => Promise<unknown>;
  handleCreatePopoverOpenChange: (open: boolean) => void;
  sessionControlsPresetRef: MutableRefObject<SessionControlsPreset | null>;
  renameListedSession: any;
  handleSessionStatusChange: any;
  handleDeleteSession: any;
  canvasApiRef: MutableRefObject<SessionCanvasApi | null>;
  setCanvasWindowSessionIds: (ids: string[]) => void;
  replaceRightSession: any;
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
                onArchiveSession={async (session) => {
                  const archived = await handleSessionStatusChange(
                    session,
                    ARCHIVED_SESSION_STATUS
                  );
                  if (archived) canvasApiRef.current?.removeSession(session.id);
                }}
                onDeleteSession={handleDeleteSession}
                onApiReady={(api) => {
                  canvasApiRef.current = api;
                }}
                onWindowSessionIdsChange={setCanvasWindowSessionIds}
                onSelectedSessionChange={replaceRightSession}
                hideSessionList={workspaceStage}
                registerWorkspaceController={workspaceStage}
                onCreateSession={() => {
                  pendingCreateParentNodeIdRef.current =
                    consumeCanvasParentNodeId();
                  if (!workspaceStage) setKanbanCanvasListVisible(true);
                  handleCreatePopoverOpenChange(true);
                }}
                onCreateSessionWithExecutor={(executorName) => {
                  if (createSessionMutation.isPending) return;
                  pendingCreateParentNodeIdRef.current =
                    consumeCanvasParentNodeId();
                  if (!workspaceStage) setKanbanCanvasListVisible(true);
                  handleCreatePopoverOpenChange(true);
                  const executorProfile: ExecutorProfileId = {
                    executor:
                      executorName as NonNullable<ExecutorProfileId>['executor'],
                    variant: null,
                  };
                  updateSelectedExecutorProfile(executorProfile);
                  if (
                    getCanCreateKanbanSession({
                      executorProfile,
                      isPending: createSessionMutation.isPending,
                      isLoadingLinkedWorktrees:
                        isLoadingLinkedWorktrees ||
                        (defaultCreateMode === 'new_workspace' &&
                          !isCreatePopoverVisible),
                      mode: defaultCreateMode,
                      selectedWorkspaceOption: findWorkspaceBranchOption(
                        workspaceBranchOptions,
                        defaultWorkspaceValue
                      ),
                      projectRepoCount: project?.is_git
                        ? projectRepos.length
                        : 0,
                      repoBranchConfigs,
                    })
                  ) {
                    void handleSubmitCreateSession(undefined, {
                      workspaceValue: defaultWorkspaceValue,
                      executorProfile,
                      mode: defaultCreateMode,
                    });
                  }
                }}
              />
            </Suspense>
          )}
        </div>
      </TooltipProvider>
    );
}
