import { useEffect, useState, type FormEvent } from 'react';
import { useTranslation } from 'react-i18next';
import type { BotRecord } from 'shared/types';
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
import {
  useBotTopologyQuery,
  useDeleteBotMutation,
  useUpdateBotMutation,
} from '../api';

export interface EditBotDialogProps {
  bot: BotRecord;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onUpdated?: (bot: BotRecord) => void;
}

export function EditBotDialog({
  bot,
  open,
  onOpenChange,
  onUpdated,
}: EditBotDialogProps) {
  const { t } = useTranslation('bots');
  const [name, setName] = useState(bot.name);
  const [defaultAgentId, setDefaultAgentId] = useState(bot.defaultAgentId ?? '');
  const [defaultModel, setDefaultModel] = useState(bot.defaultModel ?? '');
  const [errorText, setErrorText] = useState<string | null>(null);

  const topologyQuery = useBotTopologyQuery(open);
  const updateMutation = useUpdateBotMutation();
  const availableAgents = topologyQuery.data?.agents ?? [];

  useEffect(() => {
    if (open) {
      setName(bot.name);
      setDefaultAgentId(bot.defaultAgentId ?? '');
      setDefaultModel(bot.defaultModel ?? '');
      setErrorText(null);
    }
  }, [bot.defaultAgentId, bot.defaultModel, bot.name, open]);

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault();
    const trimmedName = name.trim();
    if (!trimmedName) {
      setErrorText(t('editDialog.errorRequired'));
      return;
    }

    setErrorText(null);
    try {
      const updated = await updateMutation.mutateAsync({
        botId: bot.id,
        request: {
          name: trimmedName,
          defaultAgentId: defaultAgentId.trim() || null,
          defaultModel: defaultModel.trim() || null,
          status: null,
        },
      });
      onUpdated?.(updated);
      onOpenChange(false);
    } catch (error) {
      setErrorText(
        error instanceof Error ? error.message : t('editDialog.errorFallback')
      );
    }
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-w-[460px]">
        <DialogHeader>
          <DialogTitle>{t('editDialog.title')}</DialogTitle>
          <DialogDescription>{t('editDialog.description')}</DialogDescription>
        </DialogHeader>

        <form onSubmit={(e) => void handleSubmit(e)} className="space-y-3.5">
          <div className="space-y-1.5">
            <Label
              htmlFor="bot-edit-name"
              className="block text-xs font-medium"
            >
              {t('editDialog.nameLabel')}
            </Label>
            <Input
              id="bot-edit-name"
              value={name}
              onChange={(event) => setName(event.target.value)}
              placeholder={t('editDialog.namePlaceholder')}
              autoFocus
            />
          </div>

          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div className="min-w-0 space-y-1.5">
              <Label
                htmlFor="bot-edit-agent"
                className="block truncate text-xs font-medium"
              >
                {t('editDialog.agentLabel')}
              </Label>
              {availableAgents.length > 0 ? (
                <select
                  id="bot-edit-agent"
                  value={defaultAgentId}
                  onChange={(event) => setDefaultAgentId(event.target.value)}
                  className="flex h-8 w-full rounded-[var(--_field-radius,var(--radius-element,var(--radius)))] border border-[var(--color-border-emphasized,hsl(var(--input)))] bg-[var(--color-background-surface,var(--surface-raised-control))] px-2.5 text-sm text-foreground shadow-none transition-[border-color,box-shadow] focus-visible:border-[var(--color-accent,hsl(var(--primary)))] focus-visible:outline-none focus-visible:[box-shadow:inset_0_0_0_2px_var(--color-accent-muted,hsl(var(--primary)/0.22))]"
                >
                  <option value="">{t('editDialog.hostDefault')}</option>
                  {availableAgents.map((agent) => (
                    <option key={agent.agentId} value={agent.agentId}>
                      {agent.displayName}
                    </option>
                  ))}
                </select>
              ) : (
                <Input
                  id="bot-edit-agent"
                  value={defaultAgentId}
                  onChange={(event) => setDefaultAgentId(event.target.value)}
                  placeholder={t('editDialog.agentPlaceholder')}
                />
              )}
            </div>

            <div className="min-w-0 space-y-1.5">
              <Label
                htmlFor="bot-edit-model"
                className="block truncate text-xs font-medium"
              >
                {t('editDialog.modelLabel')}
              </Label>
              <Input
                id="bot-edit-model"
                value={defaultModel}
                onChange={(event) => setDefaultModel(event.target.value)}
                placeholder={t('editDialog.modelPlaceholder')}
                className="font-mono text-xs"
              />
            </div>
          </div>

          {errorText && (
            <p className="text-xs text-[var(--status-danger-text)]" role="alert">
              {errorText}
            </p>
          )}

          <DialogFooter>
            <Button
              type="button"
              variant="secondary"
              size="sm"
              onClick={() => onOpenChange(false)}
            >
              {t('common.cancel')}
            </Button>
            <Button
              type="submit"
              variant="primary"
              size="sm"
              disabled={updateMutation.isPending}
            >
              {updateMutation.isPending
                ? t('editDialog.submitting')
                : t('editDialog.submit')}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

export interface DeleteBotDialogProps {
  bot: BotRecord;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onDeleted?: (botId: string) => void;
}

export function DeleteBotDialog({
  bot,
  open,
  onOpenChange,
  onDeleted,
}: DeleteBotDialogProps) {
  const { t } = useTranslation('bots');
  const [deleteHomeDir, setDeleteHomeDir] = useState(false);
  const [errorText, setErrorText] = useState<string | null>(null);
  const deleteMutation = useDeleteBotMutation();

  useEffect(() => {
    if (open) {
      setDeleteHomeDir(false);
      setErrorText(null);
    }
  }, [bot.id, open]);

  const handleConfirm = async () => {
    setErrorText(null);
    try {
      await deleteMutation.mutateAsync({
        botId: bot.id,
        deleteHomeDir,
      });
      onOpenChange(false);
      onDeleted?.(bot.id);
    } catch (error) {
      setErrorText(
        error instanceof Error ? error.message : t('deleteDialog.errorFallback')
      );
    }
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-w-md">
        <DialogHeader>
          <DialogTitle>{t('deleteDialog.title')}</DialogTitle>
          <DialogDescription>
            {t('deleteDialog.description', { name: bot.name })}
          </DialogDescription>
        </DialogHeader>

        <div className="space-y-3">
          <label
            htmlFor="bot-delete-home-dir"
            className="flex items-start gap-2.5 rounded-md border border-[var(--border-subtle)] bg-[var(--surface-panel-subtle)] p-2.5 text-xs text-foreground cursor-pointer"
          >
            <Checkbox
              id="bot-delete-home-dir"
              checked={deleteHomeDir}
              onCheckedChange={(checked) => setDeleteHomeDir(checked === true)}
              className="mt-0.5"
            />
            <span className="space-y-0.5">
              <span className="block font-medium">
                {t('deleteDialog.deleteHomeLabel')}
              </span>
              <span className="block text-2xs text-muted-foreground">
                {t('deleteDialog.deleteHomeHint')}
              </span>
            </span>
          </label>

          {errorText && (
            <p className="text-xs text-[var(--status-danger-text)]" role="alert">
              {errorText}
            </p>
          )}
        </div>

        <DialogFooter>
          <Button
            type="button"
            variant="secondary"
            size="sm"
            onClick={() => onOpenChange(false)}
          >
            {t('common.cancel')}
          </Button>
          <Button
            type="button"
            variant="destructive"
            size="sm"
            disabled={deleteMutation.isPending}
            onClick={() => void handleConfirm()}
          >
            {deleteMutation.isPending
              ? t('deleteDialog.deleting')
              : t('deleteDialog.confirm')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
