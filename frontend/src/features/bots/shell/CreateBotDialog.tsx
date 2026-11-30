import { useState, type FormEvent } from 'react';
import { useTranslation } from 'react-i18next';
import type { BotRecord } from 'shared/types';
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
import { useBotTopologyQuery, useCreateBotMutation } from '../api';

export interface CreateBotDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onCreated?: (bot: BotRecord) => void;
}

function slugifyName(name: string): string {
  return name
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 48);
}

export function CreateBotDialog({
  open,
  onOpenChange,
  onCreated,
}: CreateBotDialogProps) {
  const { t } = useTranslation('bots');
  const [name, setName] = useState('');
  const [slug, setSlug] = useState('');
  const [slugEdited, setSlugEdited] = useState(false);
  const [defaultAgentId, setDefaultAgentId] = useState('');
  const [defaultModel, setDefaultModel] = useState('');
  const [soulMarkdown, setSoulMarkdown] = useState('');
  const [errorText, setErrorText] = useState<string | null>(null);

  const topologyQuery = useBotTopologyQuery(open);
  const createMutation = useCreateBotMutation();

  const availableAgents = topologyQuery.data?.agents ?? [];

  const resetForm = () => {
    setName('');
    setSlug('');
    setSlugEdited(false);
    setDefaultAgentId('');
    setDefaultModel('');
    setSoulMarkdown('');
    setErrorText(null);
  };

  const handleOpenChange = (nextOpen: boolean) => {
    if (!nextOpen) {
      resetForm();
    }
    onOpenChange(nextOpen);
  };

  const handleNameChange = (value: string) => {
    setName(value);
    if (!slugEdited) {
      setSlug(slugifyName(value));
    }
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
        slug: slug.trim() || null,
        defaultAgentId: defaultAgentId.trim() || null,
        defaultModel: defaultModel.trim() || null,
        soulMarkdown: soulMarkdown.trim() || null,
        memoryMarkdown: null,
      });
      resetForm();
      onCreated?.(created);
      onOpenChange(false);
    } catch (error) {
      setErrorText(
        error instanceof Error ? error.message : t('createDialog.errorFallback')
      );
    }
  };

  return (
    <Dialog open={open} onOpenChange={handleOpenChange}>
      <DialogContent className="max-w-[460px]">
        <DialogHeader>
          <DialogTitle>{t('createDialog.title')}</DialogTitle>
          <DialogDescription>{t('createDialog.description')}</DialogDescription>
        </DialogHeader>

        <form onSubmit={(e) => void handleSubmit(e)} className="space-y-3.5">
          <div className="space-y-1.5">
            <Label
              htmlFor="bot-create-name"
              className="block text-xs font-medium"
            >
              {t('createDialog.nameLabel')}
            </Label>
            <Input
              id="bot-create-name"
              value={name}
              onChange={(event) => handleNameChange(event.target.value)}
              placeholder={t('createDialog.namePlaceholder')}
              autoFocus
            />
          </div>

          <div className="space-y-1.5">
            <Label
              htmlFor="bot-create-slug"
              className="block text-xs font-medium"
            >
              {t('createDialog.slugLabel')}
            </Label>
            <Input
              id="bot-create-slug"
              value={slug}
              onChange={(event) => {
                setSlugEdited(true);
                setSlug(event.target.value);
              }}
              placeholder={t('createDialog.slugPlaceholder')}
              className="font-mono text-xs"
            />
            <p className="text-2xs text-muted-foreground">
              {t('createDialog.slugHint')}
            </p>
          </div>

          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div className="min-w-0 space-y-1.5">
              <Label
                htmlFor="bot-create-agent"
                className="block truncate text-xs font-medium"
              >
                {t('createDialog.agentLabel')}
              </Label>
              {availableAgents.length > 0 ? (
                <select
                  id="bot-create-agent"
                  value={defaultAgentId}
                  onChange={(event) => setDefaultAgentId(event.target.value)}
                  className="flex h-8 w-full rounded-[var(--_field-radius,var(--radius-element,var(--radius)))] border border-[var(--color-border-emphasized,hsl(var(--input)))] bg-[var(--color-background-surface,var(--surface-raised-control))] px-2.5 text-sm text-foreground shadow-none transition-[border-color,box-shadow] focus-visible:border-[var(--color-accent,hsl(var(--primary)))] focus-visible:outline-none focus-visible:[box-shadow:inset_0_0_0_2px_var(--color-accent-muted,hsl(var(--primary)/0.22))]"
                >
                  <option value="">{t('createDialog.hostDefault')}</option>
                  {availableAgents.map((agent) => (
                    <option key={agent.agentId} value={agent.agentId}>
                      {agent.displayName}
                    </option>
                  ))}
                </select>
              ) : (
                <Input
                  id="bot-create-agent"
                  value={defaultAgentId}
                  onChange={(event) => setDefaultAgentId(event.target.value)}
                  placeholder={t('createDialog.agentPlaceholder')}
                />
              )}
            </div>

            <div className="min-w-0 space-y-1.5">
              <Label
                htmlFor="bot-create-model"
                className="block truncate text-xs font-medium"
              >
                {t('createDialog.modelLabel')}
              </Label>
              <Input
                id="bot-create-model"
                value={defaultModel}
                onChange={(event) => setDefaultModel(event.target.value)}
                placeholder={t('createDialog.modelPlaceholder')}
                className="font-mono text-xs"
              />
            </div>
          </div>

          <div className="space-y-1">
            <Label htmlFor="bot-create-soul" className="text-xs font-medium">
              {t('createDialog.soulLabel')}
            </Label>
            <Textarea
              id="bot-create-soul"
              value={soulMarkdown}
              onChange={(event) => setSoulMarkdown(event.target.value)}
              placeholder={t('createDialog.soulPlaceholder')}
              rows={3}
              className="text-xs"
            />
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
              onClick={() => handleOpenChange(false)}
            >
              {t('common.cancel')}
            </Button>
            <Button
              type="submit"
              variant="primary"
              size="sm"
              disabled={createMutation.isPending}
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
