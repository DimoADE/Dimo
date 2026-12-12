import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ComponentType,
  type ReactNode,
} from 'react';
import { useQueryClient } from '@tanstack/react-query';
import {
  AlertTriangle,
  ArrowLeft,
  Bell,
  ChevronRight,
  Folder,
  FolderGit2,
  FolderKanban,
  FolderPlus,
  GitBranch,
  GitFork,
  Link2,
  Loader2,
  Plus,
  Search,
  Terminal,
  Trash2,
} from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { useNavigate, useParams } from 'react-router-dom';
import type {
  Project,
  ProjectLinksChanged,
  ProjectLinkView,
} from 'shared/types';

import { ConfirmDialog } from '@/components/dialogs/shared/ConfirmDialog';
import { FolderPickerDialog } from '@/components/dialogs/shared/FolderPickerDialog';
import { Button } from '@/components/ui/button';
import { EmptyState } from '@/components/ui/empty-state';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from '@/components/ui/popover';
import { Switch } from '@/components/ui/switch';
import { Textarea } from '@/components/ui/textarea';
import { toast } from '@/components/ui/toast';
import {
  attemptsApi,
  projectsApi,
  type ProjectWorktreeSettings,
  type WorktreeCleanupStatus,
  worktreeSettingsApi,
} from '@/lib/api';
import { backendListen } from '@/lib/backendTransport';
import { SETTINGS_CHANGED_EVENT } from '@/lib/frontendPreferences';
import { cn } from '@/lib/utils';
import { SettingsSection } from './SettingsUi';
import { useLiveSettingsCommit } from './useLiveSettingsCommit';
import {
  ProjectRepoCopyFiles,
  ProjectWorktreeList,
} from './WorktreeProjectDetails';

const PROJECT_LINKS_CHANGED_EVENT = 'project-links-changed';

const EMPTY_WORKTREE_SETTINGS: ProjectWorktreeSettings = {
  create_command: null,
  delete_command: null,
  cleanup_prompt_enabled: false,
  cleanup_prompt_threshold: 5,
};

type DetailSectionKey = 'links' | 'hooks' | 'workspaces' | 'cleanup';

function isDetailSection(value?: string): value is DetailSectionKey {
  return (
    value === 'links' ||
    value === 'hooks' ||
    value === 'workspaces' ||
    value === 'cleanup'
  );
}

function normalizePathKey(raw: string): string {
  let normalized = raw.trim().replace(/\\/g, '/');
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
  return /^[a-zA-Z]:/.test(normalized) || normalized.startsWith('//')
    ? normalized.toLowerCase()
    : normalized;
}

function errorMessage(error: unknown): string {
  if (error instanceof Error && error.message) return error.message;
  return String(error);
}

function cloneWorktreeSettings(settings: ProjectWorktreeSettings) {
  return { ...settings };
}

function ProjectDrilldownRow({
  icon: Icon,
  title,
  description,
  trailing,
  onClick,
  testId,
}: {
  icon: ComponentType<{ className?: string }>;
  title: string;
  description: string;
  trailing?: ReactNode;
  onClick: () => void;
  testId?: string;
}) {
  return (
    <li>
      <button
        type="button"
        data-testid={testId}
        onClick={onClick}
        className="flex h-auto w-full items-center gap-3.5 px-4 py-3.5 text-left transition-colors duration-150 hover:bg-[hsl(var(--foreground)/0.035)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-[var(--focus-ring)]"
      >
        <span
          aria-hidden="true"
          className="flex h-9 w-9 shrink-0 items-center justify-center rounded-md border border-[var(--border-subtle)] bg-[var(--surface-raised-control)] text-muted-foreground"
        >
          <Icon className="h-4 w-4" />
        </span>
        <span className="min-w-0 flex-1 space-y-1">
          <span className="block truncate text-sm font-medium leading-snug text-foreground">
            {title}
          </span>
          <span className="block truncate text-xs leading-relaxed text-muted-foreground">
            {description}
          </span>
        </span>
        <span className="flex shrink-0 items-center gap-2.5 text-xs text-muted-foreground tabular-nums">
          {trailing}
          <ChevronRight
            className="h-4 w-4 shrink-0 text-muted-foreground"
            aria-hidden="true"
          />
        </span>
      </button>
    </li>
  );
}

export function ProjectDetailSettings() {
  const { t } = useTranslation(['settings', 'common']);
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const { projectId = '', section: rawSection } = useParams<{
    projectId: string;
    section?: string;
  }>();
  const activeSection: DetailSectionKey | null = isDetailSection(rawSection)
    ? rawSection
    : null;

  const [projects, setProjects] = useState<Project[]>([]);
  const [loadingProjects, setLoadingProjects] = useState(true);

  const [links, setLinks] = useState<ProjectLinkView[]>([]);
  const [loadingLinks, setLoadingLinks] = useState(true);
  const [addingLink, setAddingLink] = useState(false);
  const [removingIds, setRemovingIds] = useState<Set<string>>(() => new Set());
  const [pickerOpen, setPickerOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState('');
  const linksRequestSeqRef = useRef(0);
  const pickingExternalFolderRef = useRef(false);
  const mountedRef = useRef(true);

  const [worktreeDraft, setWorktreeDraft] = useState<ProjectWorktreeSettings>(
    EMPTY_WORKTREE_SETTINGS
  );
  const worktreeDraftRef = useRef(worktreeDraft);
  worktreeDraftRef.current = worktreeDraft;
  const [loadingWorktree, setLoadingWorktree] = useState(true);
  const [cleanupStatus, setCleanupStatus] =
    useState<WorktreeCleanupStatus | null>(null);
  const [workspaceCount, setWorkspaceCount] = useState<number | null>(null);
  const [worktreeSave, setWorktreeSave] = useState<
    'idle' | 'saving' | 'saved' | 'error'
  >('idle');
  const [removingProject, setRemovingProject] = useState(false);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  // Load projects
  useEffect(() => {
    let cancelled = false;
    setLoadingProjects(true);
    void projectsApi
      .getAll()
      .then((allProjects) => {
        if (cancelled) return;
        setProjects(
          allProjects.filter((item) => !item.is_home && !item.hidden)
        );
      })
      .catch((error) => {
        if (cancelled) return;
        toast.error(t('projects.loadFailed'), {
          description: errorMessage(error),
        });
      })
      .finally(() => {
        if (!cancelled) setLoadingProjects(false);
      });
    return () => {
      cancelled = true;
    };
  }, [t]);

  const project = useMemo(
    () => projects.find((item) => item.id === projectId) ?? null,
    [projectId, projects]
  );

  // Links loading & live subscription
  const fetchLinks = useCallback(
    async (options?: { silent?: boolean }) => {
      if (!projectId) return;
      const requestSeq = ++linksRequestSeqRef.current;
      if (!options?.silent) {
        setLoadingLinks(true);
      }
      try {
        const nextLinks = await projectsApi.listLinks(projectId);
        if (!mountedRef.current || linksRequestSeqRef.current !== requestSeq) {
          return;
        }
        setLinks(nextLinks);
      } catch (error) {
        if (!mountedRef.current || linksRequestSeqRef.current !== requestSeq) {
          return;
        }
        toast.error(t('projects.loadFailed'), {
          description: errorMessage(error),
        });
      } finally {
        if (
          mountedRef.current &&
          !options?.silent &&
          linksRequestSeqRef.current === requestSeq
        ) {
          setLoadingLinks(false);
        }
      }
    },
    [projectId, t]
  );

  useEffect(() => {
    setLinks([]);
    setPickerOpen(false);
    setSearchQuery('');
    void fetchLinks();
  }, [fetchLinks]);

  useEffect(() => {
    if (!projectId) return;
    let cancelled = false;
    let stop: (() => void) | undefined;
    void backendListen<ProjectLinksChanged>(
      PROJECT_LINKS_CHANGED_EVENT,
      (payload) => {
        if (cancelled || payload?.project_id !== projectId) return;
        void fetchLinks({ silent: true });
      }
    )
      .then((unlisten) => {
        if (cancelled) {
          unlisten();
          return;
        }
        stop = unlisten;
      })
      .catch(() => undefined);

    return () => {
      cancelled = true;
      stop?.();
    };
  }, [fetchLinks, projectId]);

  const availableProjects = useMemo(() => {
    const linkedProjectIds = new Set(
      links
        .map((link) => link.target_project_id)
        .filter((id): id is string => Boolean(id))
    );
    const linkedPathKeys = new Set(
      links.map((link) => normalizePathKey(link.resolved_path))
    );
    return projects.filter((candidate) => {
      if (candidate.id === projectId) return false;
      if (linkedProjectIds.has(candidate.id)) return false;
      if (
        candidate.root_path &&
        linkedPathKeys.has(normalizePathKey(candidate.root_path))
      ) {
        return false;
      }
      return true;
    });
  }, [links, projectId, projects]);

  const filteredCandidates = useMemo(() => {
    const query = searchQuery.trim().toLowerCase();
    if (!query) return availableProjects;
    return availableProjects.filter(
      (candidate) =>
        candidate.name.toLowerCase().includes(query) ||
        candidate.root_path.toLowerCase().includes(query)
    );
  }, [availableProjects, searchQuery]);

  const handlePickerOpenChange = useCallback((open: boolean) => {
    setPickerOpen(open);
    if (!open) {
      setSearchQuery('');
    }
  }, []);

  const handleAddProjectLink = useCallback(
    async (target: Project) => {
      if (!projectId || addingLink) return;
      setAddingLink(true);
      try {
        const created = await projectsApi.addLink(projectId, {
          target_project_id: target.id,
        });
        if (!mountedRef.current) return;
        setLinks((prev) =>
          prev.some((item) => item.id === created.id)
            ? prev.map((item) => (item.id === created.id ? created : item))
            : [...prev, created]
        );
        setPickerOpen(false);
        setSearchQuery('');
      } catch (error) {
        toast.error(t('projects.addFailed'), {
          description: errorMessage(error),
        });
      } finally {
        if (mountedRef.current) setAddingLink(false);
      }
    },
    [addingLink, projectId, t]
  );

  const handleAddExternalFolder = useCallback(async () => {
    if (!projectId || addingLink || pickingExternalFolderRef.current) return;
    pickingExternalFolderRef.current = true;
    let pickedPath: string | null = null;
    try {
      pickedPath = await FolderPickerDialog.show({
        title: t('projects.pickFolderTitle'),
        description: t('projects.pickFolderDescription'),
      });
    } finally {
      pickingExternalFolderRef.current = false;
    }
    if (!pickedPath || !mountedRef.current) return;

    setAddingLink(true);
    try {
      const created = await projectsApi.addLink(projectId, {
        external_path: pickedPath,
      });
      if (!mountedRef.current) return;
      setLinks((prev) =>
        prev.some((item) => item.id === created.id)
          ? prev.map((item) => (item.id === created.id ? created : item))
          : [...prev, created]
      );
    } catch (error) {
      toast.error(t('projects.addFailed'), {
        description: errorMessage(error),
      });
    } finally {
      if (mountedRef.current) setAddingLink(false);
    }
  }, [addingLink, projectId, t]);

  const handleRemoveLink = useCallback(
    async (link: ProjectLinkView) => {
      if (!projectId) return;
      setRemovingIds((prev) => {
        const next = new Set(prev);
        next.add(link.id);
        return next;
      });
      setLinks((prev) => prev.filter((item) => item.id !== link.id));
      try {
        await projectsApi.removeLink(projectId, link.id);
      } catch (error) {
        void fetchLinks({ silent: true });
        toast.error(t('projects.removeFailed'), {
          description: errorMessage(error),
        });
      } finally {
        if (mountedRef.current) {
          setRemovingIds((prev) => {
            const next = new Set(prev);
            next.delete(link.id);
            return next;
          });
        }
      }
    },
    [fetchLinks, projectId, t]
  );

  // Per-project worktree settings
  const {
    writeNow: writeWorktreeNow,
    writeSettled: writeWorktreeSettled,
    flush: flushWorktree,
    holdingRef: worktreeHoldingRef,
  } = useLiveSettingsCommit(async (next: ProjectWorktreeSettings) => {
    if (!projectId) return;
    setWorktreeSave('saving');
    try {
      const savedSettings = await worktreeSettingsApi.update(projectId, next);
      if (!mountedRef.current) return;
      const cloned = cloneWorktreeSettings(savedSettings);
      if (JSON.stringify(worktreeDraftRef.current) === JSON.stringify(next)) {
        worktreeDraftRef.current = cloned;
        setWorktreeDraft(cloned);
        setWorktreeSave('saved');
      }
      if (typeof worktreeSettingsApi.getCleanupStatus === 'function') {
        const nextStatus =
          await worktreeSettingsApi.getCleanupStatus(projectId);
        if (mountedRef.current) setCleanupStatus(nextStatus);
      }
    } catch (error) {
      if (!mountedRef.current) return;
      setWorktreeSave('error');
      toast.error(t('worktrees.saveFailed'), {
        description: errorMessage(error),
      });
    }
  });

  const loadWorktreeSummary = useCallback(() => {
    if (!projectId || worktreeHoldingRef.current) return;
    setLoadingWorktree(true);
    const settingsPromise =
      typeof worktreeSettingsApi?.get === 'function'
        ? worktreeSettingsApi.get(projectId).catch(() => null)
        : Promise.resolve(null);
    const cleanupPromise =
      typeof worktreeSettingsApi?.getCleanupStatus === 'function'
        ? worktreeSettingsApi.getCleanupStatus(projectId).catch(() => null)
        : Promise.resolve(null);
    const workspacesPromise =
      typeof attemptsApi?.getProjectWorkspaces === 'function'
        ? attemptsApi
            .getProjectWorkspaces(projectId)
            .then((items) => items.filter((ws) => ws.use_worktree).length)
            .catch(() => null)
        : Promise.resolve(null);

    void Promise.all([settingsPromise, cleanupPromise, workspacesPromise])
      .then(([settings, nextStatus, nextCount]) => {
        if (!mountedRef.current || worktreeHoldingRef.current) return;
        if (settings) {
          const cloned = cloneWorktreeSettings(settings);
          worktreeDraftRef.current = cloned;
          setWorktreeDraft(cloned);
        }
        if (nextStatus) setCleanupStatus(nextStatus);
        if (nextCount !== null) setWorkspaceCount(nextCount);
      })
      .finally(() => {
        if (mountedRef.current) setLoadingWorktree(false);
      });
  }, [projectId, worktreeHoldingRef]);

  useEffect(() => {
    loadWorktreeSummary();
    window.addEventListener('focus', loadWorktreeSummary);
    window.addEventListener(SETTINGS_CHANGED_EVENT, loadWorktreeSummary);
    return () => {
      window.removeEventListener('focus', loadWorktreeSummary);
      window.removeEventListener(SETTINGS_CHANGED_EVENT, loadWorktreeSummary);
    };
  }, [loadWorktreeSummary]);

  const updateWorktreeDraft = useCallback(
    (patch: Partial<ProjectWorktreeSettings>, settle = false) => {
      setWorktreeSave('idle');
      const next = { ...worktreeDraftRef.current, ...patch };
      worktreeDraftRef.current = next;
      setWorktreeDraft(next);
      if (settle) writeWorktreeSettled(next);
      else writeWorktreeNow(next);
    },
    [writeWorktreeNow, writeWorktreeSettled]
  );

  const handleRemoveProject = async () => {
    if (!project || removingProject) return;
    const confirmed = await ConfirmDialog.show({
      title: t('projects.removeProjectConfirmTitle', { name: project.name }),
      message: t('projects.removeProjectConfirmMessage'),
      confirmText: t('projects.removeProjectAction'),
      cancelText: t('common:cancel'),
    });
    if (confirmed !== 'confirmed') return;
    setRemovingProject(true);
    try {
      await projectsApi.delete(project.id);
      void queryClient.invalidateQueries({ queryKey: ['projects'] });
      toast.success(t('projects.removeProjectSuccess', { name: project.name }));
      navigate('/settings/projects', { replace: true });
    } catch (error) {
      toast.error(t('projects.removeProjectFailed'), {
        description: errorMessage(error),
      });
    } finally {
      if (mountedRef.current) setRemovingProject(false);
    }
  };

  const basePath = `/settings/projects/${encodeURIComponent(projectId)}`;
  const openSection = (nextSection: DetailSectionKey) => {
    void flushWorktree();
    navigate(`${basePath}/${nextSection}`);
  };
  const backToOverview = () => {
    void flushWorktree();
    navigate(basePath);
  };
  const backToProjects = () => {
    void flushWorktree();
    navigate('/settings/projects');
  };

  if (loadingProjects) {
    return (
      <div className="settings-content">
        <div
          role="status"
          aria-busy="true"
          data-testid="project-detail-loading"
          className="flex items-center justify-center py-12 text-muted-foreground"
        >
          <Loader2 className="h-4 w-4 animate-spin" aria-hidden="true" />
        </div>
      </div>
    );
  }

  if (!project) {
    return (
      <div className="settings-content">
        <div className="settings-sections">
          <div>
            <Button
              type="button"
              variant="ghost"
              size="sm"
              className="-ml-2 h-8 gap-1.5 text-muted-foreground hover:text-foreground"
              onClick={backToProjects}
            >
              <ArrowLeft className="h-4 w-4" aria-hidden="true" />
              <span>{t('projects.backToList')}</span>
            </Button>
          </div>
          <div className="settings-card rounded-lg border">
            <EmptyState
              icon={<FolderKanban />}
              title={t('projects.projectNotFound')}
            />
          </div>
        </div>
      </div>
    );
  }

  const ProjectIcon = project.is_git === false ? Folder : FolderGit2;
  const hasMissingLink = links.some((link) => !link.path_exists);
  const effectiveWorkspaceCount =
    workspaceCount ?? cleanupStatus?.current_count ?? 0;

  const hooksSummary = (() => {
    const parts: string[] = [];
    if (worktreeDraft.create_command?.trim()) {
      parts.push(t('projects.worktreeConfigCreate'));
    }
    if (worktreeDraft.delete_command?.trim()) {
      parts.push(t('projects.worktreeConfigDelete'));
    }
    return parts.length > 0
      ? parts.join(' · ')
      : t('projects.worktreeConfigDefault');
  })();

  const cleanupSummary = cleanupStatus?.should_prompt
    ? t('projects.cleanupWarningBadge', {
        count: cleanupStatus.current_count,
        threshold: cleanupStatus.threshold,
      })
    : worktreeDraft.cleanup_prompt_enabled
      ? t('projects.worktreeConfigCleanup', {
          threshold: worktreeDraft.cleanup_prompt_threshold,
        })
      : t('projects.cleanupSummaryOff');

  // --- Level 3 Sub-pages ---
  if (activeSection) {
    const sectionMeta: Record<
      DetailSectionKey,
      {
        title: string;
        description: string;
        icon: ComponentType<{ className?: string }>;
      }
    > = {
      links: {
        title: t('projects.linkedTitle'),
        description: t('projects.linkedDesc'),
        icon: Link2,
      },
      hooks: {
        title: t('projects.hooksSection'),
        description: t('projects.hooksDesc'),
        icon: Terminal,
      },
      workspaces: {
        title: t('projects.workspacesSection'),
        description: t('projects.workspacesDesc'),
        icon: GitFork,
      },
      cleanup: {
        title: t('worktrees.cleanupTitle'),
        description: t('projects.cleanupDesc'),
        icon: Bell,
      },
    };
    const meta = sectionMeta[activeSection];

    return (
      <div
        className="settings-content"
        data-testid={`project-subpage-${activeSection}`}
      >
        <div className="settings-sections">
          <div className="space-y-3">
            <div className="flex items-center gap-1 text-xs text-muted-foreground">
              <Button
                type="button"
                variant="ghost"
                size="sm"
                className="-ml-2 h-7 gap-1.5 px-2 text-xs text-muted-foreground hover:text-foreground"
                onClick={backToOverview}
              >
                <ArrowLeft className="h-3.5 w-3.5" aria-hidden="true" />
                <span>{project.name}</span>
              </Button>
              <span aria-hidden="true">/</span>
              <button
                type="button"
                className="rounded px-1 py-0.5 text-xs text-muted-foreground transition-colors hover:text-foreground"
                onClick={backToProjects}
              >
                {t('projects.backToList')}
              </button>
            </div>

            <header className="min-w-0">
              <h2 className="text-lg font-semibold tracking-[-0.01em] text-foreground">
                {meta.title}
              </h2>
              <p className="mt-0.5 text-xs text-muted-foreground">
                {meta.description}
              </p>
            </header>
          </div>

          {activeSection === 'links' ? (
            <SettingsSection
              icon={Link2}
              title={t('projects.linkedTitle')}
              headerless
            >
              <div className="space-y-3">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="text-xs text-muted-foreground tabular-nums">
                    {loadingLinks
                      ? null
                      : links.length > 0
                        ? t('projects.linkedCount', { count: links.length })
                        : t('projects.emptyLinked')}
                  </span>
                  <div className="flex shrink-0 items-center gap-2">
                    <Popover
                      open={pickerOpen}
                      onOpenChange={handlePickerOpenChange}
                    >
                      <PopoverTrigger asChild>
                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          className="raised-control h-8 gap-1.5"
                          disabled={addingLink}
                        >
                          <Plus className="h-3.5 w-3.5" aria-hidden="true" />
                          <span>{t('projects.linkExisting')}</span>
                        </Button>
                      </PopoverTrigger>
                      <PopoverContent
                        align="end"
                        sideOffset={6}
                        className="w-80 rounded-lg bg-[var(--surface-popover)] p-2"
                      >
                        <div className="relative">
                          <Search
                            className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground"
                            aria-hidden="true"
                          />
                          <Input
                            type="search"
                            value={searchQuery}
                            onChange={(event) =>
                              setSearchQuery(event.target.value)
                            }
                            placeholder={t('projects.searchPlaceholder')}
                            aria-label={t('projects.searchPlaceholder')}
                            className="h-8 rounded-md pl-8"
                            autoFocus
                          />
                        </div>
                        <div className="mt-2 max-h-60 space-y-1 overflow-y-auto">
                          {availableProjects.length === 0 ? (
                            <p className="px-2 py-4 text-center text-xs text-muted-foreground">
                              {t('projects.noAvailableProjects')}
                            </p>
                          ) : filteredCandidates.length === 0 ? (
                            <p className="px-2 py-4 text-center text-xs text-muted-foreground">
                              {t('projects.noMatchingProjects')}
                            </p>
                          ) : (
                            filteredCandidates.map((candidate) => {
                              const CandidateIcon = candidate.is_git
                                ? FolderGit2
                                : Folder;
                              return (
                                <button
                                  key={candidate.id}
                                  type="button"
                                  disabled={addingLink}
                                  onClick={() =>
                                    void handleAddProjectLink(candidate)
                                  }
                                  className="flex h-auto w-full items-center gap-2.5 rounded-md px-2.5 py-2 text-left transition-colors duration-150 hover:bg-[var(--surface-control-hover)] focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring disabled:opacity-50"
                                >
                                  <CandidateIcon
                                    className="h-4 w-4 shrink-0 text-muted-foreground"
                                    aria-hidden="true"
                                  />
                                  <span className="min-w-0 flex-1">
                                    <span className="block truncate text-sm font-medium text-foreground">
                                      {candidate.name}
                                    </span>
                                    <span className="block truncate font-mono text-xs text-muted-foreground">
                                      {candidate.root_path}
                                    </span>
                                  </span>
                                </button>
                              );
                            })
                          )}
                        </div>
                      </PopoverContent>
                    </Popover>

                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      className="raised-control h-8 gap-1.5"
                      disabled={addingLink}
                      onClick={() => void handleAddExternalFolder()}
                    >
                      <FolderPlus className="h-3.5 w-3.5" aria-hidden="true" />
                      <span>{t('projects.addFolder')}</span>
                    </Button>
                  </div>
                </div>

                {loadingLinks ? (
                  <div
                    role="status"
                    aria-busy="true"
                    data-testid="projects-links-loading"
                    className="flex items-center justify-center py-8 text-muted-foreground"
                  >
                    <Loader2
                      className="h-4 w-4 animate-spin"
                      aria-hidden="true"
                    />
                  </div>
                ) : links.length === 0 ? (
                  <EmptyState
                    icon={<Link2 />}
                    title={t('projects.emptyLinked')}
                    action={
                      <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        className="raised-control h-8 gap-1.5"
                        disabled={addingLink}
                        onClick={() => setPickerOpen(true)}
                      >
                        <Plus className="h-3.5 w-3.5" aria-hidden="true" />
                        <span>{t('projects.linkExisting')}</span>
                      </Button>
                    }
                  />
                ) : (
                  <ul className="space-y-1" role="list">
                    {links.map((link) => {
                      const RowIcon = link.is_git ? FolderGit2 : Folder;
                      return (
                        <li
                          key={link.id}
                          className="flex min-h-[48px] items-center gap-3 rounded-md px-2.5 py-2 transition-colors duration-150 hover:bg-[var(--surface-control-hover)]"
                        >
                          <RowIcon
                            className="h-4 w-4 shrink-0 text-muted-foreground"
                            aria-hidden="true"
                          />
                          <div className="min-w-0 flex-1">
                            <div className="flex min-w-0 items-center gap-2">
                              <span className="truncate text-sm font-medium text-foreground">
                                {link.display_name}
                              </span>
                              {!link.path_exists ? (
                                <span className="inline-flex shrink-0 items-center gap-1 rounded-full border border-warning/40 bg-warning/10 px-2 py-0.5 text-xs font-medium text-[var(--status-warning-text)]">
                                  <AlertTriangle
                                    className="h-3 w-3 shrink-0"
                                    aria-hidden="true"
                                  />
                                  <span>{t('projects.pathMissing')}</span>
                                </span>
                              ) : null}
                            </div>
                            <p
                              className="truncate font-mono text-xs text-muted-foreground"
                              title={link.resolved_path}
                            >
                              {link.resolved_path}
                            </p>
                          </div>
                          <Button
                            type="button"
                            variant="ghost"
                            size="icon"
                            className="h-8 w-8 shrink-0 text-muted-foreground hover:text-destructive"
                            aria-label={t('projects.removeLink')}
                            title={t('projects.removeLink')}
                            disabled={loadingLinks || removingIds.has(link.id)}
                            onClick={() => void handleRemoveLink(link)}
                          >
                            <Trash2 className="h-4 w-4" aria-hidden="true" />
                          </Button>
                        </li>
                      );
                    })}
                  </ul>
                )}
              </div>
            </SettingsSection>
          ) : null}

          {activeSection === 'hooks' ? (
            <>
              <SettingsSection
                icon={Terminal}
                title={t('worktrees.commandsTitle')}
                action={
                  worktreeSave !== 'idle' ? (
                    <div
                      role="status"
                      className="flex items-center gap-2 text-xs text-muted-foreground"
                    >
                      {worktreeSave === 'saving'
                        ? t('worktrees.saving')
                        : worktreeSave === 'saved'
                          ? t('worktrees.saved')
                          : t('worktrees.saveFailed')}
                      {worktreeSave === 'error' ? (
                        <Button
                          variant="outline"
                          size="sm"
                          className="raised-control h-7"
                          onClick={() =>
                            writeWorktreeNow(worktreeDraftRef.current)
                          }
                        >
                          {t('worktrees.retry')}
                        </Button>
                      ) : null}
                    </div>
                  ) : null
                }
              >
                <div className="space-y-4">
                  <div className="space-y-1.5">
                    <Label htmlFor={`worktree-create-command-${project.id}`}>
                      {t('worktrees.createCommand')}
                    </Label>
                    <Textarea
                      id={`worktree-create-command-${project.id}`}
                      className="min-h-20 font-mono text-sm"
                      value={worktreeDraft.create_command ?? ''}
                      onChange={(event) =>
                        updateWorktreeDraft(
                          {
                            create_command: event.target.value || null,
                          },
                          true
                        )
                      }
                      onBlur={() => void flushWorktree()}
                      placeholder={t('worktrees.createCommandPlaceholder')}
                      disabled={loadingWorktree}
                    />
                    <p className="settings-row__description">
                      {t('worktrees.createCommandHint')}
                    </p>
                  </div>

                  <div className="space-y-1.5">
                    <Label htmlFor={`worktree-delete-command-${project.id}`}>
                      {t('worktrees.deleteCommand')}
                    </Label>
                    <Textarea
                      id={`worktree-delete-command-${project.id}`}
                      className="min-h-20 font-mono text-sm"
                      value={worktreeDraft.delete_command ?? ''}
                      onChange={(event) =>
                        updateWorktreeDraft(
                          {
                            delete_command: event.target.value || null,
                          },
                          true
                        )
                      }
                      onBlur={() => void flushWorktree()}
                      placeholder={t('worktrees.deleteCommandPlaceholder')}
                      disabled={loadingWorktree}
                    />
                    <p className="settings-row__description">
                      {t('worktrees.deleteCommandHint')}
                    </p>
                  </div>
                </div>
              </SettingsSection>

              <SettingsSection
                icon={FolderGit2}
                title={t('worktrees.copyFiles')}
              >
                <ProjectRepoCopyFiles projectId={project.id} hideHeading />
              </SettingsSection>
            </>
          ) : null}

          {activeSection === 'workspaces' ? (
            <SettingsSection
              icon={GitFork}
              title={t('worktrees.manage')}
              headerless
            >
              <ProjectWorktreeList
                projectId={project.id}
                onWorkspacesChanged={loadWorktreeSummary}
              />
            </SettingsSection>
          ) : null}

          {activeSection === 'cleanup' ? (
            <SettingsSection
              icon={Bell}
              title={t('worktrees.cleanupTitle')}
              headerless
            >
              <div className="settings-row">
                <div className="min-w-0">
                  <Label htmlFor={`worktree-cleanup-prompt-${project.id}`}>
                    {t('worktrees.cleanupPrompt')}
                  </Label>
                  <p className="settings-row__description">
                    {t('worktrees.cleanupPromptHint')}
                  </p>
                </div>
                <Switch
                  id={`worktree-cleanup-prompt-${project.id}`}
                  checked={worktreeDraft.cleanup_prompt_enabled}
                  onCheckedChange={(checked) =>
                    updateWorktreeDraft({ cleanup_prompt_enabled: checked })
                  }
                  disabled={loadingWorktree}
                />
              </div>
              <div className="settings-item gap-2">
                <div className="settings-row">
                  <Label htmlFor={`worktree-cleanup-threshold-${project.id}`}>
                    {t('worktrees.cleanupThreshold')}
                  </Label>
                  <Input
                    id={`worktree-cleanup-threshold-${project.id}`}
                    type="number"
                    min={1}
                    max={999}
                    className="h-8 w-24 text-right tabular-nums"
                    value={worktreeDraft.cleanup_prompt_threshold}
                    onChange={(event) => {
                      const parsed = Number.parseInt(event.target.value, 10);
                      if (
                        !Number.isInteger(parsed) ||
                        parsed < 1 ||
                        parsed > 999
                      ) {
                        return;
                      }
                      updateWorktreeDraft(
                        { cleanup_prompt_threshold: parsed },
                        true
                      );
                    }}
                    onBlur={() => void flushWorktree()}
                    disabled={
                      loadingWorktree || !worktreeDraft.cleanup_prompt_enabled
                    }
                  />
                </div>
                {cleanupStatus?.should_prompt ? (
                  <div
                    className="flex items-start gap-2 text-xs text-[var(--status-warning-text)] tabular-nums"
                    role="status"
                  >
                    <AlertTriangle
                      className="mt-0.5 h-3.5 w-3.5 shrink-0"
                      aria-hidden="true"
                    />
                    <span>
                      {t('worktrees.cleanupRecommended', {
                        count: cleanupStatus.current_count,
                        threshold: cleanupStatus.threshold,
                      })}
                    </span>
                  </div>
                ) : null}
                {worktreeSave !== 'idle' ? (
                  <div
                    role="status"
                    className="flex items-center justify-end gap-2 text-xs text-muted-foreground"
                  >
                    {worktreeSave === 'saving'
                      ? t('worktrees.saving')
                      : worktreeSave === 'saved'
                        ? t('worktrees.saved')
                        : t('worktrees.saveFailed')}
                    {worktreeSave === 'error' ? (
                      <Button
                        variant="outline"
                        size="sm"
                        className="raised-control h-7"
                        onClick={() =>
                          writeWorktreeNow(worktreeDraftRef.current)
                        }
                      >
                        {t('worktrees.retry')}
                      </Button>
                    ) : null}
                  </div>
                ) : null}
              </div>
            </SettingsSection>
          ) : null}
        </div>
      </div>
    );
  }

  // --- Level 2: Dedicated Project Overview Page (Orca-inspired) ---
  return (
    <div
      className="settings-content"
      data-testid={`project-detail-${project.id}`}
    >
      <div className="settings-sections">
        <div className="space-y-3">
          <div>
            <Button
              type="button"
              variant="ghost"
              size="sm"
              className="-ml-2 h-7 gap-1.5 px-2 text-xs text-muted-foreground hover:text-foreground"
              onClick={backToProjects}
            >
              <ArrowLeft className="h-3.5 w-3.5" aria-hidden="true" />
              <span>{t('projects.backToList')}</span>
            </Button>
          </div>

          <header className="flex items-start gap-3">
            <span
              aria-hidden="true"
              className="mt-0.5 flex h-9 w-9 shrink-0 items-center justify-center rounded-md border border-[var(--border-subtle)] bg-[var(--surface-raised-control)] text-foreground"
            >
              <ProjectIcon className="h-4 w-4" />
            </span>
            <div className="min-w-0 flex-1">
              <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
                <h2 className="truncate text-lg font-semibold tracking-[-0.01em] text-foreground">
                  {project.name}
                </h2>
                {project.is_git !== false && project.default_main_branch ? (
                  <span className="inline-flex shrink-0 items-center gap-1 font-mono text-xs text-muted-foreground">
                    <GitBranch
                      className="h-3 w-3 shrink-0"
                      aria-hidden="true"
                    />
                    <span>{project.default_main_branch}</span>
                  </span>
                ) : project.is_git === false ? (
                  <span className="shrink-0 text-xs text-muted-foreground">
                    {t('projects.folderTag')}
                  </span>
                ) : null}
              </div>
              {project.root_path ? (
                <p
                  className="mt-0.5 truncate font-mono text-xs text-muted-foreground"
                  title={project.root_path}
                >
                  {project.root_path}
                </p>
              ) : null}
            </div>
          </header>
        </div>

        {/* Group 1: Project context */}
        <section className="settings-section min-w-0 space-y-2.5">
          <div>
            <h3 className="text-sm font-semibold text-foreground">
              {t('projects.contextGroupTitle')}
            </h3>
            <p className="mt-0.5 text-xs text-muted-foreground">
              {t('projects.contextGroupDescription')}
            </p>
          </div>
          <div className="settings-card overflow-hidden rounded-lg border">
            <ul className="settings-card__list" role="list">
              <ProjectDrilldownRow
                icon={Link2}
                title={t('projects.linkedTitle')}
                description={t('projects.linkedDesc')}
                testId="project-nav-links"
                onClick={() => openSection('links')}
                trailing={
                  loadingLinks ? (
                    <Loader2
                      className="h-3.5 w-3.5 animate-spin"
                      aria-hidden="true"
                    />
                  ) : (
                    <span className="inline-flex items-center gap-1.5">
                      {hasMissingLink ? (
                        <AlertTriangle
                          className="h-3.5 w-3.5 shrink-0 text-[var(--status-warning-text)]"
                          aria-hidden="true"
                        />
                      ) : null}
                      <span>
                        {links.length > 0
                          ? t('projects.linkedCount', { count: links.length })
                          : t('projects.summaryNone')}
                      </span>
                    </span>
                  )
                }
              />
              <ProjectDrilldownRow
                icon={Terminal}
                title={t('projects.hooksSection')}
                description={t('projects.hooksDesc')}
                testId="project-nav-hooks"
                onClick={() => openSection('hooks')}
                trailing={<span>{hooksSummary}</span>}
              />
            </ul>
          </div>
        </section>

        {/* Group 2: Workspaces & worktrees */}
        <section className="settings-section min-w-0 space-y-2.5">
          <div>
            <h3 className="text-sm font-semibold text-foreground">
              {t('projects.worktreesGroupTitle')}
            </h3>
            <p className="mt-0.5 text-xs text-muted-foreground">
              {t('projects.worktreesGroupDescription')}
            </p>
          </div>
          <div className="settings-card overflow-hidden rounded-lg border">
            <ul className="settings-card__list" role="list">
              <ProjectDrilldownRow
                icon={GitFork}
                title={t('projects.workspacesSection')}
                description={t('projects.workspacesDesc')}
                testId="project-nav-workspaces"
                onClick={() => openSection('workspaces')}
                trailing={
                  <span
                    className={cn(
                      cleanupStatus?.should_prompt &&
                        'font-medium text-[var(--status-warning-text)]'
                    )}
                  >
                    {effectiveWorkspaceCount > 0
                      ? t('projects.workspaceCount', {
                          count: effectiveWorkspaceCount,
                        })
                      : t('projects.summaryNone')}
                  </span>
                }
              />
              <ProjectDrilldownRow
                icon={Bell}
                title={t('worktrees.cleanupTitle')}
                description={t('projects.cleanupDesc')}
                testId="project-nav-cleanup"
                onClick={() => openSection('cleanup')}
                trailing={
                  <span
                    className={cn(
                      'inline-flex items-center gap-1',
                      cleanupStatus?.should_prompt &&
                        'font-medium text-[var(--status-warning-text)]'
                    )}
                  >
                    {cleanupStatus?.should_prompt ? (
                      <AlertTriangle
                        className="h-3.5 w-3.5 shrink-0"
                        aria-hidden="true"
                      />
                    ) : null}
                    <span>{cleanupSummary}</span>
                  </span>
                }
              />
            </ul>
          </div>
        </section>

        {/* Group 3: Danger Zone */}
        <section className="settings-section min-w-0 space-y-2.5">
          <h3 className="text-sm font-semibold text-foreground">
            {t('projects.dangerZoneTitle')}
          </h3>
          <div className="settings-card overflow-hidden rounded-lg border">
            <div className="settings-row">
              <div className="min-w-0">
                <p className="settings-row__label">
                  {t('projects.removeProjectTitle')}
                </p>
                <p className="settings-row__description">
                  {t('projects.removeProjectDescription')}
                </p>
              </div>
              <Button
                type="button"
                variant="outline"
                size="sm"
                className="raised-control h-8 shrink-0 text-destructive hover:text-destructive"
                disabled={removingProject}
                onClick={() => void handleRemoveProject()}
              >
                {t('projects.removeProjectAction')}
              </Button>
            </div>
          </div>
        </section>
      </div>
    </div>
  );
}
