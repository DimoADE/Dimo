import { useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertCircle,
  CheckCircle2,
  ExternalLink,
  FolderGit2,
  GitPullRequest,
  Loader2,
} from 'lucide-react';
import type { TFunction } from 'i18next';
import { useTranslation } from 'react-i18next';
import type { PrError, WorkspaceRepoMemberStatus } from 'shared/types';
import { attemptsApi } from '@/lib/api';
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
import { Textarea } from '@/components/ui/textarea';

type RepoPrStatus =
  | { state: 'idle' }
  | { state: 'pending' }
  | { state: 'creating' }
  | { state: 'created'; url: string }
  | { state: 'failed'; error: string };

export interface BundleCreatePrDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  workspaceId: string;
  defaultTitle?: string;
  repoStatuses: WorkspaceRepoMemberStatus[];
  onCompleted?: () => void;
}

function formatPrError(
  t: TFunction<['panels', 'common']>,
  error?: PrError,
  fallback?: string
): string {
  if (fallback && fallback.trim()) return fallback.trim();
  if (!error) return t('panels:ui.git.bundle.prErrorFailed');
  switch (error.type) {
    case 'cli_not_installed':
      return t('panels:ui.git.bundle.prErrorCliNotInstalled', {
        provider: error.provider,
      });
    case 'cli_not_logged_in':
      return t('panels:ui.git.bundle.prErrorCliNotLoggedIn', {
        provider: error.provider,
      });
    case 'git_cli_not_installed':
      return t('panels:ui.git.bundle.prErrorGitCliNotInstalled');
    case 'git_cli_not_logged_in':
      return t('panels:ui.git.bundle.prErrorGitCliNotLoggedIn');
    case 'target_branch_not_found':
      return t('panels:ui.git.bundle.prErrorTargetBranchNotFound', {
        branch: error.branch,
      });
    case 'unsupported_provider':
      return t('panels:ui.git.bundle.prErrorUnsupportedProvider');
    default:
      return t('panels:ui.git.bundle.prErrorFailed');
  }
}

export function BundleCreatePrDialog({
  open,
  onOpenChange,
  workspaceId,
  defaultTitle = '',
  repoStatuses,
  onCompleted,
}: BundleCreatePrDialogProps) {
  const { t } = useTranslation(['panels', 'common']);

  const eligibleRepos = useMemo(
    () => repoStatuses.filter((repo) => repo.ahead > 0),
    [repoStatuses]
  );

  const [title, setTitle] = useState(defaultTitle);
  const [body, setBody] = useState('');
  const [draft, setDraft] = useState(false);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  const [statusByRepoId, setStatusByRepoId] = useState<
    Record<string, RepoPrStatus>
  >({});
  const [isSubmitting, setIsSubmitting] = useState(false);

  const mountedRef = useRef(true);
  const submittingRef = useRef(false);
  const wasOpenRef = useRef(false);
  const prevWorkspaceIdRef = useRef<string | null>(null);
  const hasSeededReposRef = useRef(false);
  const activeWorkspaceIdRef = useRef(workspaceId);
  activeWorkspaceIdRef.current = workspaceId;
  const eligibleReposRef = useRef(eligibleRepos);
  eligibleReposRef.current = eligibleRepos;
  const defaultTitleRef = useRef(defaultTitle);
  defaultTitleRef.current = defaultTitle;

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    const justOpened = open && !wasOpenRef.current;
    const workspaceChanged = open && prevWorkspaceIdRef.current !== workspaceId;
    wasOpenRef.current = open;
    if (!open) {
      prevWorkspaceIdRef.current = null;
      hasSeededReposRef.current = false;
      return;
    }
    if (!justOpened && !workspaceChanged) {
      return;
    }
    prevWorkspaceIdRef.current = workspaceId;
    submittingRef.current = false;
    const currentEligible = eligibleReposRef.current;
    hasSeededReposRef.current = currentEligible.length > 0;
    setTitle(defaultTitleRef.current || currentEligible[0]?.branch || '');
    setBody('');
    setDraft(false);
    setSelectedIds(new Set(currentEligible.map((repo) => repo.repo_id)));
    setStatusByRepoId({});
    setIsSubmitting(false);
  }, [open, workspaceId]);

  // If the dialog opened before repo statuses finished loading, seed selection once on arrival.
  useEffect(() => {
    if (!open || hasSeededReposRef.current || eligibleRepos.length === 0) {
      return;
    }
    hasSeededReposRef.current = true;
    setSelectedIds(new Set(eligibleRepos.map((repo) => repo.repo_id)));
    setTitle(
      (prev) => prev || defaultTitleRef.current || eligibleRepos[0]?.branch || ''
    );
  }, [open, eligibleRepos]);

  if (!open) {
    return null;
  }

  const toggleRepo = (repoId: string, checked: boolean) => {
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (checked) {
        next.add(repoId);
      } else {
        next.delete(repoId);
      }
      return next;
    });
  };

  const actionableRepos = eligibleRepos.filter(
    (repo) =>
      selectedIds.has(repo.repo_id) &&
      statusByRepoId[repo.repo_id]?.state !== 'created'
  );
  const allDone =
    eligibleRepos.length > 0 &&
    eligibleRepos.every(
      (repo) => statusByRepoId[repo.repo_id]?.state === 'created'
    );

  const handleCreatePrs = async () => {
    const trimmedTitle = title.trim();
    if (
      !trimmedTitle ||
      actionableRepos.length === 0 ||
      isSubmitting ||
      submittingRef.current
    ) {
      return;
    }

    const targetWorkspaceId = workspaceId;
    const targetRepos = [...actionableRepos];
    const trimmedBody = body.trim() || null;
    const isDraft = draft;

    const isActive = () =>
      mountedRef.current && activeWorkspaceIdRef.current === targetWorkspaceId;

    submittingRef.current = true;
    setIsSubmitting(true);
    setStatusByRepoId((prev) => {
      const next = { ...prev };
      for (const repo of targetRepos) {
        next[repo.repo_id] = { state: 'pending' };
      }
      return next;
    });

    try {
      for (const repo of targetRepos) {
        if (!isActive()) return;

        setStatusByRepoId((prev) => ({
          ...prev,
          [repo.repo_id]: { state: 'creating' },
        }));

        try {
          const result = await attemptsApi.createPR(targetWorkspaceId, {
            repo_id: repo.repo_id,
            title: trimmedTitle,
            body: trimmedBody,
            target_branch: repo.target_branch || null,
            draft: isDraft,
            auto_generate_description: false,
          });

          if (!isActive()) return;

          if (result.success) {
            setStatusByRepoId((prev) => ({
              ...prev,
              [repo.repo_id]: { state: 'created', url: result.data },
            }));
          } else {
            setStatusByRepoId((prev) => ({
              ...prev,
              [repo.repo_id]: {
                state: 'failed',
                error: formatPrError(t, result.error, result.message),
              },
            }));
          }
        } catch (err) {
          if (!isActive()) return;
          const message =
            err instanceof Error
              ? err.message
              : String(err || t('panels:ui.git.bundle.prErrorFailed'));
          setStatusByRepoId((prev) => ({
            ...prev,
            [repo.repo_id]: { state: 'failed', error: message },
          }));
        }
      }

      if (isActive()) {
        onCompleted?.();
      }
    } finally {
      if (activeWorkspaceIdRef.current === targetWorkspaceId) {
        submittingRef.current = false;
      }
      if (isActive()) {
        setIsSubmitting(false);
      }
    }
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(nextOpen) => {
        if (isSubmitting || submittingRef.current) return;
        onOpenChange(nextOpen);
      }}
      className="sm:max-w-[540px]"
    >
      <DialogContent data-testid="bundle-create-pr-dialog">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <GitPullRequest className="h-4 w-4 text-muted-foreground" />
            {t('panels:ui.git.bundle.createPrsTitle')}
          </DialogTitle>
          <DialogDescription>
            {t('panels:ui.git.bundle.createPrsDescription')}
          </DialogDescription>
        </DialogHeader>

        {eligibleRepos.length === 0 ? (
          <div className="rounded-lg border border-border bg-muted/40 px-3 py-4 text-center text-xs text-muted-foreground">
            {t('panels:ui.git.bundle.noReposForPr')}
          </div>
        ) : (
          <div className="space-y-3">
            <div className="space-y-1.5">
              <Label htmlFor="bundle-pr-title" className="text-xs font-medium">
                {t('panels:ui.git.bundle.prTitleLabel')}
              </Label>
              <Input
                id="bundle-pr-title"
                value={title}
                onChange={(event) => setTitle(event.target.value)}
                placeholder={t('panels:ui.git.bundle.prTitlePlaceholder')}
                disabled={isSubmitting}
                className="h-8"
              />
            </div>

            <div className="space-y-1.5">
              <Label htmlFor="bundle-pr-body" className="text-xs font-medium">
                {t('panels:ui.git.bundle.prBodyLabel')}
              </Label>
              <Textarea
                id="bundle-pr-body"
                value={body}
                onChange={(event) => setBody(event.target.value)}
                placeholder={t('panels:ui.git.bundle.prBodyPlaceholder')}
                disabled={isSubmitting}
                rows={3}
                className="min-h-[68px] text-xs"
              />
            </div>

            <label className="flex items-center gap-2 text-xs text-foreground cursor-pointer select-none">
              <Checkbox
                id="bundle-pr-draft"
                checked={draft}
                onCheckedChange={(checked) => setDraft(checked)}
                disabled={isSubmitting}
              />
              <span>{t('panels:ui.git.bundle.draftLabel')}</span>
            </label>

            <div
              data-testid="bundle-pr-repo-list"
              className="max-h-56 overflow-y-auto rounded-lg border border-border p-1.5 space-y-1"
            >
              {eligibleRepos.map((repo) => {
                const isSelected = selectedIds.has(repo.repo_id);
                const status = statusByRepoId[repo.repo_id] ?? {
                  state: 'idle',
                };
                const isCreated = status.state === 'created';

                return (
                  <div
                    key={repo.repo_id}
                    data-testid={`bundle-pr-repo-row-${repo.repo_id}`}
                    className="rounded-md px-2 py-1.5 hover:bg-muted/60 transition-colors"
                  >
                    <div className="flex items-center gap-2 min-w-0">
                      <Checkbox
                        checked={isSelected}
                        onCheckedChange={(checked) =>
                          toggleRepo(repo.repo_id, checked)
                        }
                        disabled={isSubmitting || isCreated}
                        aria-label={repo.display_name}
                        data-testid={`bundle-pr-checkbox-${repo.repo_id}`}
                      />
                      <FolderGit2 className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
                      <span className="text-sm font-medium text-foreground truncate">
                        {repo.display_name}
                      </span>
                      <span className="font-mono text-xs text-muted-foreground truncate">
                        {repo.branch} → {repo.target_branch}
                      </span>
                      <span className="ml-auto shrink-0 rounded-full bg-muted/60 px-1.5 py-0.5 font-mono text-[11px] text-muted-foreground tabular-nums">
                        {t('panels:ui.git.bundle.commitsAhead', {
                          count: repo.ahead,
                        })}
                      </span>
                    </div>

                    {status.state !== 'idle' && (
                      <div className="mt-1 pl-6 flex items-center gap-1.5 text-xs">
                        {status.state === 'pending' && (
                          <span className="text-muted-foreground">
                            {t('panels:ui.git.bundle.statusPending')}
                          </span>
                        )}
                        {status.state === 'creating' && (
                          <span className="inline-flex items-center gap-1 text-muted-foreground">
                            <Loader2 className="h-3 w-3 animate-spin" />
                            {t('panels:ui.git.bundle.statusCreating')}
                          </span>
                        )}
                        {status.state === 'created' && (
                          <span className="inline-flex items-center gap-1.5 text-[hsl(var(--success))]">
                            <CheckCircle2 className="h-3.5 w-3.5 shrink-0" />
                            <span>
                              {t('panels:ui.git.bundle.statusCreated')}
                            </span>
                            {status.url ? (
                              <a
                                href={status.url}
                                target="_blank"
                                rel="noreferrer"
                                className="inline-flex items-center gap-0.5 underline hover:opacity-80"
                              >
                                {t('panels:ui.git.bundle.openPr')}
                                <ExternalLink className="h-3 w-3" />
                              </a>
                            ) : null}
                          </span>
                        )}
                        {status.state === 'failed' && (
                          <span className="inline-flex items-center gap-1 text-destructive min-w-0">
                            <AlertCircle className="h-3.5 w-3.5 shrink-0" />
                            <span className="truncate" title={status.error}>
                              {status.error}
                            </span>
                          </span>
                        )}
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          </div>
        )}

        <DialogFooter>
          <Button
            type="button"
            variant="outline"
            size="sm"
            className="h-8"
            data-testid="bundle-create-pr-dismiss"
            disabled={isSubmitting}
            onClick={() => onOpenChange(false)}
          >
            {allDone || eligibleRepos.length === 0
              ? t('panels:ui.git.bundle.close')
              : t('panels:ui.git.bundle.cancel')}
          </Button>
          {eligibleRepos.length > 0 && (
            <Button
              type="button"
              size="sm"
              className="h-8 gap-1.5"
              data-testid="bundle-create-pr-submit"
              disabled={
                isSubmitting ||
                !title.trim() ||
                actionableRepos.length === 0
              }
              onClick={() => {
                void handleCreatePrs();
              }}
            >
              {isSubmitting ? (
                <>
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                  {t('panels:ui.git.bundle.creatingPrs')}
                </>
              ) : (
                t('panels:ui.git.bundle.createPrsAction', {
                  count: actionableRepos.length,
                })
              )}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
