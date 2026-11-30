import { useEffect, useState, type FormEvent } from 'react';
import { useTranslation } from 'react-i18next';
import type { BotItemPriority, BotItemRecord } from 'shared/types';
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

import { useCreateBotItemMutation } from '../api';
import { ITEM_PRIORITY_LABEL_KEYS } from './statusMeta';

export interface CreateItemDialogProps {
  open: boolean;
  botId: string;
  botName?: string;
  onClose: () => void;
  onCreated?: (item: BotItemRecord) => void;
}

const PRIORITIES: readonly BotItemPriority[] = [
  'urgent',
  'high',
  'normal',
  'low',
];

export function CreateItemDialog({
  open,
  botId,
  botName,
  onClose,
  onCreated,
}: CreateItemDialogProps) {
  const { t } = useTranslation('bots');
  const [title, setTitle] = useState('');
  const [summary, setSummary] = useState('');
  const [priority, setPriority] = useState<BotItemPriority>('normal');
  const [errorText, setErrorText] = useState<string | null>(null);

  const createMutation = useCreateBotItemMutation();

  useEffect(() => {
    if (open) {
      setTitle('');
      setSummary('');
      setPriority('normal');
      setErrorText(null);
    }
  }, [open, botId]);

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault();
    const trimmedTitle = title.trim();
    if (!trimmedTitle) {
      setErrorText(t('items.createDialog.errorRequired'));
      return;
    }

    setErrorText(null);
    try {
      const created = await createMutation.mutateAsync({
        botId,
        groupId: null,
        parentItemId: null,
        title: trimmedTitle,
        summary: summary.trim(),
        status: 'open',
        priority,
        sourceKind: 'user',
        sourceRef: null,
        needsYouReason: null,
        needsYouPayload: null,
        waitingUntil: null,
        waitingEventTopic: null,
      });
      onCreated?.(created);
      onClose();
    } catch (error) {
      setErrorText(
        error instanceof Error
          ? error.message
          : t('items.createDialog.errorFallback')
      );
    }
  };

  return (
    <Dialog open={open} onOpenChange={(next) => !next && onClose()}>
      <DialogContent className="sm:max-w-[440px]">
        <DialogHeader>
          <DialogTitle>{t('items.createDialog.title')}</DialogTitle>
          <DialogDescription>
            {t('items.createDialog.description', {
              botName: botName ?? botId,
            })}
          </DialogDescription>
        </DialogHeader>

        <form onSubmit={(e) => void handleSubmit(e)} className="space-y-3">
          <div className="space-y-1.5">
            <label
              htmlFor="bot-item-title-input"
              className="text-xs font-medium text-foreground"
            >
              {t('items.createDialog.titleLabel')}
            </label>
            <Input
              id="bot-item-title-input"
              value={title}
              onChange={(event) => setTitle(event.target.value)}
              placeholder={t('items.createDialog.titlePlaceholder')}
              autoFocus
            />
          </div>

          <div className="space-y-1.5">
            <label
              htmlFor="bot-item-summary-input"
              className="text-xs font-medium text-foreground"
            >
              {t('items.createDialog.summaryLabel')}
            </label>
            <Textarea
              id="bot-item-summary-input"
              value={summary}
              onChange={(event) => setSummary(event.target.value)}
              placeholder={t('items.createDialog.summaryPlaceholder')}
              rows={3}
            />
          </div>

          <div className="space-y-1.5">
            <label
              htmlFor="bot-item-priority-select"
              className="text-xs font-medium text-foreground"
            >
              {t('items.createDialog.priorityLabel')}
            </label>
            <select
              id="bot-item-priority-select"
              value={priority}
              onChange={(event) =>
                setPriority(event.target.value as BotItemPriority)
              }
              className="h-9 w-full rounded-md border border-[var(--border-subtle)] bg-[var(--surface-raised-control)] px-2.5 text-sm text-foreground"
            >
              {PRIORITIES.map((value) => (
                <option key={value} value={value}>
                  {t(ITEM_PRIORITY_LABEL_KEYS[value] as never)}
                </option>
              ))}
            </select>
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
              disabled={createMutation.isPending}
            >
              {createMutation.isPending
                ? t('items.createDialog.submitting')
                : t('items.createDialog.submit')}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
