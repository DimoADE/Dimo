import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertTriangle,
  Folder,
  FolderGit2,
  FolderKanban,
  FolderPlus,
  Link2,
  Loader2,
  Plus,
  Search,
  Trash2,
} from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { useSearchParams } from 'react-router-dom';
import type {
  Project,
  ProjectLinksChanged,
  ProjectLinkView,
} from 'shared/types';

import { FolderPickerDialog } from '@/components/dialogs/shared/FolderPickerDialog';
import { Button } from '@/components/ui/button';
import { EmptyState } from '@/components/ui/empty-state';
import { Input } from '@/components/ui/input';
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from '@/components/ui/popover';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';
import { toast } from '@/components/ui/toast';
import { projectsApi } from '@/lib/api';
import { backendListen } from '@/lib/backendTransport';
import { SettingsSection } from './SettingsUi';

const PROJECT_LINKS_CHANGED_EVENT = 'project-links-changed';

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

export function ProjectsSettings() {
  const { t } = useTranslation('settings');
  const [searchParams, setSearchParams] = useSearchParams();
  const requestedProjectId = searchParams.get('projectId');

  const [projects, setProjects] = useState<Project[]>([]);
  const [loadingProjects, setLoadingProjects] = useState(true);
  const [selectedProjectId, setSelectedProjectId] = useState('');
  const selectedProjectIdRef = useRef('');
  selectedProjectIdRef.current = selectedProjectId;

  const [links, setLinks] = useState<ProjectLinkView[]>([]);
  const [loadingLinks, setLoadingLinks] = useState(false);
  const [adding, setAdding] = useState(false);
  const [removingIds, setRemovingIds] = useState<Set<string>>(() => new Set());

  const [pickerOpen, setPickerOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState('');

  const linksRequestSeqRef = useRef(0);
  const pickingExternalFolderRef = useRef(false);

  useEffect(() => {
    let cancelled = false;
    setLoadingProjects(true);
    void projectsApi
      .getAll()
      .then((allProjects) => {
        if (cancelled) return;
        const manageable = allProjects.filter(
          (project) => !project.is_home && !project.hidden
        );
        setProjects(manageable);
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

  useEffect(() => {
    if (projects.length === 0) {
      setSelectedProjectId('');
      return;
    }
    if (
      requestedProjectId &&
      projects.some((project) => project.id === requestedProjectId)
    ) {
      setSelectedProjectId(requestedProjectId);
      return;
    }
    setSelectedProjectId((current) =>
      current && projects.some((project) => project.id === current)
        ? current
        : (projects[0]?.id ?? '')
    );
  }, [projects, requestedProjectId]);

  const fetchLinks = useCallback(
    async (projectId: string, options?: { silent?: boolean }) => {
      const requestSeq = ++linksRequestSeqRef.current;
      if (!options?.silent) {
        setLoadingLinks(true);
      }
      try {
        const nextLinks = await projectsApi.listLinks(projectId);
        if (
          linksRequestSeqRef.current !== requestSeq ||
          selectedProjectIdRef.current !== projectId
        ) {
          return;
        }
        setLinks(nextLinks);
      } catch (error) {
        if (
          linksRequestSeqRef.current !== requestSeq ||
          selectedProjectIdRef.current !== projectId
        ) {
          return;
        }
        toast.error(t('projects.loadFailed'), {
          description: errorMessage(error),
        });
      } finally {
        if (
          !options?.silent &&
          linksRequestSeqRef.current === requestSeq &&
          selectedProjectIdRef.current === projectId
        ) {
          setLoadingLinks(false);
        }
      }
    },
    [t]
  );

  useEffect(() => {
    if (!selectedProjectId) {
      setLinks([]);
      setLoadingLinks(false);
      return;
    }
    setLinks([]);
    setLoadingLinks(true);
    void fetchLinks(selectedProjectId);
  }, [fetchLinks, selectedProjectId]);

  useEffect(() => {
    let cancelled = false;
    let stop: (() => void) | undefined;
    void backendListen<ProjectLinksChanged>(
      PROJECT_LINKS_CHANGED_EVENT,
      (payload) => {
        if (cancelled) return;
        if (
          !payload?.project_id ||
          payload.project_id !== selectedProjectIdRef.current
        ) {
          return;
        }
        void fetchLinks(payload.project_id, { silent: true });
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
  }, [fetchLinks]);

  const selectedProject = useMemo(
    () => projects.find((project) => project.id === selectedProjectId) ?? null,
    [projects, selectedProjectId]
  );

  const availableProjects = useMemo(() => {
    if (!selectedProjectId) return [];
    const linkedProjectIds = new Set(
      links
        .map((link) => link.target_project_id)
        .filter((id): id is string => Boolean(id))
    );
    const linkedPathKeys = new Set(
      links.map((link) => normalizePathKey(link.resolved_path))
    );
    return projects.filter((candidate) => {
      if (candidate.id === selectedProjectId) return false;
      if (linkedProjectIds.has(candidate.id)) return false;
      if (
        candidate.root_path &&
        linkedPathKeys.has(normalizePathKey(candidate.root_path))
      ) {
        return false;
      }
      return true;
    });
  }, [links, projects, selectedProjectId]);

  const filteredCandidates = useMemo(() => {
    const query = searchQuery.trim().toLowerCase();
    if (!query) return availableProjects;
    return availableProjects.filter(
      (candidate) =>
        candidate.name.toLowerCase().includes(query) ||
        candidate.root_path.toLowerCase().includes(query)
    );
  }, [availableProjects, searchQuery]);

  const handleSelectProject = useCallback(
    (nextProjectId: string) => {
      if (!nextProjectId || nextProjectId === selectedProjectId) return;
      setLinks([]);
      setLoadingLinks(true);
      setSelectedProjectId(nextProjectId);
      setPickerOpen(false);
      setSearchQuery('');
      const nextParams = new URLSearchParams(searchParams);
      nextParams.set('projectId', nextProjectId);
      setSearchParams(nextParams, { replace: true });
    },
    [searchParams, selectedProjectId, setSearchParams]
  );

  const handlePickerOpenChange = useCallback((open: boolean) => {
    setPickerOpen(open);
    if (!open) {
      setSearchQuery('');
    }
  }, []);

  const handleAddProjectLink = useCallback(
    async (target: Project) => {
      const currentProjectId = selectedProjectIdRef.current;
      if (!currentProjectId || adding) return;
      setAdding(true);
      try {
        const created = await projectsApi.addLink(currentProjectId, {
          target_project_id: target.id,
        });
        if (selectedProjectIdRef.current !== currentProjectId) return;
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
        setAdding(false);
      }
    },
    [adding, t]
  );

  const handleAddExternalFolder = useCallback(async () => {
    const currentProjectId = selectedProjectIdRef.current;
    if (!currentProjectId || adding || pickingExternalFolderRef.current) return;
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
    if (!pickedPath || selectedProjectIdRef.current !== currentProjectId) {
      return;
    }

    setAdding(true);
    try {
      const created = await projectsApi.addLink(currentProjectId, {
        external_path: pickedPath,
      });
      if (selectedProjectIdRef.current !== currentProjectId) return;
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
      setAdding(false);
    }
  }, [adding, t]);

  const handleRemoveLink = useCallback(
    async (link: ProjectLinkView) => {
      const targetProjectId = link.project_id;
      if (!targetProjectId) return;

      setRemovingIds((prev) => {
        const next = new Set(prev);
        next.add(link.id);
        return next;
      });
      setLinks((prev) => prev.filter((item) => item.id !== link.id));

      try {
        await projectsApi.removeLink(targetProjectId, link.id);
      } catch (error) {
        if (selectedProjectIdRef.current === targetProjectId) {
          void fetchLinks(targetProjectId, { silent: true });
        }
        toast.error(t('projects.removeFailed'), {
          description: errorMessage(error),
        });
      } finally {
        setRemovingIds((prev) => {
          const next = new Set(prev);
          next.delete(link.id);
          return next;
        });
      }
    },
    [fetchLinks, t]
  );

  return (
    <div className="settings-content">
      <div className="settings-sections">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="min-w-0 flex-1">
            <h2 className="text-base font-semibold text-foreground">
              {t('projects.title')}
            </h2>
            {selectedProject?.root_path ? (
              <p
                className="mt-0.5 truncate font-mono text-xs text-muted-foreground"
                title={selectedProject.root_path}
              >
                {selectedProject.root_path}
              </p>
            ) : null}
          </div>

          <div className="flex shrink-0 items-center gap-2.5">
            {selectedProjectId && !loadingLinks && links.length > 0 ? (
              <span className="text-xs text-muted-foreground tabular-nums">
                {t('projects.linkedCount', { count: links.length })}
              </span>
            ) : null}
            <Select
              value={selectedProjectId}
              onValueChange={handleSelectProject}
              disabled={loadingProjects || projects.length === 0}
            >
              <SelectTrigger
                aria-label={t('projects.projectLabel')}
                className="raised-control h-8 w-56"
              >
                <SelectValue placeholder={t('projects.selectProject')} />
              </SelectTrigger>
              <SelectContent>
                {projects.map((project) => (
                  <SelectItem key={project.id} value={project.id}>
                    {project.name}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
        </div>

        <SettingsSection
          icon={Link2}
          title={t('projects.linkedTitle')}
          description={t('projects.linkedDesc')}
          action={
            <div className="flex items-center gap-2">
              <Popover open={pickerOpen} onOpenChange={handlePickerOpenChange}>
                <PopoverTrigger asChild>
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    className="raised-control h-8 gap-1.5"
                    disabled={!selectedProjectId || adding}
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
                      onChange={(event) => setSearchQuery(event.target.value)}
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
                            disabled={adding}
                            onClick={() => void handleAddProjectLink(candidate)}
                            className="flex w-full items-center gap-2.5 rounded-md px-2.5 py-2 text-left transition-colors duration-150 hover:bg-[var(--surface-control-hover)] focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring disabled:opacity-50"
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
                disabled={!selectedProjectId || adding}
                onClick={() => void handleAddExternalFolder()}
              >
                <FolderPlus className="h-3.5 w-3.5" aria-hidden="true" />
                <span>{t('projects.addFolder')}</span>
              </Button>
            </div>
          }
        >
          {loadingProjects || loadingLinks ? (
            <div
              role="status"
              aria-busy="true"
              data-testid="projects-links-loading"
              className="flex items-center justify-center py-8 text-muted-foreground"
            >
              <Loader2 className="h-4 w-4 animate-spin" aria-hidden="true" />
            </div>
          ) : projects.length === 0 ? (
            <EmptyState
              icon={<FolderKanban />}
              title={t('projects.noProjects')}
            />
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
                  disabled={!selectedProjectId || adding}
                  onClick={() => setPickerOpen(true)}
                >
                  <Plus className="h-3.5 w-3.5" aria-hidden="true" />
                  <span>{t('projects.linkExisting')}</span>
                </Button>
              }
            />
          ) : (
            <ul className="space-y-1 p-2" role="list">
              {links.map((link) => {
                const RowIcon = link.is_git ? FolderGit2 : Folder;
                return (
                  <li
                    key={link.id}
                    className="flex min-h-[48px] items-center gap-3 rounded-md px-3 py-2 transition-colors duration-150 hover:bg-[var(--surface-control-hover)]"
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
        </SettingsSection>
      </div>
    </div>
  );
}
