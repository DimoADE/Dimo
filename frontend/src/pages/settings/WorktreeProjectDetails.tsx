import { useEffect, useRef, useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  AlertTriangle,
  ChevronDown,
  ChevronRight,
  FolderGit2,
} from 'lucide-react';
import { useTranslation } from 'react-i18next';
import type {
  Repo,
  Workspace,
  WorkspaceRepoMemberStatus,
  WorkspaceReposChanged,
} from 'shared/types';
import { useOptionalUserSystem } from '@/components/ConfigProvider';
import { ConfirmDialog } from '@/components/dialogs/shared/ConfirmDialog';
import { Button } from '@/components/ui/button';
import { Checkbox } from '@/components/ui/checkbox';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { toast } from '@/components/ui/toast';
import { attemptsApi, projectsApi, repoApi } from '@/lib/api';
import { configuredBackendTransport } from '@/lib/backendTransport';

const WORKSPACE_REPOS_CHANGED_EVENT = 'workspace-repos-changed';

function getMemberStatusMeta(
  member: WorkspaceRepoMemberStatus,
  t: (key: string) => string
): { label: string; className: string } {
  if (!member.exists) {
    return {
      label: t('worktrees.memberStatusMissing'),
      className: 'text-destructive',
    };
  }
  if (member.conflict_files > 0) {
    return {
      label: t('worktrees.memberStatusConflicts'),
      className: 'text-destructive',
    };
  }
  if (member.has_uncommitted_changes) {
    return {
      label: t('worktrees.memberStatusDirty'),
      className: 'text-[var(--status-warning-text)]',
    };
  }
  return {
    label: t('worktrees.memberStatusClean'),
    className: 'text-muted-foreground',
  };
}

function RepositoryCopyFiles({ repo }: { repo: Repo }) {
  const { t } = useTranslation('settings');
  const [value, setValue] = useState(repo.copy_files ?? '');
  const [error, setError] = useState('');
  const [saving, setSaving] = useState(false);
  const save = async () => {
    setSaving(true);
    setError('');
    try {
      await repoApi.update(repo.id, { copy_files: value });
    } catch (error) {
      setError(String(error));
    } finally {
      setSaving(false);
    }
  };
  return (
    <div className="space-y-2">
      <Label htmlFor={`copy-${repo.id}`}>
        {repo.display_name || repo.name}
      </Label>
      <p className="break-all text-sm text-muted-foreground">
        {t('worktrees.commandDirectory', {
          path: [repo.name, repo.default_working_dir].filter(Boolean).join('/'),
        })}
      </p>
      <Input
        id={`copy-${repo.id}`}
        value={value}
        disabled={saving}
        placeholder=".env, config/*.local"
        onChange={(e) => setValue(e.target.value)}
        onBlur={() => void save()}
      />
      {error && (
        <div role="alert">
          <p className="break-all text-sm text-destructive">{error}</p>
          <Button variant="outline" size="sm" onClick={() => void save()}>
            {t('worktrees.retry')}
          </Button>
        </div>
      )}
    </div>
  );
}

function ManagedWorkspace({
  workspace,
  projectId,
  onChanged,
}: {
  workspace: Workspace;
  projectId: string;
  onChanged: () => void;
}) {
  const { t } = useTranslation('settings');
  const userSystem = useOptionalUserSystem();
  const queryClient = useQueryClient();
  const [status, setStatus] = useState<Awaited<
    ReturnType<typeof attemptsApi.getInitialization>
  > | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [expanded, setExpanded] = useState(false);
  const [deleteDialogOpen, setDeleteDialogOpen] = useState(false);
  const [deleteMembers, setDeleteMembers] = useState<
    WorkspaceRepoMemberStatus[]
  >([]);
  const [loadingDeleteStatuses, setLoadingDeleteStatuses] = useState(false);
  const [deleteStatusesError, setDeleteStatusesError] = useState<string | null>(
    null
  );
  const [forceDelete, setForceDelete] = useState(false);
  const mountedRef = useRef(true);
  const deleteBusyRef = useRef(false);
  const openDeleteSeqRef = useRef(0);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const { data: memberStatuses = [] } = useQuery<WorkspaceRepoMemberStatus[]>({
    queryKey: ['workspaceRepoStatuses', workspace.id],
    queryFn: () => attemptsApi.getRepoStatuses(workspace.id),
    staleTime: 10_000,
  });

  useEffect(() => {
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const refresh = async () => {
      try {
        const result = await attemptsApi.getInitialization(workspace.id);
        if (cancelled) return;
        setStatus(result);
        if (result.active) timer = setTimeout(() => void refresh(), 1000);
      } catch (e) {
        if (!cancelled) setError(String(e));
      }
    };
    void refresh();
    return () => {
      cancelled = true;
      if (timer) clearTimeout(timer);
    };
  }, [
    workspace.id,
    workspace.setup_completed_at,
    workspace.container_ref,
    busy,
  ]);

  const isMultiRepoBundle = memberStatuses.length > 1;
  const hasDirtyMember = deleteMembers.some(
    (member) => member.has_uncommitted_changes
  );

  const retryInitialization = async () => {
    const confirmed = await ConfirmDialog.show({
      title: t('worktrees.retryWorkspace'),
      message: t('worktrees.retryWorkspaceConfirm', {
        branch: workspace.branch,
      }),
      variant: 'info',
    });
    if (confirmed !== 'confirmed') return;
    setBusy(true);
    setError('');
    try {
      await attemptsApi.retryInitialization(workspace.id);
      setStatus(await attemptsApi.getInitialization(workspace.id));
      onChanged();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const fetchDeleteStatuses = async (
    cachedMembers: WorkspaceRepoMemberStatus[]
  ) => {
    const reqSeq = ++openDeleteSeqRef.current;
    setLoadingDeleteStatuses(true);
    setDeleteStatusesError(null);
    try {
      const fresh = await attemptsApi.getRepoStatuses(workspace.id);
      if (!mountedRef.current || reqSeq !== openDeleteSeqRef.current) {
        return;
      }
      setDeleteMembers(fresh);
      queryClient.setQueryData(['workspaceRepoStatuses', workspace.id], fresh);
    } catch (err) {
      if (!mountedRef.current || reqSeq !== openDeleteSeqRef.current) {
        return;
      }
      if (cachedMembers.length === 0) {
        setDeleteStatusesError(
          err instanceof Error ? err.message : String(err)
        );
      }
    } finally {
      if (mountedRef.current && reqSeq === openDeleteSeqRef.current) {
        setLoadingDeleteStatuses(false);
      }
    }
  };

  const openDeleteDialog = () => {
    setForceDelete(false);
    setDeleteMembers(memberStatuses);
    setDeleteDialogOpen(true);
    void fetchDeleteStatuses(memberStatuses);
  };

  const confirmDelete = async () => {
    if (busy || deleteBusyRef.current) return;
    deleteBusyRef.current = true;
    setBusy(true);
    setError('');
    try {
      const keepUnmergedBranches =
        userSystem?.config?.worktree_settings
          ?.keep_unmerged_branches_on_cleanup ?? true;
      const result = await attemptsApi.deleteBundle(workspace.id, {
        force: forceDelete,
        keepUnmergedBranches,
        deleteBranches: true,
      });
      const keptUnmergedBranches = result?.kept_unmerged_branches ?? [];
      if (mountedRef.current) {
        setDeleteDialogOpen(false);
      }
      await Promise.all([
        queryClient.invalidateQueries({
          queryKey: ['projectWorkspaces', projectId],
        }),
        queryClient.invalidateQueries({
          queryKey: ['workspaceRepoStatuses', workspace.id],
        }),
      ]);
      if (keptUnmergedBranches.length > 0) {
        toast.success(t('worktrees.workspaceDeleted'), {
          description: t('worktrees.keptUnmergedBranchesNotice', {
            branches: keptUnmergedBranches.join(', '),
          }),
        });
      } else {
        toast.success(t('worktrees.workspaceDeleted'));
      }
      onChanged();
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      if (mountedRef.current) {
        setError(message);
        setDeleteDialogOpen(false);
      }
      toast.error(t('worktrees.workspaceDeleteFailed'), {
        description: message,
      });
    } finally {
      deleteBusyRef.current = false;
      if (mountedRef.current) {
        setBusy(false);
      }
    }
  };

  return (
    <li className="space-y-2 border-b border-border py-3 last:border-b-0">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <span className="min-w-0 break-all text-sm font-medium">
            {workspace.name || workspace.branch}
          </span>
          {isMultiRepoBundle && (
            <button
              type="button"
              aria-expanded={expanded}
              aria-label={t('worktrees.toggleRepoMembers')}
              onClick={() => setExpanded((prev) => !prev)}
              className="inline-flex h-6 shrink-0 items-center gap-1 rounded-full border border-border bg-secondary px-2 text-2xs font-medium tabular-nums text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)]"
            >
              {expanded ? (
                <ChevronDown className="h-3 w-3 shrink-0" aria-hidden="true" />
              ) : (
                <ChevronRight className="h-3 w-3 shrink-0" aria-hidden="true" />
              )}
              <span>
                {t('worktrees.repoCount', { count: memberStatuses.length })}
              </span>
            </button>
          )}
        </div>
        <div className="flex gap-2">
          {status?.active && (
            <Button
              variant="outline"
              size="sm"
              onClick={() =>
                void attemptsApi
                  .cancelInitialization(workspace.id)
                  .catch((e) => setError(String(e)))
              }
            >
              {t('worktrees.cancelInitialization')}
            </Button>
          )}
          {status &&
            !status.active &&
            ['failed', 'running', 'preparing', 'pending'].includes(
              status.phase
            ) && (
              <Button
                variant="outline"
                size="sm"
                disabled={busy}
                onClick={() => void retryInitialization()}
              >
                {t('worktrees.retryWorkspace')}
              </Button>
            )}
          <Button
            variant="outline"
            size="sm"
            disabled={busy}
            onClick={() => void openDeleteDialog()}
          >
            {t('worktrees.deleteWorkspace')}
          </Button>
        </div>
      </div>
      <p className="break-all text-sm text-muted-foreground">
        {workspace.container_ref || t('worktrees.notMaterialized')}
      </p>
      {isMultiRepoBundle && expanded && (
        <ul className="space-y-1.5 rounded-md bg-secondary/40 p-2">
          {memberStatuses.map((member) => {
            const memberStatus = getMemberStatusMeta(member, t);
            return (
              <li
                key={member.repo_id}
                className="space-y-0.5 rounded-sm px-1.5 py-1"
              >
                <div className="flex items-center justify-between gap-2">
                  <div className="flex min-w-0 items-center gap-1.5">
                    <FolderGit2
                      className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
                      aria-hidden="true"
                    />
                    <span className="truncate text-xs font-medium text-foreground">
                      {member.display_name}
                    </span>
                    {member.is_primary && (
                      <span className="shrink-0 rounded-full bg-background/80 px-1.5 py-0.5 text-2xs text-muted-foreground">
                        {t('worktrees.primaryRepoBadge')}
                      </span>
                    )}
                    <span className="truncate font-mono text-xs text-muted-foreground">
                      {member.branch}
                    </span>
                  </div>
                  <span
                    className={`shrink-0 text-xs font-medium ${memberStatus.className}`}
                  >
                    {memberStatus.label}
                  </span>
                </div>
                <p
                  className="truncate pl-5 font-mono text-2xs text-muted-foreground"
                  title={member.worktree_path}
                >
                  {member.worktree_path}
                </p>
              </li>
            );
          })}
        </ul>
      )}
      {status && (
        <p className="text-sm text-muted-foreground">
          {t(`worktrees.phase.${status.phase}`, { defaultValue: status.phase })}
        </p>
      )}
      {(error || status?.error) && (
        <pre
          role="alert"
          className="max-h-40 overflow-auto whitespace-pre-wrap break-all text-xs text-destructive"
        >
          {error || status?.error}
        </pre>
      )}
      {status?.logs && (
        <details>
          <summary className="cursor-pointer text-sm">
            {t('worktrees.output')}
          </summary>
          <pre className="max-h-48 overflow-auto whitespace-pre-wrap break-all text-xs">
            {status.logs}
          </pre>
        </details>
      )}

      <Dialog
        open={deleteDialogOpen}
        onOpenChange={(open) => {
          if (!busy) setDeleteDialogOpen(open);
        }}
      >
        <DialogContent className="max-w-lg">
          <DialogHeader>
            <DialogTitle>{t('worktrees.deleteWorkspace')}</DialogTitle>
            <DialogDescription>
              {deleteMembers.length > 0
                ? t('worktrees.bundleDeleteSummary', {
                    count: deleteMembers.length,
                  })
                : t('worktrees.deleteWorkspaceConfirm', {
                    branch: workspace.branch,
                  })}
            </DialogDescription>
          </DialogHeader>

          {loadingDeleteStatuses && deleteMembers.length === 0 ? (
            <p className="text-xs text-muted-foreground">
              {t('worktrees.loadingMemberStatuses')}
            </p>
          ) : null}

          {!loadingDeleteStatuses &&
          deleteStatusesError &&
          deleteMembers.length === 0 ? (
            <div
              role="alert"
              data-testid="bundle-delete-status-error"
              className="flex items-start justify-between gap-3 rounded-md border border-destructive/30 bg-destructive/5 px-3 py-2 text-xs text-destructive"
            >
              <div className="flex min-w-0 items-start gap-2">
                <AlertTriangle
                  className="mt-0.5 h-3.5 w-3.5 shrink-0"
                  aria-hidden="true"
                />
                <div className="min-w-0 space-y-0.5">
                  <p className="font-medium">
                    {t('worktrees.memberStatusesLoadFailed')}
                  </p>
                  <p className="break-words text-destructive/80">
                    {deleteStatusesError}
                  </p>
                </div>
              </div>
              <Button
                type="button"
                size="sm"
                variant="outline"
                disabled={busy}
                onClick={() => void fetchDeleteStatuses([])}
                className="shrink-0"
              >
                {t('worktrees.retry')}
              </Button>
            </div>
          ) : null}

          {deleteMembers.length > 0 && (
            <ul className="max-h-60 space-y-2 overflow-y-auto">
              {deleteMembers.map((member) => {
                const uncommittedTotal =
                  member.changed_files + member.untracked_files;
                return (
                  <li
                    key={member.repo_id}
                    className="space-y-1 rounded-md bg-secondary/40 px-3 py-2"
                  >
                    <div className="flex items-center justify-between gap-2">
                      <div className="flex min-w-0 items-center gap-1.5">
                        <FolderGit2
                          className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
                          aria-hidden="true"
                        />
                        <span className="truncate text-xs font-medium text-foreground">
                          {member.display_name}
                        </span>
                        {member.is_primary && (
                          <span className="shrink-0 rounded-full bg-background/80 px-1.5 py-0.5 text-2xs text-muted-foreground">
                            {t('worktrees.primaryRepoBadge')}
                          </span>
                        )}
                      </div>
                      <span className="truncate font-mono text-xs text-muted-foreground">
                        {member.branch}
                      </span>
                    </div>
                    <p
                      className="truncate font-mono text-2xs text-muted-foreground"
                      title={member.worktree_path}
                    >
                      {member.worktree_path}
                    </p>
                    {(member.has_uncommitted_changes ||
                      member.has_unmerged_commits ||
                      member.conflict_files > 0 ||
                      !member.exists) && (
                      <div className="flex flex-wrap items-center gap-x-3 gap-y-1 pt-0.5 text-xs">
                        {member.has_uncommitted_changes && (
                          <span className="inline-flex items-center gap-1 tabular-nums text-[var(--status-warning-text)]">
                            <AlertTriangle
                              className="h-3.5 w-3.5 shrink-0"
                              aria-hidden="true"
                            />
                            <span>
                              {uncommittedTotal > 0
                                ? `${t('worktrees.memberStatusDirty')} (${uncommittedTotal})`
                                : t('worktrees.memberStatusDirty')}
                            </span>
                          </span>
                        )}
                        {member.has_unmerged_commits && (
                          <span className="inline-flex items-center gap-1 tabular-nums text-[var(--status-warning-text)]">
                            <AlertTriangle
                              className="h-3.5 w-3.5 shrink-0"
                              aria-hidden="true"
                            />
                            <span>
                              {member.ahead > 0
                                ? t('worktrees.unmergedCommitsCount', {
                                    count: member.ahead,
                                  })
                                : t('worktrees.unmergedCommits')}
                            </span>
                          </span>
                        )}
                        {member.conflict_files > 0 && (
                          <span className="inline-flex items-center gap-1 tabular-nums text-destructive">
                            <AlertTriangle
                              className="h-3.5 w-3.5 shrink-0"
                              aria-hidden="true"
                            />
                            <span>
                              {`${t('worktrees.memberStatusConflicts')} (${member.conflict_files})`}
                            </span>
                          </span>
                        )}
                        {!member.exists && (
                          <span className="text-destructive">
                            {t('worktrees.memberStatusMissing')}
                          </span>
                        )}
                      </div>
                    )}
                  </li>
                );
              })}
            </ul>
          )}

          {deleteMembers.length > 0 && (
            <div className="space-y-1.5">
              <div className="flex items-center gap-2">
                <Checkbox
                  id={`force-delete-${workspace.id}`}
                  checked={forceDelete}
                  onCheckedChange={setForceDelete}
                  disabled={busy}
                />
                <Label
                  htmlFor={`force-delete-${workspace.id}`}
                  className="cursor-pointer text-sm font-normal"
                >
                  {t('worktrees.forceDeleteUncommitted')}
                </Label>
              </div>
              {hasDirtyMember && !forceDelete && (
                <p className="text-xs text-[var(--status-warning-text)]">
                  {t('worktrees.forceDeleteRequiredHint')}
                </p>
              )}
            </div>
          )}

          <DialogFooter>
            <Button
              variant="outline"
              type="button"
              disabled={busy}
              onClick={() => setDeleteDialogOpen(false)}
            >
              {t('worktrees.cancelDeleteWorkspace')}
            </Button>
            <Button
              variant="destructive"
              type="button"
              data-dialog-primary="true"
              disabled={
                busy ||
                loadingDeleteStatuses ||
                (hasDirtyMember && !forceDelete)
              }
              onClick={() => void confirmDelete()}
            >
              {t('worktrees.confirmDeleteWorkspace')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </li>
  );
}

export function ProjectRepoCopyFiles({
  projectId,
  hideHeading = false,
}: {
  projectId: string;
  hideHeading?: boolean;
}) {
  const { t } = useTranslation('settings');
  const { data: repos = [], error: reposError } = useQuery<Repo[]>({
    queryKey: ['projectRepos', projectId],
    queryFn: () => projectsApi.getRepositories(projectId),
  });

  return (
    <div className="space-y-3">
      {!hideHeading ? (
        <h4 className="text-sm font-semibold text-foreground">
          {t('worktrees.copyFiles')}
        </h4>
      ) : null}
      <p className="settings-row__description">
        {t('worktrees.copyFilesHint')}
      </p>
      {reposError ? (
        <p role="alert" className="break-all text-sm text-destructive">
          {String(reposError)}
        </p>
      ) : null}
      {repos.map((repo) => (
        <RepositoryCopyFiles key={repo.id} repo={repo} />
      ))}
    </div>
  );
}

export function ProjectWorktreeList({
  projectId,
  hideHeading = false,
  onWorkspacesChanged,
}: {
  projectId: string;
  hideHeading?: boolean;
  onWorkspacesChanged?: () => void;
}) {
  const { t } = useTranslation('settings');
  const queryClient = useQueryClient();

  const { data: allWorkspaces = [], error: workspacesError } = useQuery<
    Workspace[]
  >({
    queryKey: ['projectWorkspaces', projectId],
    queryFn: () => attemptsApi.getProjectWorkspaces(projectId),
  });

  useEffect(() => {
    const listen = configuredBackendTransport.listen?.bind(
      configuredBackendTransport
    );
    if (!listen) return;
    let active = true;
    let unlisten: (() => void) | null = null;

    const register = async () => {
      try {
        const stop = await listen<WorkspaceReposChanged>(
          WORKSPACE_REPOS_CHANGED_EVENT,
          (payload) => {
            if (!active) return;
            if (payload?.workspace_id) {
              void queryClient.invalidateQueries({
                queryKey: ['workspaceRepoStatuses', payload.workspace_id],
              });
            } else {
              void queryClient.invalidateQueries({
                queryKey: ['workspaceRepoStatuses'],
              });
            }
            if (!payload?.project_id || payload.project_id === projectId) {
              void queryClient.invalidateQueries({
                queryKey: ['projectWorkspaces', projectId],
              });
              onWorkspacesChanged?.();
            }
          }
        );
        if (!active) {
          stop();
          return;
        }
        unlisten = stop;
      } catch {
        // Ignore transport subscription errors in non-live environments.
      }
    };

    void register();
    return () => {
      active = false;
      unlisten?.();
    };
  }, [onWorkspacesChanged, projectId, queryClient]);

  const workspaces = allWorkspaces.filter(
    (workspace) => workspace.use_worktree
  );
  const error = workspacesError ? String(workspacesError) : '';

  const refreshAll = () => {
    void Promise.all([
      queryClient.invalidateQueries({ queryKey: ['projectRepos', projectId] }),
      queryClient.invalidateQueries({
        queryKey: ['projectWorkspaces', projectId],
      }),
      queryClient.invalidateQueries({ queryKey: ['workspaceRepoStatuses'] }),
    ]);
    onWorkspacesChanged?.();
  };

  return (
    <div className="space-y-2">
      <div className="flex items-center justify-between gap-2">
        {!hideHeading ? (
          <h4 className="text-sm font-semibold text-foreground">
            {t('worktrees.manage')}
          </h4>
        ) : (
          <span className="text-xs text-muted-foreground">
            {t('worktrees.manage')}
          </span>
        )}
        <Button
          size="sm"
          variant="outline"
          className="raised-control h-8"
          onClick={refreshAll}
        >
          {t('worktrees.refresh')}
        </Button>
      </div>
      {error && (
        <p role="alert" className="break-all text-sm text-destructive">
          {error}
        </p>
      )}
      <ul>
        {workspaces.map((workspace) => (
          <ManagedWorkspace
            key={workspace.id}
            workspace={workspace}
            projectId={projectId}
            onChanged={refreshAll}
          />
        ))}
      </ul>
      {!error && workspaces.length === 0 && (
        <p className="text-sm text-muted-foreground">
          {t('worktrees.noWorkspaces')}
        </p>
      )}
    </div>
  );
}

export function WorktreeProjectDetails({ projectId }: { projectId: string }) {
  return (
    <div className="space-y-5">
      <ProjectRepoCopyFiles projectId={projectId} />
      <ProjectWorktreeList projectId={projectId} />
    </div>
  );
}
