import { useEffect, useState, type FormEvent } from 'react';
import { useTranslation } from 'react-i18next';
import type {
  BotItemRecord,
  BotWorkerRunRecord,
  WorkspaceTopologySnapshot,
} from 'shared/types';
import { Button } from '@/components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Textarea } from '@/components/ui/textarea';

import { useDispatchWorkerMutation } from '../api';

export interface DispatchWorkerDialogProps {
  open: boolean;
  item: BotItemRecord | null;
  topology?: WorkspaceTopologySnapshot | null;
  onClose: () => void;
  onDispatched?: (worker: BotWorkerRunRecord) => void;
}

export function DispatchWorkerDialog({
  open,
  item,
  topology,
  onClose,
  onDispatched,
}: DispatchWorkerDialogProps) {
  const { t } = useTranslation('bots');
  const [prompt, setPrompt] = useState('');
  const [agentId, setAgentId] = useState('');
  const [projectId, setProjectId] = useState('');
  const [errorText, setErrorText] = useState<string | null>(null);

  const dispatchMutation = useDispatchWorkerMutation();

  useEffect(() => {
    if (open && item) {
      setPrompt(item.summary || item.title);
      setAgentId('');
      setProjectId('');
      setErrorText(null);
    }
  }, [open, item]);

  if (!item) return null;

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault();
    const trimmedPrompt = prompt.trim();
    if (!trimmedPrompt) {
      setErrorText(t('items.dispatchDialog.errorRequired'));
      return;
    }

    setErrorText(null);
    try {
      const worker = await dispatchMutation.mutateAsync({
        botId: item.botId,
        itemId: item.id,
        prompt: trimmedPrompt,
        roleLabel: null,
        targetEnvironmentId: null,
        targetProjectId: projectId.trim() || null,
        worktreeStrategy: projectId.trim() ? 'new_worktree' : 'scratch',
        worktreePath: null,
        gitBranch: null,
        agentId: agentId.trim() || null,
        modelId: null,
        completionWake: 'settled_only',
        connectorGrants: [],
      });
      onDispatched?.(worker);
      onClose();
    } catch (error) {
      setErrorText(
        error instanceof Error
          ? error.message
          : t('items.dispatchDialog.errorFallback')
      );
    }
  };

  const projects = topology?.projects ?? [];

  return (
    <Dialog open={open} onOpenChange={(next) => !next && onClose()}>
      <DialogContent className="sm:max-w-[460px]">
        <DialogHeader>
          <DialogTitle>{t('items.dispatchDialog.title')}</DialogTitle>
          <DialogDescription>
            {t('items.dispatchDialog.description', { itemTitle: item.title })}
          </DialogDescription>
        </DialogHeader>

        <form onSubmit={(e) => void handleSubmit(e)} className="space-y-3">
          <div className="space-y-1.5">
            <label
              htmlFor="dispatch-worker-prompt"
              className="text-xs font-medium text-foreground"
            >
              {t('items.dispatchDialog.promptLabel')}
            </label>
            <Textarea
              id="dispatch-worker-prompt"
              value={prompt}
              onChange={(event) => setPrompt(event.target.value)}
              placeholder={t('items.dispatchDialog.promptPlaceholder')}
              rows={4}
              autoFocus
            />
          </div>

          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div className="space-y-1.5">
              <label
                htmlFor="dispatch-worker-agent"
                className="text-xs font-medium text-foreground"
              >
                {t('items.dispatchDialog.agentLabel')}
              </label>
              <Input
                id="dispatch-worker-agent"
                value={agentId}
                onChange={(event) => setAgentId(event.target.value)}
                placeholder={t('items.dispatchDialog.agentPlaceholder')}
              />
            </div>

            <div className="space-y-1.5">
              <label
                htmlFor="dispatch-worker-project"
                className="text-xs font-medium text-foreground"
              >
                {t('items.dispatchDialog.projectLabel')}
              </label>
              {projects.length > 0 ? (
                <select
                  id="dispatch-worker-project"
                  value={projectId}
                  onChange={(event) => setProjectId(event.target.value)}
                  className="h-9 w-full rounded-md border border-[var(--border-subtle)] bg-[var(--surface-raised-control)] px-2.5 text-sm text-foreground"
                >
                  <option value="">{t('common.none')}</option>
                  {projects.map((proj) => (
                    <option key={proj.projectId} value={proj.projectId}>
                      {proj.name}
                    </option>
                  ))}
                </select>
              ) : (
                <Input
                  id="dispatch-worker-project"
                  value={projectId}
                  onChange={(event) => setProjectId(event.target.value)}
                  placeholder={t('items.dispatchDialog.projectPlaceholder')}
                />
              )}
            </div>
          </div>

          {errorText && (
            <p className="text-xs text-[var(--status-danger-text)]" role="alert">
              {errorText}
            </p>
          )}

          <DialogFooter>
            <Button type="button" variant="ghost" size="sm" onClick={onClose}>
              {t('common.cancel')}
            </Button>
            <Button
              type="submit"
              variant="primary"
              size="sm"
              disabled={dispatchMutation.isPending}
            >
              {dispatchMutation.isPending
                ? t('items.dispatchDialog.submitting')
                : t('items.dispatchDialog.submit')}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
