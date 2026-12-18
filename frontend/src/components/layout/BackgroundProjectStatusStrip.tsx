import { Fragment, useEffect, useMemo, useRef, useState } from 'react';
import { AlertCircle, CheckCircle2, Loader2, X } from 'lucide-react';
import { useLocation } from 'react-router-dom';
import { useTranslation } from 'react-i18next';
import type { TFunction } from 'i18next';
import type { DbConversationSummary } from 'shared/types';
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from '@/components/ui/popover';
import { useOptionalProject } from '@/contexts/ProjectContext';
import { useProjects } from '@/hooks/useProjects';
import { useProjectSwitcher } from '@/hooks/useProjectSwitcher';
import { backendCall } from '@/lib/backendTransport';
import { importedProjectName } from '@/lib/importedProject';
import { isSettingsSurfacePath } from '@/lib/settingsPreload';
import { cn } from '@/lib/utils';
import {
  useWindowProjectsStore,
  type ProjectActivityAlert,
  type ProjectActivitySnapshot,
  type ProjectRecentSessionSnapshot,
} from '@/stores/useWindowProjectsStore';
import { formatRecentSessionTitle } from './ProjectActivityUi';
import { formatCompactProjectPath } from './projectRailProjects';

const MAX_VISIBLE_PILLS = 4;
const MAX_PREVIEW_SESSIONS = 4;
// Fetch more than MAX_PREVIEW_SESSIONS because conversation_list_recent orders
// pinned conversations first; over-fetching lets the preview prioritize running
// and truly most-recently-active conversations over older pinned ones.
const RECENT_PREVIEW_FETCH_LIMIT = 20;
const HOVER_RECENT_SESSIONS_TTL_MS = 15_000;

interface HoverRecentSessionsFetchState {
  fetchedAt: number;
  activityKey: string;
}

function parseTimestampMs(value: string | null | undefined): number {
  if (!value) {
    return 0;
  }
  const parsed = Date.parse(value);
  return Number.isNaN(parsed) ? 0 : parsed;
}

function selectPreviewRecentSessions(
  records: readonly DbConversationSummary[],
  t: TFunction<['statusbar', 'panels', 'app']>
): ProjectRecentSessionSnapshot[] {
  return [...records]
    .sort((left, right) => {
      const leftRunning = left.status === 'inprogress' ? 1 : 0;
      const rightRunning = right.status === 'inprogress' ? 1 : 0;
      if (leftRunning !== rightRunning) {
        return rightRunning - leftRunning;
      }
      const updatedDiff =
        parseTimestampMs(right.updated_at) - parseTimestampMs(left.updated_at);
      if (updatedDiff !== 0) {
        return updatedDiff;
      }
      return (
        parseTimestampMs(right.created_at) - parseTimestampMs(left.created_at)
      );
    })
    .slice(0, MAX_PREVIEW_SESSIONS)
    .map((entry) => mapRecentConversationToSnapshot(entry, t));
}

function mapRecentConversationToSnapshot(
  entry: DbConversationSummary,
  t: TFunction<['statusbar', 'panels', 'app']>
): ProjectRecentSessionSnapshot {
  const status = entry.status;
  const visualState: ProjectRecentSessionSnapshot['visualState'] =
    status === 'inprogress'
      ? 'loading'
      : status === 'done' || status === 'inreview'
        ? 'success'
        : 'idle';
  const statusLabel =
    status === 'inprogress'
      ? t('panels:windowManager.statusInProgress')
      : status === 'done'
        ? t('panels:windowManager.statusDone')
        : status === 'inreview'
          ? t('panels:windowManager.statusInReview')
          : status === 'todo'
            ? t('panels:windowManager.statusTodo')
            : t('panels:windowManager.statusIdle');
  return {
    sessionId: entry.id,
    workspaceId: entry.workspace_id,
    taskId: entry.task_id ?? null,
    title: entry.title?.trim() || t('panels:windowManager.sessionFallbackName'),
    subtitle: entry.model?.trim() || entry.agent_id || '',
    statusLabel,
    visualState,
    updatedAt: entry.updated_at,
  };
}

export type BackgroundProjectVisualState =
  | 'error-unread'
  | 'loading'
  | 'success-unread';

export interface BackgroundActiveProjectItem {
  id: string;
  displayName: string;
  compactPath: string;
  visualState: BackgroundProjectVisualState;
  isRunning: boolean;
  runningCount: number;
  recentSessions: ProjectRecentSessionSnapshot[];
  alert?: ProjectActivityAlert;
}

interface SelectBackgroundProjectsInput {
  projects: Array<{
    id: string;
    name: string;
    root_path?: string | null;
    is_home?: boolean;
  }>;
  currentProjectId?: string | null;
  openProjectIds: string[];
  projectSnapshots: Record<string, ProjectActivitySnapshot | undefined>;
  projectAlerts: Record<string, ProjectActivityAlert | undefined>;
  removedProjectIds: Record<string, true | undefined>;
  resolveProjectName: (project: { name: string; is_home?: boolean }) => string;
}

function getStatePriority(state: BackgroundProjectVisualState): number {
  switch (state) {
    case 'error-unread':
      return 0;
    case 'loading':
      return 1;
    case 'success-unread':
      return 2;
  }
}

export function selectBackgroundActiveProjects(
  input: SelectBackgroundProjectsInput
): BackgroundActiveProjectItem[] {
  const openRank = new Map<string, number>();
  input.openProjectIds.forEach((projectId, index) => {
    if (!openRank.has(projectId)) {
      openRank.set(projectId, index);
    }
  });

  const ranked: Array<{
    item: BackgroundActiveProjectItem;
    priority: number;
    openIndex: number;
    projectIndex: number;
  }> = [];

  input.projects.forEach((candidate, projectIndex) => {
    if (
      candidate.id === input.currentProjectId ||
      input.removedProjectIds[candidate.id]
    ) {
      return;
    }

    const snapshot = input.projectSnapshots[candidate.id];
    const alert = input.projectAlerts[candidate.id];
    const hasUnreadError = Boolean(alert?.unread && alert.kind === 'error');
    const isRunning = Boolean(snapshot?.hasRunning);
    const hasUnreadSuccess = Boolean(alert?.unread && alert.kind === 'success');

    if (!hasUnreadError && !isRunning && !hasUnreadSuccess) {
      return;
    }

    const visualState: BackgroundProjectVisualState = hasUnreadError
      ? 'error-unread'
      : isRunning
        ? 'loading'
        : 'success-unread';

    const runningCount = isRunning
      ? Math.max(1, snapshot?.runningCount ?? 1)
      : 0;

    ranked.push({
      item: {
        id: candidate.id,
        displayName: input.resolveProjectName(candidate),
        compactPath: formatCompactProjectPath(candidate.root_path),
        visualState,
        isRunning,
        runningCount,
        recentSessions: snapshot?.recentSessions ?? [],
        alert: alert?.unread ? alert : undefined,
      },
      priority: getStatePriority(visualState),
      openIndex: openRank.get(candidate.id) ?? Number.MAX_SAFE_INTEGER,
      projectIndex,
    });
  });

  ranked.sort((left, right) => {
    if (left.priority !== right.priority) {
      return left.priority - right.priority;
    }
    if (left.openIndex !== right.openIndex) {
      return left.openIndex - right.openIndex;
    }
    return left.projectIndex - right.projectIndex;
  });

  return ranked.map((entry) => entry.item);
}

function resolveSegmentStyles(
  visualState: BackgroundProjectVisualState
): string {
  switch (visualState) {
    case 'error-unread':
      return 'background-project-seg--error';
    case 'loading':
      return '';
    case 'success-unread':
      return 'background-project-seg--done';
  }
}

export function BackgroundProjectStatusStrip() {
  const { t } = useTranslation(['statusbar', 'panels', 'app']);
  const location = useLocation();
  const projectContext = useOptionalProject();
  const { projects } = useProjects();
  const switchProject = useProjectSwitcher();

  const openProjectIds = useWindowProjectsStore(
    (state) => state.openProjectIds
  );
  const projectSnapshots = useWindowProjectsStore(
    (state) => state.projectSnapshots
  );
  const projectAlerts = useWindowProjectsStore((state) => state.projectAlerts);
  const removedProjectIds = useWindowProjectsStore(
    (state) => state.removedProjectIds
  );
  const markProjectAlertRead = useWindowProjectsStore(
    (state) => state.markProjectAlertRead
  );
  const requestProjectFocus = useWindowProjectsStore(
    (state) => state.requestProjectFocus
  );

  const [hoveredProjectId, setHoveredProjectId] = useState<string | null>(null);
  const [overflowOpen, setOverflowOpen] = useState(false);
  const [loadingPreviewProjectId, setLoadingPreviewProjectId] = useState<
    string | null
  >(null);
  const lastFetchedHoverRef = useRef<
    Record<string, HoverRecentSessionsFetchState | undefined>
  >({});
  const setProjectSnapshot = useWindowProjectsStore(
    (state) => state.setProjectSnapshot
  );

  const hoveredSnapshot = hoveredProjectId
    ? projectSnapshots[hoveredProjectId]
    : undefined;
  const hoveredAlert = hoveredProjectId
    ? projectAlerts[hoveredProjectId]
    : undefined;
  const hoveredActivityKey = hoveredProjectId
    ? `${hoveredSnapshot?.hasRunning ? 1 : 0}:${hoveredSnapshot?.runningCount ?? 0}:${hoveredSnapshot?.hasError ? 1 : 0}:${hoveredAlert?.createdAt ?? ''}`
    : '';

  // Refresh recent sessions on hover via `conversation_list_recent` rather than
  // keeping N-project background patch_stream subscriptions. Re-fetches when
  // the hover cache is missing, expired, or the project's live activity changed.
  useEffect(() => {
    if (!hoveredProjectId) {
      return undefined;
    }
    const lastFetch = lastFetchedHoverRef.current[hoveredProjectId];
    const isFresh =
      lastFetch !== undefined &&
      lastFetch.activityKey === hoveredActivityKey &&
      Date.now() - lastFetch.fetchedAt < HOVER_RECENT_SESSIONS_TTL_MS;
    if (isFresh) {
      return undefined;
    }

    let cancelled = false;
    setLoadingPreviewProjectId(hoveredProjectId);

    void backendCall<DbConversationSummary[]>('conversation_list_recent', {
      projectId: hoveredProjectId,
      limit: RECENT_PREVIEW_FETCH_LIMIT,
    })
      .then((records) => {
        if (cancelled || !Array.isArray(records)) {
          return;
        }
        lastFetchedHoverRef.current[hoveredProjectId] = {
          fetchedAt: Date.now(),
          activityKey: hoveredActivityKey,
        };
        const recentSessions = selectPreviewRecentSessions(records, t);
        const current =
          useWindowProjectsStore.getState().projectSnapshots[hoveredProjectId];
        setProjectSnapshot(hoveredProjectId, {
          isLoading: current?.isLoading ?? false,
          hasRunning: current?.hasRunning ?? false,
          runningCount: current?.runningCount ?? 0,
          hasError: current?.hasError ?? false,
          hasSessions:
            (current?.hasSessions ?? false) || recentSessions.length > 0,
          recentSessions,
        });
      })
      .catch(() => {
        // Non-fatal: keep pill preview visible even if hover fetch is unavailable.
      })
      .finally(() => {
        if (!cancelled) {
          setLoadingPreviewProjectId((current) =>
            current === hoveredProjectId ? null : current
          );
        }
      });

    return () => {
      cancelled = true;
    };
  }, [hoveredActivityKey, hoveredProjectId, setProjectSnapshot, t]);

  const isSettingsRoute = isSettingsSurfacePath(location.pathname);
  const currentProjectId = projectContext?.projectId ?? null;

  const activeItems = useMemo(() => {
    if (isSettingsRoute) {
      return [];
    }
    return selectBackgroundActiveProjects({
      projects,
      currentProjectId,
      openProjectIds,
      projectSnapshots,
      projectAlerts,
      removedProjectIds,
      resolveProjectName: (candidate) =>
        importedProjectName(candidate, (key) => t(key, { ns: 'app' })),
    });
  }, [
    currentProjectId,
    isSettingsRoute,
    openProjectIds,
    projectAlerts,
    projectSnapshots,
    projects,
    removedProjectIds,
    t,
  ]);

  if (activeItems.length === 0) {
    return null;
  }

  const visibleItems = activeItems.slice(0, MAX_VISIBLE_PILLS);
  const overflowItems = activeItems.slice(MAX_VISIBLE_PILLS);

  const resolveStatusLabel = (item: BackgroundActiveProjectItem): string => {
    if (item.visualState === 'error-unread') {
      return t('panels:projectActivity.statusErrorUnread');
    }
    if (item.visualState === 'loading') {
      return t('statusbar:backgroundProjects.runningStatus', {
        count: item.runningCount,
      });
    }
    return t('panels:projectActivity.statusSuccessUnread');
  };

  const handleSelectProject = (item: BackgroundActiveProjectItem) => {
    setHoveredProjectId(null);
    setOverflowOpen(false);
    if (item.alert?.unread && item.alert.workspaceId && item.alert.sessionId) {
      requestProjectFocus(item.id, {
        workspaceId: item.alert.workspaceId,
        sessionId: item.alert.sessionId,
        requestedAt: Date.now(),
      });
    }
    markProjectAlertRead(item.id);
    switchProject(item.id);
  };

  const handleDismissProject = (projectId: string) => {
    setHoveredProjectId((prev) => (prev === projectId ? null : prev));
    markProjectAlertRead(projectId);
  };

  return (
    <div
      role="region"
      aria-label={t('statusbar:backgroundProjects.ariaLabel')}
      data-testid="background-project-status-strip"
      className="flex min-w-0 items-center gap-1.5 overflow-visible"
    >
      <span aria-hidden="true" className="h-3.5 w-px shrink-0 bg-border/70" />

      <div
        data-testid="background-project-dock"
        className="background-project-dock min-w-0"
      >
        {visibleItems.map((item, index) => {
          const statusLabel = resolveStatusLabel(item);
          const showPreview = hoveredProjectId === item.id && !overflowOpen;
          const previewSessions = item.recentSessions.slice(
            0,
            MAX_PREVIEW_SESSIONS
          );
          const canDismiss = item.visualState !== 'loading';

          return (
            <Fragment key={item.id}>
              {index > 0 ? (
                <span
                  aria-hidden="true"
                  className="h-2.5 w-px shrink-0 bg-border/80"
                />
              ) : null}
              <div
                className="relative flex h-full min-w-0 items-center"
                onMouseEnter={() => setHoveredProjectId(item.id)}
                onMouseLeave={() =>
                  setHoveredProjectId((prev) =>
                    prev === item.id ? null : prev
                  )
                }
              >
                <div
                  className={cn(
                    'background-project-seg',
                    resolveSegmentStyles(item.visualState)
                  )}
                >
                  <button
                    type="button"
                    data-testid={`background-project-pill-${item.id}`}
                    aria-label={`${t('statusbar:openProject', { name: item.displayName })} · ${statusLabel}`}
                    onFocus={() => setHoveredProjectId(item.id)}
                    onBlur={() =>
                      setHoveredProjectId((prev) =>
                        prev === item.id ? null : prev
                      )
                    }
                    onClick={() => handleSelectProject(item)}
                    className={cn(
                      'inline-flex h-full min-w-0 items-center gap-1.5 rounded-full text-[11.5px] font-medium outline-none focus-visible:ring-1 focus-visible:ring-ring',
                      canDismiss ? 'pl-2 pr-0.5' : 'px-2'
                    )}
                  >
                    {item.visualState === 'loading' ? (
                      <Loader2
                        data-testid={`background-project-spinner-${item.id}`}
                        className="h-3 w-3 shrink-0 animate-spin text-[var(--session-status-inprogress)]"
                        aria-hidden="true"
                      />
                    ) : item.visualState === 'error-unread' ? (
                      <AlertCircle
                        data-testid={`background-project-dot-${item.id}`}
                        className="h-3 w-3 shrink-0 text-destructive"
                        aria-hidden="true"
                      />
                    ) : (
                      <CheckCircle2
                        data-testid={`background-project-dot-${item.id}`}
                        className="h-3 w-3 shrink-0 text-[var(--status-success-text)]"
                        aria-hidden="true"
                      />
                    )}

                    <span className="min-w-0 truncate">{item.displayName}</span>

                    {item.isRunning && item.runningCount > 1 ? (
                      <span
                        data-testid={`background-project-running-count-${item.id}`}
                        className="shrink-0 text-[10.5px] font-medium text-muted-foreground tabular-nums"
                      >
                        {item.runningCount}
                      </span>
                    ) : null}
                  </button>

                  {canDismiss ? (
                    <button
                      type="button"
                      data-testid={`background-project-dismiss-${item.id}`}
                      aria-label={t(
                        'statusbar:backgroundProjects.dismissAria',
                        { name: item.displayName }
                      )}
                      title={t('statusbar:backgroundProjects.dismissAria', {
                        name: item.displayName,
                      })}
                      onClick={(event) => {
                        event.stopPropagation();
                        handleDismissProject(item.id);
                      }}
                      className="mr-0.5 inline-flex h-4 w-4 shrink-0 items-center justify-center rounded-full text-current/70 outline-none transition-colors hover:bg-foreground/10 hover:text-current focus-visible:ring-1 focus-visible:ring-ring"
                    >
                      <X className="h-2.5 w-2.5" aria-hidden="true" />
                    </button>
                  ) : null}
                </div>

                {showPreview ? (
                  <div
                    data-testid={`background-project-preview-${item.id}`}
                    className="pointer-events-none absolute bottom-full left-0 z-50 mb-1.5 w-72 max-w-[calc(100vw-1rem)] overflow-hidden rounded-lg border border-border bg-popover text-popover-foreground shadow-[var(--shadow-popover)]"
                  >
                    <div className="border-b border-border/80 px-2.5 py-2">
                      <div className="flex items-center justify-between gap-2">
                        <span className="min-w-0 truncate text-xs font-semibold text-foreground">
                          {item.displayName}
                        </span>
                        <span
                          className={cn(
                            'shrink-0 text-[10.5px] font-semibold tabular-nums',
                            item.visualState === 'error-unread'
                              ? 'text-destructive'
                              : item.visualState === 'loading'
                                ? 'text-[var(--session-status-inprogress)]'
                                : 'text-[var(--status-success-text)]'
                          )}
                        >
                          {statusLabel}
                        </span>
                      </div>

                      {item.compactPath ? (
                        <div className="mt-0.5 truncate font-mono text-[10.5px] text-muted-foreground">
                          {item.compactPath}
                        </div>
                      ) : null}
                    </div>

                    {item.alert?.unread &&
                    (item.alert.description || item.alert.title) &&
                    item.alert.description !== statusLabel ? (
                      <div
                        className={cn(
                          'mx-2 mt-2 rounded-md border px-2 py-1.5 text-[11px]',
                          item.alert.kind === 'error'
                            ? 'border-destructive/30 bg-destructive/10 text-foreground'
                            : 'border-[hsl(var(--success)/0.35)] bg-[hsl(var(--success)/0.1)] text-foreground'
                        )}
                      >
                        <div className="truncate font-medium">
                          {item.alert.description || item.alert.title}
                        </div>
                      </div>
                    ) : null}

                    <div className="p-1.5">
                      <div className="mb-1 px-1.5 text-[10.5px] font-medium text-muted-foreground">
                        {t('panels:projectActivity.recentSessions')}
                      </div>
                      {previewSessions.length === 0 ? (
                        loadingPreviewProjectId === item.id ? (
                          <div className="flex items-center gap-1.5 rounded-md px-2 py-1.5 text-xs text-muted-foreground">
                            <Loader2 className="h-3 w-3 shrink-0 animate-spin" />
                            <span>
                              {t('panels:projectActivity.recentSessions')}
                            </span>
                          </div>
                        ) : (
                          <div className="rounded-md px-2 py-1.5 text-xs text-muted-foreground">
                            {t('panels:projectActivity.noRecentSessions')}
                          </div>
                        )
                      ) : (
                        <div className="space-y-0.5">
                          {previewSessions.map((session) => (
                            <div
                              key={session.sessionId}
                              className="rounded-md px-2 py-1.5"
                            >
                              <div className="flex min-w-0 items-center gap-2">
                                {session.visualState === 'loading' ? (
                                  <Loader2 className="h-3 w-3 shrink-0 animate-spin text-[var(--session-status-inprogress)]" />
                                ) : session.visualState === 'error' ? (
                                  <AlertCircle className="h-3 w-3 shrink-0 text-destructive" />
                                ) : session.visualState === 'success' ? (
                                  <CheckCircle2 className="h-3 w-3 shrink-0 text-[var(--status-success-text)]" />
                                ) : (
                                  <span className="h-2 w-2 shrink-0 rounded-full bg-muted-foreground/60" />
                                )}
                                <span className="min-w-0 flex-1 truncate text-xs font-medium text-foreground">
                                  {formatRecentSessionTitle(session.title)}
                                </span>
                                <span className="ml-auto shrink-0 text-[10px] text-muted-foreground">
                                  {session.statusLabel}
                                </span>
                              </div>
                              {session.subtitle ? (
                                <div className="mt-0.5 truncate pl-5 text-[10px] text-muted-foreground">
                                  {session.subtitle}
                                </div>
                              ) : null}
                            </div>
                          ))}
                        </div>
                      )}
                    </div>

                    <div className="flex items-center justify-between border-t border-border/80 bg-muted/40 px-2.5 py-1.5 text-[10.5px] text-muted-foreground">
                      <span>
                        {t('statusbar:backgroundProjects.clickToSwitch')}
                      </span>
                      {canDismiss ? (
                        <span>
                          {t('statusbar:backgroundProjects.clickToDismiss')}
                        </span>
                      ) : null}
                    </div>
                  </div>
                ) : null}
              </div>
            </Fragment>
          );
        })}

        {overflowItems.length > 0 ? (
          <>
            <span
              aria-hidden="true"
              className="h-2.5 w-px shrink-0 bg-border/80"
            />
            <Popover
              open={overflowOpen}
              onOpenChange={(nextOpen) => {
                setOverflowOpen(nextOpen);
                if (nextOpen) {
                  setHoveredProjectId(null);
                }
              }}
            >
              <PopoverTrigger asChild>
                <button
                  type="button"
                  data-testid="background-project-overflow-trigger"
                  aria-label={t(
                    'statusbar:backgroundProjects.moreProjectsAria',
                    {
                      count: overflowItems.length,
                    }
                  )}
                  className="inline-flex h-full shrink-0 items-center justify-center rounded-full px-1.5 text-[11px] font-semibold text-muted-foreground tabular-nums outline-none transition-colors hover:bg-accent/70 hover:text-foreground focus-visible:ring-1 focus-visible:ring-ring"
                >
                  +{overflowItems.length}
                </button>
              </PopoverTrigger>
              <PopoverContent
                side="top"
                align="start"
                sideOffset={8}
                data-testid="background-project-overflow-popover"
                className="w-72 rounded-lg border border-border bg-popover p-1.5 text-xs text-popover-foreground shadow-[var(--shadow-popover)]"
              >
                <div className="mb-1 px-2 py-0.5 text-[11px] font-medium text-muted-foreground">
                  {t('statusbar:backgroundProjects.moreProjectsTitle')}
                </div>
                <div className="space-y-0.5">
                  {overflowItems.map((item) => {
                    const statusLabel = resolveStatusLabel(item);
                    const subtitle =
                      item.alert?.description ||
                      item.compactPath ||
                      statusLabel;
                    return (
                      <div
                        key={item.id}
                        className="flex items-center gap-1 rounded-md transition-colors hover:bg-accent/60"
                      >
                        <button
                          type="button"
                          data-testid={`background-project-overflow-item-${item.id}`}
                          onClick={() => handleSelectProject(item)}
                          className="flex min-w-0 flex-1 items-center gap-2 rounded-md px-2 py-1.5 text-left outline-none focus-visible:ring-1 focus-visible:ring-ring"
                        >
                          {item.visualState === 'loading' ? (
                            <Loader2
                              className="h-3.5 w-3.5 shrink-0 animate-spin text-[var(--session-status-inprogress)]"
                              aria-hidden="true"
                            />
                          ) : item.visualState === 'error-unread' ? (
                            <AlertCircle
                              className="h-3.5 w-3.5 shrink-0 text-destructive"
                              aria-hidden="true"
                            />
                          ) : (
                            <CheckCircle2
                              className="h-3.5 w-3.5 shrink-0 text-[var(--status-success-text)]"
                              aria-hidden="true"
                            />
                          )}
                          <span className="min-w-0 flex-1">
                            <span className="block truncate text-xs font-medium text-foreground">
                              {item.displayName}
                            </span>
                            <span className="block truncate text-[11px] text-muted-foreground">
                              {subtitle}
                            </span>
                          </span>
                          <span className="shrink-0 text-[10px] font-medium text-muted-foreground tabular-nums">
                            {statusLabel}
                          </span>
                        </button>
                        {item.visualState !== 'loading' ? (
                          <button
                            type="button"
                            aria-label={t(
                              'statusbar:backgroundProjects.dismissAria',
                              { name: item.displayName }
                            )}
                            onClick={() => handleDismissProject(item.id)}
                            className="mr-1 inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-full text-muted-foreground outline-none hover:bg-accent hover:text-foreground focus-visible:ring-1 focus-visible:ring-ring"
                          >
                            <X className="h-3 w-3" aria-hidden="true" />
                          </button>
                        ) : null}
                      </div>
                    );
                  })}
                </div>
              </PopoverContent>
            </Popover>
          </>
        ) : null}
      </div>
    </div>
  );
}
