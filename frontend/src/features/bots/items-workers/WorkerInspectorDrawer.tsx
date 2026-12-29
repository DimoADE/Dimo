import {
  useEffect,
  useRef,
  useState,
  type FormEvent,
  type ReactNode,
} from 'react';
import { useTranslation } from 'react-i18next';
import {
  ArrowRightLeft,
  ExternalLink,
  GitBranch,
  Send,
  Server,
  Square,
  X,
} from 'lucide-react';
import type { BotWorkerRunRecord } from 'shared/types';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { cn } from '@/lib/utils';
import {
  useCancelWorkerMutation,
  useSteerWorkerMutation,
  useWorkerInspectQuery,
  type WorkerTransferResult,
} from '../api';
import { BotHandoffDialog } from './BotHandoffDialog';
import { WORKER_STATUS_META, isTerminalWorkerStatus } from './statusMeta';

export interface WorkerInspectorDrawerProps {
  worker: BotWorkerRunRecord;
  focusSteer?: boolean;
  onClose: () => void;
  /** Opens Dimo's unified ConversationTimeline in workspace or dedicated tab. */
  onOpenConversation?: (
    conversationId: string,
    targetEnvironmentId: string | null
  ) => void;
  /** Optional inline ConversationTimeline renderer slot for embedded split-pane view. */
  renderConversationTimeline?: (
    conversationId: string,
    targetEnvironmentId: string | null
  ) => ReactNode;
  onTransferred?: (result: WorkerTransferResult) => void;
}

export function WorkerInspectorDrawer({
  worker,
  focusSteer = false,
  onClose,
  onOpenConversation,
  renderConversationTimeline,
  onTransferred,
}: WorkerInspectorDrawerProps) {
  const { t } = useTranslation('bots');
  const [instruction, setInstruction] = useState('');
  const [feedbackMessage, setFeedbackMessage] = useState<string | null>(null);
  const [errorText, setErrorText] = useState<string | null>(null);
  const [transferDialogOpen, setTransferDialogOpen] = useState(false);
  const steerInputRef = useRef<HTMLInputElement | null>(null);

  const inspectQuery = useWorkerInspectQuery(worker.id);
  const steerMutation = useSteerWorkerMutation();
  const cancelMutation = useCancelWorkerMutation();

  const liveWorker = inspectQuery.data?.worker ?? worker;
  const statusMeta = WORKER_STATUS_META[liveWorker.status];
  const terminal = isTerminalWorkerStatus(liveWorker.status);
  const remoteEnvId = liveWorker.targetEnvironmentId?.trim() || null;
  const isRemoteHost = Boolean(
    remoteEnvId && remoteEnvId.toLowerCase() !== 'local'
  );
  const canTransfer = liveWorker.status !== 'cancelled';

  useEffect(() => {
    if (focusSteer) {
      steerInputRef.current?.focus();
    }
  }, [focusSteer, worker.id]);

  const runAction = async (
    action: () => Promise<string>,
    fallbackError: string
  ) => {
    setErrorText(null);
    setFeedbackMessage(null);
    try {
      setFeedbackMessage(await action());
    } catch (error) {
      setErrorText(error instanceof Error ? error.message : fallbackError);
    }
  };

  const handleSteerSubmit = (event: FormEvent) => {
    event.preventDefault();
    const trimmed = instruction.trim();
    if (!trimmed) return;
    void runAction(async () => {
      await steerMutation.mutateAsync({
        workerRunId: liveWorker.id,
        instruction: trimmed,
      });
      setInstruction('');
      return t('workers.inspector.steerSent');
    }, t('workers.inspector.steerError'));
  };

  const handleCancel = () =>
    void runAction(async () => {
      await cancelMutation.mutateAsync({ workerRunId: liveWorker.id });
      return t('workers.inspector.cancelled');
    }, t('workers.inspector.cancelError'));

  const workerName =
    liveWorker.roleLabel ??
    t('workers.defaultName', { id: liveWorker.id.slice(0, 8) });

  return (
    <aside
      data-testid="worker-inspector-drawer"
      aria-label={t('workers.inspector.ariaLabel', { name: workerName })}
      className="flex h-full w-full flex-col border-l border-[var(--border-subtle)] bg-[var(--surface-content)]"
    >
      <header className="flex items-start justify-between gap-2 border-b border-[var(--border-subtle)] bg-[var(--surface-panel-subtle)] px-3.5 py-2.5">
        <div className="min-w-0 space-y-1">
          <div className="flex items-center gap-2">
            <h3 className="truncate text-sm font-semibold text-foreground">
              {workerName}
            </h3>
            <span
              className={cn(
                'inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-xs font-medium',
                statusMeta.badgeClass
              )}
            >
              <span
                className={cn('h-1.5 w-1.5 rounded-full', statusMeta.dotClass)}
                aria-hidden="true"
              />
              {t(statusMeta.labelKey as never)}
            </span>
          </div>

          <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
            <span>{liveWorker.agentId}</span>
            {liveWorker.modelId && (
              <span className="font-mono text-foreground">
                {liveWorker.modelId}
              </span>
            )}
            {isRemoteHost && remoteEnvId && (
              <span
                data-testid="worker-inspector-remote-host"
                className="inline-flex items-center gap-1 rounded-full bg-[var(--surface-control)] px-1.5 py-0.5 font-mono text-[11px] text-foreground"
              >
                <Server className="h-3 w-3" aria-hidden="true" />
                {remoteEnvId}
              </span>
            )}
            {liveWorker.gitBranch && (
              <span className="inline-flex items-center gap-1 font-mono">
                <GitBranch className="h-3 w-3" aria-hidden="true" />
                {liveWorker.gitBranch}
              </span>
            )}
          </div>
        </div>

        <Button
          type="button"
          variant="ghost"
          size="icon"
          isIconOnly
          label={t('workers.inspector.closeAria')}
          onClick={onClose}
        >
          <X className="h-4 w-4" aria-hidden="true" />
        </Button>
      </header>

      <div className="flex flex-wrap items-center gap-2 border-b border-[var(--border-subtle)] px-3.5 py-2">
        {liveWorker.conversationId && onOpenConversation && (
          <Button
            type="button"
            variant="secondary"
            size="sm"
            onClick={() =>
              onOpenConversation(
                liveWorker.conversationId!,
                liveWorker.targetEnvironmentId
              )
            }
          >
            <ExternalLink className="h-3.5 w-3.5" aria-hidden="true" />
            {t('workers.inspector.openFullTimeline')}
          </Button>
        )}
        <Button
          type="button"
          variant="secondary"
          size="sm"
          disabled={!canTransfer}
          onClick={() => setTransferDialogOpen(true)}
        >
          <ArrowRightLeft className="h-3.5 w-3.5" aria-hidden="true" />
          {t('workers.transferToBot')}
        </Button>
        {!terminal && (
          <Button
            type="button"
            variant="destructive"
            size="sm"
            disabled={cancelMutation.isPending}
            onClick={handleCancel}
          >
            <Square className="h-3.5 w-3.5" aria-hidden="true" />
            {t('workers.cancel')}
          </Button>
        )}
      </div>

      <div className="flex-1 overflow-y-auto px-3.5 py-3 space-y-3">
        {liveWorker.conversationId && renderConversationTimeline ? (
          <div className="min-h-[240px] rounded-lg border border-[var(--border-subtle)] overflow-hidden">
            {renderConversationTimeline(
              liveWorker.conversationId,
              liveWorker.targetEnvironmentId
            )}
          </div>
        ) : (
          <div className="settings-surface rounded-lg border border-[var(--border-subtle)] p-3 space-y-2">
            <div className="text-xs font-medium text-muted-foreground">
              {t('workers.inspector.recentTurns')}
            </div>
            {inspectQuery.isLoading ? (
              <p className="text-xs text-muted-foreground">
                {t('workers.inspector.loadingTurns')}
              </p>
            ) : inspectQuery.data?.recentTurnSummaries?.length ? (
              <ul className="space-y-1.5 text-xs text-foreground">
                {inspectQuery.data.recentTurnSummaries.map((summary, idx) => (
                  <li
                    key={`${idx}-${summary.slice(0, 16)}`}
                    className="rounded-sm bg-[var(--surface-control)] px-2.5 py-1.5"
                  >
                    {summary}
                  </li>
                ))}
              </ul>
            ) : (
              <p className="text-xs text-muted-foreground">
                {liveWorker.progressPhase ??
                  liveWorker.resultSummary ??
                  t('workers.inspector.waitingActivity')}
              </p>
            )}
          </div>
        )}

        {liveWorker.worktreePath && (
          <div className="text-xs text-muted-foreground">
            <span className="font-medium text-foreground">
              {t('workers.inspector.worktreeLabel')}{' '}
            </span>
            <span className="font-mono break-all">
              {liveWorker.worktreePath}
            </span>
          </div>
        )}

        {feedbackMessage && (
          <p
            className="text-xs text-[var(--status-success-text)]"
            role="status"
          >
            {feedbackMessage}
          </p>
        )}
        {errorText && (
          <p className="text-xs text-[var(--status-danger-text)]" role="alert">
            {errorText}
          </p>
        )}
      </div>

      <form
        onSubmit={handleSteerSubmit}
        className="border-t border-[var(--border-subtle)] bg-[var(--surface-panel-subtle)] p-3"
      >
        <div className="flex items-center gap-2">
          <Input
            ref={steerInputRef}
            value={instruction}
            onChange={(event) => setInstruction(event.target.value)}
            placeholder={
              terminal
                ? t('workers.inspector.steerFinished')
                : t('workers.inspector.steerPlaceholder')
            }
            disabled={terminal || steerMutation.isPending}
            aria-label={t('workers.inspector.steerAria')}
          />
          <Button
            type="submit"
            variant="primary"
            size="sm"
            disabled={
              terminal || steerMutation.isPending || !instruction.trim()
            }
          >
            <Send className="h-3.5 w-3.5" aria-hidden="true" />
            {t('workers.steer')}
          </Button>
        </div>
      </form>

      {transferDialogOpen ? (
        <BotHandoffDialog
          open={transferDialogOpen}
          onOpenChange={setTransferDialogOpen}
          mode="bot-to-bot"
          title={workerName}
          subtitle={liveWorker.gitBranch ?? liveWorker.worktreePath}
          workerRunId={liveWorker.id}
          excludeBotId={liveWorker.botId}
          onSuccess={(result, targetBot) => {
            setFeedbackMessage(
              t('workers.inspector.transferSuccess', { name: targetBot.name })
            );
            onTransferred?.(result as WorkerTransferResult);
          }}
        />
      ) : null}
    </aside>
  );
}
