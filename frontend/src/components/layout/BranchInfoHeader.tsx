import { memo, useRef } from 'react';
import { AlertTriangle, ArrowDown, ArrowUp } from 'lucide-react';
import { HostGlass } from '@/components/ui/host-glass';
import { Button } from '@/components/ui/button';
import { useOptionalProject } from '@/contexts/ProjectContext';
import { useOptionalWorktree } from '@/contexts/WorktreeContext';
import { useOptionalKanbanSessionContext } from '@/contexts/KanbanSessionContext';
import { useWorkspaceBranchStatus } from '@/hooks/useWorkspaceBranchStatus';
import { useTaskAttempt } from '@/hooks/useTaskAttempt';
import { useTask } from '@/hooks/useTask';
import type { TaskWithAttemptStatus } from 'shared/types';
import { GitActionsDialog } from '@/components/dialogs/tasks/GitActionsDialog';
import { useMediaQuery } from '@/hooks/useMediaQuery';
import i18n from '@/i18n';

const STATIC_GLASS_POINTER = { x: 0, y: 0 };

export function BranchInfoHeader({
  workspaceId: propWorkspaceId,
}: {
  workspaceId?: string | null;
} = {}) {
  if (propWorkspaceId !== undefined) {
    return <BoundBranchInfoHeader workspaceId={propWorkspaceId} />;
  }
  return <ActiveBranchInfoHeader />;
}

function ActiveBranchInfoHeader() {
  const worktree = useOptionalWorktree();
  const kanbanSession = useOptionalKanbanSessionContext();
  const effectiveWorktreeId =
    worktree?.activeWorktreeId ??
    kanbanSession?.visibleRightSession?.workspaceId ??
    null;
  return <BoundBranchInfoHeader workspaceId={effectiveWorktreeId} />;
}

const BoundBranchInfoHeader = memo(function BoundBranchInfoHeader({
  workspaceId: effectiveWorktreeId,
}: {
  workspaceId: string | null;
}) {
  const glassStageRef = useRef<HTMLDivElement | null>(null);
  const prefersReducedMotion = useMediaQuery(
    '(prefers-reduced-motion: reduce)'
  );
  const projectContext = useOptionalProject();
  const { data: branchStatus } = useWorkspaceBranchStatus(
    effectiveWorktreeId ?? undefined
  );
  const { data: workspace } = useTaskAttempt(effectiveWorktreeId ?? undefined);
  const { data: task } = useTask(workspace?.task_id, {
    enabled: !!workspace?.task_id,
  });

  if (
    !effectiveWorktreeId ||
    !workspace?.use_worktree ||
    (projectContext?.projectId &&
      workspace.project_id &&
      workspace.project_id !== projectContext.projectId)
  ) {
    return null;
  }

  const repo = branchStatus?.[0];

  const gitActionsTask: TaskWithAttemptStatus | undefined = task
    ? {
        ...task,
        has_in_progress_attempt:
          task.status === 'inprogress' || task.status === 'inreview',
        last_attempt_failed: false,
        executor: '',
      }
    : undefined;

  return (
    <div className="branch-info-header-host">
      <div ref={glassStageRef} className="branch-info-glass-stage">
        <HostGlass
          className="branch-info-liquid-glass"
          padding="0"
          cornerRadius={12}
          displacementScale={72}
          blurAmount={0.04}
          saturation={140}
          aberrationIntensity={2}
          elasticity={prefersReducedMotion ? 0 : 0.12}
          mouseContainer={glassStageRef}
          globalMousePos={
            prefersReducedMotion ? STATIC_GLASS_POINTER : undefined
          }
          mouseOffset={prefersReducedMotion ? STATIC_GLASS_POINTER : undefined}
          mode="prominent"
          style={{
            position: 'absolute',
            top: '50%',
            left: '50%',
            width: '100%',
            height: '100%',
          }}
        >
          <div
            className="branch-info-toolbar"
            role="toolbar"
            aria-label={i18n.t('panels:ui.branch.gitWorkspaceControls')}
          >
            <div className="branch-info-summary">
              {(repo?.commits_ahead ?? 0) > 0 && (
                <span className="branch-info-ahead tabular-nums">
                  <ArrowUp className="h-3 w-3" aria-hidden="true" />
                  {repo?.commits_ahead}
                </span>
              )}
              {(repo?.commits_behind ?? 0) > 0 && (
                <span className="branch-info-behind tabular-nums">
                  <ArrowDown className="h-3 w-3" aria-hidden="true" />
                  {repo?.commits_behind}
                </span>
              )}
              {repo?.is_rebase_in_progress && (
                <span className="branch-info-rebase-status">
                  <AlertTriangle className="h-3 w-3" aria-hidden="true" />
                  {i18n.t('panels:ui.branch.rebaseInProgress')}
                </span>
              )}
            </div>
            <div className="branch-info-actions">
              <GitActionsButton
                worktreeId={effectiveWorktreeId}
                task={gitActionsTask}
              />
            </div>
          </div>
        </HostGlass>
      </div>
    </div>
  );
});

function GitActionsButton({
  worktreeId,
  task,
}: {
  worktreeId: string;
  task?: TaskWithAttemptStatus;
}) {
  return (
    <Button
      variant="ghost"
      size="sm"
      className="branch-info-action branch-info-action-primary"
      onClick={() => {
        if (!task) return;
        GitActionsDialog.show({
          attemptId: worktreeId,
          task,
        });
      }}
      disabled={!task}
    >
      {i18n.t('panels:ui.branch.gitActions')}
    </Button>
  );
}
