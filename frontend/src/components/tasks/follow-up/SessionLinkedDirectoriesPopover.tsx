import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useInRouterContext, useNavigate } from 'react-router-dom';
import {
  AlertTriangle,
  ArrowLeft,
  Folder,
  FolderGit2,
  FolderPlus,
  GitBranch,
  Info,
  Link2,
  Loader2,
  LoaderCircle,
  X,
} from 'lucide-react';
import type {
  ConversationActiveBinding,
  Project,
  ProjectLinksChanged,
  ProjectLinkView,
  RepoWithTargetBranch,
  SessionExtraDirectoriesChanged,
  SessionExtraDirectoryView,
  WorkspaceReposChanged,
} from 'shared/types';
import { FolderPickerDialog } from '@/components/dialogs';
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from '@/components/ui/popover';
import { toast } from '@/components/ui/toast';
import { AGENT_EVENTS_CHANNEL } from '@/features/agents/events';
import type { AgentEventEnvelope } from '@/features/agents/types';
import { conversationApi } from '@/features/conversation/conversationApi';
import { useAttemptRepo } from '@/hooks/useAttemptRepo';
import {
  attemptsApi,
  openSettingsSurface,
  projectsApi,
  sessionsApi,
} from '@/lib/api';
import { configuredBackendTransport } from '@/lib/backendTransport';
import { getErrorMessage } from '@/lib/modals';
import { cn } from '@/lib/utils';

export const SESSION_EXTRA_DIRECTORIES_QUERY_KEY = 'session-extra-directories';
export const SESSION_ADDITIONAL_DIRS_CAPABILITY_QUERY_KEY =
  'session-additional-dirs-capability';
const PROJECT_LINKS_CHANGED_EVENT = 'project-links-changed';
const SESSION_EXTRA_DIRECTORIES_CHANGED_EVENT =
  'session-extra-directories-changed';
const WORKSPACE_REPOS_CHANGED_EVENT = 'workspace-repos-changed';

const KNOWN_NATIVE_ADDITIONAL_DIRS_AGENTS = new Set([
  'claude_code',
  'claude',
  'claude_native',
  'codex',
  'codex_native',
  'muse_code',
  'muse',
  'muse_native',
]);

function isKnownNativeAdditionalDirsAgent(
  agentId: string | null | undefined
): boolean {
  if (!agentId) return false;
  const normalized = agentId
    .trim()
    .toLowerCase()
    .replace(/^builtin:/, '')
    .replace(/[\s-]+/g, '_');
  return KNOWN_NATIVE_ADDITIONAL_DIRS_AGENTS.has(normalized);
}

export function resolveAdditionalDirectoriesSupported({
  binding,
  agentId,
  catalogSupported,
}: {
  binding?: ConversationActiveBinding | null;
  agentId?: string | null;
  catalogSupported?: boolean | null;
}): boolean | null {
  if (binding?.capabilities?.additional_directories === true) {
    return true;
  }
  if (catalogSupported === true) {
    return true;
  }
  if (
    binding?.capabilities?.protocol_version === 'native-v1' ||
    isKnownNativeAdditionalDirsAgent(binding?.agent_type) ||
    isKnownNativeAdditionalDirsAgent(agentId)
  ) {
    return true;
  }
  const hasLiveBindingSession = Boolean(binding?.acp_session_id?.trim());
  if (
    hasLiveBindingSession &&
    binding?.capabilities?.additional_directories === false
  ) {
    return false;
  }
  return null;
}

export interface SessionLinkedDirectoriesPopoverProps {
  sessionId: string;
  projectId?: string | null;
  workspaceId?: string | null;
  workspaceBranch?: string | null;
  useWorktree?: boolean;
  additionalDirectoriesSupported?: boolean | null;
  disabled?: boolean;
  align?: 'start' | 'center' | 'end';
}

export function normalizePathKey(path: string): string {
  let normalized = path.trim().replace(/\\/g, '/');
  if (/^\/\/\?\/unc\//i.test(normalized)) {
    normalized = `//${normalized.slice(8)}`;
  } else if (normalized.startsWith('//?/')) {
    normalized = normalized.slice(4);
  }
  if (!normalized) return '';
  if (/^\/+$/.test(normalized)) {
    return '/';
  }
  if (/^[a-zA-Z]:\/+$/.test(normalized)) {
    return `${normalized.slice(0, 2).toLowerCase()}/`;
  }
  normalized = normalized.replace(/\/+$/, '');
  if (/^[a-zA-Z]:/.test(normalized) || normalized.startsWith('//')) {
    return normalized.toLowerCase();
  }
  return normalized;
}

function ManageProjectLinksAction({
  projectId,
  label,
  onAfterNavigate,
}: {
  projectId: string;
  label: string;
  onAfterNavigate: () => void;
}) {
  const navigate = useNavigate();
  const handleClick = useCallback(() => {
    openSettingsSurface(
      navigate,
      `/settings/projects?projectId=${encodeURIComponent(projectId)}`
    );
    onAfterNavigate();
  }, [navigate, onAfterNavigate, projectId]);

  return (
    <button
      type="button"
      onClick={handleClick}
      className="rounded-sm px-1 py-0.5 text-xs text-muted-foreground transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary/35 motion-reduce:transition-none"
      data-testid="linked-dirs-manage-project"
    >
      {label}
    </button>
  );
}

function FallbackManageProjectLinksAction({
  projectId,
  label,
  onAfterNavigate,
}: {
  projectId: string;
  label: string;
  onAfterNavigate: () => void;
}) {
  const handleClick = useCallback(() => {
    openSettingsSurface(
      (path) => {
        if (typeof window !== 'undefined') {
          window.location.assign(path);
        }
      },
      `/settings/projects?projectId=${encodeURIComponent(projectId)}`
    );
    onAfterNavigate();
  }, [onAfterNavigate, projectId]);

  return (
    <button
      type="button"
      onClick={handleClick}
      className="rounded-sm px-1 py-0.5 text-xs text-muted-foreground transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary/35 motion-reduce:transition-none"
      data-testid="linked-dirs-manage-project"
    >
      {label}
    </button>
  );
}

export function SessionLinkedDirectoriesPopover({
  sessionId,
  projectId = null,
  workspaceId = null,
  workspaceBranch = null,
  useWorktree = false,
  additionalDirectoriesSupported,
  disabled = false,
  align = 'start',
}: SessionLinkedDirectoriesPopoverProps) {
  const { t } = useTranslation(['conversation']);
  const queryClient = useQueryClient();
  const inRouterContext = useInRouterContext();
  const [open, setOpen] = useState(false);
  const [pickerOpen, setPickerOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState('');
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [joiningProjectIds, setJoiningProjectIds] = useState<string[]>([]);
  const mountedRef = useRef(true);
  const activeSessionIdRef = useRef(sessionId);
  activeSessionIdRef.current = sessionId;
  const activeWorkspaceIdRef = useRef(workspaceId);
  activeWorkspaceIdRef.current = workspaceId;
  const joiningProjectIdsRef = useRef(new Set<string>());
  const busyActionRef = useRef<string | null>(null);
  const choosingFolderRef = useRef(false);

  const isWorktreeMode = Boolean(useWorktree && workspaceId);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (!workspaceId) {
      setJoiningProjectIds([]);
      return;
    }
    const prefix = `${workspaceId}:`;
    const activeIds: string[] = [];
    joiningProjectIdsRef.current.forEach((key) => {
      if (key.startsWith(prefix)) {
        activeIds.push(key.slice(prefix.length));
      }
    });
    setJoiningProjectIds(activeIds);
  }, [workspaceId]);

  useEffect(() => {
    busyActionRef.current = null;
    setBusyAction(null);
  }, [sessionId]);

  const queryKey = useMemo(
    () => [SESSION_EXTRA_DIRECTORIES_QUERY_KEY, sessionId] as const,
    [sessionId]
  );
  const capabilityQueryKey = useMemo(
    () => [SESSION_ADDITIONAL_DIRS_CAPABILITY_QUERY_KEY, sessionId] as const,
    [sessionId]
  );
  const projectLinksQueryKey = useMemo(
    () => ['projectLinks', projectId] as const,
    [projectId]
  );

  const { data: directories = [] } = useQuery<SessionExtraDirectoryView[]>({
    queryKey,
    queryFn: () => sessionsApi.listExtraDirectories(sessionId),
    enabled: Boolean(sessionId),
    staleTime: 15_000,
  });

  const { repos: workspaceRepos } = useAttemptRepo(
    isWorktreeMode ? (workspaceId ?? undefined) : undefined,
    { enabled: isWorktreeMode }
  );

  const { data: rawProjectLinks = [] } = useQuery<ProjectLinkView[]>({
    queryKey: projectLinksQueryKey,
    queryFn: () => projectsApi.listLinks(projectId!),
    enabled: isWorktreeMode && Boolean(projectId),
    staleTime: 15_000,
  });

  const { data: inferredAdditionalDirsSupported } = useQuery<boolean | null>({
    queryKey: capabilityQueryKey,
    queryFn: async () => {
      const detail = await conversationApi.detail(sessionId, { tailTurns: 1 });
      return resolveAdditionalDirectoriesSupported({
        binding: detail?.active_binding,
        agentId: detail?.summary?.agent_id,
      });
    },
    enabled:
      open &&
      Boolean(sessionId) &&
      additionalDirectoriesSupported === undefined,
    staleTime: 5_000,
  });

  const resolvedAdditionalDirsSupported =
    additionalDirectoriesSupported !== undefined
      ? additionalDirectoriesSupported
      : (inferredAdditionalDirsSupported ?? null);

  const { data: allProjects = [], isLoading: loadingProjects } = useQuery<
    Project[]
  >({
    queryKey: ['projects', 'all'],
    queryFn: () => projectsApi.getAll(),
    enabled: open && pickerOpen,
    staleTime: 30_000,
  });

  useEffect(() => {
    const listen = configuredBackendTransport.listen?.bind(
      configuredBackendTransport
    );
    if (!sessionId || !listen) return;
    let active = true;
    const unlisteners: Array<() => void> = [];

    const register = async () => {
      try {
        const unlistenSession = await listen<SessionExtraDirectoriesChanged>(
          SESSION_EXTRA_DIRECTORIES_CHANGED_EVENT,
          (payload) => {
            if (!active) return;
            if (!payload?.session_id || payload.session_id === sessionId) {
              void queryClient.invalidateQueries({ queryKey });
              void queryClient.invalidateQueries({
                queryKey: capabilityQueryKey,
              });
            }
          }
        );
        if (!active) {
          unlistenSession();
          return;
        }
        unlisteners.push(unlistenSession);

        const unlistenProject = await listen<ProjectLinksChanged>(
          PROJECT_LINKS_CHANGED_EVENT,
          (payload) => {
            if (!active) return;
            if (
              !projectId ||
              !payload?.project_id ||
              payload.project_id === projectId
            ) {
              void queryClient.invalidateQueries({ queryKey });
              void queryClient.invalidateQueries({
                queryKey: capabilityQueryKey,
              });
              if (projectId) {
                void queryClient.invalidateQueries({
                  queryKey: projectLinksQueryKey,
                });
              }
            }
          }
        );
        if (!active) {
          unlistenProject();
          return;
        }
        unlisteners.push(unlistenProject);

        if (isWorktreeMode && workspaceId) {
          const unlistenWorkspaceRepos = await listen<WorkspaceReposChanged>(
            WORKSPACE_REPOS_CHANGED_EVENT,
            (payload) => {
              if (!active) return;
              if (
                !payload?.workspace_id ||
                payload.workspace_id === workspaceId
              ) {
                void queryClient.invalidateQueries({ queryKey });
              }
            }
          );
          if (!active) {
            unlistenWorkspaceRepos();
            return;
          }
          unlisteners.push(unlistenWorkspaceRepos);
        }

        const unlistenAgent = await listen<AgentEventEnvelope>(
          AGENT_EVENTS_CHANNEL,
          (payload) => {
            if (!active) return;
            if (payload?.session_id && payload.session_id !== sessionId) {
              return;
            }
            const kind = payload?.event?.kind;
            if (
              kind === 'session_created' ||
              kind === 'session_linked' ||
              kind === 'session_bind_ready' ||
              kind === 'session_config_stale'
            ) {
              void queryClient.invalidateQueries({
                queryKey: capabilityQueryKey,
              });
            }
          }
        );
        if (!active) {
          unlistenAgent();
          return;
        }
        unlisteners.push(unlistenAgent);
      } catch {
        // Ignore transport subscription errors in non-live environments.
      }
    };

    void register();
    return () => {
      active = false;
      unlisteners.forEach((unlisten) => unlisten());
    };
  }, [
    capabilityQueryKey,
    isWorktreeMode,
    projectId,
    projectLinksQueryKey,
    queryClient,
    queryKey,
    sessionId,
    workspaceId,
  ]);

  const handleOpenChange = useCallback((nextOpen: boolean) => {
    setOpen(nextOpen);
    if (!nextOpen) {
      setPickerOpen(false);
      setSearchQuery('');
    }
  }, []);

  const isolatedMembers = useMemo<RepoWithTargetBranch[]>(() => {
    if (!isWorktreeMode) return [];
    return [...workspaceRepos].sort(
      (a, b) => Number(b.is_primary) - Number(a.is_primary)
    );
  }, [isWorktreeMode, workspaceRepos]);

  const isolatedLookup = useMemo(() => {
    const projectIds = new Set<string>();
    const paths = new Set<string>();
    for (const repo of isolatedMembers) {
      if (repo.source_project_id) {
        projectIds.add(repo.source_project_id);
      }
      const normalized = normalizePathKey(repo.path);
      if (normalized) {
        paths.add(normalized);
      }
    }
    return { projectIds, paths };
  }, [isolatedMembers]);

  const unisolatedLinkedProjects = useMemo(() => {
    if (!isWorktreeMode) return [];
    const seen = new Set<string>();
    const result: Array<ProjectLinkView & { target_project_id: string }> = [];
    for (const link of rawProjectLinks) {
      if (!link.is_git || !link.target_project_id || !link.path_exists) {
        continue;
      }
      if (projectId && link.target_project_id === projectId) {
        continue;
      }
      if (seen.has(link.target_project_id)) {
        continue;
      }
      if (isolatedLookup.projectIds.has(link.target_project_id)) {
        continue;
      }
      const normalizedLinkPath = normalizePathKey(link.resolved_path);
      if (normalizedLinkPath && isolatedLookup.paths.has(normalizedLinkPath)) {
        continue;
      }
      seen.add(link.target_project_id);
      result.push(link as ProjectLinkView & { target_project_id: string });
    }
    return result;
  }, [isWorktreeMode, isolatedLookup, projectId, rawProjectLinks]);

  const unisolatedLookup = useMemo(() => {
    const projectIds = new Set<string>();
    const paths = new Set<string>();
    for (const link of unisolatedLinkedProjects) {
      projectIds.add(link.target_project_id);
      const normalized = normalizePathKey(link.resolved_path);
      if (normalized) {
        paths.add(normalized);
      }
    }
    return { projectIds, paths };
  }, [unisolatedLinkedProjects]);

  const projectLinks = useMemo(
    () => directories.filter((entry) => entry.source === 'project_link'),
    [directories]
  );

  const visibleProjectLinks = useMemo(() => {
    if (!isWorktreeMode) return projectLinks;
    return projectLinks.filter((entry) => {
      if (
        entry.target_project_id &&
        (isolatedLookup.projectIds.has(entry.target_project_id) ||
          unisolatedLookup.projectIds.has(entry.target_project_id))
      ) {
        return false;
      }
      const normalizedPath = normalizePathKey(entry.path);
      if (
        normalizedPath &&
        (isolatedLookup.paths.has(normalizedPath) ||
          unisolatedLookup.paths.has(normalizedPath))
      ) {
        return false;
      }
      return true;
    });
  }, [isWorktreeMode, isolatedLookup, projectLinks, unisolatedLookup]);

  const sessionOverrides = useMemo(
    () => directories.filter((entry) => entry.source === 'session_override'),
    [directories]
  );

  const additionalIsolatedCount = useMemo(() => {
    if (!isWorktreeMode || isolatedMembers.length === 0) return 0;
    const hasPrimaryFlag = isolatedMembers.some((repo) => repo.is_primary);
    return hasPrimaryFlag
      ? isolatedMembers.filter((repo) => !repo.is_primary).length
      : Math.max(0, isolatedMembers.length - 1);
  }, [isWorktreeMode, isolatedMembers]);

  const effectiveCount = isWorktreeMode
    ? additionalIsolatedCount +
      unisolatedLinkedProjects.length +
      visibleProjectLinks.length +
      sessionOverrides.length
    : directories.length;

  const hasVisibleEntries =
    (isWorktreeMode &&
      (isolatedMembers.length > 0 || unisolatedLinkedProjects.length > 0)) ||
    visibleProjectLinks.length > 0 ||
    sessionOverrides.length > 0;

  const showAcpUnsupportedNotice =
    resolvedAdditionalDirsSupported === false && directories.length > 0;

  const availableProjects = useMemo(() => {
    const mountedProjectIds = new Set(
      directories
        .map((entry) => entry.target_project_id)
        .filter((id): id is string => Boolean(id))
    );
    const mountedPaths = new Set(
      directories.map((entry) => normalizePathKey(entry.path))
    );
    if (isWorktreeMode) {
      isolatedLookup.projectIds.forEach((id) => mountedProjectIds.add(id));
      isolatedLookup.paths.forEach((path) => mountedPaths.add(path));
    }
    const needle = searchQuery.trim().toLowerCase();

    return allProjects.filter((project) => {
      if (project.hidden || project.is_home) return false;
      if (projectId && project.id === projectId) return false;
      if (mountedProjectIds.has(project.id)) return false;
      if (
        project.root_path &&
        mountedPaths.has(normalizePathKey(project.root_path))
      ) {
        return false;
      }
      if (!needle) return true;
      return (
        project.name.toLowerCase().includes(needle) ||
        project.root_path.toLowerCase().includes(needle)
      );
    });
  }, [
    allProjects,
    directories,
    isWorktreeMode,
    isolatedLookup,
    projectId,
    searchQuery,
  ]);

  const handleJoinIsolation = useCallback(
    async (link: ProjectLinkView & { target_project_id: string }) => {
      const targetWorkspaceId = workspaceId;
      const targetSessionId = sessionId;
      const targetProjectId = link.target_project_id;
      if (!targetWorkspaceId || !targetProjectId) return;
      const joinKey = `${targetWorkspaceId}:${targetProjectId}`;
      if (joiningProjectIdsRef.current.has(joinKey)) return;

      joiningProjectIdsRef.current.add(joinKey);
      setJoiningProjectIds((prev) =>
        prev.includes(targetProjectId) ? prev : [...prev, targetProjectId]
      );
      try {
        await attemptsApi.addLinkedRepo(
          targetWorkspaceId,
          targetProjectId,
          undefined,
          targetSessionId
        );
        await Promise.all([
          queryClient.invalidateQueries({
            queryKey: ['attemptRepo', targetWorkspaceId],
          }),
          queryClient.invalidateQueries({
            queryKey: ['workspaceRepoStatuses', targetWorkspaceId],
          }),
          queryClient.invalidateQueries({
            queryKey: [SESSION_EXTRA_DIRECTORIES_QUERY_KEY, targetSessionId],
          }),
        ]);
        if (
          mountedRef.current &&
          activeWorkspaceIdRef.current === targetWorkspaceId
        ) {
          toast.success(
            t('conversation:linkedDirs.joinedSuccess', {
              name: link.display_name,
            })
          );
        }
      } catch (error) {
        if (
          mountedRef.current &&
          activeWorkspaceIdRef.current === targetWorkspaceId
        ) {
          toast.error(
            t('conversation:linkedDirs.joinFailed', {
              name: link.display_name,
              error: getErrorMessage(error),
            })
          );
        }
      } finally {
        joiningProjectIdsRef.current.delete(joinKey);
        if (
          mountedRef.current &&
          activeWorkspaceIdRef.current === targetWorkspaceId
        ) {
          setJoiningProjectIds((prev) =>
            prev.filter((id) => id !== targetProjectId)
          );
        }
      }
    },
    [queryClient, sessionId, t, workspaceId]
  );

  const handleRemoveEntry = useCallback(
    async (entryId: string) => {
      const targetSessionId = sessionId;
      if (!targetSessionId) return;
      const actionKey = `${targetSessionId}:remove:${entryId}`;
      if (busyActionRef.current) return;
      busyActionRef.current = actionKey;
      setBusyAction(`remove:${entryId}`);
      try {
        const updated = await sessionsApi.removeExtraDirectory(
          targetSessionId,
          entryId
        );
        queryClient.setQueryData(
          [SESSION_EXTRA_DIRECTORIES_QUERY_KEY, targetSessionId],
          updated
        );
      } catch (error) {
        if (
          mountedRef.current &&
          activeSessionIdRef.current === targetSessionId
        ) {
          toast.error(getErrorMessage(error));
        }
      } finally {
        if (busyActionRef.current === actionKey) {
          busyActionRef.current = null;
        }
        if (
          mountedRef.current &&
          activeSessionIdRef.current === targetSessionId
        ) {
          setBusyAction((prev) => (prev === `remove:${entryId}` ? null : prev));
        }
      }
    },
    [queryClient, sessionId]
  );

  const handleAddProject = useCallback(
    async (project: Project) => {
      const targetSessionId = sessionId;
      if (!targetSessionId) return;
      const actionKey = `${targetSessionId}:add-project:${project.id}`;
      if (busyActionRef.current) return;
      busyActionRef.current = actionKey;
      setBusyAction(`add-project:${project.id}`);
      try {
        const updated = await sessionsApi.addExtraDirectory(targetSessionId, {
          targetProjectId: project.id,
          persistToProject: false,
        });
        queryClient.setQueryData(
          [SESSION_EXTRA_DIRECTORIES_QUERY_KEY, targetSessionId],
          updated
        );
        if (
          mountedRef.current &&
          activeSessionIdRef.current === targetSessionId
        ) {
          setPickerOpen(false);
          setSearchQuery('');
        }
      } catch (error) {
        if (
          mountedRef.current &&
          activeSessionIdRef.current === targetSessionId
        ) {
          toast.error(getErrorMessage(error));
        }
      } finally {
        if (busyActionRef.current === actionKey) {
          busyActionRef.current = null;
        }
        if (
          mountedRef.current &&
          activeSessionIdRef.current === targetSessionId
        ) {
          setBusyAction((prev) =>
            prev === `add-project:${project.id}` ? null : prev
          );
        }
      }
    },
    [queryClient, sessionId]
  );

  const handleChooseFolder = useCallback(async () => {
    if (choosingFolderRef.current || busyActionRef.current) return;
    const targetSessionId = sessionId;
    if (!targetSessionId) return;
    const actionKey = `${targetSessionId}:choose-folder`;
    choosingFolderRef.current = true;
    busyActionRef.current = actionKey;
    setBusyAction('choose-folder');
    try {
      const selectedPath = await FolderPickerDialog.show({
        title: t('conversation:linkedDirs.chooseFolderTitle'),
      });
      if (
        !selectedPath ||
        !mountedRef.current ||
        activeSessionIdRef.current !== targetSessionId
      ) {
        return;
      }
      const updated = await sessionsApi.addExtraDirectory(targetSessionId, {
        path: selectedPath,
        persistToProject: false,
      });
      if (
        !mountedRef.current ||
        activeSessionIdRef.current !== targetSessionId
      ) {
        return;
      }
      queryClient.setQueryData(
        [SESSION_EXTRA_DIRECTORIES_QUERY_KEY, targetSessionId],
        updated
      );
    } catch (error) {
      if (
        mountedRef.current &&
        activeSessionIdRef.current === targetSessionId
      ) {
        toast.error(getErrorMessage(error));
      }
    } finally {
      choosingFolderRef.current = false;
      if (busyActionRef.current === actionKey) {
        busyActionRef.current = null;
      }
      if (
        mountedRef.current &&
        activeSessionIdRef.current === targetSessionId
      ) {
        setBusyAction((prev) => (prev === 'choose-folder' ? null : prev));
      }
    }
  }, [queryClient, sessionId, t]);

  const renderManageProjectAction = () => {
    if (!projectId) return null;
    if (inRouterContext) {
      return (
        <ManageProjectLinksAction
          projectId={projectId}
          label={t('conversation:linkedDirs.manage')}
          onAfterNavigate={() => setOpen(false)}
        />
      );
    }
    return (
      <FallbackManageProjectLinksAction
        projectId={projectId}
        label={t('conversation:linkedDirs.manage')}
        onAfterNavigate={() => setOpen(false)}
      />
    );
  };

  const triggerAriaLabel =
    effectiveCount > 0
      ? t('conversation:linkedDirs.titleWithCount', { count: effectiveCount })
      : t('conversation:linkedDirs.title');

  const showManageOnIsolated = isWorktreeMode && isolatedMembers.length > 0;
  const showManageOnUnisolated =
    isWorktreeMode &&
    !showManageOnIsolated &&
    unisolatedLinkedProjects.length > 0;
  const showManageOnProjectLinks =
    !showManageOnIsolated && !showManageOnUnisolated;

  return (
    <Popover open={open} onOpenChange={handleOpenChange}>
      <PopoverTrigger asChild>
        <button
          type="button"
          className={cn(
            'composer-cockpit-footer-trigger h-7',
            effectiveCount > 0 && 'text-foreground'
          )}
          data-testid="composer-footer-linked-dirs"
          aria-label={triggerAriaLabel}
          title={triggerAriaLabel}
          disabled={disabled}
        >
          <Link2
            className="h-3.5 w-3.5 shrink-0 opacity-80"
            aria-hidden="true"
          />
          {effectiveCount > 0 ? (
            <span
              className="tabular-nums"
              data-testid="composer-footer-linked-dirs-count"
            >
              {effectiveCount}
            </span>
          ) : null}
        </button>
      </PopoverTrigger>
      <PopoverContent
        side="top"
        align={align}
        sideOffset={8}
        className="w-80 rounded-lg bg-[var(--surface-popover)] p-3 text-popover-foreground motion-reduce:animate-none"
        data-testid="session-linked-dirs-popover"
      >
        {showAcpUnsupportedNotice ? (
          <div
            role="status"
            data-testid="linked-dirs-acp-unsupported"
            className="mb-2.5 flex items-start gap-2 rounded-md border border-[hsl(var(--warning)/0.34)] bg-[hsl(var(--warning)/0.12)] px-2.5 py-2 text-xs text-[var(--status-warning-text)]"
          >
            <Info className="mt-0.5 h-3.5 w-3.5 shrink-0" aria-hidden="true" />
            <span>{t('conversation:linkedDirs.acpUnsupported')}</span>
          </div>
        ) : null}

        {pickerOpen ? (
          <div className="space-y-2" data-testid="linked-dirs-project-picker">
            <div className="flex items-center gap-1.5">
              <button
                type="button"
                onClick={() => {
                  setPickerOpen(false);
                  setSearchQuery('');
                }}
                className="inline-flex h-6 w-6 items-center justify-center rounded-sm text-muted-foreground transition-colors hover:bg-[var(--surface-control-hover)] hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary/35 motion-reduce:transition-none"
                aria-label={t('conversation:linkedDirs.back')}
              >
                <ArrowLeft className="h-3.5 w-3.5" aria-hidden="true" />
              </button>
              <span className="text-sm text-foreground">
                {t('conversation:linkedDirs.linkProject')}
              </span>
            </div>

            <input
              type="text"
              value={searchQuery}
              onChange={(event) => setSearchQuery(event.target.value)}
              placeholder={t('conversation:linkedDirs.searchPlaceholder')}
              aria-label={t('conversation:linkedDirs.searchPlaceholder')}
              autoFocus
              className="h-8 w-full rounded-md border border-[var(--border-subtle)] bg-[var(--surface-raised-control)] px-2.5 text-xs text-foreground placeholder:text-muted-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary/35"
            />

            <div className="max-h-48 space-y-0.5 overflow-y-auto overscroll-contain">
              {loadingProjects ? (
                <div
                  className="flex items-center justify-center px-2 py-2 text-muted-foreground"
                  data-testid="linked-dirs-projects-loading"
                >
                  <Loader2
                    className="h-3 w-3 animate-spin"
                    aria-hidden="true"
                  />
                </div>
              ) : availableProjects.length > 0 ? (
                availableProjects.map((project) => {
                  const ProjectIcon = project.is_git ? FolderGit2 : Folder;
                  const isAdding = busyAction === `add-project:${project.id}`;
                  return (
                    <button
                      key={project.id}
                      type="button"
                      disabled={Boolean(busyAction)}
                      onClick={() => void handleAddProject(project)}
                      className="flex w-full items-start gap-2 rounded-sm px-2 py-1.5 text-left transition-colors hover:bg-[var(--surface-control-hover)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary/35 disabled:opacity-50 motion-reduce:transition-none"
                      data-testid={`linked-dirs-project-option-${project.id}`}
                    >
                      <ProjectIcon
                        className="mt-0.5 h-3.5 w-3.5 shrink-0 text-muted-foreground"
                        aria-hidden="true"
                      />
                      <span className="min-w-0 flex-1">
                        <span className="block truncate text-sm text-foreground">
                          {project.name}
                        </span>
                        <span className="block truncate font-mono text-xs text-muted-foreground">
                          {project.root_path}
                        </span>
                      </span>
                      {isAdding ? (
                        <span
                          className="shrink-0 text-muted-foreground"
                          data-testid={`linked-dirs-project-adding-${project.id}`}
                        >
                          <Loader2
                            className="h-3 w-3 animate-spin"
                            aria-hidden="true"
                          />
                        </span>
                      ) : null}
                    </button>
                  );
                })
              ) : (
                <p className="px-2 py-3 text-center text-xs text-muted-foreground">
                  {t('conversation:linkedDirs.noAvailableProjects')}
                </p>
              )}
            </div>
          </div>
        ) : (
          <div>
            {isWorktreeMode && isolatedMembers.length > 0 ? (
              <div
                className="space-y-1.5"
                data-testid="linked-dirs-isolated-section"
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="text-xs text-muted-foreground">
                    {t('conversation:linkedDirs.isolatedMembers')}
                  </span>
                  {showManageOnIsolated ? renderManageProjectAction() : null}
                </div>
                <ul className="space-y-1">
                  {isolatedMembers.map((repo) => {
                    const displayBranch =
                      workspaceBranch?.trim() || repo.target_branch;
                    return (
                      <li
                        key={repo.id}
                        className="flex items-center gap-2 rounded-md px-1.5 py-1"
                        data-testid={`linked-dir-isolated-${repo.id}`}
                      >
                        <GitBranch
                          className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
                          aria-hidden="true"
                        />
                        <div className="flex min-w-0 flex-1 items-center gap-1.5">
                          <span
                            className="truncate text-sm text-foreground"
                            title={repo.display_name}
                          >
                            {repo.display_name}
                          </span>
                          {repo.is_primary ? (
                            <span className="shrink-0 rounded-sm bg-muted px-1.5 py-0.5 text-[11px] leading-none text-muted-foreground">
                              {t('conversation:linkedDirs.primaryBadge')}
                            </span>
                          ) : null}
                        </div>
                        {displayBranch ? (
                          <span
                            className="max-w-28 shrink-0 truncate rounded-sm border border-[var(--border-subtle)] bg-muted/50 px-1.5 py-0.5 font-mono text-xs text-muted-foreground"
                            title={displayBranch}
                          >
                            {displayBranch}
                          </span>
                        ) : null}
                      </li>
                    );
                  })}
                </ul>
              </div>
            ) : null}

            {isWorktreeMode && unisolatedLinkedProjects.length > 0 ? (
              <div
                className={cn(
                  'space-y-1.5',
                  isolatedMembers.length > 0 && 'mt-3'
                )}
                data-testid="linked-dirs-unisolated-section"
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="text-xs text-muted-foreground">
                    {t('conversation:linkedDirs.unisolatedLinkedProjects')}
                  </span>
                  {showManageOnUnisolated ? renderManageProjectAction() : null}
                </div>
                <ul className="space-y-1">
                  {unisolatedLinkedProjects.map((link) => {
                    const isJoining = joiningProjectIds.includes(
                      link.target_project_id
                    );
                    return (
                      <li
                        key={link.id}
                        className="flex items-center gap-2 rounded-md px-1.5 py-1"
                        data-testid={`linked-dir-unisolated-${link.target_project_id}`}
                      >
                        <FolderGit2
                          className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
                          aria-hidden="true"
                        />
                        <div className="min-w-0 flex-1">
                          <div
                            className="truncate text-sm text-foreground"
                            title={link.display_name}
                          >
                            {link.display_name}
                          </div>
                          <div
                            className="truncate font-mono text-xs text-muted-foreground"
                            title={link.resolved_path}
                          >
                            {link.resolved_path}
                          </div>
                        </div>
                        <button
                          type="button"
                          disabled={disabled || isJoining}
                          onClick={() => void handleJoinIsolation(link)}
                          className="raised-control inline-flex h-7 shrink-0 items-center justify-center gap-1.5 rounded-md px-2 text-xs text-foreground transition-colors disabled:opacity-50 motion-reduce:transition-none"
                          data-testid={`linked-dir-join-isolation-${link.target_project_id}`}
                        >
                          {isJoining ? (
                            <LoaderCircle
                              className="h-3.5 w-3.5 animate-spin motion-reduce:animate-none"
                              aria-hidden="true"
                            />
                          ) : null}
                          <span>
                            {t('conversation:linkedDirs.joinIsolation')}
                          </span>
                        </button>
                      </li>
                    );
                  })}
                </ul>
              </div>
            ) : null}

            {visibleProjectLinks.length > 0 ? (
              <div
                className={cn(
                  'space-y-1.5',
                  isWorktreeMode &&
                    (isolatedMembers.length > 0 ||
                      unisolatedLinkedProjects.length > 0) &&
                    'mt-3'
                )}
                data-testid="linked-dirs-project-section"
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="text-xs text-muted-foreground">
                    {t('conversation:linkedDirs.fromProject')}
                  </span>
                  {showManageOnProjectLinks
                    ? renderManageProjectAction()
                    : null}
                </div>
                <ul className="space-y-1">
                  {visibleProjectLinks.map((entry) => (
                    <LinkedDirectoryRow key={entry.id} entry={entry} />
                  ))}
                </ul>
              </div>
            ) : null}

            {sessionOverrides.length > 0 ? (
              <div
                className={cn(
                  'space-y-1.5',
                  ((isWorktreeMode &&
                    (isolatedMembers.length > 0 ||
                      unisolatedLinkedProjects.length > 0)) ||
                    visibleProjectLinks.length > 0) &&
                    'mt-3'
                )}
                data-testid="linked-dirs-session-section"
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="text-xs text-muted-foreground">
                    {t('conversation:linkedDirs.sessionOnly')}
                  </span>
                </div>
                <ul className="space-y-1">
                  {sessionOverrides.map((entry) => (
                    <LinkedDirectoryRow
                      key={entry.id}
                      entry={entry}
                      removable
                      removing={busyAction === `remove:${entry.id}`}
                      disabled={disabled || Boolean(busyAction)}
                      onRemove={() => void handleRemoveEntry(entry.id)}
                    />
                  ))}
                </ul>
              </div>
            ) : null}

            {!hasVisibleEntries ? (
              <p className="py-2 text-center text-xs text-muted-foreground">
                {t('conversation:linkedDirs.empty')}
              </p>
            ) : null}

            <div className="mt-3 flex items-center gap-2 border-t border-[var(--border-subtle)] pt-2.5">
              <button
                type="button"
                disabled={disabled || Boolean(busyAction)}
                onClick={() => setPickerOpen(true)}
                className="raised-control inline-flex h-7 flex-1 items-center justify-center gap-1.5 rounded-md px-2 text-xs text-foreground transition-colors disabled:opacity-50 motion-reduce:transition-none"
                data-testid="linked-dirs-add-project-btn"
              >
                <Link2 className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                <span className="truncate">
                  {t('conversation:linkedDirs.linkProject')}
                </span>
              </button>
              <button
                type="button"
                disabled={disabled || Boolean(busyAction)}
                onClick={() => void handleChooseFolder()}
                className="raised-control inline-flex h-7 flex-1 items-center justify-center gap-1.5 rounded-md px-2 text-xs text-foreground transition-colors disabled:opacity-50 motion-reduce:transition-none"
                data-testid="linked-dirs-choose-folder-btn"
              >
                <FolderPlus
                  className="h-3.5 w-3.5 shrink-0"
                  aria-hidden="true"
                />
                <span className="truncate">
                  {t('conversation:linkedDirs.chooseFolder')}
                </span>
              </button>
            </div>
          </div>
        )}
      </PopoverContent>
    </Popover>
  );
}

function LinkedDirectoryRow({
  entry,
  removable = false,
  removing = false,
  disabled = false,
  onRemove,
}: {
  entry: SessionExtraDirectoryView;
  removable?: boolean;
  removing?: boolean;
  disabled?: boolean;
  onRemove?: () => void;
}) {
  const { t } = useTranslation(['conversation']);
  const Icon = entry.is_git ? FolderGit2 : Folder;

  return (
    <li
      className="flex items-start gap-2 rounded-sm px-1.5 py-1"
      data-testid={`linked-dir-row-${entry.id}`}
    >
      <Icon
        className="mt-0.5 h-3.5 w-3.5 shrink-0 text-muted-foreground"
        aria-hidden="true"
      />
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-1.5">
          <span className="truncate text-sm text-foreground">
            {entry.display_name}
          </span>
          {!entry.path_exists ? (
            <span
              className="inline-flex shrink-0 items-center gap-1 rounded-sm border border-[hsl(var(--warning)/0.34)] bg-[hsl(var(--warning)/0.12)] px-1.5 py-0.5 text-[11px] font-medium leading-none text-[var(--status-warning-text)]"
              title={t('conversation:linkedDirs.pathMissing')}
              aria-label={t('conversation:linkedDirs.pathMissing')}
              data-testid={`linked-dir-missing-${entry.id}`}
            >
              <AlertTriangle className="h-3 w-3 shrink-0" aria-hidden="true" />
              <span>{t('conversation:linkedDirs.pathMissing')}</span>
            </span>
          ) : null}
        </div>
        <div
          className="truncate font-mono text-xs text-muted-foreground"
          title={entry.path}
        >
          {entry.path}
        </div>
      </div>
      {removable && onRemove ? (
        <button
          type="button"
          onClick={onRemove}
          disabled={disabled || removing}
          aria-label={t('conversation:linkedDirs.removeDirectory', {
            name: entry.display_name,
          })}
          className="mt-0.5 inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-sm text-muted-foreground transition-colors hover:bg-[var(--surface-control-hover)] hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary/35 disabled:opacity-50 motion-reduce:transition-none"
          data-testid={`linked-dir-remove-${entry.id}`}
        >
          <X className="h-3.5 w-3.5" aria-hidden="true" />
        </button>
      ) : null}
    </li>
  );
}
