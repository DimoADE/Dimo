import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import {
  SegmentedControl,
  SegmentedControlItem,
} from '@astryxdesign/core/SegmentedControl';
import {
  Archive,
  Check,
  FileText,
  Pause,
  Play,
  RefreshCw,
  Trash2,
} from 'lucide-react';
import type {
  AgentSessionConfigOption,
  AgentSessionControlsSnapshot,
  BotRecord,
  BotStatus,
} from 'shared/types';
import { AgentIcon } from '@/components/agents/AgentIcon';
import { useOptionalUserSystem } from '@/components/ConfigProvider';
import { useCanvasPanelHeaderSlot } from '@/components/kanban/canvas/CanvasPanelHeaderSlotContext';
import { resolveEffectiveSessionConfig } from '@/components/settings/AgentSessionConfigPicker';
import { advertisedSessionConfigValues } from '@/components/tasks/follow-up/SessionConfigOptionSelectors';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Textarea } from '@/components/ui/textarea';
import { isEnabledInstalledAgent } from '@/features/agents/operationalAgent';
import { normalizeAgentType } from '@/features/agents/sessionControlsQuery';
import { useSelectableAgents } from '@/features/agents/useSelectableAgents';
import {
  MemberBotAvatarPicker,
  type MemberBotAvatarConfig,
} from '@/features/collaboration/MemberBotAvatar';
import { CustomRoleSessionControls } from '@/features/collaboration/MultiAgentSettings';
import '@/features/collaboration/collaboration.css';
import { createConversationApi } from '@/features/conversation/conversationApi';
import { useConversationTimeline } from '@/features/conversation/useConversationTimeline';
import { useBackendTransport } from '@/lib/transport';
import { cn } from '@/lib/utils';
import {
  botV2Keys,
  ensureBotChat,
  translateBotStatus,
  useBotChatSessionsQuery,
  useBotTopologyQuery,
  useUpdateBotMutation,
  type BotChatEnsureResult,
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

type CustomizeSubTab = 'basic' | 'connectors';

interface InitialBotSessionConfig {
  modeId: string;
  values: Record<string, string>;
}

function normalizeAgentKey(value: string): string {
  return value.trim().toLowerCase().replaceAll('_', '-');
}

function buildInitialSessionConfig(
  bot: BotRecord,
  agentId: string
): InitialBotSessionConfig {
  const trimmedAgent = agentId.trim();
  if (!trimmedAgent) {
    return { modeId: '', values: {} };
  }
  const values: Record<string, string> = {};
  if (
    bot.defaultModel?.trim() &&
    normalizeAgentKey(trimmedAgent) ===
      normalizeAgentKey(bot.defaultAgentId ?? '')
  ) {
    values.model = bot.defaultModel.trim();
  }
  return {
    modeId: '',
    values,
  };
}

function extractLiveNonModelConfigValues(
  options: AgentSessionConfigOption[]
): Record<string, string> {
  const nonModelOptions = options.filter(
    (option) => option.key !== 'model' && option.category !== 'model'
  );
  return advertisedSessionConfigValues(nonModelOptions);
}

export interface BotCustomizePanelProps {
  bot: BotRecord;
  isUpdatingStatus?: boolean;
  onStatusChange: (status: BotStatus) => void;
  onOpenDelete: () => void;
  onJumpToChat?: () => void;
  renderConnectors?: () => React.ReactNode;
}

export function BotCustomizePanel({
  bot,
  isUpdatingStatus = false,
  onStatusChange,
  onOpenDelete,
  onJumpToChat,
  renderConnectors,
}: BotCustomizePanelProps) {
  const { t } = useTranslation('bots');
  const inCanvasHeader = useCanvasPanelHeaderSlot() !== null;
  const transport = useBackendTransport();
  const queryClient = useQueryClient();
  const optionalUserSystem = useOptionalUserSystem();
  useBotAvatarVersion();
  const updateBotMutation = useUpdateBotMutation();
  const topologyQuery = useBotTopologyQuery(true);
  const conversationApi = useMemo(
    () => createConversationApi(transport),
    [transport]
  );

  const [subTab, setSubTab] = useState<CustomizeSubTab>('basic');
  const [name, setName] = useState(bot.name);
  const [avatar, setAvatar] = useState<MemberBotAvatarConfig>(() =>
    getBotAvatar(bot.id, bot.name)
  );
  const [defaultAgentId, setDefaultAgentId] = useState(
    bot.defaultAgentId ?? ''
  );
  const initialSession = useMemo(
    () => buildInitialSessionConfig(bot, bot.defaultAgentId ?? ''),
    [bot]
  );
  const [sessionModeId, setSessionModeId] = useState(initialSession.modeId);
  const [sessionConfigValues, setSessionConfigValues] = useState<
    Record<string, string>
  >(initialSession.values);
  const userEditedModeRef = useRef(false);
  const userEditedConfigKeysRef = useRef<Set<string>>(new Set());
  const [sessionCatalog, setSessionCatalog] =
    useState<AgentSessionControlsSnapshot | null>(null);
  const [sessionCatalogReloadToken, setSessionCatalogReloadToken] = useState(0);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [savedNotice, setSavedNotice] = useState(false);

  const isEditingSavedAgent =
    Boolean(defaultAgentId.trim()) &&
    normalizeAgentKey(defaultAgentId) ===
      normalizeAgentKey(bot.defaultAgentId ?? '');
  const chatSessionsQuery = useBotChatSessionsQuery(
    isEditingSavedAgent ? bot.id : null
  );
  const cachedChatEnsure = queryClient.getQueryData<BotChatEnsureResult>(
    botV2Keys.chatEnsure(bot.id)
  );
  const activeConversationId = useMemo(() => {
    if (!isEditingSavedAgent) return null;
    const sessions = chatSessionsQuery.data ?? [];
    const activeSession = sessions.find((session) => session.isActive);
    return (
      activeSession?.conversationId ?? cachedChatEnsure?.conversationId ?? null
    );
  }, [
    cachedChatEnsure?.conversationId,
    chatSessionsQuery.data,
    isEditingSavedAgent,
  ]);
  const activeTimeline = useConversationTimeline(activeConversationId, {
    active: Boolean(activeConversationId),
  });

  const [soulExpanded, setSoulExpanded] = useState(false);
  const [soulDraft, setSoulDraft] = useState('');
  const [soulDirty, setSoulDirty] = useState(false);
  const [soulSavedNotice, setSoulSavedNotice] = useState(false);
  const [soulSaveError, setSoulSaveError] = useState<string | null>(null);

  const soulFileQuery = useBotHomeFileContent(
    bot.id,
    soulExpanded ? 'SOUL.md' : null
  );
  const saveSoulMutation = useSaveBotHomeFile(bot.id);

  useEffect(() => {
    setSubTab('basic');
    setSoulExpanded(false);
    setSoulDraft('');
    setSoulDirty(false);
    setSoulSavedNotice(false);
    setSoulSaveError(null);
  }, [bot.id]);

  useEffect(() => {
    if (!soulExpanded || soulDirty) return;
    if (typeof soulFileQuery.data?.content === 'string') {
      setSoulDraft(soulFileQuery.data.content);
    }
  }, [soulDirty, soulExpanded, soulFileQuery.data?.content]);

  useEffect(() => {
    setName(bot.name);
    setAvatar(getBotAvatar(bot.id, bot.name));
    const nextAgent = bot.defaultAgentId ?? '';
    setDefaultAgentId(nextAgent);
    const nextSession = buildInitialSessionConfig(bot, nextAgent);
    userEditedModeRef.current = false;
    userEditedConfigKeysRef.current = new Set();
    setSessionModeId(nextSession.modeId);
    setSessionConfigValues(nextSession.values);
    setSessionCatalog(null);
    setSaveError(null);
    setSavedNotice(false);
  }, [bot]);

  const liveSessionModeCurrent = activeTimeline.sessionModes?.current ?? null;

  useEffect(() => {
    if (!isEditingSavedAgent || !activeConversationId) {
      return;
    }
    const timelineAgent =
      activeTimeline.controlsAgentId ?? activeTimeline.agentId ?? null;
    if (
      timelineAgent &&
      normalizeAgentKey(timelineAgent) !== normalizeAgentKey(defaultAgentId)
    ) {
      return;
    }

    const liveMode = liveSessionModeCurrent?.trim() ?? '';
    if (liveMode && !userEditedModeRef.current) {
      setSessionModeId((prev) => (prev === liveMode ? prev : liveMode));
    }

    const liveNonModelValues = extractLiveNonModelConfigValues(
      activeTimeline.sessionConfigOptions
    );
    const entries = Object.entries(liveNonModelValues);
    if (entries.length > 0) {
      setSessionConfigValues((prev) => {
        let changed = false;
        const next = { ...prev };
        for (const [key, value] of entries) {
          if (userEditedConfigKeysRef.current.has(key)) continue;
          if (next[key] !== value) {
            next[key] = value;
            changed = true;
          }
        }
        return changed ? next : prev;
      });
    }
  }, [
    activeConversationId,
    activeTimeline.agentId,
    activeTimeline.controlsAgentId,
    activeTimeline.sessionConfigOptions,
    defaultAgentId,
    isEditingSavedAgent,
    liveSessionModeCurrent,
  ]);

  const handleAgentChange = useCallback(
    (nextAgentId: string) => {
      setDefaultAgentId(nextAgentId);
      const nextSession = buildInitialSessionConfig(bot, nextAgentId);
      userEditedModeRef.current = false;
      userEditedConfigKeysRef.current = new Set();
      setSessionModeId(nextSession.modeId);
      setSessionConfigValues(nextSession.values);
      setSessionCatalog(null);
      setSavedNotice(false);
    },
    [bot]
  );

  const selectableAgents = useSelectableAgents(bot.id);
  const enabledSelectableAgents = useMemo(
    () => selectableAgents.filter(isEnabledInstalledAgent),
    [selectableAgents]
  );

  const agents = useMemo(() => {
    const base =
      enabledSelectableAgents.length > 0
        ? enabledSelectableAgents.map((agent) => ({
            agentId: agent.agentId,
            displayName: agent.displayName,
            iconLight: agent.iconLight,
            iconDark: agent.iconDark,
            iconSvg: agent.iconSvg,
          }))
        : (topologyQuery.data?.agents ?? []).map((agent) => ({
            agentId: agent.agentId,
            displayName: agent.displayName,
            iconLight: null as string | null,
            iconDark: null as string | null,
            iconSvg: null as string | null,
          }));

    const savedAgentId = bot.defaultAgentId?.trim() ?? '';
    if (
      savedAgentId &&
      !base.some(
        (agent) =>
          agent.agentId === savedAgentId ||
          normalizeAgentKey(agent.agentId) === normalizeAgentKey(savedAgentId)
      )
    ) {
      const fromSelectable = selectableAgents.find(
        (agent) =>
          agent.agentId === savedAgentId ||
          normalizeAgentKey(agent.agentId) === normalizeAgentKey(savedAgentId)
      );
      base.push({
        agentId: savedAgentId,
        displayName: fromSelectable?.displayName ?? savedAgentId,
        iconLight: fromSelectable?.iconLight ?? null,
        iconDark: fromSelectable?.iconDark ?? null,
        iconSvg: fromSelectable?.iconSvg ?? null,
      });
    }
    return base;
  }, [
    bot.defaultAgentId,
    enabledSelectableAgents,
    selectableAgents,
    topologyQuery.data?.agents,
  ]);

  const resolvedGlobalDefaultAgentName = useMemo(() => {
    const rawExecutor =
      optionalUserSystem?.config?.executor_profile?.executor?.trim() ?? '';
    if (!rawExecutor) return null;
    const normalized = normalizeAgentKey(rawExecutor);
    const matched = agents.find(
      (agent) =>
        agent.agentId === rawExecutor ||
        normalizeAgentKey(agent.agentId) === normalized
    );
    return matched?.displayName ?? rawExecutor;
  }, [agents, optionalUserSystem?.config?.executor_profile?.executor]);

  const hostDefaultLabel = resolvedGlobalDefaultAgentName
    ? t('editDialog.hostDefaultWithAgent', {
        agent: resolvedGlobalDefaultAgentName,
      })
    : t('editDialog.hostDefault');

  const agentOptions = useMemo<BotSelectOption[]>(
    () => [
      { value: '', label: hostDefaultLabel },
      ...agents.map((agent) => ({
        value: agent.agentId,
        label: agent.displayName,
        icon: (
          <AgentIcon
            agent={agent.agentId}
            iconLight={agent.iconLight}
            iconDark={agent.iconDark}
            iconSvg={agent.iconSvg}
            className="h-3.5 w-3.5 shrink-0"
          />
        ),
      })),
    ],
    [agents, hostDefaultLabel]
  );

  const isSaving = updateBotMutation.isPending;

  const syncLiveSessionConfig = useCallback(
    async (
      modeId: string | null,
      configValues: Record<string, string>
    ): Promise<void> => {
      const normalizedMode = modeId?.trim() || null;
      const entries = Object.entries(configValues).filter(
        ([key, value]) => key.trim() !== '' && value.trim() !== ''
      );
      if (!normalizedMode && entries.length === 0) {
        return;
      }

      try {
        const ensured = await ensureBotChat(transport, bot.id);
        const conversationId =
          ensured && typeof ensured.conversationId === 'string'
            ? ensured.conversationId.trim()
            : '';
        if (!conversationId) {
          return;
        }

        const ops: Array<Promise<unknown>> = [];
        if (normalizedMode) {
          ops.push(
            conversationApi.setSessionMode({
              conversationId,
              modeId: normalizedMode,
            })
          );
        }
        for (const [key, value] of entries) {
          ops.push(
            conversationApi.setSessionConfigOption({
              conversationId,
              key,
              value: value.trim(),
            })
          );
        }
        await Promise.allSettled(ops);
      } catch {
        // Non-fatal: bot defaults are already persisted in SQLite and apply on next session bind.
      }
    },
    [bot.id, conversationApi, transport]
  );

  const saveProfile = async () => {
    const trimmedName = name.trim();
    if (!trimmedName) {
      setSaveError(t('createDialog.errorRequired'));
      return;
    }

    const trimmedAgent = defaultAgentId.trim();
    const effectiveSession = trimmedAgent
      ? resolveEffectiveSessionConfig(
          sessionCatalog,
          sessionModeId || null,
          sessionConfigValues
        )
      : { modeId: null, configValues: {} };
    const effectiveModel = trimmedAgent
      ? effectiveSession.configValues.model?.trim() || null
      : null;

    setSaveError(null);
    setSavedNotice(false);
    try {
      await updateBotMutation.mutateAsync({
        botId: bot.id,
        request: {
          name: trimmedName,
          defaultAgentId: trimmedAgent || null,
          defaultModel: effectiveModel,
          avatarJson: serializeBotAvatarJson(avatar),
          status: null,
        },
      });
      saveBotAvatar(bot.id, avatar);
      if (trimmedAgent) {
        await syncLiveSessionConfig(
          effectiveSession.modeId,
          effectiveSession.configValues
        );
      }
      setSavedNotice(true);
    } catch (error) {
      setSaveError(
        error instanceof Error ? error.message : t('editDialog.errorFallback')
      );
    }
  };

  const handleSaveProfile = (event: React.FormEvent) => {
    event.preventDefault();
    void saveProfile();
  };

  const handleSaveSoul = async () => {
    setSoulSaveError(null);
    setSoulSavedNotice(false);
    try {
      await saveSoulMutation.mutateAsync({
        relativePath: 'SOUL.md',
        content: soulDraft,
      });
      setSoulDirty(false);
      setSoulSavedNotice(true);
    } catch (error) {
      setSoulSaveError(
        error instanceof Error ? error.message : t('homeFiles.saveError')
      );
    }
  };

  return (
    <div
      className={cn(
        'h-full overflow-y-auto px-4 pb-8',
        inCanvasHeader ? 'pt-4' : 'pt-16'
      )}
      data-testid="bot-customize-panel"
    >
      <div
        className={cn(
          'mx-auto flex w-full flex-col gap-4',
          subTab === 'connectors' ? 'max-w-4xl' : 'max-w-2xl'
        )}
      >
        <div
          className="flex flex-wrap items-center justify-between gap-2"
          data-testid="bot-customize-header"
        >
          <div className="flex items-center gap-2.5">
            <h2 className="text-base font-semibold text-foreground">
              {t('capsule.customize')}
            </h2>
            {savedNotice && subTab === 'basic' ? (
              <span className="inline-flex items-center gap-1 text-xs font-medium text-[var(--status-success-text)]">
                <Check className="h-3.5 w-3.5" aria-hidden="true" />
                {t('capsule.customizeSaved')}
              </span>
            ) : null}
          </div>

          <div className="flex items-center gap-2">
            <SegmentedControl
              value={subTab}
              label={t('capsule.customizeTabsAria')}
              size="sm"
              layout="hug"
              onChange={(value: string) =>
                setSubTab(value === 'connectors' ? 'connectors' : 'basic')
              }
            >
              <SegmentedControlItem
                value="basic"
                label={t('capsule.customizeBasicInfo')}
              />
              <SegmentedControlItem
                value="connectors"
                label={t('capsule.customizeConnectorsTitle')}
              />
            </SegmentedControl>
            {subTab === 'basic' ? (
              <Button
                type="button"
                variant="primary"
                size="sm"
                data-testid="bot-customize-save-button"
                disabled={isSaving || !name.trim()}
                onClick={() => void saveProfile()}
              >
                {isSaving
                  ? t('editDialog.submitting')
                  : t('editDialog.submit')}
              </Button>
            ) : null}
          </div>
        </div>

        {bot.status !== 'active' ? (
          <div
            role="status"
            data-testid="bot-customize-status-banner"
            className={cn(
              'flex flex-wrap items-center justify-between gap-3 rounded-lg border px-3.5 py-2.5 text-xs',
              bot.status === 'paused'
                ? 'border-[hsl(var(--warning)/0.35)] bg-[hsl(var(--warning)/0.1)] text-[var(--status-warning-text)]'
                : 'border-[var(--border-subtle)] bg-[var(--surface-control)] text-muted-foreground'
            )}
          >
            <span className="min-w-0 flex-1 font-medium">
              {bot.status === 'paused'
                ? t('capsule.statusBannerPaused')
                : t('capsule.statusBannerArchived')}
            </span>
            <Button
              type="button"
              variant="secondary"
              size="xs"
              disabled={isUpdatingStatus}
              data-testid="bot-customize-status-resume"
              onClick={() => onStatusChange('active')}
            >
              <Play className="h-3.5 w-3.5" aria-hidden="true" />
              {bot.status === 'paused'
                ? t('shell.resumeBot')
                : t('capsule.statusBannerActivate')}
            </Button>
          </div>
        ) : null}

        {subTab === 'basic' ? (
          <>
            <form
              onSubmit={handleSaveProfile}
              className="settings-surface flex flex-col gap-3.5 rounded-lg p-4"
              data-testid="bot-customize-profile-form"
            >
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

              <div className="space-y-1.5">
                <Label>{t('editDialog.agentLabel')}</Label>
                {agents.length > 0 ? (
                  <BotOptionSelect
                    ariaLabel={t('editDialog.agentLabel')}
                    value={defaultAgentId}
                    placeholder={hostDefaultLabel}
                    options={agentOptions}
                    onChange={handleAgentChange}
                  />
                ) : (
                  <Input
                    value={defaultAgentId}
                    onChange={(event) => handleAgentChange(event.target.value)}
                    placeholder={t('editDialog.agentPlaceholder')}
                    className="h-8 px-2.5 text-[13px]"
                  />
                )}
                {!defaultAgentId.trim() && resolvedGlobalDefaultAgentName ? (
                  <p className="text-[11px] leading-snug text-muted-foreground">
                    {t('editDialog.hostDefaultHint', {
                      agent: resolvedGlobalDefaultAgentName,
                    })}
                  </p>
                ) : null}
              </div>

              {defaultAgentId.trim() ? (
                <div
                  className="space-y-1.5"
                  data-testid="bot-customize-session-config"
                >
                  <div className="flex items-center justify-between gap-2">
                    <Label>{t('capsule.customizeSessionConfig')}</Label>
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon"
                      className="h-6 w-6"
                      aria-label={t('capsule.customizeRefreshSessionConfig')}
                      onClick={() =>
                        setSessionCatalogReloadToken((count) => count + 1)
                      }
                    >
                      <RefreshCw className="h-3 w-3" aria-hidden="true" />
                    </Button>
                  </div>
                  <CustomRoleSessionControls
                    key={normalizeAgentType(defaultAgentId)}
                    agentId={defaultAgentId}
                    modeId={sessionModeId}
                    values={sessionConfigValues}
                    onModeId={(nextMode) => {
                      userEditedModeRef.current = true;
                      setSessionModeId(nextMode);
                      setSavedNotice(false);
                    }}
                    onValues={(nextValues) => {
                      for (const key of Object.keys(nextValues)) {
                        if (nextValues[key] !== sessionConfigValues[key]) {
                          userEditedConfigKeysRef.current.add(key);
                        }
                      }
                      for (const key of Object.keys(sessionConfigValues)) {
                        if (!(key in nextValues)) {
                          userEditedConfigKeysRef.current.add(key);
                        }
                      }
                      setSessionConfigValues(nextValues);
                      setSavedNotice(false);
                    }}
                    onCatalogChange={setSessionCatalog}
                    reloadToken={sessionCatalogReloadToken}
                  />
                  <p
                    className="text-[11px] leading-snug text-muted-foreground"
                    data-testid="bot-customize-session-config-hint"
                  >
                    {t('capsule.customizeSessionConfigHint')}
                  </p>
                </div>
              ) : null}

              {saveError ? (
                <p
                  role="alert"
                  className="text-xs text-[var(--status-danger-text)]"
                >
                  {saveError}
                </p>
              ) : null}
            </form>

            <section
              className="settings-surface flex flex-col gap-3 rounded-lg p-4"
              data-testid="bot-customize-soul-section"
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex min-w-0 items-center gap-2">
                  <FileText
                    className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
                    aria-hidden="true"
                  />
                  <div className="min-w-0">
                    <h3 className="text-xs font-semibold text-foreground">
                      {t('capsule.customizeSoulTitle')}
                    </h3>
                    <p className="truncate text-2xs text-muted-foreground">
                      {t('capsule.customizeSoulHint')}
                    </p>
                  </div>
                </div>
                <Button
                  type="button"
                  variant="secondary"
                  size="xs"
                  data-testid="bot-customize-soul-toggle"
                  onClick={() => {
                    setSoulExpanded((prev) => !prev);
                    setSoulSavedNotice(false);
                    setSoulSaveError(null);
                  }}
                >
                  {soulExpanded
                    ? t('capsule.customizeSoulCollapse')
                    : t('capsule.customizeSoulEdit')}
                </Button>
              </div>

              {soulExpanded ? (
                <div className="flex flex-col gap-2">
                  {soulFileQuery.isLoading ? (
                    <p className="text-xs text-muted-foreground">
                      {t('common.loading')}
                    </p>
                  ) : (
                    <>
                      <Textarea
                        aria-label={t('capsule.customizeSoulEditorAria')}
                        value={soulDraft}
                        onChange={(event) => {
                          setSoulDraft(event.target.value);
                          setSoulDirty(true);
                          setSoulSavedNotice(false);
                        }}
                        placeholder={t('capsule.customizeSoulPlaceholder')}
                        className="min-h-[140px] font-mono text-xs"
                      />
                      {soulSaveError ? (
                        <p
                          role="alert"
                          className="text-xs text-[var(--status-danger-text)]"
                        >
                          {soulSaveError}
                        </p>
                      ) : null}
                      <div className="flex items-center justify-between gap-2">
                        <div>
                          {soulSavedNotice ? (
                            <span className="inline-flex items-center gap-1 text-xs font-medium text-[var(--status-success-text)]">
                              <Check
                                className="h-3.5 w-3.5"
                                aria-hidden="true"
                              />
                              {t('capsule.customizeSoulSaved')}
                            </span>
                          ) : null}
                        </div>
                        <Button
                          type="button"
                          variant="primary"
                          size="xs"
                          data-testid="bot-customize-soul-save"
                          disabled={saveSoulMutation.isPending || !soulDirty}
                          onClick={() => void handleSaveSoul()}
                        >
                          {saveSoulMutation.isPending
                            ? t('common.saving')
                            : t('capsule.customizeSoulSave')}
                        </Button>
                      </div>
                    </>
                  )}
                </div>
              ) : null}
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
          </>
        ) : (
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
                onJumpToChat={onJumpToChat}
              />
            )}
          </section>
        )}
      </div>
    </div>
  );
}
