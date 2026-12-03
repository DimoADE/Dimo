import {
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import { useTranslation } from 'react-i18next';
import { QueryClientContext, useQuery } from '@tanstack/react-query';
import { AlertTriangle, Link2, X } from 'lucide-react';
import type {
  Project,
  ProjectLinksChanged,
  SessionExtraDirectoriesChanged,
  SessionExtraDirectoryView,
} from 'shared/types';
import { toast } from '@/components/ui/toast';
import type { ConversationTimelineTurn } from '@/features/conversation/conversationStore';
import { SESSION_EXTRA_DIRECTORIES_QUERY_KEY } from '@/components/tasks/follow-up/SessionLinkedDirectoriesPopover';
import { projectsApi, sessionsApi } from '@/lib/api';
import { configuredBackendTransport } from '@/lib/backendTransport';
import { getErrorMessage } from '@/lib/modals';
import {
  isPathWithinRoot,
  resolveCrossDirectoryLinkTarget,
} from './PermissionRequestCard';

export interface CrossDirectorySandboxBlockedFinding {
  key: string;
  targetPath: string;
  reason: string;
  toolName: string | null;
  toolCallId: string | null;
}

export interface CrossDirectorySandboxNoticeProps {
  sessionId: string | null;
  timeline: ReadonlyArray<ConversationTimelineTurn>;
  workingDir?: string | null;
  projects?: ReadonlyArray<Project>;
  onRetry?: () => void | Promise<unknown>;
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function readStringField(
  obj: Record<string, unknown> | null,
  ...keys: string[]
): string | null {
  if (!obj) return null;
  for (const key of keys) {
    const val = obj[key];
    if (typeof val === 'string') {
      const trimmed = val.trim();
      if (trimmed.length > 0) return trimmed;
    }
  }
  return null;
}

/**
 * Extracts the latest `crossDirectorySandboxBlocked` metadata from the latest
 * assistant turn's tool blocks. Stops when scanning back past a user turn so
 * older resolved turns do not keep surfacing stale recovery banners.
 */
export function extractLatestCrossDirectorySandboxBlocked(
  timeline: ReadonlyArray<ConversationTimelineTurn>
): CrossDirectorySandboxBlockedFinding | null {
  for (let i = timeline.length - 1; i >= 0; i -= 1) {
    const row = timeline[i];
    if (!row) continue;
    if (row.turn.role === 'user') {
      break;
    }
    if (row.turn.role !== 'assistant') {
      continue;
    }
    const blocks = row.turn.blocks ?? [];
    for (let j = blocks.length - 1; j >= 0; j -= 1) {
      const block = blocks[j];
      if (!block || block.type !== 'tool_use') continue;
      const meta = asRecord(block.meta);
      const blocked = asRecord(meta?.crossDirectorySandboxBlocked);
      if (!blocked) continue;
      const targetPath = readStringField(blocked, 'targetPath', 'target_path');
      if (!targetPath) continue;
      const reason = readStringField(blocked, 'reason') ?? '';
      const toolName =
        readStringField(blocked, 'toolName', 'tool_name') ??
        block.tool_name ??
        null;
      const toolCallId =
        readStringField(blocked, 'toolCallId', 'tool_call_id') ??
        block.tool_use_id ??
        null;
      return {
        key: `${row.turn.id}:${toolCallId ?? j}:${targetPath}`,
        targetPath,
        reason,
        toolName,
        toolCallId,
      };
    }
  }
  return null;
}

export function CrossDirectorySandboxNotice({
  sessionId,
  timeline,
  workingDir = null,
  projects: projectsProp,
  onRetry,
}: CrossDirectorySandboxNoticeProps) {
  const queryClient = useContext(QueryClientContext);
  if (!queryClient) return null;
  return (
    <CrossDirectorySandboxNoticeInner
      sessionId={sessionId}
      timeline={timeline}
      workingDir={workingDir}
      projects={projectsProp}
      onRetry={onRetry}
    />
  );
}

function CrossDirectorySandboxNoticeInner({
  sessionId,
  timeline,
  workingDir = null,
  projects: projectsProp,
  onRetry,
}: CrossDirectorySandboxNoticeProps) {
  const { t } = useTranslation(['conversation']);
  const queryClient = useContext(QueryClientContext)!;
  const [dismissedKeys, setDismissedKeys] = useState<Set<string>>(
    () => new Set()
  );
  const [linking, setLinking] = useState(false);
  const activeSessionIdRef = useRef(sessionId);
  activeSessionIdRef.current = sessionId;
  const linkingRef = useRef(false);

  useEffect(() => {
    setDismissedKeys(new Set());
  }, [sessionId]);

  const finding = useMemo(
    () => extractLatestCrossDirectorySandboxBlocked(timeline),
    [timeline]
  );

  const queryKey = useMemo(
    () => [SESSION_EXTRA_DIRECTORIES_QUERY_KEY, sessionId] as const,
    [sessionId]
  );

  const shouldQuery = Boolean(sessionId && finding);

  const { data: extraDirectories = [], isPending: isExtraDirsPending } =
    useQuery<SessionExtraDirectoryView[]>({
      queryKey,
      queryFn: () => sessionsApi.listExtraDirectories(sessionId!),
      enabled: shouldQuery,
      staleTime: 15_000,
      retry: false,
    });

  const { data: fetchedProjects = [], isPending: isProjectsPending } = useQuery<
    Project[]
  >({
    queryKey: ['projects', 'all'],
    queryFn: () => projectsApi.getAll(),
    enabled: shouldQuery && projectsProp === undefined,
    staleTime: 30_000,
    retry: false,
  });

  useEffect(() => {
    const listen = configuredBackendTransport.listen?.bind(
      configuredBackendTransport
    );
    if (!shouldQuery || !sessionId || !listen) return;
    let active = true;
    const unlisteners: Array<() => void> = [];

    const register = async () => {
      try {
        const unlistenSession = await listen<SessionExtraDirectoriesChanged>(
          'session-extra-directories-changed',
          (payload) => {
            if (!active) return;
            if (!payload?.session_id || payload.session_id === sessionId) {
              void queryClient.invalidateQueries({ queryKey });
            }
          }
        );
        if (!active) {
          unlistenSession();
          return;
        }
        unlisteners.push(unlistenSession);

        const unlistenProject = await listen<ProjectLinksChanged>(
          'project-links-changed',
          () => {
            if (!active) return;
            void queryClient.invalidateQueries({ queryKey });
          }
        );
        if (!active) {
          unlistenProject();
          return;
        }
        unlisteners.push(unlistenProject);
      } catch {
        // Ignore transport subscription errors in non-live environments.
      }
    };

    void register();
    return () => {
      active = false;
      unlisteners.forEach((unlisten) => unlisten());
    };
  }, [queryClient, queryKey, sessionId, shouldQuery]);

  const effectiveProjects = projectsProp ?? fetchedProjects;

  const isAlreadyAccessible = useMemo(() => {
    if (!finding) return false;
    if (workingDir && isPathWithinRoot(finding.targetPath, workingDir)) {
      return true;
    }
    return extraDirectories.some((entry) =>
      isPathWithinRoot(finding.targetPath, entry.path)
    );
  }, [extraDirectories, finding, workingDir]);

  const linkTarget = useMemo(() => {
    if (!finding || isAlreadyAccessible) return null;
    return resolveCrossDirectoryLinkTarget({
      targetPath: finding.targetPath,
      projects: effectiveProjects,
    });
  }, [effectiveProjects, finding, isAlreadyAccessible]);

  const handleLink = useCallback(async () => {
    if (!sessionId || !linkTarget || linking || linkingRef.current) return;
    const targetSessionId = sessionId;
    const targetQueryKey = queryKey;
    linkingRef.current = true;
    setLinking(true);
    try {
      const updated = await sessionsApi.addExtraDirectory(targetSessionId, {
        targetProjectId: linkTarget.matchedProject?.id ?? null,
        path: linkTarget.matchedProject ? null : linkTarget.linkPath,
        persistToProject: false,
      });
      queryClient.setQueryData(targetQueryKey, updated);
      if (activeSessionIdRef.current !== targetSessionId) {
        return;
      }
      if (onRetry) {
        toast.success(
          t('conversation:sandboxBlocked.linkedAndRetrying', {
            name: linkTarget.displayName,
          })
        );
        try {
          await Promise.resolve(onRetry());
        } catch (retryError) {
          if (activeSessionIdRef.current === targetSessionId) {
            toast.error(getErrorMessage(retryError));
          }
        }
      } else {
        toast.success(
          t('conversation:sandboxBlocked.linkedCanRetry', {
            name: linkTarget.displayName,
          })
        );
      }
    } catch (error) {
      if (activeSessionIdRef.current === targetSessionId) {
        toast.error(getErrorMessage(error));
      }
    } finally {
      linkingRef.current = false;
      setLinking(false);
    }
  }, [linkTarget, linking, onRetry, queryClient, queryKey, sessionId, t]);

  const handleDismiss = useCallback(() => {
    if (!finding) return;
    setDismissedKeys((prev) => {
      if (prev.has(finding.key)) return prev;
      const next = new Set(prev);
      next.add(finding.key);
      return next;
    });
  }, [finding]);

  const isResolvingContext =
    shouldQuery &&
    (isExtraDirsPending || (projectsProp === undefined && isProjectsPending));

  if (
    !sessionId ||
    !finding ||
    isResolvingContext ||
    !linkTarget ||
    isAlreadyAccessible ||
    dismissedKeys.has(finding.key)
  ) {
    return null;
  }

  return (
    <div
      role="status"
      data-testid="cross-directory-sandbox-notice"
      className="my-2 flex flex-wrap items-center justify-between gap-2 rounded-lg border border-[hsl(var(--warning)/0.34)] bg-[var(--surface-content)] px-3 py-2 text-xs text-foreground"
    >
      <div
        className="flex min-w-0 flex-1 items-center gap-2"
        title={finding.reason || finding.targetPath}
      >
        <AlertTriangle
          className="h-3.5 w-3.5 shrink-0 text-[hsl(var(--warning))]"
          aria-hidden="true"
        />
        <span className="truncate">
          {t('conversation:sandboxBlocked.message', {
            name: linkTarget.displayName,
          })}
        </span>
      </div>
      <div className="flex shrink-0 items-center gap-1.5">
        <button
          type="button"
          disabled={linking}
          onClick={() => void handleLink()}
          className="raised-control inline-flex h-7 items-center gap-1.5 rounded-md px-2.5 text-xs text-foreground transition-colors disabled:opacity-50 motion-reduce:transition-none"
          data-testid="cross-directory-sandbox-link-btn"
        >
          <Link2 className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
          <span>
            {onRetry
              ? t('conversation:sandboxBlocked.linkAndRetry', {
                  name: linkTarget.displayName,
                })
              : t('conversation:sandboxBlocked.linkToSession', {
                  name: linkTarget.displayName,
                })}
          </span>
        </button>
        <button
          type="button"
          onClick={handleDismiss}
          aria-label={t('conversation:sandboxBlocked.dismiss')}
          className="inline-flex h-6 w-6 items-center justify-center rounded-sm text-muted-foreground transition-colors hover:bg-[var(--surface-control-hover)] hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary/35 motion-reduce:transition-none"
          data-testid="cross-directory-sandbox-dismiss-btn"
        >
          <X className="h-3.5 w-3.5" aria-hidden="true" />
        </button>
      </div>
    </div>
  );
}
