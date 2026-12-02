import { useEffect, useState } from 'react';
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
import { useDeleteBotMutation } from '../api';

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
