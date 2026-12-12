import { useEffect, useMemo, useState } from 'react';
import {
  AlertTriangle,
  ChevronRight,
  Folder,
  FolderGit2,
  FolderKanban,
  GitBranch,
  Loader2,
  Search,
} from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { useNavigate, useSearchParams } from 'react-router-dom';
import type { Project } from 'shared/types';

import { EmptyState } from '@/components/ui/empty-state';
import { Input } from '@/components/ui/input';
import { toast } from '@/components/ui/toast';
import {
  attemptsApi,
  projectsApi,
  type WorktreeCleanupStatus,
  worktreeSettingsApi,
} from '@/lib/api';
import { preloadSettingsPath } from '@/lib/settingsPreload';
import { GlobalWorktreeSettingsSection } from './GlobalWorktreeSettingsSection';
import { SettingsSection } from './SettingsUi';

interface ProjectRowSummary {
  linkedCount: number;
  workspaceCount: number;
  cleanupWarning: boolean;
}

function errorMessage(error: unknown): string {
  if (error instanceof Error && error.message) return error.message;
  return String(error);
}

export function ProjectsSettings() {
  const { t } = useTranslation('settings');
  const navigate = useNavigate();
  const [searchParams] = useSearchParams();
  const requestedProjectId = searchParams.get('projectId');

  const [projects, setProjects] = useState<Project[]>([]);
  const [loadingProjects, setLoadingProjects] = useState(true);
  const [filterQuery, setFilterQuery] = useState('');
  const [summaries, setSummaries] = useState<Record<string, ProjectRowSummary>>(
    {}
  );

  // Redirect legacy ?projectId=... deep links straight to that project's Linked Directories sub-page.
  useEffect(() => {
    if (!requestedProjectId) return;
    navigate(
      `/settings/projects/${encodeURIComponent(requestedProjectId)}/links`,
      { replace: true }
    );
  }, [navigate, requestedProjectId]);

  useEffect(() => {
    if (requestedProjectId) return;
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
  }, [requestedProjectId, t]);

  useEffect(() => {
    if (projects.length === 0) {
      setSummaries({});
      return;
    }
    let cancelled = false;
    void Promise.all(
      projects.map(async (project) => {
        const [links, cleanupStatus, workspaces] = await Promise.all([
          typeof projectsApi.listLinks === 'function'
            ? projectsApi.listLinks(project.id).catch(() => [])
            : Promise.resolve([]),
          typeof worktreeSettingsApi?.getCleanupStatus === 'function'
            ? worktreeSettingsApi
                .getCleanupStatus(project.id)
                .catch((): WorktreeCleanupStatus | null => null)
            : Promise.resolve(null),
          typeof attemptsApi?.getProjectWorkspaces === 'function'
            ? attemptsApi
                .getProjectWorkspaces(project.id)
                .then((items) => items.filter((ws) => ws.use_worktree).length)
                .catch(() => null)
            : Promise.resolve(null),
        ]);
        const summary: ProjectRowSummary = {
          linkedCount: links.length,
          workspaceCount: workspaces ?? cleanupStatus?.current_count ?? 0,
          cleanupWarning: Boolean(cleanupStatus?.should_prompt),
        };
        return [project.id, summary] as const;
      })
    ).then((entries) => {
      if (!cancelled) {
        setSummaries(Object.fromEntries(entries));
      }
    });

    return () => {
      cancelled = true;
    };
  }, [projects]);

  const filteredProjects = useMemo(() => {
    const query = filterQuery.trim().toLowerCase();
    if (!query) return projects;
    return projects.filter(
      (project) =>
        project.name.toLowerCase().includes(query) ||
        project.root_path.toLowerCase().includes(query)
    );
  }, [filterQuery, projects]);

  const openProjectDetail = (projectId: string) => {
    const target = `/settings/projects/${encodeURIComponent(projectId)}`;
    preloadSettingsPath(target);
    navigate(target);
  };

  return (
    <div className="settings-content">
      <div className="settings-sections">
        <GlobalWorktreeSettingsSection />

        <SettingsSection
          icon={FolderKanban}
          title={t('projects.listTitle')}
          description={t('projects.listDescription')}
          action={
            projects.length > 1 ? (
              <div className="relative w-52">
                <Search
                  className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground"
                  aria-hidden="true"
                />
                <Input
                  type="search"
                  value={filterQuery}
                  onChange={(event) => setFilterQuery(event.target.value)}
                  placeholder={t('projects.filterPlaceholder')}
                  aria-label={t('projects.filterPlaceholder')}
                  className="h-8 rounded-md pl-8"
                />
              </div>
            ) : !loadingProjects && projects.length === 1 ? (
              <span className="text-xs text-muted-foreground tabular-nums">
                {t('projects.projectCount', { count: projects.length })}
              </span>
            ) : null
          }
        >
          {loadingProjects ? (
            <div
              role="status"
              aria-busy="true"
              data-testid="projects-loading"
              className="flex items-center justify-center py-8 text-muted-foreground"
            >
              <Loader2 className="h-4 w-4 animate-spin" aria-hidden="true" />
            </div>
          ) : projects.length === 0 ? (
            <EmptyState
              icon={<FolderKanban />}
              title={t('projects.noProjects')}
            />
          ) : filteredProjects.length === 0 ? (
            <EmptyState
              icon={<Search />}
              title={t('projects.noMatchingProjects')}
            />
          ) : (
            <ul
              className="settings-card__list"
              role="list"
              data-testid="projects-list"
            >
              {filteredProjects.map((project) => {
                const RowIcon = project.is_git === false ? Folder : FolderGit2;
                const summary = summaries[project.id];
                const metaParts: string[] = [];
                if (summary && summary.linkedCount > 0) {
                  metaParts.push(
                    t('projects.linkedCount', { count: summary.linkedCount })
                  );
                }
                if (summary && summary.workspaceCount > 0) {
                  metaParts.push(
                    t('projects.workspaceCount', {
                      count: summary.workspaceCount,
                    })
                  );
                }
                const targetPath = `/settings/projects/${encodeURIComponent(project.id)}`;
                return (
                  <li key={project.id}>
                    <button
                      type="button"
                      data-testid={`project-row-${project.id}`}
                      onClick={() => openProjectDetail(project.id)}
                      onMouseEnter={() => preloadSettingsPath(targetPath)}
                      onFocus={() => preloadSettingsPath(targetPath)}
                      className="flex h-auto w-full items-center gap-3.5 px-4 py-3.5 text-left transition-colors duration-150 hover:bg-[hsl(var(--foreground)/0.035)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-[var(--focus-ring)]"
                    >
                      <span
                        aria-hidden="true"
                        className="flex h-9 w-9 shrink-0 items-center justify-center rounded-md border border-[var(--border-subtle)] bg-[var(--surface-raised-control)] text-muted-foreground"
                      >
                        <RowIcon className="h-4 w-4" />
                      </span>
                      <span className="min-w-0 flex-1 space-y-1">
                        <span className="flex min-w-0 items-center gap-2">
                          <span className="truncate text-sm font-medium leading-snug text-foreground">
                            {project.name}
                          </span>
                          {project.is_git !== false &&
                          project.default_main_branch ? (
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
                        </span>
                        {project.root_path ? (
                          <span
                            className="block truncate font-mono text-xs leading-relaxed text-muted-foreground"
                            title={project.root_path}
                          >
                            {project.root_path}
                          </span>
                        ) : null}
                      </span>
                      <span className="flex shrink-0 items-center gap-2.5 text-xs text-muted-foreground tabular-nums">
                        {summary?.cleanupWarning ? (
                          <AlertTriangle
                            className="h-3.5 w-3.5 shrink-0 text-[var(--status-warning-text)]"
                            aria-hidden="true"
                          />
                        ) : null}
                        {metaParts.length > 0 ? (
                          <span className="hidden sm:inline">
                            {metaParts.join(' · ')}
                          </span>
                        ) : null}
                        <ChevronRight
                          className="h-4 w-4 shrink-0 text-muted-foreground"
                          aria-hidden="true"
                        />
                      </span>
                    </button>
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
