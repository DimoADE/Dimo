import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import { createPortal } from 'react-dom';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { useParams, useSearchParams } from 'react-router-dom';
import { useTranslation } from 'react-i18next';
import { Loader2, X } from 'lucide-react';
import { getCanvasWorkspaceController } from '@/components/kanban/canvas/canvasWorkspaceBridge';
import { BranchInfoHeader } from '@/components/layout/BranchInfoHeader';
import { useWorkspaceStageCreationHost } from '@/components/layout/workspaceStageCreationHost';
import { KanbanSessionConversationView } from '@/components/kanban/KanbanSessionConversationView';
import { useUserSystem } from '@/components/ConfigProvider';
import { effectiveWorkspaceTab } from '@/lib/hostSurfaceIds';
import { useKanbanSessionContext } from '@/contexts/KanbanSessionContext';
import { kanbanBindsExecutionConversation } from '@/lib/kanbanViews';
import {
  isKnownRightPanelHost,
  useIsRightPanelHostAttached,
  useRightPanelSlot,
} from '@/contexts/RightPanelSlotContext';
import { useWorktree } from '@/contexts/WorktreeContext';
import {
  useProjectRepos,
  useProjectWorktrees,
  useRepoBranches,
  useRepoBranchSelection,
} from '@/hooks';
import { useTaskAttempt } from '@/hooks/useTaskAttempt';
import { useLayoutStore } from '@/stores/useLayoutStore';
import { usePanelActionsContext } from '@/contexts/PanelActionsContext';
import { NativeSurfaceOcclusionHold } from '@/contexts/WorkspaceOverlayContext';
import { useProject } from '@/contexts/ProjectContext';
import { scratchApi, sessionsApi } from '@/lib/api';
import {
  buildWorkspaceBranchOptions,
  findWorkspaceBranchOption,
  resolveCreateWorkspaceDefault,
  resolveWorkspaceBranchSelection,
  type WorkspaceBranchOption,
} from '@/lib/workspaceBranchOptions';
import { getDefaultProfileForExecutor } from '@/utils/executor';
import {
  recordLastSessionAgent,
  useNewSessionDefaultExecutorProfile,
} from '@/lib/lastSessionAgent';
import {
  CREATE_AGENT_SESSION_EVENT,
  DISMISS_CREATE_SESSION_OVERLAY_EVENT,
  REQUEST_CREATE_SESSION_OVERLAY_EVENT,
  dismissCollaborationCreateOverlays,
  type CreateAgentSessionEventDetail,
  type RequestCreateSessionOverlayEventDetail,
} from '@/lib/requestCreateSession';
import {
  SessionCreationForm,
  type SessionControlsPreset,
  type SessionCreationMode,
} from '@/components/sessions/SessionCreationForm';
import {
  useLinkedWorktreeSelection,
  type LinkedWorktreeOption,
} from '@/components/sessions/useLinkedWorktreeSelection';
import {
  ScratchType,
  type AgentId,
  type BundlePreflightIssue,
  type ExecutorProfileId,
  type GitBranch,
  type LinkedWorktreeRepoInput,
  type Repo,
  type Workspace,
} from 'shared/types';
import { getSessionUiErrorMessage } from '@/lib/sessionUiErrors';
import { paths } from '@/lib/paths';
import { confirmWorktreeCreation } from '@/lib/confirmWorktreeCreation';
import {
  isCreateSessionFormVisibleForProject,
  resolveDefaultCreateSessionMode,
  shouldRenderExecutionCreateSessionForm,
} from '@/lib/createSessionFormVisibility';
import { executionConversationSurface } from '@/lib/workspaceSurface';
import { useNavigateWithSearch } from '@/hooks/useNavigateWithSearch';
import i18n from '@/i18n';

const MAINLINE_BRANCH_NAMES = new Set(['main', 'master']);
const CREATE_SESSION_ERROR_FALLBACK =
  'Failed to create session. Please try again.';
const EMPTY_REPOS: Repo[] = [];
const EMPTY_REPO_BRANCHES: GitBranch[] = [];

function matchesBranch(
  branch: string | null | undefined,
  expectedBranch: string
) {
  const normalized = (branch ?? '').trim().toLowerCase();
  return (
    normalized === expectedBranch || normalized.endsWith(`/${expectedBranch}`)
  );
}

function isMainlineBranch(branch: string | null | undefined) {
  const normalized = (branch ?? '').trim().toLowerCase();
  return (
    MAINLINE_BRANCH_NAMES.has(normalized) ||
    normalized.endsWith('/main') ||
    normalized.endsWith('/master')
  );
}

function CreateSessionOverlay({
  createMode,
  setCreateMode,
  workspaceBranchOptions,
  createWorkspaceValue,
  setCreateWorkspaceValue,
  profiles,
  selectedExecutorProfile,
  setSelectedExecutorProfile,
  repoBranchConfigs,
  setRepoBranch,
  isLoadingRepoBranches,
  gitInitIncomplete,
  isGitProject,
  canCreateSession,
  isCreatePending,
  createError,
  onSubmitCreate,
  onClose,
  dismissible = true,
  onSessionControlsPresetChange,
  linkedWorktreeItems,
  onToggleLinkedWorktree,
  onToggleAllLinkedWorktrees,
  onLinkedWorktreeBranchChange,
  linkedWorktreeIssues,
}: {
  createMode: SessionCreationMode;
  setCreateMode: (value: SessionCreationMode) => void;
  workspaceBranchOptions: WorkspaceBranchOption[];
  createWorkspaceValue: string;
  setCreateWorkspaceValue: (value: string) => void;
  profiles: ReturnType<typeof useUserSystem>['profiles'];
  selectedExecutorProfile: ExecutorProfileId | null;
  setSelectedExecutorProfile: (value: ExecutorProfileId | null) => void;
  repoBranchConfigs: ReturnType<typeof useRepoBranchSelection>['configs'];
  setRepoBranch: ReturnType<typeof useRepoBranchSelection>['setRepoBranch'];
  isLoadingRepoBranches: boolean;
  gitInitIncomplete: boolean;
  isGitProject: boolean;
  canCreateSession: boolean;
  isCreatePending: boolean;
  createError: unknown;
  onSubmitCreate: (input?: { includeUncommitted?: boolean }) => void;
  onClose: () => void;
  dismissible?: boolean;
  onSessionControlsPresetChange?: (
    preset: SessionControlsPreset | null
  ) => void;
  linkedWorktreeItems?: LinkedWorktreeOption[];
  onToggleLinkedWorktree?: (projectId: string) => void;
  onToggleAllLinkedWorktrees?: () => void;
  onLinkedWorktreeBranchChange?: (projectId: string, branch: string) => void;
  linkedWorktreeIssues?: BundlePreflightIssue[];
}) {
  const { t } = useTranslation(['panels', 'common']);

  useEffect(() => {
    if (!dismissible) return;
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        onClose();
      }
    };
    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, [dismissible, onClose]);

  const dialogTitle = t('rightPanelContent.newSession');

  return (
    <div
      className="collaboration-thread-overlay pointer-events-auto absolute inset-0 z-40 flex items-center justify-center bg-background/70 p-6"
      onMouseDown={(event) => {
        if (dismissible && event.target === event.currentTarget) {
          onClose();
        }
      }}
    >
      {dismissible ? <NativeSurfaceOcclusionHold /> : null}
      <div
        role="dialog"
        aria-modal="true"
        aria-label={dialogTitle}
        className="dialog-surface relative flex max-h-full w-full max-w-[380px] flex-col overflow-y-auto rounded-xl border border-border/70 p-4 shadow-xl"
      >
        {dismissible ? (
          <button
            type="button"
            aria-label={t('common:buttons.close', 'Close')}
            className="absolute right-2 top-2 z-10 rounded-sm opacity-70 ring-offset-background transition-opacity hover:opacity-100 focus:outline-none focus:ring-2 focus:ring-ring focus:ring-offset-2"
            onClick={onClose}
          >
            <X className="h-4 w-4" />
            <span className="sr-only">Close</span>
          </button>
        ) : null}
        <SessionCreationForm
          title={dialogTitle}
          gitInitIncomplete={gitInitIncomplete}
          isGitProject={isGitProject}
          mode={createMode}
          onModeChange={setCreateMode}
          workspaceBranchOptions={workspaceBranchOptions}
          selectedWorkspaceValue={createWorkspaceValue}
          onSelectedWorkspaceValueChange={setCreateWorkspaceValue}
          profiles={profiles}
          selectedExecutorProfile={selectedExecutorProfile}
          onSelectedExecutorProfileChange={setSelectedExecutorProfile}
          repoBranchConfigs={repoBranchConfigs}
          onRepoBranchChange={setRepoBranch}
          isLoadingBranches={isLoadingRepoBranches}
          onSessionControlsPresetChange={onSessionControlsPresetChange}
          linkedWorktreeItems={linkedWorktreeItems}
          onToggleLinkedWorktree={onToggleLinkedWorktree}
          onToggleAllLinkedWorktrees={onToggleAllLinkedWorktrees}
          onLinkedWorktreeBranchChange={onLinkedWorktreeBranchChange}
          linkedWorktreeIssues={linkedWorktreeIssues}
          canSubmit={canCreateSession}
          isSubmitting={isCreatePending}
          errorMessage={
            createError
              ? getSessionUiErrorMessage(
                  createError,
                  CREATE_SESSION_ERROR_FALLBACK
                )
              : null
          }
          onSubmit={onSubmitCreate}
          onCancel={dismissible ? onClose : undefined}
          dropdownSide="top"
        />
      </div>
    </div>
  );
}

export function RightPanelContent() {
  const { t } = useTranslation(['panels', 'common', 'settings']);
  const navigate = useNavigateWithSearch();
  const [searchParams, setSearchParams] = useSearchParams();
  const { host: slotHost } = useRightPanelSlot();
  const rootRef = useRef<HTMLDivElement>(null);
  const [inferredPortalHost, setInferredPortalHost] =
    useState<HTMLElement | null>(null);

  useLayoutEffect(() => {
    if (slotHost) {
      setInferredPortalHost(null);
      return;
    }
    const parent = rootRef.current?.parentElement ?? null;
    const isManagedPortalHost = Boolean(
      parent && (!parent.isConnected || isKnownRightPanelHost(parent))
    );
    setInferredPortalHost(isManagedPortalHost ? parent : null);
  }, [slotHost]);

  const isSlotSurfaceAttached = useIsRightPanelHostAttached(
    slotHost ?? inferredPortalHost
  );
  const {
    projectId: routeProjectId,
    workspaceId,
    sessionId,
  } = useParams<{
    projectId?: string;
    workspaceId?: string;
    sessionId?: string;
  }>();
  const { profiles, config } = useUserSystem();
  const activeTab = useLayoutStore((state) => state.activeTab);
  const isRightPanelVisible = useLayoutStore(
    (state) => state.isRightPanelVisible
  );
  const routeTab = workspaceId || sessionId ? 'workspace' : null;
  const effectiveActiveTab = effectiveWorkspaceTab(routeTab, activeTab, {
    collaborationEnabled: Boolean(config?.multi_agent_enabled),
  });
  const {
    activeViewId,
    visibleRightSession,
    activateExecutionSession,
    placeCreatedSession,
    isRightSessionPending,
    lastActiveWorkspaceId,
  } = useKanbanSessionContext();
  const { activeWorktreeId, setActiveWorktree } = useWorktree();
  const { projectId, project } = useProject();
  const effectiveProjectId = projectId ?? routeProjectId;
  const showRightSession = !!visibleRightSession;
  const rightSessionWorkspaceId = visibleRightSession?.workspaceId ?? '';
  const rightSessionId = visibleRightSession?.sessionId ?? '';
  const isWorkspaceRoute = effectiveActiveTab === 'workspace' && !!workspaceId;
  const scopedRightSession =
    workspaceId && visibleRightSession?.workspaceId !== workspaceId
      ? null
      : visibleRightSession;
  const workspaceExecutionWorkspaceId =
    workspaceId ?? scopedRightSession?.workspaceId;
  const workspaceExecutionSessionId =
    sessionId ?? scopedRightSession?.sessionId;
  const bindExecutionConversation = kanbanBindsExecutionConversation(
    activeViewId,
    executionConversationSurface(workspaceId, sessionId, effectiveActiveTab)
  );
  const showEmptyCreateForm = shouldRenderExecutionCreateSessionForm({
    bindsExecutionConversation: bindExecutionConversation,
    isSessionPending: isRightSessionPending,
    hasVisibleSession: showRightSession,
    hasWorkspaceConversation: Boolean(
      isWorkspaceRoute && workspaceExecutionWorkspaceId
    ),
  });
  const fallbackWorkspaceId =
    activeWorktreeId ?? visibleRightSession?.workspaceId ?? workspaceId;
  const queryClient = useQueryClient();
  const { data: repos = EMPTY_REPOS, isPending: isReposPending } =
    useProjectRepos(effectiveProjectId);
  const isGitProject = Boolean(project?.is_git);
  const primaryRepo = repos[0];
  const {
    data: primaryRepoBranches = EMPTY_REPO_BRANCHES,
    isPending: isBranchesPending,
  } = useRepoBranches(primaryRepo?.id, {
    enabled: Boolean(primaryRepo?.id),
  });
  const { worktrees, isLoading: isLoadingWorktrees } =
    useProjectWorktrees(effectiveProjectId);
  const { data: fallbackWorkspace } = useTaskAttempt(fallbackWorkspaceId);
  const { data: lastActiveWorkspace } = useTaskAttempt(
    lastActiveWorkspaceId ?? undefined
  );
  const preferredMainBranch = useMemo(
    () =>
      repos
        .map((repo) => repo.default_target_branch?.trim().toLowerCase() ?? '')
        .find((branch) => branch.length > 0) ?? null,
    [repos]
  );
  const createWorkspaceOptions = useMemo(() => {
    const baseWorkspaces = worktrees.map((item) => item.workspace);
    const nextWorkspaces: Workspace[] = [];

    [fallbackWorkspace, lastActiveWorkspace, ...baseWorkspaces].forEach(
      (workspace) => {
        if (!workspace) {
          return;
        }
        if (
          effectiveProjectId &&
          workspace.project_id &&
          workspace.project_id !== effectiveProjectId
        ) {
          return;
        }

        if (nextWorkspaces.some((candidate) => candidate.id === workspace.id)) {
          return;
        }

        nextWorkspaces.push(workspace);
      }
    );

    return nextWorkspaces;
  }, [effectiveProjectId, fallbackWorkspace, lastActiveWorkspace, worktrees]);
  const workspaceBranchOptions = useMemo(
    () =>
      buildWorkspaceBranchOptions({
        workspaces: createWorkspaceOptions,
        repoBranches: primaryRepoBranches,
      }),
    [createWorkspaceOptions, primaryRepoBranches]
  );
  const mainlineWorkspaceValue = useMemo(
    () =>
      workspaceBranchOptions.find((option) =>
        preferredMainBranch
          ? matchesBranch(option.branch, preferredMainBranch)
          : isMainlineBranch(option.branch)
      )?.value ?? null,
    [preferredMainBranch, workspaceBranchOptions]
  );
  const defaultWorkspaceValue = useMemo(
    () =>
      resolveCreateWorkspaceDefault({
        options: workspaceBranchOptions,
        preferredWorkspaceIds:
          effectiveActiveTab === 'workspace'
            ? [workspaceId, activeWorktreeId, visibleRightSession?.workspaceId]
            : [activeWorktreeId],
        lastActiveWorkspaceId,
        mainlineWorkspaceValue,
        preferCurrentProjectBranch: true,
      }),
    [
      activeWorktreeId,
      effectiveActiveTab,
      lastActiveWorkspaceId,
      mainlineWorkspaceValue,
      visibleRightSession?.workspaceId,
      workspaceBranchOptions,
      workspaceId,
    ]
  );

  const canUseExistingWorkspace = workspaceBranchOptions.length > 0;
  const isWorkspaceOptionsReady = isGitProject
    ? !isLoadingWorktrees &&
      !isReposPending &&
      (!primaryRepo || !isBranchesPending)
    : true;
  const defaultCreateMode = resolveDefaultCreateSessionMode({
    isGitProject,
    isWorkspaceOptionsReady,
    hasExistingWorkspace: canUseExistingWorkspace,
  });

  const currentOverlayWorkspaceId = workspaceId ?? activeWorktreeId ?? null;
  const [isCreateOverlayOpen, setIsCreateOverlayOpen] = useState(false);
  const [createOverlayProjectId, setCreateOverlayProjectId] = useState<
    string | null
  >(null);
  const [createOverlayWorkspaceId, setCreateOverlayWorkspaceId] = useState<
    string | null
  >(null);
  const [userCreateMode, setUserCreateMode] =
    useState<SessionCreationMode | null>(null);
  const createMode = userCreateMode ?? defaultCreateMode;
  const [createWorkspaceValue, setCreateWorkspaceValue] = useState(
    defaultWorkspaceValue
  );
  const isCreateOverlayVisible = isCreateSessionFormVisibleForProject({
    open: isCreateOverlayOpen,
    openedForProjectId: createOverlayProjectId,
    currentProjectId: effectiveProjectId,
    openedForWorkspaceId: createOverlayWorkspaceId,
    currentWorkspaceId: currentOverlayWorkspaceId,
  });
  const defaultExecutorProfile = useNewSessionDefaultExecutorProfile({
    configExecutorProfile: config?.executor_profile,
    profiles,
    refreshKey: isCreateOverlayVisible || showEmptyCreateForm,
  });
  const [userSelectedExecutorProfile, setUserSelectedExecutorProfile] =
    useState<ExecutorProfileId | null>(null);
  const selectedExecutorProfile =
    userSelectedExecutorProfile ?? defaultExecutorProfile;
  const {
    configs: repoBranchConfigs,
    isLoading: isLoadingRepoBranches,
    isGitInitIncomplete,
    setRepoBranch,
    getWorkspaceRepoInputs,
    reset: resetRepoBranchSelection,
  } = useRepoBranchSelection({
    repos,
    enabled:
      isCreateOverlayVisible || (isSlotSurfaceAttached && showEmptyCreateForm),
  });
  const linkedWorktreeSelection = useLinkedWorktreeSelection({
    projectId: effectiveProjectId,
    enabled:
      (isCreateOverlayVisible ||
        (isSlotSurfaceAttached && showEmptyCreateForm)) &&
      isGitProject &&
      createMode === 'new_workspace',
  });
  const {
    clearPreflightIssues: clearLinkedWorktreeIssues,
    reset: resetLinkedWorktreeSelection,
    runPreflight: runLinkedWorktreePreflight,
  } = linkedWorktreeSelection;
  const handleRepoBranchChange = useCallback(
    (repoId: string, branch: string) => {
      setRepoBranch(repoId, branch);
      clearLinkedWorktreeIssues();
    },
    [clearLinkedWorktreeIssues, setRepoBranch]
  );

  useEffect(() => {
    if (
      !createWorkspaceValue ||
      !workspaceBranchOptions.some(
        (option) => option.value === createWorkspaceValue
      )
    ) {
      setCreateWorkspaceValue(defaultWorkspaceValue);
    }
  }, [createWorkspaceValue, defaultWorkspaceValue, workspaceBranchOptions]);

  const selectedWorkspaceOption = useMemo<WorkspaceBranchOption | null>(
    () =>
      findWorkspaceBranchOption(workspaceBranchOptions, createWorkspaceValue),
    [createWorkspaceValue, workspaceBranchOptions]
  );
  const syncWorkspaceRouteSession = useCallback(
    (session: { sessionId: string; workspaceId: string }) => {
      if (activeWorktreeId !== session.workspaceId) {
        setActiveWorktree(session.workspaceId, null);
      }

      if (effectiveProjectId && isWorkspaceRoute) {
        navigate(
          paths.projectSession(
            effectiveProjectId,
            session.workspaceId,
            session.sessionId
          )
        );
      }
    },
    [
      activeWorktreeId,
      effectiveProjectId,
      isWorkspaceRoute,
      navigate,
      setActiveWorktree,
    ]
  );

  const { openSessionTab } = usePanelActionsContext();
  const stageCreationHost = useWorkspaceStageCreationHost();
  const pendingTargetGroupIdRef = useRef<string | null>(null);

  const handleCreatedSession = useCallback(
    (session: {
      sessionId: string;
      workspaceId: string;
      agentId?: string | null;
      targetGroupId?: string | null;
    }) => {
      const targetGroupId =
        session.targetGroupId !== undefined
          ? session.targetGroupId
          : pendingTargetGroupIdRef.current;
      pendingTargetGroupIdRef.current = null;
      openSessionTab({
        sessionId: session.sessionId,
        workspaceId: session.workspaceId,
        agentId: session.agentId ?? null,
        targetGroupId,
      });
      placeCreatedSession(session);
      syncWorkspaceRouteSession(session);
    },
    [openSessionTab, placeCreatedSession, syncWorkspaceRouteSession]
  );

  const handleSelectedSession = useCallback(
    (session: { sessionId: string; workspaceId: string }) => {
      setIsCreateOverlayOpen(false);
      setCreateOverlayWorkspaceId(null);
      openSessionTab({
        sessionId: session.sessionId,
        workspaceId: session.workspaceId,
      });
      activateExecutionSession(session);
      syncWorkspaceRouteSession(session);
    },
    [activateExecutionSession, openSessionTab, syncWorkspaceRouteSession]
  );

  useEffect(() => {
    if (!isWorkspaceRoute || !workspaceId || !sessionId) {
      return;
    }
    activateExecutionSession({ sessionId, workspaceId });
  }, [activateExecutionSession, isWorkspaceRoute, sessionId, workspaceId]);

  const activeWorkspaceSessionId =
    workspaceExecutionSessionId || rightSessionId;
  const activeWorkspaceSessionWorkspaceId =
    workspaceExecutionWorkspaceId || rightSessionWorkspaceId;

  const lastAutoOpenedSessionKeyRef = useRef<string | null>(null);
  useEffect(() => {
    if (
      effectiveActiveTab !== 'workspace' ||
      !activeWorkspaceSessionId ||
      !activeWorkspaceSessionWorkspaceId ||
      (!isRightPanelVisible && !sessionId)
    ) {
      lastAutoOpenedSessionKeyRef.current = null;
      return;
    }
    const sessionKey = `${activeWorkspaceSessionWorkspaceId}:${activeWorkspaceSessionId}`;
    if (lastAutoOpenedSessionKeyRef.current === sessionKey) {
      return;
    }
    if (isCreateOverlayVisible) {
      return;
    }
    lastAutoOpenedSessionKeyRef.current = sessionKey;
    // Canvas selection already updates `replaceRightSession`; echoing that
    // back into `openSessionTab` would re-invoke `canvasController.openOrFocusSession`
    // and force-expand/pan the node the user is actively interacting with.
    if (
      getCanvasWorkspaceController()?.isSessionSelected?.(
        activeWorkspaceSessionId
      )
    ) {
      return;
    }
    openSessionTab({
      sessionId: activeWorkspaceSessionId,
      workspaceId: activeWorkspaceSessionWorkspaceId,
    });
  }, [
    activeWorkspaceSessionId,
    activeWorkspaceSessionWorkspaceId,
    effectiveActiveTab,
    isCreateOverlayVisible,
    isRightPanelVisible,
    openSessionTab,
    sessionId,
  ]);

  const canCreateSession =
    !!selectedExecutorProfile?.executor &&
    (isGitProject
      ? createMode === 'existing_workspace'
        ? !!selectedWorkspaceOption
        : repos.length > 0 &&
          repoBranchConfigs.length > 0 &&
          repoBranchConfigs.every((repoConfig) => !!repoConfig.targetBranch) &&
          !linkedWorktreeSelection.isLoading
      : true);

  // Latest ACP control preset picked in the create form. Create writes it onto
  // the conversation binding; the draft scratch keeps it visible in the composer
  // until the live session reports the same mode.
  const sessionControlsPresetRef = useRef<SessionControlsPreset | null>(null);

  const safeFallbackWorkspaceId =
    fallbackWorkspace &&
    effectiveProjectId &&
    fallbackWorkspace.project_id &&
    fallbackWorkspace.project_id !== effectiveProjectId
      ? null
      : (fallbackWorkspaceId ?? null);

  const effectiveProjectIdRef = useRef<string | undefined>(effectiveProjectId);
  effectiveProjectIdRef.current = effectiveProjectId;
  const projectSwitchGenerationRef = useRef(0);

  const createSessionMutation = useMutation({
    onMutate: (input?: {
      includeUncommitted?: boolean;
      executorProfile?: ExecutorProfileId;
      linkedWorktreeRepos?: LinkedWorktreeRepoInput[];
    }) => ({
      originProjectId: effectiveProjectId,
      originPrimaryRepoId: primaryRepo?.id ?? null,
      originGeneration: projectSwitchGenerationRef.current,
      originProfile: input?.executorProfile ?? selectedExecutorProfile,
      originSessionControls: sessionControlsPresetRef.current,
      originTargetGroupId: pendingTargetGroupIdRef.current,
    }),
    mutationFn: async (input?: {
      includeUncommitted?: boolean;
      executorProfile?: ExecutorProfileId;
      linkedWorktreeRepos?: LinkedWorktreeRepoInput[];
    }) => {
      if (!effectiveProjectId) {
        throw new Error('Project is required');
      }

      const activeProfile = input?.executorProfile ?? selectedExecutorProfile;

      const workspaceSelection = isGitProject
        ? createMode === 'existing_workspace' || input?.executorProfile
          ? selectedWorkspaceOption
            ? resolveWorkspaceBranchSelection(selectedWorkspaceOption)
            : { workspaceId: safeFallbackWorkspaceId, branch: null }
          : { workspaceId: null, branch: null }
        : { workspaceId: null, branch: null };

      const sessionControls = sessionControlsPresetRef.current;
      const isCreatingWorktree =
        isGitProject &&
        createMode === 'new_workspace' &&
        !input?.executorProfile;
      return sessionsApi.createProject({
        project_id: effectiveProjectId,
        workspace_id: workspaceSelection.workspaceId,
        branch: workspaceSelection.branch,
        executor: activeProfile?.executor ?? undefined,
        name: null,
        create_workspace: isCreatingWorktree,
        include_uncommitted: isCreatingWorktree
          ? Boolean(input?.includeUncommitted)
          : undefined,
        repos: isCreatingWorktree ? getWorkspaceRepoInputs() : undefined,
        linked_worktree_repos:
          isCreatingWorktree && input?.linkedWorktreeRepos?.length
            ? input.linkedWorktreeRepos
            : undefined,
        mode_override: sessionControls?.modeOverride ?? null,
        config_overrides: sessionControls?.configOverrides ?? null,
        ...(sessionControls?.providerInstanceId
          ? { provider_instance_id: sessionControls.providerInstanceId }
          : {}),
      });
    },
    onSuccess: async (newSession, variables, context) => {
      const originProjectId = context?.originProjectId;
      const originPrimaryRepoId = context?.originPrimaryRepoId ?? null;
      const originSessionControls = context?.originSessionControls ?? null;
      const profileToPersist =
        context?.originProfile ??
        variables?.executorProfile ??
        selectedExecutorProfile;
      recordLastSessionAgent(profileToPersist?.executor ?? newSession.executor);
      if (profileToPersist?.executor) {
        try {
          await scratchApi.update(ScratchType.DRAFT_FOLLOW_UP, newSession.id, {
            payload: {
              type: 'DRAFT_FOLLOW_UP',
              data: {
                message: '',
                images: [],
                executor_config: profileToPersist,
                queued: false,
                mode_override: originSessionControls?.modeOverride ?? undefined,
                config_overrides: originSessionControls?.configOverrides ?? {},
              },
            },
          });
        } catch (error) {
          console.warn('Failed to persist created session profile', error);
        }
      }
      await queryClient.invalidateQueries({
        queryKey: ['workspaceSessions', newSession.workspace_id],
      });
      await queryClient.invalidateQueries({
        queryKey: ['taskAttempt', newSession.workspace_id],
      });
      await queryClient.invalidateQueries({
        queryKey: ['taskAttemptWithSession', newSession.workspace_id],
      });
      if (originProjectId) {
        await queryClient.invalidateQueries({
          queryKey: ['projectWorktrees', originProjectId],
        });
      }
      if (originPrimaryRepoId) {
        await queryClient.invalidateQueries({
          queryKey: ['repoBranches', originPrimaryRepoId],
        });
      }
      const isCurrentProject =
        Boolean(originProjectId) &&
        effectiveProjectIdRef.current === originProjectId &&
        projectSwitchGenerationRef.current === context?.originGeneration;
      if (!isCurrentProject) {
        return;
      }
      handleCreatedSession({
        sessionId: newSession.id,
        workspaceId: newSession.workspace_id,
        agentId: newSession.executor ?? profileToPersist?.executor ?? null,
        targetGroupId: context?.originTargetGroupId ?? null,
      });
      setUserSelectedExecutorProfile(null);
      setIsCreateOverlayOpen(false);
    },
    onError: (_error, _variables, context) => {
      const originProjectId = context?.originProjectId;
      const isCurrentProject =
        Boolean(originProjectId) &&
        effectiveProjectIdRef.current === originProjectId &&
        projectSwitchGenerationRef.current === context?.originGeneration;
      if (!isCurrentProject) {
        return;
      }
      if (!isCreateOverlayOpen && originProjectId) {
        dismissCollaborationCreateOverlays();
        setIsCreateOverlayOpen(true);
        setCreateOverlayProjectId(originProjectId);
        setCreateOverlayWorkspaceId(currentOverlayWorkspaceId);
      }
    },
  });

  const { reset: resetCreateSessionMutation } = createSessionMutation;

  const previousProjectIdRef = useRef<string | undefined>(effectiveProjectId);
  useEffect(() => {
    if (previousProjectIdRef.current === effectiveProjectId) {
      return;
    }
    previousProjectIdRef.current = effectiveProjectId;
    projectSwitchGenerationRef.current += 1;
    pendingTargetGroupIdRef.current = null;
    sessionControlsPresetRef.current = null;
    setCreateWorkspaceValue('');
    setUserCreateMode(null);
    setUserSelectedExecutorProfile(null);
    resetRepoBranchSelection();
    resetLinkedWorktreeSelection();
    resetCreateSessionMutation();
  }, [
    effectiveProjectId,
    resetCreateSessionMutation,
    resetLinkedWorktreeSelection,
    resetRepoBranchSelection,
  ]);

  const handleCreateOverlayOpenChange = useCallback(
    (open: boolean) => {
      setIsCreateOverlayOpen(open);
      setCreateOverlayProjectId(open ? (effectiveProjectId ?? null) : null);
      setCreateOverlayWorkspaceId(open ? currentOverlayWorkspaceId : null);

      if (open) {
        dismissCollaborationCreateOverlays();
        sessionControlsPresetRef.current = null;
        setCreateWorkspaceValue(defaultWorkspaceValue);
        setUserSelectedExecutorProfile(null);
        setUserCreateMode(null);
        resetRepoBranchSelection();
        resetLinkedWorktreeSelection();
        return;
      }

      pendingTargetGroupIdRef.current = null;
      resetLinkedWorktreeSelection();
      resetCreateSessionMutation();
    },
    [
      currentOverlayWorkspaceId,
      defaultWorkspaceValue,
      effectiveProjectId,
      resetCreateSessionMutation,
      resetLinkedWorktreeSelection,
      resetRepoBranchSelection,
    ]
  );

  useEffect(() => {
    const handleDismiss = () => {
      handleCreateOverlayOpenChange(false);
    };
    window.addEventListener(
      DISMISS_CREATE_SESSION_OVERLAY_EVENT,
      handleDismiss
    );
    return () => {
      window.removeEventListener(
        DISMISS_CREATE_SESSION_OVERLAY_EVENT,
        handleDismiss
      );
    };
  }, [handleCreateOverlayOpenChange]);

  useEffect(() => {
    if (!isCreateOverlayOpen) {
      return;
    }
    if (
      createOverlayProjectId &&
      createOverlayProjectId === effectiveProjectId &&
      createOverlayWorkspaceId === null &&
      currentOverlayWorkspaceId !== null
    ) {
      setCreateOverlayWorkspaceId(currentOverlayWorkspaceId);
      return;
    }
    if (
      isCreateSessionFormVisibleForProject({
        open: true,
        openedForProjectId: createOverlayProjectId,
        currentProjectId: effectiveProjectId,
        openedForWorkspaceId: createOverlayWorkspaceId,
        currentWorkspaceId: currentOverlayWorkspaceId,
      })
    ) {
      return;
    }

    handleCreateOverlayOpenChange(false);
  }, [
    createOverlayProjectId,
    createOverlayWorkspaceId,
    currentOverlayWorkspaceId,
    effectiveProjectId,
    handleCreateOverlayOpenChange,
    isCreateOverlayOpen,
  ]);

  const openCreateSessionOverlay = useCallback(() => {
    handleCreateOverlayOpenChange(true);
  }, [handleCreateOverlayOpenChange]);

  useEffect(() => {
    const handleRequestOverlay = (event: Event) => {
      const customEvent =
        event as CustomEvent<RequestCreateSessionOverlayEventDetail>;
      pendingTargetGroupIdRef.current =
        customEvent.detail?.targetGroupId ?? null;
      openCreateSessionOverlay();
    };
    window.addEventListener(
      REQUEST_CREATE_SESSION_OVERLAY_EVENT,
      handleRequestOverlay
    );
    return () => {
      window.removeEventListener(
        REQUEST_CREATE_SESSION_OVERLAY_EVENT,
        handleRequestOverlay
      );
    };
  }, [openCreateSessionOverlay]);

  useEffect(() => {
    if (searchParams.get('newSession') !== '1') {
      return;
    }

    const canvasController = getCanvasWorkspaceController();
    if (canvasController?.createSession) {
      canvasController.createSession();
    } else {
      pendingTargetGroupIdRef.current = null;
      if (effectiveActiveTab === 'kanban') {
        useLayoutStore.getState().setKanbanSessionVisible(true);
      }
      if (!isCreateOverlayVisible) {
        openCreateSessionOverlay();
      }
    }

    const nextSearchParams = new URLSearchParams(searchParams);
    nextSearchParams.delete('newSession');
    setSearchParams(nextSearchParams, { replace: true });
  }, [
    effectiveActiveTab,
    isCreateOverlayVisible,
    openCreateSessionOverlay,
    searchParams,
    setSearchParams,
  ]);

  useEffect(() => {
    const handleCreateAgentSession = (event: Event) => {
      const customEvent = event as CustomEvent<CreateAgentSessionEventDetail>;
      const agentId = customEvent.detail?.agentId?.trim();
      if (!agentId) return;
      pendingTargetGroupIdRef.current =
        customEvent.detail?.targetGroupId ?? null;

      const targetProfile: ExecutorProfileId = getDefaultProfileForExecutor(
        agentId as AgentId,
        profiles
      ) ?? {
        executor: agentId as AgentId,
        variant: null,
      };

      setUserSelectedExecutorProfile(targetProfile);

      const canCreateImmediately =
        Boolean(effectiveProjectId) &&
        (!isGitProject ||
          Boolean(selectedWorkspaceOption || safeFallbackWorkspaceId));

      if (canCreateImmediately) {
        sessionControlsPresetRef.current = null;
        createSessionMutation.mutate({ executorProfile: targetProfile });
        return;
      }

      openCreateSessionOverlay();
      setUserSelectedExecutorProfile(targetProfile);
    };

    window.addEventListener(
      CREATE_AGENT_SESSION_EVENT,
      handleCreateAgentSession
    );
    return () => {
      window.removeEventListener(
        CREATE_AGENT_SESSION_EVENT,
        handleCreateAgentSession
      );
    };
  }, [
    createSessionMutation,
    effectiveProjectId,
    isGitProject,
    openCreateSessionOverlay,
    profiles,
    safeFallbackWorkspaceId,
    selectedWorkspaceOption,
  ]);

  // Stable props for the conversation view: the view mounts placement slots
  // from a useLayoutEffect keyed on these props — fresh object literals per
  // render would re-run that effect every render and, combined with the
  // placement provider's version bump, loop into "Maximum update depth".
  const shouldAutoMarkSessionViewed =
    effectiveActiveTab === 'workspace' || effectiveActiveTab === 'kanban';
  const workspaceConversationViewProps = useMemo(
    () => ({
      workspaceId: workspaceExecutionWorkspaceId!,
      sessionId: workspaceExecutionSessionId,
      interactive: true,
      markViewed: shouldAutoMarkSessionViewed,
      showSessionSelector: true,
      onSessionCreated: handleCreatedSession,
      onSessionSelected: handleSelectedSession,
      onCreateSessionRequested: openCreateSessionOverlay,
      className: 'h-full',
      imagePreviewPresentation: 'workspace-tab' as const,
      conversationWidthMode: 'workspace' as const,
    }),
    [
      workspaceExecutionWorkspaceId,
      workspaceExecutionSessionId,
      shouldAutoMarkSessionViewed,
      handleCreatedSession,
      handleSelectedSession,
      openCreateSessionOverlay,
    ]
  );
  const rightSessionConversationViewProps = useMemo(
    () =>
      rightSessionWorkspaceId && rightSessionId
        ? {
            workspaceId: rightSessionWorkspaceId,
            sessionId: rightSessionId,
            interactive: true,
            markViewed: shouldAutoMarkSessionViewed,
            showSessionSelector: true,
            onSessionCreated: handleCreatedSession,
            onSessionSelected: handleSelectedSession,
            onCreateSessionRequested: openCreateSessionOverlay,
            className: 'h-full',
          }
        : null,
    [
      handleCreatedSession,
      handleSelectedSession,
      openCreateSessionOverlay,
      rightSessionId,
      rightSessionWorkspaceId,
      shouldAutoMarkSessionViewed,
    ]
  );

  const handleSessionControlsPresetChange = useCallback(
    (preset: SessionControlsPreset | null) => {
      sessionControlsPresetRef.current = preset;
    },
    []
  );

  const isSubmittingCreateRef = useRef(false);
  const handleCreateModeChange = useCallback(
    (nextMode: SessionCreationMode) => {
      setUserCreateMode(nextMode);
      clearLinkedWorktreeIssues();
    },
    [clearLinkedWorktreeIssues]
  );

  const overlayProps = {
    createMode,
    setCreateMode: handleCreateModeChange,
    workspaceBranchOptions,
    createWorkspaceValue,
    setCreateWorkspaceValue,
    profiles,
    selectedExecutorProfile,
    setSelectedExecutorProfile: setUserSelectedExecutorProfile,
    repoBranchConfigs,
    setRepoBranch: handleRepoBranchChange,
    isLoadingRepoBranches,
    gitInitIncomplete: isGitInitIncomplete,
    isGitProject,
    linkedWorktreeItems: linkedWorktreeSelection.items,
    onToggleLinkedWorktree: linkedWorktreeSelection.toggleItem,
    onToggleAllLinkedWorktrees: linkedWorktreeSelection.toggleAll,
    onLinkedWorktreeBranchChange: linkedWorktreeSelection.setBaseBranch,
    linkedWorktreeIssues: linkedWorktreeSelection.preflightIssues,
    canCreateSession,
    isCreatePending:
      linkedWorktreeSelection.isPreflighting || createSessionMutation.isPending,
    createError: createSessionMutation.error,
    onSubmitCreate: async (input?: { includeUncommitted?: boolean }) => {
      if (isSubmittingCreateRef.current || createSessionMutation.isPending) {
        return;
      }
      isSubmittingCreateRef.current = true;
      const originProjectId = effectiveProjectIdRef.current;
      try {
        if (createMode === 'new_workspace' && originProjectId) {
          const confirmed = await confirmWorktreeCreation(originProjectId, t);
          if (!confirmed || effectiveProjectIdRef.current !== originProjectId) {
            return;
          }
        }
        if (isGitProject && createMode === 'new_workspace') {
          const preflight = await runLinkedWorktreePreflight({
            includeUncommitted: Boolean(input?.includeUncommitted),
            repos: getWorkspaceRepoInputs(),
            fallbackErrorMessage: CREATE_SESSION_ERROR_FALLBACK,
          });
          if (
            !preflight.ok ||
            effectiveProjectIdRef.current !== originProjectId
          ) {
            return;
          }
          createSessionMutation.mutate({
            ...input,
            linkedWorktreeRepos:
              preflight.linkedWorktreeRepos.length > 0
                ? preflight.linkedWorktreeRepos
                : undefined,
          });
          return;
        }
        if (effectiveProjectIdRef.current !== originProjectId) {
          return;
        }
        createSessionMutation.mutate(input);
      } finally {
        isSubmittingCreateRef.current = false;
      }
    },
    onClose: () => handleCreateOverlayOpenChange(false),
    dismissible: !showEmptyCreateForm,
    onSessionControlsPresetChange: handleSessionControlsPresetChange,
  };

  const branchHeaderWorkspaceId =
    isWorkspaceRoute && workspaceExecutionWorkspaceId
      ? workspaceExecutionWorkspaceId
      : bindExecutionConversation && showRightSession && visibleRightSession
        ? visibleRightSession.workspaceId
        : null;

  return (
    <div ref={rootRef} className="h-full flex overflow-hidden bg-transparent">
      <div className="relative flex-1 min-w-0 flex flex-col overflow-hidden">
        {isSlotSurfaceAttached && isGitProject && branchHeaderWorkspaceId ? (
          <BranchInfoHeader workspaceId={branchHeaderWorkspaceId} />
        ) : null}
        <div className="right-panel-conversation-region relative flex-1 min-h-0 overflow-hidden">
          {isSlotSurfaceAttached ? (
            isWorkspaceRoute && workspaceExecutionWorkspaceId ? (
              <div className="h-full min-h-0 overflow-hidden">
                <KanbanSessionConversationView
                  {...workspaceConversationViewProps}
                />
              </div>
            ) : bindExecutionConversation &&
              showRightSession &&
              visibleRightSession &&
              rightSessionConversationViewProps ? (
              <div className="h-full min-h-0 overflow-hidden">
                <KanbanSessionConversationView
                  {...rightSessionConversationViewProps}
                />
              </div>
            ) : bindExecutionConversation && isRightSessionPending ? (
              <div className="workspace-loading-state flex h-full min-h-0 flex-col items-center justify-center gap-3 p-6 text-sm">
                <Loader2 className="h-6 w-6 animate-spin" />
                <div className="workspace-loading-panel flex flex-col items-center gap-1 px-5 py-4">
                  <p className="font-medium text-foreground">
                    {i18n.t('panels:ui.rightPanel.loadingSession')}
                  </p>
                  <p className="text-xs text-muted-foreground">
                    {i18n.t(
                      'panels:ui.rightPanel.preparingTheConversationPanel'
                    )}
                  </p>
                </div>
              </div>
            ) : null
          ) : null}

          {isSlotSurfaceAttached &&
          !(isCreateOverlayVisible && stageCreationHost) &&
          (isCreateOverlayVisible || showEmptyCreateForm) ? (
            <CreateSessionOverlay
              key={effectiveProjectId ?? 'create-session'}
              {...overlayProps}
            />
          ) : null}
          {isCreateOverlayVisible && stageCreationHost
            ? createPortal(
                <CreateSessionOverlay
                  key={effectiveProjectId ?? 'create-session'}
                  {...overlayProps}
                  dismissible
                />,
                stageCreationHost
              )
            : null}
        </div>
      </div>
    </div>
  );
}
