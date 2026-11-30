import { useEffect, useMemo, useState, type FormEvent } from 'react';
import { useTranslation } from 'react-i18next';
import type { BotRecord } from 'shared/types';
import { AgentIcon } from '@/components/agents/AgentIcon';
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
  MemberBotAvatarPicker,
  type MemberBotAvatarConfig,
} from '@/features/collaboration/MemberBotAvatar';
import '@/features/collaboration/collaboration.css';
import {
  useBotTopologyQuery,
  useDeleteBotMutation,
  useUpdateBotMutation,
} from '../api';
import { getBotAvatar, saveBotAvatar } from '../api/botAvatarStore';
import { BotOptionSelect, type BotSelectOption } from './BotOptionSelect';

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
  const [avatar, setAvatar] = useState<MemberBotAvatarConfig>(() =>
    getBotAvatar(bot.id, bot.name)
  );
  const [defaultAgentId, setDefaultAgentId] = useState(bot.defaultAgentId ?? '');
  const [defaultModel, setDefaultModel] = useState(bot.defaultModel ?? '');
  const [errorText, setErrorText] = useState<string | null>(null);

  const topologyQuery = useBotTopologyQuery(open);
  const updateMutation = useUpdateBotMutation();
  const availableAgents = useMemo(
    () => topologyQuery.data?.agents ?? [],
    [topologyQuery.data?.agents]
  );

  const agentSelectOptions = useMemo<BotSelectOption[]>(
    () => [
      { value: '', label: t('editDialog.hostDefault') },
      ...availableAgents.map((agent) => ({
        value: agent.agentId,
        label: agent.displayName,
        icon: (
          <AgentIcon
            agent={agent.agentId}
            className="h-3.5 w-3.5 shrink-0"
          />
        ),
      })),
    ],
    [availableAgents, t]
  );

  useEffect(() => {
    if (open) {
      setName(bot.name);
      setAvatar(getBotAvatar(bot.id, bot.name));
      setDefaultAgentId(bot.defaultAgentId ?? '');
      setDefaultModel(bot.defaultModel ?? '');
      setErrorText(null);
    }
  }, [bot.defaultAgentId, bot.defaultModel, bot.id, bot.name, open]);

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
      saveBotAvatar(bot.id, avatar);
      onUpdated?.(updated);
      onOpenChange(false);
    } catch (error) {
      setErrorText(
        error instanceof Error ? error.message : t('editDialog.errorFallback')
      );
    }
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange} className="max-w-[440px]">
      <DialogHeader>
        <DialogTitle className="text-[14px] font-semibold">
          {t('editDialog.title')}
        </DialogTitle>
        <DialogDescription>{t('editDialog.description')}</DialogDescription>
      </DialogHeader>

      <DialogContent>
        <form
          onSubmit={(e) => void handleSubmit(e)}
          className="flex flex-col gap-3.5"
        >
          <div className="space-y-1.5">
            <Label htmlFor="bot-edit-name">{t('editDialog.nameLabel')}</Label>
            <Input
              id="bot-edit-name"
              value={name}
              onChange={(event) => setName(event.target.value)}
              placeholder={t('editDialog.namePlaceholder')}
              className="h-8 px-2.5 text-[13px]"
              autoFocus
            />
          </div>

          <MemberBotAvatarPicker value={avatar} onChange={setAvatar} compact />

          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div className="min-w-0 space-y-1.5">
              <Label htmlFor="bot-edit-agent">{t('editDialog.agentLabel')}</Label>
              {availableAgents.length > 0 ? (
                <BotOptionSelect
                  id="bot-edit-agent"
                  ariaLabel={t('editDialog.agentLabel')}
                  value={defaultAgentId}
                  placeholder={t('editDialog.hostDefault')}
                  options={agentSelectOptions}
                  onChange={setDefaultAgentId}
                />
              ) : (
                <Input
                  id="bot-edit-agent"
                  value={defaultAgentId}
                  onChange={(event) => setDefaultAgentId(event.target.value)}
                  placeholder={t('editDialog.agentPlaceholder')}
                  className="h-8 px-2.5 text-[13px]"
                />
              )}
            </div>

            <div className="min-w-0 space-y-1.5">
              <Label htmlFor="bot-edit-model">{t('editDialog.modelLabel')}</Label>
              <Input
                id="bot-edit-model"
                value={defaultModel}
                onChange={(event) => setDefaultModel(event.target.value)}
                placeholder={t('editDialog.modelPlaceholder')}
                className="h-8 px-2.5 font-mono text-xs"
              />
            </div>
          </div>

          {errorText && (
            <p className="collaboration-error px-0" role="alert">
              {errorText}
            </p>
          )}

          <DialogFooter className="mt-1">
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
              data-dialog-primary="true"
              disabled={!name.trim() || updateMutation.isPending}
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
