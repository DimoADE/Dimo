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
  Info,
  Link2,
  X,
} from 'lucide-react';
import type {
  ConversationActiveBinding,
  Project,
  ProjectLinksChanged,
  SessionExtraDirectoriesChanged,
  SessionExtraDirectoryView,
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
import { openSettingsSurface, projectsApi, sessionsApi } from '@/lib/api';
import { configuredBackendTransport } from '@/lib/backendTransport';
import { getErrorMessage } from '@/lib/modals';
import { cn } from '@/lib/utils';

export const SESSION_EXTRA_DIRECTORIES_QUERY_KEY = 'session-extra-directories';
export const SESSION_ADDITIONAL_DIRS_CAPABILITY_QUERY_KEY =
  'session-additional-dirs-capability';
const PROJECT_LINKS_CHANGED_EVENT = 'project-links-changed';
const SESSION_EXTRA_DIRECTORIES_CHANGED_EVENT =
  'session-extra-directories-changed';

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
  const activeSessionIdRef = useRef(sessionId);
  activeSessionIdRef.current = sessionId;
  const choosingFolderRef = useRef(false);

  const queryKey = useMemo(
    () => [SESSION_EXTRA_DIRECTORIES_QUERY_KEY, sessionId] as const,
    [sessionId]
  );
  const capabilityQueryKey = useMemo(
    () => [SESSION_ADDITIONAL_DIRS_CAPABILITY_QUERY_KEY, sessionId] as const,
    [sessionId]
  );

  const { data: directories = [] } = useQuery<SessionExtraDirectoryView[]>({
    queryKey,
    queryFn: () => sessionsApi.listExtraDirectories(sessionId),
    enabled: Boolean(sessionId),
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
            }
          }
        );
        if (!active) {
          unlistenProject();
          return;
        }
        unlisteners.push(unlistenProject);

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
  }, [capabilityQueryKey, projectId, queryClient, queryKey, sessionId]);

  const handleOpenChange = useCallback((nextOpen: boolean) => {
    setOpen(nextOpen);
    if (!nextOpen) {
      setPickerOpen(false);
      setSearchQuery('');
    }
  }, []);

  const projectLinks = useMemo(
    () => directories.filter((entry) => entry.source === 'project_link'),
    [directories]
  );
  const sessionOverrides = useMemo(
    () => directories.filter((entry) => entry.source === 'session_override'),
    [directories]
  );

  const effectiveCount = directories.length;
  const showAcpUnsupportedNotice =
    resolvedAdditionalDirsSupported === false && effectiveCount > 0;

  const availableProjects = useMemo(() => {
    const mountedProjectIds = new Set(
      directories
        .map((entry) => entry.target_project_id)
        .filter((id): id is string => Boolean(id))
    );
    const mountedPaths = new Set(
      directories.map((entry) => normalizePathKey(entry.path))
    );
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
  }, [allProjects, directories, projectId, searchQuery]);

  const handleRemoveEntry = useCallback(
    async (entryId: string) => {
      setBusyAction(`remove:${entryId}`);
      try {
        const updated = await sessionsApi.removeExtraDirectory(
          sessionId,
          entryId
        );
        queryClient.setQueryData(queryKey, updated);
      } catch (error) {
        toast.error(getErrorMessage(error));
      } finally {
        setBusyAction(null);
      }
    },
    [queryClient, queryKey, sessionId]
  );

  const handleAddProject = useCallback(
    async (project: Project) => {
      setBusyAction(`add-project:${project.id}`);
      try {
        const updated = await sessionsApi.addExtraDirectory(sessionId, {
          targetProjectId: project.id,
          persistToProject: false,
        });
        queryClient.setQueryData(queryKey, updated);
        setPickerOpen(false);
        setSearchQuery('');
      } catch (error) {
        toast.error(getErrorMessage(error));
      } finally {
        setBusyAction(null);
      }
    },
    [queryClient, queryKey, sessionId]
  );

  const handleChooseFolder = useCallback(async () => {
    if (choosingFolderRef.current) return;
    const targetSessionId = sessionId;
    if (!targetSessionId) return;
    choosingFolderRef.current = true;
    setBusyAction('choose-folder');
    try {
      const selectedPath = await FolderPickerDialog.show({
        title: t('conversation:linkedDirs.chooseFolderTitle'),
      });
      if (!selectedPath || activeSessionIdRef.current !== targetSessionId) {
        return;
      }
      const updated = await sessionsApi.addExtraDirectory(targetSessionId, {
        path: selectedPath,
        persistToProject: false,
      });
      if (activeSessionIdRef.current !== targetSessionId) {
        return;
      }
      queryClient.setQueryData(
        [SESSION_EXTRA_DIRECTORIES_QUERY_KEY, targetSessionId],
        updated
      );
    } catch (error) {
      if (activeSessionIdRef.current === targetSessionId) {
        toast.error(getErrorMessage(error));
      }
    } finally {
      choosingFolderRef.current = false;
      setBusyAction(null);
    }
  }, [queryClient, sessionId, t]);

  const triggerAriaLabel =
    effectiveCount > 0
      ? t('conversation:linkedDirs.titleWithCount', { count: effectiveCount })
      : t('conversation:linkedDirs.title');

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
          <Link2 className="h-3.5 w-3.5 shrink-0 opacity-80" aria-hidden="true" />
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
                <p className="px-2 py-2 text-xs text-muted-foreground">…</p>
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
                        <span className="shrink-0 text-xs text-muted-foreground">
                          …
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
            {projectLinks.length > 0 ? (
              <div
                className="space-y-1.5"
                data-testid="linked-dirs-project-section"
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="text-xs text-muted-foreground">
                    {t('conversation:linkedDirs.fromProject')}
                  </span>
                  {projectId ? (
                    inRouterContext ? (
                      <ManageProjectLinksAction
                        projectId={projectId}
                        label={t('conversation:linkedDirs.manage')}
                        onAfterNavigate={() => setOpen(false)}
                      />
                    ) : (
                      <FallbackManageProjectLinksAction
                        projectId={projectId}
                        label={t('conversation:linkedDirs.manage')}
                        onAfterNavigate={() => setOpen(false)}
                      />
                    )
                  ) : null}
                </div>
                <ul className="space-y-1">
                  {projectLinks.map((entry) => (
                    <LinkedDirectoryRow key={entry.id} entry={entry} />
                  ))}
                </ul>
              </div>
            ) : null}

            {sessionOverrides.length > 0 ? (
              <div
                className={cn(
                  'space-y-1.5',
                  projectLinks.length > 0 && 'mt-3'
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

            {effectiveCount === 0 ? (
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
