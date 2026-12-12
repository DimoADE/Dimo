import { useCallback, useEffect, useRef, useState } from 'react';
import { FolderGit2, ShieldCheck, Sparkles } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import type { MultiRepoWorktreeSettings } from 'shared/types';
import { TextInput } from '@astryxdesign/core/TextInput';

import { useOptionalUserSystem } from '@/components/ConfigProvider';
import { FolderPickerDialog } from '@/components/dialogs/shared/FolderPickerDialog';
import { Button } from '@/components/ui/button';
import { Label } from '@/components/ui/label';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';
import { Switch } from '@/components/ui/switch';
import { toast } from '@/components/ui/toast';
import { worktreeSettingsApi } from '@/lib/api';
import { cn } from '@/lib/utils';
import { SettingsSection } from './SettingsUi';
import { useLiveSettingsCommit } from './useLiveSettingsCommit';

const DEFAULT_WORKTREE_SETTINGS: Required<MultiRepoWorktreeSettings> = {
  auto_select_linked_repo_limit: 16,
  allow_primary_checkout_access: true,
  keep_unmerged_branches_on_cleanup: true,
  auto_cleanup_completed_enabled: true,
  auto_cleanup_inactive_enabled: true,
  auto_cleanup_inactive_days: 3,
  protect_uncommitted_changes: true,
};

const INACTIVE_DAY_OPTIONS = [3, 7, 14, 30] as const;

function resolveWorktreeSettings(
  settings?: MultiRepoWorktreeSettings | null
): Required<MultiRepoWorktreeSettings> {
  if (!settings) {
    return { ...DEFAULT_WORKTREE_SETTINGS };
  }
  return {
    auto_select_linked_repo_limit:
      settings.auto_select_linked_repo_limit === undefined
        ? DEFAULT_WORKTREE_SETTINGS.auto_select_linked_repo_limit
        : settings.auto_select_linked_repo_limit,
    allow_primary_checkout_access:
      settings.allow_primary_checkout_access ??
      DEFAULT_WORKTREE_SETTINGS.allow_primary_checkout_access,
    keep_unmerged_branches_on_cleanup:
      settings.keep_unmerged_branches_on_cleanup ??
      DEFAULT_WORKTREE_SETTINGS.keep_unmerged_branches_on_cleanup,
    auto_cleanup_completed_enabled:
      settings.auto_cleanup_completed_enabled ??
      DEFAULT_WORKTREE_SETTINGS.auto_cleanup_completed_enabled,
    auto_cleanup_inactive_enabled:
      settings.auto_cleanup_inactive_enabled ??
      DEFAULT_WORKTREE_SETTINGS.auto_cleanup_inactive_enabled,
    auto_cleanup_inactive_days:
      settings.auto_cleanup_inactive_days ??
      DEFAULT_WORKTREE_SETTINGS.auto_cleanup_inactive_days,
    protect_uncommitted_changes:
      settings.protect_uncommitted_changes ??
      DEFAULT_WORKTREE_SETTINGS.protect_uncommitted_changes,
  };
}

export function GlobalWorktreeSettingsSection() {
  const { t } = useTranslation(['settings', 'common']);
  const userSystem = useOptionalUserSystem();
  const config = userSystem?.config ?? null;
  const updateAndSaveConfig = userSystem?.updateAndSaveConfig;

  const [dirSave, setDirSave] = useState<'idle' | 'saving' | 'saved' | 'error'>(
    'idle'
  );
  const [workspaceDir, setWorkspaceDir] = useState<string | null>(null);
  const workspaceDirRef = useRef<string | null>(workspaceDir);
  workspaceDirRef.current = workspaceDir;
  const workspaceDirEditedRef = useRef(false);

  const [runningCleanup, setRunningCleanup] = useState(false);
  const [lastCleanupSummary, setLastCleanupSummary] = useState<string | null>(
    null
  );

  const {
    writeNow: writeDirNow,
    writeSettled: writeDirSettled,
    flush: flushDir,
    holdingRef: dirHoldingRef,
  } = useLiveSettingsCommit(async (nextDir: string | null) => {
    if (!updateAndSaveConfig) return;
    setDirSave('saving');
    try {
      const savedConfig = await updateAndSaveConfig({
        workspace_dir: nextDir,
      });
      if (!savedConfig) {
        setDirSave('error');
        toast.error(t('versionControl.saveFailed'), {
          description: t('versionControl.saveFailedDesc'),
        });
        return;
      }
      if (workspaceDirRef.current === nextDir) {
        workspaceDirEditedRef.current = false;
        setDirSave('saved');
      }
    } catch (error) {
      setDirSave('error');
      toast.error(t('versionControl.saveFailed'), {
        description:
          error instanceof Error
            ? error.message
            : t('versionControl.saveFailedDesc'),
      });
    }
  });

  const [policyDraft, setPolicyDraft] = useState<
    Required<MultiRepoWorktreeSettings>
  >(() => resolveWorktreeSettings(config?.worktree_settings));
  const policyDraftRef = useRef(policyDraft);
  policyDraftRef.current = policyDraft;
  const policyLastSavedRef = useRef(policyDraft);

  const { writeNow: writePolicyNow, holdingRef: policyHoldingRef } =
    useLiveSettingsCommit(async (next: Required<MultiRepoWorktreeSettings>) => {
      if (!updateAndSaveConfig) return;
      try {
        const savedConfig = await updateAndSaveConfig({
          worktree_settings: next,
        });
        if (!savedConfig) {
          if (JSON.stringify(policyDraftRef.current) === JSON.stringify(next)) {
            const fallback = policyLastSavedRef.current;
            policyDraftRef.current = fallback;
            setPolicyDraft(fallback);
          }
          toast.error(t('worktrees.saveFailed'), {
            description: t('versionControl.saveFailedDesc'),
          });
          return;
        }
        policyLastSavedRef.current = next;
      } catch (error) {
        if (JSON.stringify(policyDraftRef.current) === JSON.stringify(next)) {
          const fallback = policyLastSavedRef.current;
          policyDraftRef.current = fallback;
          setPolicyDraft(fallback);
        }
        toast.error(t('worktrees.saveFailed'), {
          description:
            error instanceof Error
              ? error.message
              : t('versionControl.saveFailedDesc'),
        });
      }
    });

  useEffect(() => {
    if (
      config === null ||
      workspaceDirEditedRef.current ||
      dirHoldingRef.current
    ) {
      return;
    }
    const nextDir = config.workspace_dir ?? null;
    workspaceDirRef.current = nextDir;
    setWorkspaceDir(nextDir);
  }, [config, dirHoldingRef]);

  useEffect(() => {
    if (config === null || policyHoldingRef.current) {
      return;
    }
    const next = resolveWorktreeSettings(config.worktree_settings);
    policyLastSavedRef.current = next;
    policyDraftRef.current = next;
    setPolicyDraft(next);
  }, [config, policyHoldingRef]);

  const updateWorkspaceDir = useCallback(
    (nextDir: string | null) => {
      workspaceDirEditedRef.current = true;
      setDirSave('idle');
      workspaceDirRef.current = nextDir;
      setWorkspaceDir(nextDir);
      writeDirSettled(nextDir);
    },
    [writeDirSettled]
  );

  const updatePolicyDraft = useCallback(
    (patch: Partial<MultiRepoWorktreeSettings>) => {
      const next: Required<MultiRepoWorktreeSettings> = {
        ...policyDraftRef.current,
        ...patch,
      };
      policyDraftRef.current = next;
      setPolicyDraft(next);
      writePolicyNow(next);
    },
    [writePolicyNow]
  );

  const handleBrowseWorkspaceDir = async () => {
    const result = await FolderPickerDialog.show({
      value: workspaceDir ?? '',
      title: t('versionControl.pickWorkspaceTitle'),
      description: t('versionControl.pickWorkspaceDescription'),
    });
    if (result) {
      updateWorkspaceDir(result);
    }
  };

  const handleRunCleanupNow = async () => {
    if (
      runningCleanup ||
      typeof worktreeSettingsApi.runCleanup !== 'function'
    ) {
      return;
    }
    setRunningCleanup(true);
    try {
      const report = await worktreeSettingsApi.runCleanup();
      if (report.cleaned_count === 0) {
        setLastCleanupSummary(t('projects.autoCleanupResultEmpty'));
      } else if (report.skipped_protected_count > 0) {
        setLastCleanupSummary(
          t('projects.autoCleanupResultCleanedWithProtected', {
            cleaned: report.cleaned_count,
            protected: report.skipped_protected_count,
          })
        );
      } else {
        setLastCleanupSummary(
          t('projects.autoCleanupResultCleaned', {
            count: report.cleaned_count,
          })
        );
      }
    } catch (error) {
      toast.error(t('projects.autoCleanupResultFailed'), {
        description: error instanceof Error ? error.message : String(error),
      });
    } finally {
      setRunningCleanup(false);
    }
  };

  const autoCleanupActive =
    policyDraft.auto_cleanup_completed_enabled ||
    policyDraft.auto_cleanup_inactive_enabled;

  const isCustomInactiveDays = !INACTIVE_DAY_OPTIONS.includes(
    policyDraft.auto_cleanup_inactive_days as (typeof INACTIVE_DAY_OPTIONS)[number]
  );

  return (
    <div className="space-y-5" data-testid="global-project-settings">
      {/* 1. Global Project Settings: Worktree directory */}
      <SettingsSection
        icon={FolderGit2}
        title={t('projects.globalProjectTitle')}
        description={t('projects.globalProjectDescription')}
      >
        <div className="space-y-3">
          <div className="settings-row">
            <div className="min-w-0">
              <Label>{t('projects.worktreeDirLabel')}</Label>
              <p className="settings-row__description">
                {t('projects.worktreeDirDescription')}
              </p>
            </div>
            <div className="flex shrink-0 items-center gap-2">
              <TextInput
                label={t('projects.worktreeDirLabel')}
                isLabelHidden
                value={workspaceDir ?? ''}
                onChange={(value) => updateWorkspaceDir(value || null)}
                onBlur={() => void flushDir()}
                placeholder={t('versionControl.workspaceDirPlaceholder')}
                width="220px"
                className="w-[220px] [&_input]:text-sm"
              />
              <Button
                variant="outline"
                type="button"
                className="raised-control h-8"
                onClick={() => void handleBrowseWorkspaceDir()}
              >
                {t('versionControl.browse')}
              </Button>
            </div>
          </div>

          {dirSave !== 'idle' ? (
            <div
              role="status"
              className="flex items-center justify-end gap-2 text-xs text-muted-foreground"
            >
              {dirSave === 'saving'
                ? t('worktrees.saving')
                : dirSave === 'saved'
                  ? t('worktrees.saved')
                  : t('worktrees.saveFailed')}
              {dirSave === 'error' ? (
                <Button
                  variant="outline"
                  size="sm"
                  className="raised-control h-7"
                  onClick={() => writeDirNow(workspaceDirRef.current)}
                >
                  {t('worktrees.retry')}
                </Button>
              ) : null}
            </div>
          ) : null}
        </div>
      </SettingsSection>

      {/* 2. Auto-cleanup (Orca-inspired) */}
      <section className="settings-section min-w-0 space-y-2.5">
        <div className="flex flex-wrap items-end justify-between gap-3">
          <div className="min-w-0">
            <h3 className="flex items-center gap-2 text-sm font-semibold text-foreground">
              <Sparkles
                className="h-4 w-4 text-muted-foreground"
                aria-hidden="true"
              />
              <span>{t('projects.autoCleanupTitle')}</span>
              <span
                className={cn(
                  'inline-flex items-center gap-1.5 rounded-full border border-[var(--border-subtle)] bg-[var(--surface-raised-control)] px-2 py-0.5 text-xs font-medium',
                  autoCleanupActive
                    ? 'text-foreground'
                    : 'text-muted-foreground'
                )}
              >
                <span
                  aria-hidden="true"
                  className={cn(
                    'h-1.5 w-1.5 rounded-full',
                    autoCleanupActive
                      ? 'settings-status-dot-success'
                      : 'bg-muted-foreground/50'
                  )}
                />
                <span>
                  {autoCleanupActive
                    ? t('projects.autoCleanupEnabled')
                    : t('projects.autoCleanupPaused')}
                </span>
              </span>
            </h3>
            <p className="mt-1 text-xs leading-5 text-muted-foreground">
              {lastCleanupSummary ?? t('projects.autoCleanupSchedule')}
            </p>
          </div>
          <Button
            type="button"
            variant="outline"
            size="sm"
            className="raised-control h-8 shrink-0"
            disabled={runningCleanup}
            onClick={() => void handleRunCleanupNow()}
          >
            {runningCleanup
              ? t('projects.autoCleanupRunning')
              : t('projects.autoCleanupRunNow')}
          </Button>
        </div>

        <div className="settings-card overflow-hidden rounded-lg border">
          <div className="settings-row">
            <div className="min-w-0">
              <div className="flex items-center gap-2">
                <Label htmlFor="worktree-auto-cleanup-completed">
                  {t('projects.autoCleanupCompletedTitle')}
                </Label>
                <span className="rounded-full border border-[var(--border-subtle)] bg-[var(--surface-raised-control)] px-2 py-0.5 text-2xs font-medium text-muted-foreground">
                  {t('projects.autoCleanupRecommended')}
                </span>
              </div>
              <p className="settings-row__description">
                {t('projects.autoCleanupCompletedDesc')}
              </p>
            </div>
            <Switch
              id="worktree-auto-cleanup-completed"
              checked={policyDraft.auto_cleanup_completed_enabled}
              onCheckedChange={(checked) =>
                updatePolicyDraft({ auto_cleanup_completed_enabled: checked })
              }
              disabled={config === null}
            />
          </div>

          <div className="settings-row">
            <div className="min-w-0">
              <Label htmlFor="worktree-auto-cleanup-inactive">
                {t('projects.autoCleanupInactiveTitle')}
              </Label>
              <p className="settings-row__description">
                {t('projects.autoCleanupInactiveDesc')}
              </p>
            </div>
            <div className="flex shrink-0 items-center gap-2.5">
              <Select
                value={String(policyDraft.auto_cleanup_inactive_days)}
                onValueChange={(value) => {
                  const days = Number.parseInt(value, 10);
                  if (Number.isInteger(days) && days >= 1) {
                    updatePolicyDraft({ auto_cleanup_inactive_days: days });
                  }
                }}
                disabled={
                  config === null || !policyDraft.auto_cleanup_inactive_enabled
                }
              >
                <SelectTrigger
                  aria-label={t('projects.autoCleanupInactiveTitle')}
                  className="raised-control h-8 !w-24 tabular-nums"
                >
                  <SelectValue />
                </SelectTrigger>
                <SelectContent align="end">
                  {INACTIVE_DAY_OPTIONS.map((days) => (
                    <SelectItem key={days} value={String(days)}>
                      {t('projects.autoCleanupDays', { days })}
                    </SelectItem>
                  ))}
                  {isCustomInactiveDays ? (
                    <SelectItem
                      value={String(policyDraft.auto_cleanup_inactive_days)}
                    >
                      {t('projects.autoCleanupDays', {
                        days: policyDraft.auto_cleanup_inactive_days,
                      })}
                    </SelectItem>
                  ) : null}
                </SelectContent>
              </Select>
              <Switch
                id="worktree-auto-cleanup-inactive"
                checked={policyDraft.auto_cleanup_inactive_enabled}
                onCheckedChange={(checked) =>
                  updatePolicyDraft({
                    auto_cleanup_inactive_enabled: checked,
                  })
                }
                disabled={config === null}
              />
            </div>
          </div>

          <div className="text-xs text-muted-foreground">
            {t('projects.autoCleanupFooterNote')}
          </div>
        </div>
      </section>

      {/* 3. Protection (Orca-inspired) */}
      <section className="settings-section min-w-0 space-y-2.5">
        <h3 className="flex items-center gap-2 text-sm font-semibold text-foreground">
          <ShieldCheck
            className="h-4 w-4 text-muted-foreground"
            aria-hidden="true"
          />
          <span>{t('projects.protectionTitle')}</span>
        </h3>

        <div className="settings-card overflow-hidden rounded-lg border">
          <div className="settings-row">
            <div className="min-w-0">
              <p className="settings-row__label">
                {t('projects.alwaysKeepTitle')}
              </p>
              <p className="settings-row__description">
                {t('projects.alwaysKeepDesc')}
              </p>
            </div>
          </div>

          <div className="settings-row">
            <div className="min-w-0">
              <Label htmlFor="worktree-protect-uncommitted">
                {t('projects.protectUncommittedTitle')}
              </Label>
              <p className="settings-row__description">
                {t('projects.protectUncommittedDesc')}
              </p>
            </div>
            <Switch
              id="worktree-protect-uncommitted"
              checked={policyDraft.protect_uncommitted_changes}
              onCheckedChange={(checked) =>
                updatePolicyDraft({ protect_uncommitted_changes: checked })
              }
              disabled={config === null}
            />
          </div>

          <div className="settings-row">
            <div className="min-w-0">
              <Label htmlFor="worktree-keep-unmerged-branch">
                {t('worktrees.keepUnmergedBranch')}
              </Label>
              <p className="settings-row__description">
                {t('worktrees.keepUnmergedBranchDescription')}
              </p>
            </div>
            <Switch
              id="worktree-keep-unmerged-branch"
              checked={policyDraft.keep_unmerged_branches_on_cleanup}
              onCheckedChange={(checked) =>
                updatePolicyDraft({
                  keep_unmerged_branches_on_cleanup: checked,
                })
              }
              disabled={config === null}
            />
          </div>
        </div>
      </section>
    </div>
  );
}
