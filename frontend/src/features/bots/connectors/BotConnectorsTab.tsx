import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type FormEvent,
} from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import {
  KeyRound,
  Loader2,
  MessageSquare,
  Plug,
  Plus,
  SendHorizontal,
  Shield,
  SlidersHorizontal,
  Trash2,
  X,
} from 'lucide-react';
import type {
  BotConnectorBindingRecord,
  ConnectorOwnerKind,
  WhoCanAskPolicy,
} from 'shared/types';
import { ChatChannelFormDialog } from '@/components/channels/ChatChannelFormDialog';
import {
  channelSummaryFromConfig,
  draftFromChannelConfig,
  emptyChannelDraft,
  kindLabel,
  type ChannelDraft,
} from '@/components/channels/chatChannelModel';
import {
  ConnectorMarketplace,
  type ConnectorMarketplaceCustomAdapter,
} from '@/components/connectors/ConnectorMarketplace';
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
import { Switch } from '@/components/ui/switch';
import { Textarea } from '@/components/ui/textarea';
import { useBackendTransport } from '@/lib/transport';
import { cn } from '@/lib/utils';
import { startGoogleSetup, startGuidedConnectorSetup } from '../api/botV2Api';
import {
  bindingToImChannelView,
  buildBotImChannelBindingConfig,
  buildImChannelPolicyUpsertPayload,
  buildMcpPolicyUpsertPayload,
  deriveImChannelBindingId,
  mcpBindingsToLocalServers,
  normalizeAllowedTools,
  parseAllowedToolsInput,
  prepareBotMcpBindingPayload,
  readImChannelPolicy,
  readMcpTransportLabel,
  type BotImChannelView,
} from './botConnectorAdapters';
import { BotQuickConnectSection } from './BotQuickConnectSection';
import type { GuidedConnectorProviderId } from './guidedConnectorProviders';
import {
  WHO_CAN_ASK_POLICY_OPTIONS,
  parseConnectorTokenList,
  useBotConnectorBindings,
  useDeleteConnectorBinding,
  useSaveConnectorAccount,
  useUpsertConnectorBinding,
} from './useBotConnectors';

function resolveBotImChannelId(channel: BotImChannelView): string {
  const explicit =
    (typeof channel.config.channel_id === 'string' &&
      channel.config.channel_id.trim()) ||
    (typeof channel.config.channelId === 'string' &&
      channel.config.channelId.trim()) ||
    '';
  return (
    explicit || `bot-im:${channel.binding.ownerId}:${channel.binding.bindingId}`
  );
}

export interface BotConnectorsTabProps {
  botId: string;
  botName?: string;
  ownerKind?: ConnectorOwnerKind;
  showMcpSection?: boolean;
  onJumpToChat?: () => void;
}

interface ImPolicyDraft {
  bindingId: string;
  policy: WhoCanAskPolicy;
  ownerIdsText: string;
  allowlistText: string;
}

export function BotConnectorsTab({
  botId,
  botName,
  ownerKind = 'bot',
  showMcpSection = true,
  onJumpToChat,
}: BotConnectorsTabProps) {
  const { t } = useTranslation('bots');
  const { t: tSettings } = useTranslation('settings');
  const transport = useBackendTransport();
  const queryClient = useQueryClient();
  const [launchingProvider, setLaunchingProvider] =
    useState<GuidedConnectorProviderId | null>(null);
  const [guidedLaunchError, setGuidedLaunchError] = useState<string | null>(
    null
  );
  const {
    data: bindings = [],
    isLoading: loadingBindings,
    error: bindingsError,
  } = useBotConnectorBindings(botId, ownerKind);
  const upsertBinding = useUpsertConnectorBinding();
  const deleteBinding = useDeleteConnectorBinding();
  const saveAccount = useSaveConnectorAccount();

  const [channelDialogOpen, setChannelDialogOpen] = useState(false);
  const [editingChannel, setEditingChannel] = useState<BotImChannelView | null>(
    null
  );
  const [channelDraft, setChannelDraft] = useState<ChannelDraft>(() =>
    emptyChannelDraft()
  );
  const [channelHasToken, setChannelHasToken] = useState(false);
  const [removeExistingSecret, setRemoveExistingSecret] = useState(false);
  const [channelFormError, setChannelFormError] = useState<string | null>(null);
  const [savingChannel, setSavingChannel] = useState(false);
  const [weixinQrOpen, setWeixinQrOpen] = useState(false);
  const [weixinQrImage, setWeixinQrImage] = useState<string | null>(null);
  const [weixinQrId, setWeixinQrId] = useState<string | null>(null);
  const [weixinQrStatus, setWeixinQrStatus] = useState('idle');
  const weixinQrRequestSeqRef = useRef(0);
  const [pendingDelete, setPendingDelete] =
    useState<BotConnectorBindingRecord | null>(null);

  const [defaultNewMcpInheritable, setDefaultNewMcpInheritable] =
    useState(false);
  const [expandedMcpBindingId, setExpandedMcpBindingId] = useState<
    string | null
  >(null);
  const [mcpToolDrafts, setMcpToolDrafts] = useState<Record<string, string>>(
    {}
  );

  const [expandedImBindingId, setExpandedImBindingId] = useState<string | null>(
    null
  );
  const [imPolicyDraft, setImPolicyDraft] = useState<ImPolicyDraft | null>(
    null
  );

  useEffect(() => {
    weixinQrRequestSeqRef.current += 1;
    setPendingDelete(null);
    setEditingChannel(null);
    setChannelDialogOpen(false);
    setChannelFormError(null);
    setWeixinQrOpen(false);
    setWeixinQrImage(null);
    setWeixinQrId(null);
    setWeixinQrStatus('idle');
    setDefaultNewMcpInheritable(false);
    setExpandedMcpBindingId(null);
    setMcpToolDrafts({});
    setExpandedImBindingId(null);
    setImPolicyDraft(null);
    setLaunchingProvider(null);
    setGuidedLaunchError(null);
  }, [botId]);

  useEffect(() => {
    if (
      !weixinQrOpen ||
      !weixinQrId ||
      !editingChannel ||
      weixinQrStatus !== 'waiting'
    ) {
      return;
    }
    let cancelled = false;
    const channelId = resolveBotImChannelId(editingChannel);
    const timer = window.setInterval(() => {
      void transport
        .call('weixin_check_qrcode', {
          request: { channel_id: channelId, qrcode: weixinQrId },
        })
        .then((rawResult) => {
          const result = rawResult as {
            status?: string;
            bot_token?: string | null;
            token?: string | null;
            base_url?: string | null;
            baseUrl?: string | null;
          } | null;
          if (cancelled || !result) return;
          if (result.status === 'confirmed') {
            const confirmedToken =
              (typeof result.bot_token === 'string' &&
                result.bot_token.trim()) ||
              (typeof result.token === 'string' && result.token.trim()) ||
              '';
            const confirmedBaseUrl =
              (typeof result.base_url === 'string' && result.base_url.trim()) ||
              (typeof result.baseUrl === 'string' && result.baseUrl.trim()) ||
              '';
            if (confirmedToken || confirmedBaseUrl) {
              setChannelDraft((prev) => ({
                ...prev,
                ...(confirmedToken ? { token: confirmedToken } : {}),
                ...(confirmedBaseUrl ? { base_url: confirmedBaseUrl } : {}),
              }));
            }
            setChannelHasToken(true);
            setRemoveExistingSecret(false);
            setWeixinQrStatus('confirmed');
            setWeixinQrOpen(false);
          } else if (result.status === 'expired') {
            setWeixinQrStatus('expired');
          }
        })
        .catch(() => undefined);
    }, 2000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [editingChannel, transport, weixinQrId, weixinQrOpen, weixinQrStatus]);

  const handleOpenWeixinQr = useCallback(() => {
    const requestSeq = ++weixinQrRequestSeqRef.current;
    setWeixinQrOpen(true);
    setWeixinQrImage(null);
    setWeixinQrId(null);
    setWeixinQrStatus('loading');
    void (async () => {
      try {
        const qr = (await transport.call('weixin_get_qrcode', {})) as {
          qrcode_id?: string;
          qrcode_url?: string;
          qrcode_img_content?: string;
        } | null;
        if (weixinQrRequestSeqRef.current !== requestSeq) return;
        const qrcodeId = qr?.qrcode_id ?? '';
        const imgContent = qr?.qrcode_img_content ?? '';
        setWeixinQrId(qrcodeId);
        if (imgContent.startsWith('data:')) {
          setWeixinQrImage(imgContent);
        } else {
          const QRCode = (await import('qrcode')).default;
          const dataUrl = await QRCode.toDataURL(
            qr?.qrcode_url || imgContent || qrcodeId,
            { margin: 1, width: 220 }
          );
          if (weixinQrRequestSeqRef.current !== requestSeq) return;
          setWeixinQrImage(dataUrl);
        }
        setWeixinQrStatus('waiting');
      } catch {
        if (weixinQrRequestSeqRef.current !== requestSeq) return;
        setWeixinQrStatus('error');
      }
    })();
  }, [transport]);

  const mcpBindings = useMemo(
    () => bindings.filter((b) => b.connectorKind === 'mcp_server'),
    [bindings]
  );

  const imChannels = useMemo(
    () =>
      bindings
        .filter((b) => b.connectorKind === 'im_channel')
        .map(bindingToImChannelView),
    [bindings]
  );

  const botInstalledMcpServers = useMemo(
    () => mcpBindingsToLocalServers(mcpBindings),
    [mcpBindings]
  );

  const botMcpAdapter = useMemo<ConnectorMarketplaceCustomAdapter>(
    () => ({
      hideAgentTargetSelector: true,
      scopeNotice: t('connectors.botMcpScopeNotice'),
      installServer: async ({
        entry,
        option,
        parameterValues,
        resolvedSpec,
      }) => {
        const existing = mcpBindings.find(
          (b) => b.bindingId.toLowerCase() === entry.serverId.toLowerCase()
        );
        const prepared = prepareBotMcpBindingPayload({
          serverId: existing?.bindingId ?? entry.serverId,
          spec: resolvedSpec,
          entry,
          option,
          parameterValues,
        });

        let accountId = existing?.accountId ?? null;
        if (prepared.secretPayload) {
          const savedAccount = await saveAccount.mutateAsync({
            id: accountId,
            provider: `mcp:${prepared.bindingId}`,
            label: `${botName || botId} · ${entry.name}`,
            authKind: 'api_key',
            secretPayload: prepared.secretPayload,
          });
          accountId = savedAccount.id;
        }

        const upserted = await upsertBinding.mutateAsync({
          ownerKind,
          ownerId: botId,
          bindingId: prepared.bindingId,
          connectorKind: 'mcp_server',
          accountId,
          configJson: prepared.configJson,
          allowedTools: existing?.allowedTools ?? [],
          inheritableByWorkers:
            existing?.inheritableByWorkers ?? defaultNewMcpInheritable,
          whoCanAsk: null,
          enabled: existing?.enabled ?? true,
        });

        setExpandedMcpBindingId(upserted.bindingId);

        const nextBindings = [
          ...mcpBindings.filter((b) => b.bindingId !== upserted.bindingId),
          upserted,
        ];
        return mcpBindingsToLocalServers(nextBindings);
      },
      upsertCustomServer: async ({ serverId, spec }) => {
        const existing = mcpBindings.find(
          (b) => b.bindingId.toLowerCase() === serverId.toLowerCase()
        );
        const prepared = prepareBotMcpBindingPayload({
          serverId: existing?.bindingId ?? serverId,
          spec,
        });

        let accountId = existing?.accountId ?? null;
        if (prepared.secretPayload) {
          const savedAccount = await saveAccount.mutateAsync({
            id: accountId,
            provider: `mcp:${prepared.bindingId}`,
            label: `${botName || botId} · ${prepared.bindingId}`,
            authKind: 'api_key',
            secretPayload: prepared.secretPayload,
          });
          accountId = savedAccount.id;
        }

        const upserted = await upsertBinding.mutateAsync({
          ownerKind,
          ownerId: botId,
          bindingId: prepared.bindingId,
          connectorKind: 'mcp_server',
          accountId,
          configJson: prepared.configJson,
          allowedTools: existing?.allowedTools ?? [],
          inheritableByWorkers:
            existing?.inheritableByWorkers ?? defaultNewMcpInheritable,
          whoCanAsk: null,
          enabled: existing?.enabled ?? true,
        });

        setExpandedMcpBindingId(upserted.bindingId);

        const nextBindings = [
          ...mcpBindings.filter((b) => b.bindingId !== upserted.bindingId),
          upserted,
        ];
        return mcpBindingsToLocalServers(nextBindings);
      },
      uninstallServer: async (serverId) => {
        const target = mcpBindings.find(
          (b) => b.bindingId.toLowerCase() === serverId.toLowerCase()
        );
        const targetBindingId = target?.bindingId ?? serverId;
        await deleteBinding.mutateAsync({
          ownerKind,
          ownerId: botId,
          bindingId: targetBindingId,
        });
        setExpandedMcpBindingId((prev) =>
          prev === targetBindingId ? null : prev
        );
        const nextBindings = mcpBindings.filter(
          (b) => b.bindingId !== targetBindingId
        );
        return mcpBindingsToLocalServers(nextBindings);
      },
    }),
    [
      botId,
      botName,
      defaultNewMcpInheritable,
      deleteBinding,
      mcpBindings,
      ownerKind,
      saveAccount,
      t,
      upsertBinding,
    ]
  );

  const openCreateChannel = useCallback(() => {
    setEditingChannel(null);
    setChannelDraft(emptyChannelDraft());
    setChannelHasToken(false);
    setRemoveExistingSecret(false);
    setChannelFormError(null);
    setChannelDialogOpen(true);
  }, []);

  const openEditChannel = useCallback((channel: BotImChannelView) => {
    setEditingChannel(channel);
    const bindingPolicy = channel.binding.whoCanAsk?.policy;
    const bindingAllowlist = normalizeAllowedTools(
      channel.binding.whoCanAsk?.allowlist ?? []
    );
    let hydratedConfig: Record<string, unknown> = channel.config;
    if (bindingAllowlist.length > 0) {
      hydratedConfig = {
        ...channel.config,
        authorized_senders: bindingAllowlist,
      };
    } else if (bindingPolicy === 'open' || bindingPolicy === 'owner_only') {
      const rest = { ...channel.config };
      delete rest.authorized_senders;
      hydratedConfig = rest;
    }
    setChannelDraft(
      draftFromChannelConfig({
        name: channel.name,
        kind: channel.kind,
        enabled: channel.enabled,
        config: hydratedConfig,
      })
    );
    setChannelHasToken(channel.hasToken);
    setRemoveExistingSecret(false);
    setChannelFormError(null);
    setChannelDialogOpen(true);
  }, []);

  const updateChannelDraft = useCallback((patch: Partial<ChannelDraft>) => {
    setChannelDraft((prev) => ({ ...prev, ...patch }));
    setChannelFormError(null);
  }, []);

  const handleSaveChannel = useCallback(async () => {
    if (!channelDraft.name.trim()) {
      setChannelFormError(tSettings('chatChannels.nameRequired'));
      return;
    }

    setSavingChannel(true);
    setChannelFormError(null);
    try {
      const existingBinding = editingChannel?.binding ?? null;
      const existingIds = new Set(bindings.map((b) => b.bindingId));
      const bindingId =
        existingBinding?.bindingId ??
        deriveImChannelBindingId(
          channelDraft.kind,
          channelDraft.name,
          existingIds
        );

      let accountId = removeExistingSecret
        ? null
        : (existingBinding?.accountId ?? null);

      const trimmedToken = channelDraft.token.trim();
      if (trimmedToken) {
        const authKind =
          channelDraft.kind === 'feishu' ? 'app_secret' : 'bot_token';
        const savedAccount = await saveAccount.mutateAsync({
          id: accountId,
          provider: channelDraft.kind,
          label: `${botName || botId} · ${channelDraft.name.trim()}`,
          authKind,
          secretPayload: { token: trimmedToken },
        });
        accountId = savedAccount.id;
      }

      const { configJson, whoCanAsk } = buildBotImChannelBindingConfig(
        channelDraft,
        existingBinding
      );

      await upsertBinding.mutateAsync({
        ownerKind,
        ownerId: botId,
        bindingId,
        connectorKind: 'im_channel',
        accountId,
        configJson,
        allowedTools: existingBinding?.allowedTools ?? [],
        inheritableByWorkers: existingBinding?.inheritableByWorkers ?? false,
        whoCanAsk,
        enabled: channelDraft.enabled,
      });
      setChannelDialogOpen(false);
    } catch (error) {
      setChannelFormError(
        error instanceof Error ? error.message : t('connectors.actionError')
      );
    } finally {
      setSavingChannel(false);
    }
  }, [
    bindings,
    botId,
    botName,
    channelDraft,
    editingChannel,
    ownerKind,
    removeExistingSecret,
    saveAccount,
    t,
    tSettings,
    upsertBinding,
  ]);

  const handleToggleEnabled = useCallback(
    (binding: BotConnectorBindingRecord, enabled: boolean) => {
      upsertBinding.mutate({
        ownerKind: binding.ownerKind,
        ownerId: binding.ownerId,
        bindingId: binding.bindingId,
        connectorKind: binding.connectorKind,
        accountId: binding.accountId,
        configJson: binding.configJson,
        allowedTools: binding.allowedTools,
        inheritableByWorkers: binding.inheritableByWorkers,
        whoCanAsk: binding.whoCanAsk,
        enabled,
      });
    },
    [upsertBinding]
  );

  const handleUpdateMcpPolicy = useCallback(
    (
      binding: BotConnectorBindingRecord,
      patch: { inheritableByWorkers?: boolean; allowedTools?: string[] }
    ) => {
      upsertBinding.mutate(buildMcpPolicyUpsertPayload(binding, patch));
    },
    [upsertBinding]
  );

  const handleAddMcpTools = useCallback(
    (binding: BotConnectorBindingRecord, event?: FormEvent) => {
      event?.preventDefault();
      const raw = mcpToolDrafts[binding.bindingId] ?? '';
      const additions = parseAllowedToolsInput(raw);
      if (additions.length === 0) return;
      const merged = normalizeAllowedTools([
        ...binding.allowedTools,
        ...additions,
      ]);
      setMcpToolDrafts((prev) => ({ ...prev, [binding.bindingId]: '' }));
      if (
        merged.length === binding.allowedTools.length &&
        merged.every((tool, idx) => tool === binding.allowedTools[idx])
      ) {
        return;
      }
      handleUpdateMcpPolicy(binding, { allowedTools: merged });
    },
    [handleUpdateMcpPolicy, mcpToolDrafts]
  );

  const handleRemoveMcpTool = useCallback(
    (binding: BotConnectorBindingRecord, toolToRemove: string) => {
      const nextTools = binding.allowedTools.filter(
        (tool) => tool !== toolToRemove
      );
      handleUpdateMcpPolicy(binding, { allowedTools: nextTools });
    },
    [handleUpdateMcpPolicy]
  );

  const toggleImPolicyPanel = useCallback(
    (channel: BotImChannelView) => {
      if (expandedImBindingId === channel.binding.bindingId) {
        setExpandedImBindingId(null);
        setImPolicyDraft(null);
        return;
      }
      const current = readImChannelPolicy(channel.binding);
      setExpandedImBindingId(channel.binding.bindingId);
      setImPolicyDraft({
        bindingId: channel.binding.bindingId,
        policy: current.policy,
        ownerIdsText: current.ownerIds.join('\n'),
        allowlistText: current.allowlist.join('\n'),
      });
    },
    [expandedImBindingId]
  );

  const handleSaveImPolicy = useCallback(
    async (binding: BotConnectorBindingRecord) => {
      if (!imPolicyDraft || imPolicyDraft.bindingId !== binding.bindingId) {
        return;
      }
      const payload = buildImChannelPolicyUpsertPayload(binding, {
        policy: imPolicyDraft.policy,
        ownerIds: parseConnectorTokenList(imPolicyDraft.ownerIdsText),
        allowlist: parseConnectorTokenList(imPolicyDraft.allowlistText),
      });
      await upsertBinding.mutateAsync(payload);
      setExpandedImBindingId(null);
      setImPolicyDraft(null);
    },
    [imPolicyDraft, upsertBinding]
  );

  const handleConfirmDelete = async () => {
    if (!pendingDelete) return;
    try {
      await deleteBinding.mutateAsync({
        ownerKind: pendingDelete.ownerKind,
        ownerId: pendingDelete.ownerId,
        bindingId: pendingDelete.bindingId,
      });
      if (expandedMcpBindingId === pendingDelete.bindingId) {
        setExpandedMcpBindingId(null);
      }
      if (expandedImBindingId === pendingDelete.bindingId) {
        setExpandedImBindingId(null);
        setImPolicyDraft(null);
      }
      setPendingDelete(null);
    } catch {
      // Error surfaced via deleteBinding.error alert.
    }
  };

  const handleLaunchGuidedConnector = useCallback(
    async (providerId: GuidedConnectorProviderId) => {
      setLaunchingProvider(providerId);
      setGuidedLaunchError(null);
      try {
        if (providerId === 'google') {
          const snapshot = await startGoogleSetup(transport, { botId });
          queryClient.setQueryData(['bot_v2', 'google_setup', botId], snapshot);
          await queryClient.invalidateQueries({
            queryKey: ['bot_v2', 'google_setup', botId],
          });
        } else {
          await startGuidedConnectorSetup(transport, {
            botId,
            provider: providerId,
          });
          await queryClient.invalidateQueries({
            queryKey: ['bot_v2', 'connector_offers', botId],
          });
        }
        onJumpToChat?.();
      } catch (err) {
        setGuidedLaunchError(
          err instanceof Error ? err.message : t('connectors.actionError')
        );
      } finally {
        setLaunchingProvider(null);
      }
    },
    [botId, onJumpToChat, queryClient, t, transport]
  );

  const actionError = upsertBinding.error ?? deleteBinding.error;

  return (
    <div className="flex flex-col gap-4" data-testid="bot-connectors-tab">
      {(bindingsError || actionError) && (
        <div
          role="alert"
          className="rounded-md border border-[var(--border-subtle)] bg-[hsl(var(--destructive)/0.1)] px-3 py-2 text-xs text-[var(--status-danger-text)]"
        >
          {actionError instanceof Error
            ? actionError.message
            : bindingsError instanceof Error
              ? bindingsError.message
              : t('connectors.actionError')}
        </div>
      )}

      {loadingBindings ? (
        <div className="settings-surface rounded-lg px-3.5 py-5 text-center text-xs text-muted-foreground">
          {t('connectors.loading')}
        </div>
      ) : (
        <>
          {/* Messaging Channels (Bot-scoped, reusing project ChatChannel form) */}
          <section
            aria-label={t('connectors.section.im.title')}
            data-testid="bot-connectors-channels-section"
            className="settings-surface flex flex-col gap-3 rounded-lg p-3.5"
          >
            <div className="flex items-center justify-between gap-2">
              <div className="flex min-w-0 items-center gap-2">
                <MessageSquare
                  className="h-3.5 w-3.5 text-muted-foreground"
                  aria-hidden="true"
                />
                <h4 className="truncate text-xs font-medium text-foreground">
                  {t('connectors.section.im.title')}
                </h4>
                {imChannels.length > 0 ? (
                  <span className="font-mono text-2xs tabular-nums text-muted-foreground">
                    {imChannels.length}
                  </span>
                ) : null}
              </div>
              <Button
                type="button"
                variant="secondary"
                size="xs"
                onClick={openCreateChannel}
              >
                <Plus className="h-3 w-3" aria-hidden="true" />
                {tSettings('chatChannels.newChannel')}
              </Button>
            </div>

            {imChannels.length === 0 ? (
              <div className="flex flex-col items-center justify-center gap-1.5 rounded-lg border border-dashed border-[var(--border-subtle)] px-4 py-6 text-center">
                <SendHorizontal
                  className="h-6 w-6 text-muted-foreground/50"
                  aria-hidden="true"
                />
                <p className="text-xs font-medium text-foreground">
                  {t('connectors.emptyChannelsTitle')}
                </p>
                <p className="max-w-sm text-2xs text-muted-foreground">
                  {t('connectors.emptyChannelsHint')}
                </p>
              </div>
            ) : (
              <div className="space-y-1.5">
                {imChannels.map((channel) => {
                  const activePolicy =
                    channel.binding.whoCanAsk?.policy ?? 'owner_only';
                  const allowlistCount =
                    channel.binding.whoCanAsk?.allowlist?.length ?? 0;
                  const policyLabel = t(
                    `connectors.whoCanAsk.${activePolicy}.label`
                  );
                  const policySummary =
                    (activePolicy === 'allowlist' ||
                      activePolicy === 'allowlist_with_approval') &&
                    allowlistCount > 0
                      ? t('connectors.binding.whoCanAskWithCount', {
                          policy: policyLabel,
                          count: allowlistCount,
                        })
                      : policyLabel;
                  const isPolicyOpen =
                    expandedImBindingId === channel.binding.bindingId &&
                    imPolicyDraft?.bindingId === channel.binding.bindingId;

                  return (
                    <div
                      key={channel.binding.bindingId}
                      data-testid={`im-channel-row-${channel.binding.bindingId}`}
                      className="rounded-md border border-transparent transition-colors"
                    >
                      <div className="group flex items-center gap-2 rounded-md px-2.5 py-2 transition-colors hover:bg-[var(--surface-control-hover)]">
                        <button
                          type="button"
                          onClick={() => openEditChannel(channel)}
                          className="min-w-0 flex-1 text-left"
                        >
                          <div className="flex flex-wrap items-center gap-1.5">
                            <span className="truncate text-sm font-medium text-foreground">
                              {channel.name}
                            </span>
                            <span className="settings-status-pill-neutral shrink-0 px-1.5 py-0.5 text-[10px] font-medium">
                              {kindLabel(channel.kind, tSettings)}
                            </span>
                            <span className="settings-status-pill-neutral shrink-0 px-1.5 py-0.5 text-[10px] font-medium">
                              {policySummary}
                            </span>
                            {channel.hasToken ? (
                              <span className="inline-flex shrink-0 items-center gap-1 text-[10px] text-muted-foreground">
                                <KeyRound
                                  className="h-3 w-3"
                                  aria-hidden="true"
                                />
                                {tSettings('chatChannels.secretBadge')}
                              </span>
                            ) : null}
                          </div>
                          <div className="mt-0.5 truncate text-xs text-muted-foreground">
                            {channelSummaryFromConfig(
                              channel.kind,
                              channel.config,
                              tSettings
                            )}
                          </div>
                        </button>

                        <Button
                          type="button"
                          variant="ghost"
                          size="sm"
                          className={cn(
                            'h-8 w-8 shrink-0 p-0 text-muted-foreground hover:text-foreground',
                            isPolicyOpen &&
                              'bg-[var(--surface-control-hover)] text-foreground'
                          )}
                          onClick={() => toggleImPolicyPanel(channel)}
                          aria-expanded={isPolicyOpen}
                          aria-label={t('connectors.policy.configureImAria', {
                            name: channel.name,
                            defaultValue:
                              'Configure access policy for {{name}}',
                          })}
                          title={t('connectors.whoCanAsk.label')}
                        >
                          <Shield className="h-3.5 w-3.5" aria-hidden="true" />
                        </Button>
                        <Switch
                          className="settings-switch shrink-0"
                          checked={channel.enabled}
                          onCheckedChange={(checked: boolean) =>
                            handleToggleEnabled(channel.binding, checked)
                          }
                          aria-label={
                            channel.enabled
                              ? tSettings('chatChannels.disableChannel')
                              : tSettings('chatChannels.enableChannel')
                          }
                        />
                        <Button
                          type="button"
                          variant="ghost"
                          size="sm"
                          className="h-8 w-8 shrink-0 p-0 text-muted-foreground hover:text-destructive"
                          onClick={() => setPendingDelete(channel.binding)}
                          title={tSettings('chatChannels.deleteChannel')}
                          aria-label={t('connectors.binding.deleteAria', {
                            id: channel.name,
                          })}
                        >
                          <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                        </Button>
                      </div>

                      {isPolicyOpen && imPolicyDraft ? (
                        <div
                          data-testid={`im-policy-panel-${channel.binding.bindingId}`}
                          className="mt-1 space-y-3 rounded-md border border-[var(--border-subtle)] bg-[var(--surface-control-solid)] p-3"
                        >
                          <div className="space-y-1.5">
                            <Label className="text-xs font-medium text-foreground">
                              {t('connectors.whoCanAsk.label')}
                            </Label>
                            <div
                              role="radiogroup"
                              aria-label={t('connectors.whoCanAsk.label')}
                              className="grid grid-cols-1 gap-1.5 sm:grid-cols-2"
                            >
                              {WHO_CAN_ASK_POLICY_OPTIONS.map((option) => {
                                const selected =
                                  imPolicyDraft.policy === option.value;
                                return (
                                  <button
                                    key={option.value}
                                    type="button"
                                    role="radio"
                                    aria-checked={selected}
                                    aria-label={t(option.labelKey)}
                                    onClick={() =>
                                      setImPolicyDraft((prev) =>
                                        prev
                                          ? { ...prev, policy: option.value }
                                          : prev
                                      )
                                    }
                                    className={cn(
                                      'flex flex-col items-start gap-0.5 rounded-md border px-2.5 py-2 text-left transition-colors',
                                      selected
                                        ? 'border-[var(--border-strong)] bg-[var(--surface-control-hover)] text-foreground'
                                        : 'border-[var(--border-subtle)] bg-transparent text-muted-foreground hover:bg-[var(--surface-control-hover)] hover:text-foreground'
                                    )}
                                  >
                                    <span className="text-xs font-medium text-foreground">
                                      {t(option.labelKey)}
                                    </span>
                                    <span className="text-2xs leading-snug text-muted-foreground">
                                      {t(option.descriptionKey)}
                                    </span>
                                  </button>
                                );
                              })}
                            </div>
                          </div>

                          {imPolicyDraft.policy !== 'open' ? (
                            <div className="space-y-1.5">
                              <Label
                                htmlFor={`im-owner-ids-${channel.binding.bindingId}`}
                                className="text-xs"
                              >
                                {t('connectors.whoCanAsk.ownerIdsLabel', {
                                  defaultValue: 'Owner sender IDs',
                                })}
                              </Label>
                              <Textarea
                                id={`im-owner-ids-${channel.binding.bindingId}`}
                                rows={2}
                                value={imPolicyDraft.ownerIdsText}
                                onChange={(event) =>
                                  setImPolicyDraft((prev) =>
                                    prev
                                      ? {
                                          ...prev,
                                          ownerIdsText: event.target.value,
                                        }
                                      : prev
                                  )
                                }
                                placeholder={t(
                                  'connectors.whoCanAsk.ownerIdsPlaceholder',
                                  {
                                    defaultValue:
                                      'One owner user ID per line or comma-separated',
                                  }
                                )}
                                className="font-mono text-xs"
                              />
                              <p className="text-2xs text-muted-foreground">
                                {t('connectors.whoCanAsk.ownerIdsHint', {
                                  defaultValue:
                                    'Verified owner IDs allowed to control this bot and approve requests.',
                                })}
                              </p>
                            </div>
                          ) : null}

                          {imPolicyDraft.policy === 'allowlist' ||
                          imPolicyDraft.policy === 'allowlist_with_approval' ? (
                            <div className="space-y-1.5">
                              <Label
                                htmlFor={`im-allowlist-${channel.binding.bindingId}`}
                                className="text-xs"
                              >
                                {t('connectors.whoCanAsk.allowlistInputLabel')}
                              </Label>
                              <Textarea
                                id={`im-allowlist-${channel.binding.bindingId}`}
                                rows={2}
                                value={imPolicyDraft.allowlistText}
                                onChange={(event) =>
                                  setImPolicyDraft((prev) =>
                                    prev
                                      ? {
                                          ...prev,
                                          allowlistText: event.target.value,
                                        }
                                      : prev
                                  )
                                }
                                placeholder={t(
                                  'connectors.whoCanAsk.allowlistPlaceholder'
                                )}
                                className="font-mono text-xs"
                              />
                              <p className="text-2xs text-muted-foreground">
                                {t('connectors.whoCanAsk.allowlistHint')}
                              </p>
                            </div>
                          ) : null}

                          <div className="flex items-center justify-end gap-2 pt-1">
                            <Button
                              type="button"
                              variant="secondary"
                              size="xs"
                              onClick={() => {
                                setExpandedImBindingId(null);
                                setImPolicyDraft(null);
                              }}
                            >
                              {t('common.cancel')}
                            </Button>
                            <Button
                              type="button"
                              size="xs"
                              disabled={upsertBinding.isPending}
                              onClick={() =>
                                void handleSaveImPolicy(channel.binding)
                              }
                            >
                              {upsertBinding.isPending
                                ? t('common.saving')
                                : t('connectors.policy.savePolicy', {
                                    defaultValue: 'Save policy',
                                  })}
                            </Button>
                          </div>
                        </div>
                      ) : null}
                    </div>
                  );
                })}
              </div>
            )}
          </section>

          {/* Connectors (Bot-scoped, reusing project Connector Marketplace) */}
          {showMcpSection ? (
            <section
              aria-label={t('connectors.section.mcp.title')}
              data-testid="bot-connectors-mcp-section"
              className="settings-surface flex flex-col gap-3 rounded-lg p-3.5"
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex min-w-0 items-center gap-2">
                  <Plug
                    className="h-3.5 w-3.5 text-muted-foreground"
                    aria-hidden="true"
                  />
                  <h4 className="truncate text-xs font-medium text-foreground">
                    {t('connectors.section.mcp.title')}
                  </h4>
                  {mcpBindings.length > 0 ? (
                    <span className="font-mono text-2xs tabular-nums text-muted-foreground">
                      {mcpBindings.length}
                    </span>
                  ) : null}
                </div>

                <div className="flex items-center gap-2">
                  <Label
                    htmlFor="bot-mcp-default-inherit"
                    className="cursor-pointer text-2xs font-normal text-muted-foreground"
                  >
                    {t('connectors.policy.defaultInheritWorkers', {
                      defaultValue: 'Share new with workers',
                    })}
                  </Label>
                  <Switch
                    id="bot-mcp-default-inherit"
                    className="settings-switch scale-75"
                    checked={defaultNewMcpInheritable}
                    onCheckedChange={setDefaultNewMcpInheritable}
                  />
                </div>
              </div>

              {mcpBindings.length > 0 ? (
                <div
                  className="space-y-1.5"
                  data-testid="bot-configured-mcp-list"
                >
                  {mcpBindings.map((binding) => {
                    const cfg =
                      binding.configJson &&
                      typeof binding.configJson === 'object' &&
                      !Array.isArray(binding.configJson)
                        ? (binding.configJson as Record<string, unknown>)
                        : {};
                    const label =
                      typeof cfg.displayName === 'string' &&
                      cfg.displayName.trim()
                        ? cfg.displayName.trim()
                        : binding.bindingId;
                    const transport = readMcpTransportLabel(binding.configJson);
                    const isExpanded =
                      expandedMcpBindingId === binding.bindingId;
                    const toolDraft = mcpToolDrafts[binding.bindingId] ?? '';

                    return (
                      <div
                        key={binding.bindingId}
                        data-testid={`mcp-binding-row-${binding.bindingId}`}
                        className="rounded-md border border-[var(--border-subtle)] bg-[var(--surface-control-solid)]"
                      >
                        <div className="flex items-center gap-2 px-2.5 py-2">
                          <button
                            type="button"
                            onClick={() =>
                              setExpandedMcpBindingId((prev) =>
                                prev === binding.bindingId
                                  ? null
                                  : binding.bindingId
                              )
                            }
                            className="min-w-0 flex-1 text-left"
                          >
                            <div className="flex flex-wrap items-center gap-1.5">
                              <span className="truncate text-xs font-medium text-foreground">
                                {label}
                              </span>
                              {transport ? (
                                <span className="settings-status-pill-neutral shrink-0 px-1.5 py-0.5 font-mono text-[10px]">
                                  {transport}
                                </span>
                              ) : null}
                              <span className="settings-status-pill-neutral shrink-0 px-1.5 py-0.5 text-[10px] font-medium">
                                {binding.inheritableByWorkers
                                  ? t('connectors.binding.workersInheritable')
                                  : t('connectors.binding.coordinatorOnly')}
                              </span>
                            </div>
                            <div className="mt-0.5 truncate text-2xs text-muted-foreground">
                              {binding.allowedTools.length > 0
                                ? t('connectors.binding.toolsLabel', {
                                    tools: binding.allowedTools.join(', '),
                                  })
                                : t('connectors.binding.allToolsAllowed', {
                                    defaultValue: 'All tools allowed',
                                  })}
                            </div>
                          </button>

                          <Button
                            type="button"
                            variant="ghost"
                            size="sm"
                            className={cn(
                              'h-7 w-7 shrink-0 p-0 text-muted-foreground hover:text-foreground',
                              isExpanded &&
                                'bg-[var(--surface-control-hover)] text-foreground'
                            )}
                            onClick={() =>
                              setExpandedMcpBindingId((prev) =>
                                prev === binding.bindingId
                                  ? null
                                  : binding.bindingId
                              )
                            }
                            aria-expanded={isExpanded}
                            aria-label={t(
                              'connectors.policy.configureMcpAria',
                              {
                                id: binding.bindingId,
                                defaultValue: 'Configure policy for {{id}}',
                              }
                            )}
                            title={t('connectors.binding.edit')}
                          >
                            <SlidersHorizontal
                              className="h-3.5 w-3.5"
                              aria-hidden="true"
                            />
                          </Button>
                          <Switch
                            className="settings-switch scale-75 shrink-0"
                            checked={binding.enabled}
                            onCheckedChange={(checked: boolean) =>
                              handleToggleEnabled(binding, checked)
                            }
                            aria-label={t('connectors.binding.toggleAria', {
                              id: binding.bindingId,
                            })}
                          />
                          <button
                            type="button"
                            onClick={() => setPendingDelete(binding)}
                            aria-label={t('connectors.binding.deleteAria', {
                              id: binding.bindingId,
                            })}
                            className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-muted-foreground transition-colors hover:text-destructive"
                          >
                            <Trash2
                              className="h-3.5 w-3.5"
                              aria-hidden="true"
                            />
                          </button>
                        </div>

                        {isExpanded ? (
                          <div
                            data-testid={`mcp-policy-panel-${binding.bindingId}`}
                            className="space-y-3 border-t border-[var(--border-subtle)] px-3 py-2.5"
                          >
                            <div className="flex items-start justify-between gap-3">
                              <div className="space-y-0.5">
                                <Label
                                  htmlFor={`mcp-inherit-${binding.bindingId}`}
                                  className="text-xs font-medium text-foreground"
                                >
                                  {t('connectors.dialog.inheritableLabel')}
                                </Label>
                                <p className="text-2xs text-muted-foreground">
                                  {t('connectors.dialog.inheritableHint')}
                                </p>
                              </div>
                              <Switch
                                id={`mcp-inherit-${binding.bindingId}`}
                                className="settings-switch shrink-0"
                                checked={binding.inheritableByWorkers}
                                onCheckedChange={(checked: boolean) =>
                                  handleUpdateMcpPolicy(binding, {
                                    inheritableByWorkers: checked,
                                  })
                                }
                              />
                            </div>

                            <div className="space-y-1.5">
                              <div className="flex items-center justify-between gap-2">
                                <Label
                                  htmlFor={`mcp-tools-input-${binding.bindingId}`}
                                  className="text-xs font-medium text-foreground"
                                >
                                  {t('connectors.dialog.allowedToolsLabel')}
                                </Label>
                                {binding.allowedTools.length > 0 ? (
                                  <Button
                                    type="button"
                                    variant="ghost"
                                    size="xs"
                                    className="h-6 px-1.5 text-2xs text-muted-foreground hover:text-foreground"
                                    onClick={() =>
                                      handleUpdateMcpPolicy(binding, {
                                        allowedTools: [],
                                      })
                                    }
                                  >
                                    {t('connectors.policy.clearTools', {
                                      defaultValue: 'Allow all',
                                    })}
                                  </Button>
                                ) : null}
                              </div>

                              {binding.allowedTools.length > 0 ? (
                                <div className="flex flex-wrap gap-1.5">
                                  {binding.allowedTools.map((tool) => (
                                    <span
                                      key={tool}
                                      className="inline-flex items-center gap-1 rounded-full border border-[var(--border-subtle)] bg-[var(--surface-control-hover)] px-2 py-0.5 font-mono text-2xs text-foreground"
                                    >
                                      <span>{tool}</span>
                                      <button
                                        type="button"
                                        onClick={() =>
                                          handleRemoveMcpTool(binding, tool)
                                        }
                                        aria-label={t(
                                          'connectors.policy.removeToolAria',
                                          {
                                            tool,
                                            defaultValue:
                                              'Remove tool {{tool}}',
                                          }
                                        )}
                                        className="inline-flex h-3.5 w-3.5 items-center justify-center rounded-full text-muted-foreground transition-colors hover:text-destructive"
                                      >
                                        <X
                                          className="h-2.5 w-2.5"
                                          aria-hidden="true"
                                        />
                                      </button>
                                    </span>
                                  ))}
                                </div>
                              ) : (
                                <p className="text-2xs text-muted-foreground">
                                  {t('connectors.policy.allToolsAllowedHint', {
                                    defaultValue:
                                      'Empty — all tools from this server are allowed.',
                                  })}
                                </p>
                              )}

                              <form
                                onSubmit={(event) =>
                                  handleAddMcpTools(binding, event)
                                }
                                className="flex items-center gap-2"
                              >
                                <Input
                                  id={`mcp-tools-input-${binding.bindingId}`}
                                  value={toolDraft}
                                  onChange={(event) =>
                                    setMcpToolDrafts((prev) => ({
                                      ...prev,
                                      [binding.bindingId]: event.target.value,
                                    }))
                                  }
                                  placeholder={t(
                                    'connectors.dialog.allowedToolsPlaceholder'
                                  )}
                                  aria-label={t(
                                    'connectors.policy.addToolInputAria',
                                    {
                                      id: binding.bindingId,
                                      defaultValue:
                                        'Add allowed tool names for {{id}}',
                                    }
                                  )}
                                  className="h-8 flex-1 font-mono text-xs"
                                />
                                <Button
                                  type="button"
                                  variant="secondary"
                                  size="xs"
                                  onClick={() => handleAddMcpTools(binding)}
                                  disabled={
                                    parseAllowedToolsInput(toolDraft).length ===
                                    0
                                  }
                                >
                                  {t('connectors.policy.addTool', {
                                    defaultValue: 'Add',
                                  })}
                                </Button>
                              </form>
                            </div>
                          </div>
                        ) : null}
                      </div>
                    );
                  })}
                </div>
              ) : null}

              <ConnectorMarketplace
                mode="page"
                embedded
                installedServers={botInstalledMcpServers}
                customAdapter={botMcpAdapter}
                beforeGroupedSections={
                  ownerKind === 'bot' ? (
                    <BotQuickConnectSection
                      mcpBindings={mcpBindings}
                      launchingProvider={launchingProvider}
                      error={guidedLaunchError}
                      onLaunch={(providerId) =>
                        void handleLaunchGuidedConnector(providerId)
                      }
                    />
                  ) : undefined
                }
              />
            </section>
          ) : null}
        </>
      )}

      <Dialog
        open={weixinQrOpen}
        onOpenChange={(open) => {
          if (!open) {
            weixinQrRequestSeqRef.current += 1;
          }
          setWeixinQrOpen(open);
        }}
        role="dialog"
        aria-modal="true"
        aria-labelledby="bot-weixin-qr-title"
      >
        <DialogContent data-testid="bot-weixin-qr-dialog">
          <DialogHeader>
            <DialogTitle id="bot-weixin-qr-title">
              {tSettings('chatChannels.weixinScanTitle')}
            </DialogTitle>
          </DialogHeader>
          <div className="flex flex-col items-center gap-3 py-2">
            {weixinQrImage ? (
              <img src={weixinQrImage} width={220} height={220} alt="" />
            ) : (
              <Loader2 className="h-6 w-6 animate-spin text-muted-foreground" />
            )}
            <p className="text-xs text-muted-foreground">{weixinQrStatus}</p>
          </div>
        </DialogContent>
      </Dialog>

      <ChatChannelFormDialog
        open={channelDialogOpen}
        onOpenChange={setChannelDialogOpen}
        isEditing={Boolean(editingChannel)}
        hasToken={channelHasToken}
        draft={channelDraft}
        onChangeDraft={updateChannelDraft}
        onSubmit={handleSaveChannel}
        saving={savingChannel}
        includeWebhook={false}
        description={t('connectors.botChannelScopeNotice')}
        errorMessage={channelFormError}
        onOpenWeixinQr={handleOpenWeixinQr}
        onRemoveToken={
          channelHasToken
            ? () => {
                setChannelHasToken(false);
                setRemoveExistingSecret(true);
              }
            : undefined
        }
      />

      <Dialog
        open={pendingDelete !== null}
        onOpenChange={(open) => {
          if (!open) setPendingDelete(null);
        }}
        className="max-w-sm"
      >
        <DialogHeader>
          <DialogTitle>
            {t('connectors.binding.confirmDeleteTitle')}
          </DialogTitle>
          <DialogDescription>
            {t('connectors.binding.confirmDeleteBody', {
              id: pendingDelete?.bindingId ?? '',
            })}
          </DialogDescription>
        </DialogHeader>
        <DialogContent />
        <DialogFooter>
          <Button
            type="button"
            variant="secondary"
            size="sm"
            onClick={() => setPendingDelete(null)}
          >
            {t('common.cancel')}
          </Button>
          <Button
            type="button"
            variant="destructive"
            size="sm"
            disabled={deleteBinding.isPending}
            onClick={() => void handleConfirmDelete()}
          >
            {deleteBinding.isPending
              ? t('connectors.binding.deleting')
              : t('connectors.binding.confirmDeleteAction')}
          </Button>
        </DialogFooter>
      </Dialog>
    </div>
  );
}
