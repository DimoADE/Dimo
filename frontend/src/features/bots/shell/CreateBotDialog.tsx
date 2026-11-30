import { useEffect, useMemo, useState, type FormEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { ChevronDown, ChevronRight } from 'lucide-react';
import type { BotRecord } from 'shared/types';
import { AgentIcon } from '@/components/agents/AgentIcon';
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
import { Label } from '@/components/ui/label';
import { Textarea } from '@/components/ui/textarea';
import {
  MemberBotAvatarPicker,
  type MemberBotAvatarConfig,
} from '@/features/collaboration/MemberBotAvatar';
import '@/features/collaboration/collaboration.css';
import { useBotTopologyQuery, useCreateBotMutation } from '../api';
import {
  randomMemberBotAvatar,
  saveBotAvatar,
} from '../api/botAvatarStore';
import { BotOptionSelect, type BotSelectOption } from './BotOptionSelect';

export interface CreateBotDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onCreated?: (bot: BotRecord) => void;
}

export function CreateBotDialog({
  open,
  onOpenChange,
  onCreated,
}: CreateBotDialogProps) {
  const { t } = useTranslation('bots');
  const [name, setName] = useState('');
  const [avatar, setAvatar] = useState<MemberBotAvatarConfig>(() =>
    randomMemberBotAvatar()
  );
  const [defaultAgentId, setDefaultAgentId] = useState('');
  const [defaultModel, setDefaultModel] = useState('');
  const [soulMarkdown, setSoulMarkdown] = useState('');
  const [showAdvanced, setShowAdvanced] = useState(false);
  const [errorText, setErrorText] = useState<string | null>(null);

  const topologyQuery = useBotTopologyQuery(open);
  const createMutation = useCreateBotMutation();

  const availableAgents = useMemo(
    () => topologyQuery.data?.agents ?? [],
    [topologyQuery.data?.agents]
  );

  const agentSelectOptions = useMemo<BotSelectOption[]>(
    () => [
      { value: '', label: t('createDialog.hostDefault') },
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
    if (!open) return;
    setName('');
    setAvatar(randomMemberBotAvatar());
    setDefaultAgentId('');
    setDefaultModel('');
    setSoulMarkdown('');
    setShowAdvanced(false);
    setErrorText(null);
  }, [open]);

  const handleOpenChange = (nextOpen: boolean) => {
    onOpenChange(nextOpen);
  };

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault();
    const trimmedName = name.trim();
    if (!trimmedName) {
      setErrorText(t('createDialog.errorRequired'));
      return;
    }

    setErrorText(null);
    try {
      const created = await createMutation.mutateAsync({
        name: trimmedName,
        slug: null,
        defaultAgentId: defaultAgentId.trim() || null,
        defaultModel: defaultModel.trim() || null,
        soulMarkdown: soulMarkdown.trim() || null,
        memoryMarkdown: null,
      });
      saveBotAvatar(created.id, avatar);
      onCreated?.(created);
      onOpenChange(false);
    } catch (error) {
      setErrorText(
        error instanceof Error ? error.message : t('createDialog.errorFallback')
      );
    }
  };

  return (
    <Dialog open={open} onOpenChange={handleOpenChange} className="max-w-[440px]">
      <DialogHeader>
        <DialogTitle className="text-[14px] font-semibold">
          {t('createDialog.title')}
        </DialogTitle>
        <DialogDescription>{t('createDialog.description')}</DialogDescription>
      </DialogHeader>

      <DialogContent>
        <form
          onSubmit={(e) => void handleSubmit(e)}
          className="flex flex-col gap-3.5"
        >
          <div className="space-y-1.5">
            <Label htmlFor="bot-create-name">{t('createDialog.nameLabel')}</Label>
            <Input
              id="bot-create-name"
              value={name}
              onChange={(event) => setName(event.target.value)}
              placeholder={t('createDialog.namePlaceholder')}
              className="h-8 px-2.5 text-[13px]"
              autoFocus
            />
          </div>

          <MemberBotAvatarPicker value={avatar} onChange={setAvatar} />

          <div className="space-y-1.5">
            <Label htmlFor="bot-create-agent">
              {t('createDialog.agentLabel')}
            </Label>
            {availableAgents.length > 0 ? (
              <BotOptionSelect
                id="bot-create-agent"
                ariaLabel={t('createDialog.agentLabel')}
                value={defaultAgentId}
                placeholder={t('createDialog.hostDefault')}
                options={agentSelectOptions}
                onChange={setDefaultAgentId}
              />
            ) : (
              <Input
                id="bot-create-agent"
                value={defaultAgentId}
                onChange={(event) => setDefaultAgentId(event.target.value)}
                placeholder={t('createDialog.agentPlaceholder')}
                className="h-8 px-2.5 text-[13px]"
              />
            )}
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="bot-create-soul">{t('createDialog.soulLabel')}</Label>
            <Textarea
              id="bot-create-soul"
              value={soulMarkdown}
              onChange={(event) => setSoulMarkdown(event.target.value)}
              placeholder={t('createDialog.soulPlaceholder')}
              className="min-h-[64px] px-2.5 py-1.5 text-[13px]"
            />
          </div>

          <div>
            <button
              type="button"
              className="inline-flex items-center gap-1 text-xs text-muted-foreground transition-colors hover:text-foreground"
              aria-expanded={showAdvanced}
              onClick={() => setShowAdvanced((prev) => !prev)}
            >
              {showAdvanced ? (
                <ChevronDown className="h-3.5 w-3.5" aria-hidden="true" />
              ) : (
                <ChevronRight className="h-3.5 w-3.5" aria-hidden="true" />
              )}
              <span>{t('createDialog.advancedOptions')}</span>
            </button>

            {showAdvanced ? (
              <div className="mt-2.5 space-y-1.5">
                <Label htmlFor="bot-create-model">
                  {t('createDialog.modelLabel')}
                </Label>
                <Input
                  id="bot-create-model"
                  value={defaultModel}
                  onChange={(event) => setDefaultModel(event.target.value)}
                  placeholder={t('createDialog.modelPlaceholder')}
                  className="h-8 px-2.5 font-mono text-xs"
                />
              </div>
            ) : null}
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
              onClick={() => handleOpenChange(false)}
            >
              {t('common.cancel')}
            </Button>
            <Button
              type="submit"
              variant="primary"
              size="sm"
              data-dialog-primary="true"
              disabled={!name.trim() || createMutation.isPending}
            >
              {createMutation.isPending
                ? t('createDialog.submitting')
                : t('createDialog.submit')}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
