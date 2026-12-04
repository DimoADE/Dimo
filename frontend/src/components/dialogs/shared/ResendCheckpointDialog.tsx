import { useEffect, useMemo, useState } from 'react';
import NiceModal, { useModal } from '@ebay/nice-modal-react';
import {
  AlertTriangle,
  ChevronRight,
  FileCode2,
  FolderGit2,
  RotateCcw,
  Send,
  ShieldAlert,
} from 'lucide-react';
import { useTranslation } from 'react-i18next';
import type { ConversationFileChange } from 'shared/types';
import { Button } from '@/components/ui/button';
import { Checkbox } from '@/components/ui/checkbox';
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import type { RollbackSafetyReport } from '@/features/conversation/conversationApi';
import { defineModal } from '@/lib/modals';
import { cn } from '@/lib/utils';

export type { RollbackSafetyReport };

export type ResendCheckpointResult = 'restore' | 'resend' | 'dismissed';

export interface ResendCheckpointDialogProps {
  title: string;
  files: ConversationFileChange[];
  previewUnavailable?: boolean;
  safetyReport?: RollbackSafetyReport;
  mode?: 'resend' | 'undo';
  onRestoreRepoIds?: (repoIds: string[]) => void;
}

interface RepoFileGroup {
  repoId: string;
  repoName: string;
  files: ConversationFileChange[];
}

function groupFilesByRepo(files: ConversationFileChange[]): RepoFileGroup[] {
  const groups = new Map<string, RepoFileGroup>();
  for (const file of files) {
    const repoId = file.repo_id?.trim();
    if (!repoId) continue;
    const existing = groups.get(repoId);
    if (existing) {
      existing.files.push(file);
    } else {
      groups.set(repoId, {
        repoId,
        repoName: file.repo_name?.trim() || repoId,
        files: [file],
      });
    }
  }
  return Array.from(groups.values());
}

export function shouldConfirmResendCheckpoint({
  files,
  previewUnavailable = false,
  safetyReport,
}: {
  files: ConversationFileChange[];
  previewUnavailable?: boolean;
  safetyReport?: RollbackSafetyReport;
}): boolean {
  if (
    safetyReport?.status === 'degraded' ||
    safetyReport?.status === 'unsafe'
  ) {
    return true;
  }
  return previewUnavailable || files.length > 0;
}

const ResendCheckpointDialogImpl =
  NiceModal.create<ResendCheckpointDialogProps>((props) => {
    const modal = useModal();
    const { t } = useTranslation(['panels', 'common', 'conversation']);
    const [filesExpanded, setFilesExpanded] = useState(false);

    const isUndoMode = props.mode === 'undo';
    const repoGroups = useMemo(
      () => groupFilesByRepo(props.files),
      [props.files]
    );
    const unscopedFiles = useMemo(
      () => props.files.filter((file) => !file.repo_id?.trim()),
      [props.files]
    );
    const isMultiRepo = repoGroups.length >= 2;
    const repoGroupsKey = useMemo(
      () => repoGroups.map((group) => group.repoId).join('\0'),
      [repoGroups]
    );

    const [selectedRepoIds, setSelectedRepoIds] = useState<Set<string>>(
      () => new Set(repoGroups.map((group) => group.repoId))
    );
    const [expandedRepoIds, setExpandedRepoIds] = useState<Set<string>>(
      () => new Set()
    );
    const [unscopedExpanded, setUnscopedExpanded] = useState(false);

    useEffect(() => {
      const ids = repoGroupsKey ? repoGroupsKey.split('\0') : [];
      setSelectedRepoIds(new Set(ids));
      setExpandedRepoIds(new Set());
      setUnscopedExpanded(false);
    }, [repoGroupsKey]);

    const safety = props.safetyReport;
    const isUnsafe = safety?.status === 'unsafe';
    const isDegraded =
      safety?.status === 'degraded' ||
      (safety?.status === 'safe' && !safety.engineSupportsRevert);
    const degradedReason =
      safety?.status === 'degraded' ? safety.reason.trim() : '';
    const unsafeReason =
      safety?.status === 'unsafe' ? safety.reason.trim() : '';

    const restoreDescription = isUndoMode
      ? t('timeline.undoSelectedDescription')
      : isDegraded
        ? t('timeline.rollbackDegradedNotice')
        : safety?.status === 'safe' && safety.engineSupportsRevert
          ? t('timeline.restoreAndResendSafeDescription')
          : t('timeline.restoreAndResendDescription');

    const isPartialRepoSelection =
      isMultiRepo && selectedRepoIds.size < repoGroups.length;
    const restoreDisabled =
      isUnsafe || (isMultiRepo && selectedRepoIds.size === 0);

    const restoreActionLabel = isUndoMode
      ? isPartialRepoSelection
        ? t('timeline.undoSelectedRepos', {
            selected: selectedRepoIds.size,
            total: repoGroups.length,
          })
        : t('conversation:turnFileChanges.undoConfirm')
      : isPartialRepoSelection
        ? t('timeline.restoreSelectedRepos', {
            selected: selectedRepoIds.size,
            total: repoGroups.length,
          })
        : t('timeline.restoreAndResend');

    const resolve = (result: ResendCheckpointResult) => {
      modal.resolve(result);
      modal.hide();
    };

    const toggleRepoSelected = (repoId: string, checked: boolean) => {
      setSelectedRepoIds((prev) => {
        const next = new Set(prev);
        if (checked) {
          next.add(repoId);
        } else {
          next.delete(repoId);
        }
        return next;
      });
    };

    const toggleRepoExpanded = (repoId: string) => {
      setExpandedRepoIds((prev) => {
        const next = new Set(prev);
        if (next.has(repoId)) {
          next.delete(repoId);
        } else {
          next.add(repoId);
        }
        return next;
      });
    };

    return (
      <Dialog
        open={modal.visible}
        onOpenChange={(open) => {
          if (!open) resolve('dismissed');
        }}
        className="!max-w-[520px] overflow-x-hidden p-0 sm:!max-w-[520px]"
      >
        <DialogContent className="gap-0">
          <div className="resend-checkpoint-surface">
            <DialogHeader className="pr-8">
              <DialogTitle>{props.title}</DialogTitle>
            </DialogHeader>

            {isUnsafe ? (
              <div
                role="alert"
                data-testid="rollback-safety-unsafe"
                className="mt-3 flex items-start gap-2.5 rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2.5 text-xs text-destructive"
              >
                <ShieldAlert className="mt-0.5 h-4 w-4 shrink-0" />
                <div className="min-w-0 flex-1 space-y-0.5">
                  <div className="font-semibold">
                    {t('timeline.rollbackUnsafeTitle')}
                  </div>
                  {unsafeReason ? (
                    <div className="break-words text-destructive/90">
                      {unsafeReason}
                    </div>
                  ) : null}
                </div>
              </div>
            ) : isDegraded ? (
              <div
                role="status"
                data-testid="rollback-safety-degraded"
                className="mt-3 flex items-start gap-2.5 rounded-lg border border-warning/35 bg-warning/10 px-3 py-2.5 text-xs text-foreground"
              >
                <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0 text-warning" />
                <div className="min-w-0 flex-1 space-y-0.5">
                  <div className="font-medium">
                    {t('timeline.rollbackDegradedNotice')}
                  </div>
                  {degradedReason &&
                  degradedReason !== t('timeline.rollbackDegradedNotice') ? (
                    <div className="break-words text-muted-foreground">
                      {degradedReason}
                    </div>
                  ) : null}
                </div>
              </div>
            ) : null}

            <div className="mt-4 space-y-2">
              <div
                className={cn(
                  'resend-checkpoint-option',
                  restoreDisabled && 'opacity-65'
                )}
              >
                <div className="min-w-0 flex-1">
                  <div className="text-sm font-semibold text-foreground">
                    {isUndoMode
                      ? t('conversation:turnFileChanges.undoConfirm')
                      : t('timeline.restoreAndResend')}
                  </div>
                  <div className="text-xs text-muted-foreground">
                    {restoreDescription}
                  </div>
                </div>
                <Button
                  type="button"
                  size="sm"
                  className="shrink-0 gap-1.5"
                  disabled={restoreDisabled}
                  data-testid="resend-checkpoint-restore-btn"
                  onClick={() => {
                    if (restoreDisabled) return;
                    if (isMultiRepo) {
                      props.onRestoreRepoIds?.(Array.from(selectedRepoIds));
                    }
                    resolve('restore');
                  }}
                >
                  <RotateCcw className="h-3.5 w-3.5" />
                  {restoreActionLabel}
                </Button>
              </div>

              {!isUndoMode && (
                <div className="resend-checkpoint-option">
                  <div className="min-w-0 flex-1">
                    <div className="text-sm font-semibold text-foreground">
                      {t('timeline.resendOnly')}
                    </div>
                    <div className="text-xs text-muted-foreground">
                      {t('timeline.resendOnlyDescription')}
                    </div>
                  </div>
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    className="shrink-0 gap-1.5"
                    data-testid="resend-checkpoint-resend-only-btn"
                    onClick={() => resolve('resend')}
                  >
                    <Send className="h-3.5 w-3.5" />
                    {t('timeline.resendOnly')}
                  </Button>
                </div>
              )}
            </div>

            {isMultiRepo ? (
              <div
                data-testid="resend-checkpoint-repo-list"
                className="mt-3 overflow-hidden rounded-lg border border-border bg-background/55"
              >
                <div className="flex items-center justify-between px-3 py-2 text-xs font-medium text-foreground border-b border-border/60">
                  <span>{t('timeline.selectReposToRollback')}</span>
                  <span className="text-muted-foreground tabular-nums">
                    {selectedRepoIds.size} / {repoGroups.length}
                  </span>
                </div>
                <div className="max-h-56 overflow-y-auto p-1.5 space-y-1">
                  {repoGroups.map((group) => {
                    const isChecked = selectedRepoIds.has(group.repoId);
                    const isExpanded = expandedRepoIds.has(group.repoId);
                    return (
                      <div
                        key={group.repoId}
                        data-testid={`checkpoint-repo-group-${group.repoId}`}
                        className="rounded-md"
                      >
                        <div className="flex items-center gap-2 rounded-md px-2 py-1.5 hover:bg-muted/60 transition-colors">
                          <Checkbox
                            checked={isChecked}
                            onCheckedChange={(checked) =>
                              toggleRepoSelected(group.repoId, checked)
                            }
                            aria-label={group.repoName}
                            data-testid={`checkpoint-repo-checkbox-${group.repoId}`}
                          />
                          <button
                            type="button"
                            className="flex min-w-0 flex-1 items-center gap-1.5 text-left text-xs font-medium text-foreground"
                            aria-expanded={isExpanded}
                            onClick={() => toggleRepoExpanded(group.repoId)}
                          >
                            <ChevronRight
                              className={cn(
                                'h-3.5 w-3.5 shrink-0 text-muted-foreground transition-transform duration-150',
                                isExpanded && 'rotate-90'
                              )}
                            />
                            <FolderGit2 className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
                            <span className="min-w-0 flex-1 truncate">
                              {group.repoName}
                            </span>
                            <span className="shrink-0 rounded-full bg-muted/60 px-1.5 py-0.5 text-[11px] text-muted-foreground tabular-nums">
                              {t('timeline.repoFilesCount', {
                                count: group.files.length,
                              })}
                            </span>
                          </button>
                        </div>
                        {isExpanded ? (
                          <div className="pl-7 pr-2 pb-1.5 space-y-0.5">
                            {group.files.map((file) => (
                              <div
                                key={`${group.repoId}:${file.change_kind}:${file.path}`}
                                className="flex items-center gap-2 rounded-md px-2 py-1 font-mono text-[11px] text-foreground"
                              >
                                <span className="min-w-0 flex-1 truncate">
                                  {file.old_path
                                    ? `${file.old_path} → ${file.path}`
                                    : file.path}
                                </span>
                                {file.additions != null ? (
                                  <span className="text-[hsl(var(--success))] tabular-nums">
                                    +{Number(file.additions)}
                                  </span>
                                ) : null}
                                {file.deletions != null ? (
                                  <span className="text-destructive tabular-nums">
                                    -{Number(file.deletions)}
                                  </span>
                                ) : null}
                              </div>
                            ))}
                          </div>
                        ) : null}
                      </div>
                    );
                  })}
                  {unscopedFiles.length > 0 ? (
                    <div
                      data-testid="checkpoint-unscoped-files-group"
                      className="rounded-md"
                    >
                      <div className="flex items-center gap-2 rounded-md px-2 py-1.5 hover:bg-muted/60 transition-colors">
                        <button
                          type="button"
                          className="flex min-w-0 flex-1 items-center gap-1.5 text-left text-xs font-medium text-foreground"
                          aria-expanded={unscopedExpanded}
                          onClick={() =>
                            setUnscopedExpanded((expanded) => !expanded)
                          }
                        >
                          <ChevronRight
                            className={cn(
                              'h-3.5 w-3.5 shrink-0 text-muted-foreground transition-transform duration-150',
                              unscopedExpanded && 'rotate-90'
                            )}
                          />
                          <FileCode2 className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
                          <span className="min-w-0 flex-1 truncate">
                            {t('timeline.otherFiles', {
                              defaultValue: 'Other files',
                            })}
                          </span>
                          <span className="shrink-0 rounded-full bg-muted/60 px-1.5 py-0.5 text-[11px] text-muted-foreground tabular-nums">
                            {t('timeline.repoFilesCount', {
                              count: unscopedFiles.length,
                            })}
                          </span>
                        </button>
                      </div>
                      {unscopedExpanded ? (
                        <div className="pl-7 pr-2 pb-1.5 space-y-0.5">
                          {unscopedFiles.map((file) => (
                            <div
                              key={`unscoped:${file.change_kind}:${file.path}`}
                              className="flex items-center gap-2 rounded-md px-2 py-1 font-mono text-[11px] text-foreground"
                            >
                              <span className="min-w-0 flex-1 truncate">
                                {file.old_path
                                  ? `${file.old_path} → ${file.path}`
                                  : file.path}
                              </span>
                              {file.additions != null ? (
                                <span className="text-[hsl(var(--success))] tabular-nums">
                                  +{Number(file.additions)}
                                </span>
                              ) : null}
                              {file.deletions != null ? (
                                <span className="text-destructive tabular-nums">
                                  -{Number(file.deletions)}
                                </span>
                              ) : null}
                            </div>
                          ))}
                        </div>
                      ) : null}
                    </div>
                  ) : null}
                </div>
              </div>
            ) : (
              <div className="mt-3 overflow-hidden rounded-lg bg-background/55">
                <button
                  type="button"
                  className="flex w-full items-center gap-2 px-3 py-2 text-left text-xs font-medium text-foreground transition-colors hover:bg-muted/50"
                  onClick={() => setFilesExpanded((expanded) => !expanded)}
                  aria-expanded={filesExpanded}
                >
                  <ChevronRight
                    className={cn(
                      'h-3.5 w-3.5 text-muted-foreground transition-transform duration-150',
                      filesExpanded && 'rotate-90'
                    )}
                  />
                  <FileCode2 className="h-3.5 w-3.5 text-muted-foreground" />
                  <span>
                    {props.previewUnavailable
                      ? t('timeline.rollbackFilesUnavailable')
                      : t('timeline.rollbackFiles', {
                          count: props.files.length,
                        })}
                  </span>
                </button>
                {filesExpanded ? (
                  <div className="max-h-52 overflow-y-auto px-2 pb-2">
                    {props.files.length > 0 ? (
                      props.files.map((file) => (
                        <div
                          key={`${file.change_kind}:${file.path}`}
                          className="flex items-center gap-2 rounded-md px-2 py-1.5 font-mono text-[11px] text-foreground"
                        >
                          <span className="min-w-0 flex-1 truncate">
                            {file.old_path
                              ? `${file.old_path} → ${file.path}`
                              : file.path}
                          </span>
                          {file.additions != null ? (
                            <span className="text-[hsl(var(--success))]">
                              +{Number(file.additions)}
                            </span>
                          ) : null}
                          {file.deletions != null ? (
                            <span className="text-destructive">
                              -{Number(file.deletions)}
                            </span>
                          ) : null}
                        </div>
                      ))
                    ) : (
                      <div className="px-2 py-2 text-xs text-muted-foreground">
                        {t('timeline.noRollbackFiles')}
                      </div>
                    )}
                  </div>
                ) : null}
              </div>
            )}
          </div>
        </DialogContent>
      </Dialog>
    );
  });

export const ResendCheckpointDialog = defineModal<
  ResendCheckpointDialogProps,
  ResendCheckpointResult
>(ResendCheckpointDialogImpl);
