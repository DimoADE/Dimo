import { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Archive, Check, Pause, Play, Trash2 } from 'lucide-react';
import type { BotRecord, BotStatus } from 'shared/types';
import { AgentIcon } from '@/components/agents/AgentIcon';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Textarea } from '@/components/ui/textarea';
import {
  MemberBotAvatarPicker,
  type MemberBotAvatarConfig,
} from '@/features/collaboration/MemberBotAvatar';
import '@/features/collaboration/collaboration.css';
import {
  translateBotStatus,
  useBotTopologyQuery,
  useUpdateBotMutation,
} from '../api';
import {
  getBotAvatar,
  saveBotAvatar,
  serializeBotAvatarJson,
  useBotAvatarVersion,
} from '../api/botAvatarStore';
import { BotConnectorsTab } from '../connectors';
import {
  useBotHomeFileContent,
  useSaveBotHomeFile,
} from '../home-files/useBotHomeFiles';
import { BotOptionSelect, type BotSelectOption } from './BotOptionSelect';

export interface BotCustomizePanelProps {
  bot: BotRecord;
  isUpdatingStatus?: boolean;
  onStatusChange: (status: BotStatus) => void;
  onOpenDelete: () => void;
  renderConnectors?: () => React.ReactNode;
}

export function BotCustomizePanel({
  bot,
  isUpdatingStatus = false,
  onStatusChange,
  onOpenDelete,
  renderConnectors,
}: BotCustomizePanelProps) {
  const { t } = useTranslation('bots');
  useBotAvatarVersion();
  const updateBotMutation = useUpdateBotMutation();
  const topologyQuery = useBotTopologyQuery(true);
  const soulQuery = useBotHomeFileContent(bot.id, 'SOUL.md');
  const saveHomeFile = useSaveBotHomeFile(bot.id);

  const [name, setName] = useState(bot.name);
  const [avatar, setAvatar] = useState<MemberBotAvatarConfig>(() =>
    getBotAvatar(bot.id, bot.name)
  );
  const [defaultAgentId, setDefaultAgentId] = useState(
    bot.defaultAgentId ?? ''
  );
  const [defaultModel, setDefaultModel] = useState(bot.defaultModel ?? '');
  const [soulMarkdown, setSoulMarkdown] = useState('');
  const [soulDirty, setSoulDirty] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [savedNotice, setSavedNotice] = useState(false);

  useEffect(() => {
    setName(bot.name);
    setAvatar(getBotAvatar(bot.id, bot.name));
    setDefaultAgentId(bot.defaultAgentId ?? '');
    setDefaultModel(bot.defaultModel ?? '');
    setSoulMarkdown('');
    setSoulDirty(false);
    setSaveError(null);
    setSavedNotice(false);
  }, [bot.id, bot.name, bot.defaultAgentId, bot.defaultModel]);

  useEffect(() => {
    if (soulQuery.data?.content !== undefined && !soulDirty) {
      setSoulMarkdown(soulQuery.data.content);
    }
  }, [bot.id, soulDirty, soulQuery.data?.content]);

  const agents = useMemo(
    () => topologyQuery.data?.agents ?? [],
    [topologyQuery.data?.agents]
  );
  const agentOptions = useMemo<BotSelectOption[]>(
    () => [
      { value: '', label: t('editDialog.hostDefault') },
      ...agents.map((agent) => ({
        value: agent.agentId,
        label: agent.displayName,
        icon: (
          <AgentIcon agent={agent.agentId} className="h-3.5 w-3.5 shrink-0" />
        ),
      })),
    ],
    [agents, t]
  );

  const isSaving = updateBotMutation.isPending || saveHomeFile.isPending;

  const handleSaveProfile = async (event: React.FormEvent) => {
    event.preventDefault();
    const trimmedName = name.trim();
    if (!trimmedName) {
      setSaveError(t('createDialog.errorRequired'));
      return;
    }

    setSaveError(null);
    setSavedNotice(false);
    try {
      await updateBotMutation.mutateAsync({
        botId: bot.id,
        request: {
          name: trimmedName,
          defaultAgentId: defaultAgentId.trim() || null,
          defaultModel: defaultModel.trim() || null,
          avatarJson: serializeBotAvatarJson(avatar),
          status: null,
        },
      });
      saveBotAvatar(bot.id, avatar);
      if (soulDirty && soulMarkdown !== (soulQuery.data?.content ?? '')) {
        await saveHomeFile.mutateAsync({
          relativePath: 'SOUL.md',
          content: soulMarkdown,
        });
        setSoulDirty(false);
      }
      setSavedNotice(true);
    } catch (error) {
      setSaveError(
        error instanceof Error ? error.message : t('editDialog.errorFallback')
      );
    }
  };

  return (
    <div
      className="h-full overflow-y-auto px-4 pb-8 pt-16"
      data-testid="bot-customize-panel"
    >
      <div className="mx-auto flex w-full max-w-2xl flex-col gap-4">
        <div className="flex items-center justify-between gap-2">
          <h2 className="text-base font-semibold text-foreground">
            {t('capsule.customize')}
          </h2>
          {savedNotice ? (
            <span className="inline-flex items-center gap-1 text-xs font-medium text-[var(--status-success-text)]">
              <Check className="h-3.5 w-3.5" aria-hidden="true" />
              {t('capsule.customizeSaved')}
            </span>
          ) : null}
        </div>

        <form
          onSubmit={handleSaveProfile}
          className="settings-surface flex flex-col gap-3.5 rounded-lg p-4"
          data-testid="bot-customize-profile-form"
        >
          <h3 className="text-xs font-semibold text-foreground">
            {t('capsule.customizeProfileTitle')}
          </h3>

          <div className="space-y-1.5">
            <Label htmlFor="customize-bot-name">
              {t('editDialog.nameLabel')}
            </Label>
            <Input
              id="customize-bot-name"
              value={name}
              onChange={(event) => {
                setName(event.target.value);
                setSavedNotice(false);
              }}
              placeholder={t('editDialog.namePlaceholder')}
              className="h-8 px-2.5 text-[13px]"
            />
          </div>

          <MemberBotAvatarPicker
            value={avatar}
            onChange={(next) => {
              setAvatar(next);
              setSavedNotice(false);
            }}
          />

          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div className="space-y-1.5">
              <Label>{t('editDialog.agentLabel')}</Label>
              {agents.length > 0 ? (
                <BotOptionSelect
                  ariaLabel={t('editDialog.agentLabel')}
                  value={defaultAgentId}
                  placeholder={t('editDialog.hostDefault')}
                  options={agentOptions}
                  onChange={(next) => {
                    setDefaultAgentId(next);
                    setSavedNotice(false);
                  }}
                />
              ) : (
                <Input
                  value={defaultAgentId}
                  onChange={(event) => {
                    setDefaultAgentId(event.target.value);
                    setSavedNotice(false);
                  }}
                  placeholder={t('editDialog.agentPlaceholder')}
                  className="h-8 px-2.5 text-[13px]"
                />
              )}
            </div>

            <div className="space-y-1.5">
              <Label htmlFor="customize-bot-model">
                {t('editDialog.modelLabel')}
              </Label>
              <Input
                id="customize-bot-model"
                value={defaultModel}
                onChange={(event) => {
                  setDefaultModel(event.target.value);
                  setSavedNotice(false);
                }}
                placeholder={t('editDialog.modelPlaceholder')}
                className="h-8 px-2.5 text-[13px]"
              />
            </div>
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="customize-bot-soul">
              {t('capsule.customizeSoulLabel')}
            </Label>
            <Textarea
              id="customize-bot-soul"
              rows={4}
              value={soulMarkdown}
              onChange={(event) => {
                setSoulMarkdown(event.target.value);
                setSoulDirty(true);
                setSavedNotice(false);
              }}
              placeholder={t('capsule.customizeSoulPlaceholder')}
              className="min-h-[84px] px-2.5 py-1.5 text-[13px]"
            />
          </div>

          {saveError ? (
            <p
              role="alert"
              className="text-xs text-[var(--status-danger-text)]"
            >
              {saveError}
            </p>
          ) : null}

          <div className="flex justify-end">
            <Button
              type="submit"
              variant="primary"
              size="sm"
              disabled={isSaving || !name.trim()}
            >
              {isSaving ? t('editDialog.submitting') : t('editDialog.submit')}
            </Button>
          </div>
        </form>

        <section
          className="flex flex-col gap-2"
          data-testid="bot-customize-connectors-section"
        >
          {renderConnectors ? (
            renderConnectors()
          ) : (
            <BotConnectorsTab
              botId={bot.id}
              botName={bot.name}
              ownerKind="bot"
            />
          )}
        </section>

        <section className="settings-surface flex flex-wrap items-center justify-between gap-3 rounded-lg p-4">
          <div className="flex flex-col gap-0.5">
            <h3 className="text-xs font-semibold text-foreground">
              {t('capsule.customizeLifecycleTitle')}
            </h3>
            <p className="text-2xs text-muted-foreground">
              {translateBotStatus(t, bot.status)}
            </p>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            {bot.status === 'active' ? (
              <Button
                type="button"
                variant="secondary"
                size="xs"
                disabled={isUpdatingStatus}
                onClick={() => onStatusChange('paused')}
              >
                <Pause className="h-3.5 w-3.5" aria-hidden="true" />
                {t('shell.pauseBot')}
              </Button>
            ) : (
              <Button
                type="button"
                variant="secondary"
                size="xs"
                disabled={isUpdatingStatus}
                onClick={() => onStatusChange('active')}
              >
                <Play className="h-3.5 w-3.5" aria-hidden="true" />
                {t('shell.resumeBot')}
              </Button>
            )}

            {bot.status !== 'archived' ? (
              <Button
                type="button"
                variant="secondary"
                size="xs"
                disabled={isUpdatingStatus}
                onClick={() => onStatusChange('archived')}
              >
                <Archive className="h-3.5 w-3.5" aria-hidden="true" />
                {t('shell.archiveBot')}
              </Button>
            ) : null}

            <Button
              type="button"
              variant="destructive"
              size="xs"
              onClick={onOpenDelete}
            >
              <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
              {t('shell.deleteBot')}
            </Button>
          </div>
        </section>
      </div>
    </div>
  );
}
