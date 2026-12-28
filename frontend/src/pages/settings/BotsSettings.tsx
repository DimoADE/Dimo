import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useQueries } from '@tanstack/react-query';
import {
  BotMessageSquare,
  KeyRound,
  Link2,
  Pencil,
  Plug,
  RefreshCw,
  SendHorizontal,
  SlidersHorizontal,
} from 'lucide-react';
import { useTranslation } from 'react-i18next';
import type {
  BotConnectorBindingRecord,
  Config,
  ConnectorAccountRecord,
  ConnectorAccountStatus,
  ConnectorAuthKind,
} from 'shared/types';

import { useUserSystem } from '@/components/ConfigProvider';
import { SurfaceLoading } from '@/components/layout/SurfaceLoading';
import { Button } from '@/components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { Label } from '@/components/ui/label';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';
import { Switch } from '@/components/ui/switch';
import { toast } from '@/components/ui/toast';
import {
  translateAccountStatus,
  translateAuthKind,
  useBotsQuery,
} from '@/features/bots/api';
import {
  botConnectorsQueryKeys,
  useConnectorAccounts,
  useSaveConnectorAccount,
} from '@/features/bots/connectors';
import { GuidedProviderBrandIcon } from '@/features/bots/connectors/GuidedConnectorIcons';
import {
  getGuidedProviderMeta,
  parseGuidedProviderId,
  type GuidedConnectorProviderId,
} from '@/features/bots/connectors/guidedConnectorProviders';
import { VaultAccountForm } from '@/features/bots/connectors/VaultAccountForm';
import { MultiAgentSettings } from '@/features/collaboration/MultiAgentSettings';
import {
  setBotToolCallDisplayMode,
  useBotToolCallDisplayMode,
  type BotToolCallDisplayMode,
} from '@/lib/botToolCallDisplay';
import { setHideBotSessions, useHideBotSessions } from '@/lib/hideBotSessions';
import { useBackendTransport } from '@/lib/transport';
import { cn } from '@/lib/utils';

import { SettingsSection } from './SettingsUi';
import { useLiveSettingsCommit } from './useLiveSettingsCommit';

function cloneConfig(config: Config): Config {
  return structuredClone(config);
}

const IM_PROVIDER_IDS = new Set([
  'feishu',
  'telegram',
  'qq',
  'wecom',
  'weixin',
  'discord',
]);

interface BoundBotBadge {
  botId: string;
  botName: string;
  enabled: boolean;
}

interface ExternalConnectionRow {
  key: string;
  account: ConnectorAccountRecord | null;
  providerRaw: string;
  guidedProviderId: GuidedConnectorProviderId | null;
  providerLabel: string;
  accountLabel: string;
  authKind: ConnectorAuthKind | null;
  status: ConnectorAccountStatus;
  boundBots: BoundBotBadge[];
  services: string[];
}

function readConfigObject(
  value: BotConnectorBindingRecord['configJson']
): Record<string, unknown> | null {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return null;
  return value as Record<string, unknown>;
}

function extractBindingServices(
  binding: BotConnectorBindingRecord,
  guidedProviderId: GuidedConnectorProviderId | null
): string[] {
  const cfg = readConfigObject(binding.configJson);
  const rawServices = cfg?.selectedServices;
  if (!Array.isArray(rawServices)) return [];
  const serviceMetaMap = guidedProviderId
    ? new Map(
        getGuidedProviderMeta(guidedProviderId).services.map((svc) => [
          svc.id,
          svc,
        ])
      )
    : null;
  return rawServices
    .filter(
      (item): item is string => typeof item === 'string' && item.trim() !== ''
    )
    .map((id) => serviceMetaMap?.get(id)?.defaultLabel ?? id);
}

function resolveProviderDisplay(
  providerRaw: string,
  tBots: (key: string, options?: Record<string, unknown>) => string
): {
  guidedProviderId: GuidedConnectorProviderId | null;
  providerLabel: string;
} {
  const trimmed = providerRaw.trim();
  const guidedId = parseGuidedProviderId(trimmed);
  if (guidedId) {
    return {
      guidedProviderId: guidedId,
      providerLabel: getGuidedProviderMeta(guidedId).displayName,
    };
  }
  const lower = trimmed.toLowerCase();
  if (lower.startsWith('mcp:')) {
    const serverName = trimmed.slice(4).trim() || trimmed;
    return { guidedProviderId: null, providerLabel: `MCP · ${serverName}` };
  }
  if (IM_PROVIDER_IDS.has(lower)) {
    return {
      guidedProviderId: null,
      providerLabel: tBots(`connectors.platforms.${lower}`, {
        defaultValue: trimmed,
      }),
    };
  }
  return { guidedProviderId: null, providerLabel: trimmed || 'Connector' };
}

function ProviderTileIcon({
  providerRaw,
  guidedProviderId,
}: {
  providerRaw: string;
  guidedProviderId: GuidedConnectorProviderId | null;
}) {
  if (guidedProviderId) {
    return (
      <GuidedProviderBrandIcon
        providerId={guidedProviderId}
        colored
        className="h-4 w-4"
      />
    );
  }
  const lower = providerRaw.trim().toLowerCase();
  if (lower.startsWith('mcp:')) {
    return (
      <Plug className="h-4 w-4 text-muted-foreground" aria-hidden="true" />
    );
  }
  if (IM_PROVIDER_IDS.has(lower)) {
    return (
      <SendHorizontal
        className="h-4 w-4 text-muted-foreground"
        aria-hidden="true"
      />
    );
  }
  return (
    <KeyRound className="h-4 w-4 text-muted-foreground" aria-hidden="true" />
  );
}

function statusBadgeClass(status: ConnectorAccountStatus): string {
  switch (status) {
    case 'active':
      return 'border-[hsl(var(--success))]/30 bg-[hsl(var(--success))]/10 text-[hsl(var(--success))]';
    case 'expired':
      return 'border-warning/30 bg-warning/10 text-warning';
    case 'error':
      return 'border-destructive/30 bg-destructive/10 text-destructive';
    case 'revoked':
      return 'border-border bg-muted text-muted-foreground';
  }
}

export function BotsSettings() {
  const { t } = useTranslation(['settings', 'common']);
  const { t: tBots } = useTranslation('bots');
  const transport = useBackendTransport();
  const { config, loading, updateAndSaveConfig } = useUserSystem();
  const hideBotSessions = useHideBotSessions();
  const toolCallDisplayMode = useBotToolCallDisplayMode();

  const [draft, setDraft] = useState<Config | null>(() =>
    config ? cloneConfig(config) : null
  );
  const draftRef = useRef(draft);
  draftRef.current = draft;

  const [, setMultiAgentRangeError] = useState<string | null>(null);
  const reportMultiAgentRange = useCallback((message: string | null) => {
    setMultiAgentRangeError(message);
  }, []);

  const { writeNow, writeSettled, holding } = useLiveSettingsCommit(
    async (next: Config) => {
      const saved = await updateAndSaveConfig(next);
      if (!saved) {
        toast.error(t('general.saveFailed'), {
          description: t('general.saveGeneralFailed'),
        });
      }
    }
  );

  const appliedConfig = useRef(config);
  useEffect(() => {
    if (!config || holding) return;
    if (config === appliedConfig.current) return;
    appliedConfig.current = config;
    const next = cloneConfig(config);
    draftRef.current = next;
    setDraft(next);
  }, [config, holding]);

  const updateDraft = useCallback(
    (patch: Partial<Config>, settle = false) => {
      const previous = draftRef.current;
      if (!previous) return;
      const next = { ...previous, ...patch };
      draftRef.current = next;
      setDraft(next);
      if (settle) writeSettled(next);
      else writeNow(next);
    },
    [writeNow, writeSettled]
  );

  // External connections data: saved connector accounts + per-bot bindings
  const accountsQuery = useConnectorAccounts();
  const botsQuery = useBotsQuery();
  const saveAccount = useSaveConnectorAccount();

  const bots = useMemo(() => botsQuery.data ?? [], [botsQuery.data]);
  const bindingQueries = useQueries({
    queries: bots.map((bot) => ({
      queryKey: botConnectorsQueryKeys.bindings('bot', bot.id),
      queryFn: async () => {
        const result = await transport.call('bot_v2.connector_bindings_list', {
          ownerKind: 'bot',
          ownerId: bot.id,
        });
        return (result ?? []) as BotConnectorBindingRecord[];
      },
      staleTime: 30_000,
    })),
  });

  const connectionsLoading =
    accountsQuery.isLoading ||
    (botsQuery.isLoading && (accountsQuery.data?.length ?? 0) === 0);
  const connectionsRefreshing =
    accountsQuery.isFetching ||
    botsQuery.isFetching ||
    bindingQueries.some((q) => q.isFetching);

  const handleRefreshConnections = () => {
    void accountsQuery.refetch();
    void botsQuery.refetch();
    for (const q of bindingQueries) {
      void q.refetch();
    }
  };

  const connectionRows = useMemo<ExternalConnectionRow[]>(() => {
    const accounts = accountsQuery.data ?? [];
    const bindingsByAccountId = new Map<
      string,
      Array<{
        botId: string;
        botName: string;
        binding: BotConnectorBindingRecord;
      }>
    >();
    const unboundGuidedBindings: Array<{
      botId: string;
      botName: string;
      binding: BotConnectorBindingRecord;
      guidedProviderId: GuidedConnectorProviderId;
    }> = [];

    const knownAccountIds = new Set(accounts.map((acct) => acct.id));

    bots.forEach((bot, index) => {
      const bindings = bindingQueries[index]?.data ?? [];
      for (const binding of bindings) {
        if (binding.accountId && knownAccountIds.has(binding.accountId)) {
          const list = bindingsByAccountId.get(binding.accountId) ?? [];
          list.push({ botId: bot.id, botName: bot.name, binding });
          bindingsByAccountId.set(binding.accountId, list);
          continue;
        }
        const cfg = readConfigObject(binding.configJson);
        const guidedId =
          parseGuidedProviderId(binding.bindingId) ??
          parseGuidedProviderId(
            typeof cfg?.provider === 'string' ? cfg.provider : ''
          ) ??
          parseGuidedProviderId(
            typeof cfg?.builtin_provider === 'string'
              ? cfg.builtin_provider
              : ''
          );
        if (guidedId) {
          unboundGuidedBindings.push({
            botId: bot.id,
            botName: bot.name,
            binding,
            guidedProviderId: guidedId,
          });
        }
      }
    });

    const rows: ExternalConnectionRow[] = accounts.map((account) => {
      const { guidedProviderId, providerLabel } = resolveProviderDisplay(
        account.provider,
        tBots
      );
      const linked = bindingsByAccountId.get(account.id) ?? [];
      const botMap = new Map<string, BoundBotBadge>();
      const serviceSet = new Set<string>();
      for (const entry of linked) {
        const existingBot = botMap.get(entry.botId);
        if (!existingBot || (!existingBot.enabled && entry.binding.enabled)) {
          botMap.set(entry.botId, {
            botId: entry.botId,
            botName: entry.botName,
            enabled: entry.binding.enabled,
          });
        }
        for (const svc of extractBindingServices(
          entry.binding,
          guidedProviderId
        )) {
          serviceSet.add(svc);
        }
      }
      return {
        key: `account:${account.id}`,
        account,
        providerRaw: account.provider,
        guidedProviderId,
        providerLabel,
        accountLabel: account.label,
        authKind: account.authKind,
        status: account.status,
        boundBots: Array.from(botMap.values()),
        services: Array.from(serviceSet),
      };
    });

    // Merge any guided bindings (e.g. Google/GitHub) that have no matching account_id row
    const fallbackGroups = new Map<string, ExternalConnectionRow>();
    for (const entry of unboundGuidedBindings) {
      const cfg = readConfigObject(entry.binding.configJson);
      const rawLabel =
        typeof cfg?.accountLabel === 'string' && cfg.accountLabel.trim()
          ? cfg.accountLabel.trim()
          : getGuidedProviderMeta(entry.guidedProviderId).displayName;
      const groupKey = `binding:${entry.guidedProviderId}:${rawLabel.toLowerCase()}`;
      const existing = fallbackGroups.get(groupKey);
      const services = extractBindingServices(
        entry.binding,
        entry.guidedProviderId
      );
      if (existing) {
        if (!existing.boundBots.some((b) => b.botId === entry.botId)) {
          existing.boundBots.push({
            botId: entry.botId,
            botName: entry.botName,
            enabled: entry.binding.enabled,
          });
        }
        for (const svc of services) {
          if (!existing.services.includes(svc)) existing.services.push(svc);
        }
      } else {
        fallbackGroups.set(groupKey, {
          key: groupKey,
          account: null,
          providerRaw: entry.guidedProviderId,
          guidedProviderId: entry.guidedProviderId,
          providerLabel: getGuidedProviderMeta(entry.guidedProviderId)
            .displayName,
          accountLabel: rawLabel,
          authKind: null,
          status: entry.binding.enabled ? 'active' : 'revoked',
          boundBots: [
            {
              botId: entry.botId,
              botName: entry.botName,
              enabled: entry.binding.enabled,
            },
          ],
          services,
        });
      }
    }

    return [...rows, ...fallbackGroups.values()];
  }, [accountsQuery.data, bindingQueries, bots, tBots]);

  // Edit external connector account dialog state
  const [editingAccount, setEditingAccount] =
    useState<ConnectorAccountRecord | null>(null);
  const [editProvider, setEditProvider] = useState('');
  const [editLabel, setEditLabel] = useState('');
  const [editAuthKind, setEditAuthKind] = useState<ConnectorAuthKind>('oauth');
  const [editStatus, setEditStatus] =
    useState<ConnectorAccountStatus>('active');
  const [editSecretInput, setEditSecretInput] = useState('');
  const [editFormError, setEditFormError] = useState<string | null>(null);

  const openEditAccount = (account: ConnectorAccountRecord) => {
    setEditingAccount(account);
    setEditProvider(account.provider);
    setEditLabel(account.label);
    setEditAuthKind(account.authKind);
    setEditStatus(account.status);
    setEditSecretInput('');
    setEditFormError(null);
  };

  const closeEditAccount = () => {
    setEditingAccount(null);
    setEditSecretInput('');
    setEditFormError(null);
  };

  const handleSaveAccount = async () => {
    if (!editingAccount) return;
    const provider = editProvider.trim();
    const label = editLabel.trim();
    if (!provider || !label) {
      setEditFormError(tBots('connectors.vault.requiredError'));
      return;
    }
    setEditFormError(null);
    const trimmedSecret = editSecretInput.trim();
    try {
      await saveAccount.mutateAsync({
        id: editingAccount.id,
        provider,
        label,
        authKind: editAuthKind,
        status: editStatus,
        secretPayload: trimmedSecret ? { secret: trimmedSecret } : null,
      });
      toast.success(t('bots.connectionsSaved'));
      closeEditAccount();
    } catch (error) {
      const message =
        error instanceof Error
          ? error.message
          : t('bots.connectionsSaveFailed');
      setEditFormError(message);
    }
  };

  if (loading) {
    return <SurfaceLoading />;
  }

  if (!draft) {
    return null;
  }

  return (
    <div className="settings-content">
      <div className="settings-sections">
        <SettingsSection
          icon={SlidersHorizontal}
          title={t('bots.switchesTitle')}
        >
          <div className="settings-row">
            <div>
              <Label htmlFor="bots-enabled" className="cursor-pointer">
                {t('bots.enabledLabel')}
              </Label>
              <p className="settings-row__description">
                {t('bots.enabledHint')}
              </p>
            </div>
            <Switch
              id="bots-enabled"
              className="settings-switch"
              checked={Boolean(draft.multi_agent_enabled)}
              onCheckedChange={(checked: boolean) => {
                const previous = draft.multi_agent_enabled;
                setDraft((current) =>
                  current
                    ? { ...current, multi_agent_enabled: checked }
                    : current
                );
                if (!checked) setMultiAgentRangeError(null);
                void updateAndSaveConfig({
                  multi_agent_enabled: checked,
                }).then((saved) => {
                  if (saved) return;
                  setDraft((current) =>
                    current
                      ? { ...current, multi_agent_enabled: previous }
                      : current
                  );
                  toast.error(t('general.saveFailed'));
                });
              }}
            />
          </div>

          <div className="settings-row">
            <div>
              <Label
                htmlFor="bots-hide-bot-sessions"
                className="cursor-pointer"
              >
                {t('bots.hideBotSessionsLabel')}
              </Label>
              <p className="settings-row__description">
                {t('bots.hideBotSessionsHint')}
              </p>
            </div>
            <Switch
              id="bots-hide-bot-sessions"
              className="settings-switch"
              checked={hideBotSessions}
              onCheckedChange={(checked: boolean) => {
                setHideBotSessions(checked);
              }}
            />
          </div>

          <div className="settings-row">
            <div>
              <Label htmlFor="bots-tool-call-display">
                {t('bots.toolCallDisplayLabel')}
              </Label>
              <p className="settings-row__description">
                {t('bots.toolCallDisplayHint')}
              </p>
            </div>
            <Select
              value={toolCallDisplayMode}
              onValueChange={(value) => {
                setBotToolCallDisplayMode(value as BotToolCallDisplayMode);
              }}
            >
              <SelectTrigger
                id="bots-tool-call-display"
                className="!w-36"
                aria-label={t('bots.toolCallDisplayLabel')}
              >
                <SelectValue />
              </SelectTrigger>
              <SelectContent align="start">
                <SelectItem value="compact">
                  {t('bots.toolCallDisplayCompact')}
                </SelectItem>
                <SelectItem value="full">
                  {t('bots.toolCallDisplayFull')}
                </SelectItem>
              </SelectContent>
            </Select>
          </div>
        </SettingsSection>

        <SettingsSection
          icon={BotMessageSquare}
          title={t('bots.templatesTitle')}
          description={t('bots.templatesDescription')}
        >
          {draft.multi_agent_enabled ? (
            <MultiAgentSettings
              draft={draft}
              hostReady={Boolean(config?.multi_agent_enabled)}
              updateDraft={updateDraft}
              onRangeError={reportMultiAgentRange}
              terminology="template"
            />
          ) : (
            <p className="text-xs text-muted-foreground">
              {t('bots.templatesDisabledHint')}
            </p>
          )}
        </SettingsSection>

        <SettingsSection
          icon={Link2}
          title={t('bots.connectionsTitle')}
          description={t('bots.connectionsDescription')}
          action={
            <Button
              type="button"
              variant="ghost"
              size="icon"
              className="h-7 w-7 text-muted-foreground hover:text-foreground"
              aria-label={t('bots.connectionsRefresh')}
              disabled={connectionsRefreshing}
              onClick={handleRefreshConnections}
            >
              <RefreshCw
                className={cn(
                  'h-3.5 w-3.5',
                  connectionsRefreshing && 'animate-spin'
                )}
                aria-hidden="true"
              />
            </Button>
          }
        >
          {connectionsLoading ? (
            <p className="text-xs text-muted-foreground">
              {t('bots.connectionsLoading')}
            </p>
          ) : accountsQuery.isError ? (
            <p role="alert" className="text-xs text-destructive">
              {t('bots.connectionsLoadError')}
            </p>
          ) : connectionRows.length === 0 ? (
            <div
              data-testid="bots-external-connections-empty"
              className="flex flex-col gap-1 py-2"
            >
              <p className="text-xs font-medium text-foreground">
                {t('bots.connectionsEmptyTitle')}
              </p>
              <p className="text-xs leading-5 text-muted-foreground">
                {t('bots.connectionsEmptyHint')}
              </p>
            </div>
          ) : (
            <div
              data-testid="bots-external-connections-list"
              className="min-w-0 divide-y divide-border/60 overflow-hidden rounded-lg border border-border bg-background/50"
            >
              {connectionRows.map((row) => (
                <div
                  key={row.key}
                  data-testid={`bot-external-connection-${row.key}`}
                  className="flex min-w-0 items-start justify-between gap-3 px-3.5 py-3"
                >
                  <div className="flex min-w-0 flex-1 items-start gap-3">
                    <div className="mt-0.5 flex h-9 w-9 shrink-0 items-center justify-center rounded-lg border border-border/70 bg-background">
                      <ProviderTileIcon
                        providerRaw={row.providerRaw}
                        guidedProviderId={row.guidedProviderId}
                      />
                    </div>
                    <div className="min-w-0 flex-1 space-y-1">
                      <div className="flex min-w-0 flex-wrap items-center gap-1.5">
                        <span className="text-xs font-medium text-foreground">
                          {row.providerLabel}
                        </span>
                        {row.accountLabel &&
                        row.accountLabel !== row.providerLabel ? (
                          <span className="min-w-0 truncate text-xs text-muted-foreground">
                            · {row.accountLabel}
                          </span>
                        ) : null}
                        <span
                          className={cn(
                            'inline-flex shrink-0 items-center rounded-full border px-1.5 py-0.5 text-[10px] font-medium leading-none',
                            statusBadgeClass(row.status)
                          )}
                        >
                          {translateAccountStatus(tBots, row.status)}
                        </span>
                        {row.authKind ? (
                          <span className="inline-flex shrink-0 items-center rounded bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground">
                            {translateAuthKind(tBots, row.authKind)}
                          </span>
                        ) : null}
                      </div>

                      <div className="flex flex-wrap items-center gap-1.5 text-xs text-muted-foreground">
                        {row.boundBots.length > 0 ? (
                          <>
                            <span className="shrink-0">
                              {t('bots.connectionsBoundBots')}:
                            </span>
                            {row.boundBots.map((bot) => (
                              <span
                                key={bot.botId}
                                className="inline-flex items-center gap-1 rounded bg-muted px-1.5 py-0.5 text-[11px] text-foreground"
                              >
                                <span className="max-w-[10rem] truncate">
                                  {bot.botName}
                                </span>
                                {!bot.enabled ? (
                                  <span className="text-[10px] text-muted-foreground">
                                    ({t('bots.connectionsDisabledTag')})
                                  </span>
                                ) : null}
                              </span>
                            ))}
                          </>
                        ) : (
                          <span>{t('bots.connectionsUnbound')}</span>
                        )}
                      </div>

                      {row.services.length > 0 ? (
                        <div className="flex flex-wrap items-center gap-1 pt-0.5">
                          {row.services.map((service) => (
                            <span
                              key={service}
                              className="inline-flex items-center rounded-full border border-border/70 bg-background px-2 py-0.5 text-[10px] text-muted-foreground"
                            >
                              {service}
                            </span>
                          ))}
                        </div>
                      ) : null}
                    </div>
                  </div>

                  {row.account ? (
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      className="h-7 shrink-0 gap-1 px-2 text-xs text-muted-foreground hover:text-foreground"
                      onClick={() => {
                        if (row.account) openEditAccount(row.account);
                      }}
                    >
                      <Pencil className="h-3 w-3" aria-hidden="true" />
                      <span>{t('bots.connectionsEdit')}</span>
                    </Button>
                  ) : null}
                </div>
              ))}
            </div>
          )}
        </SettingsSection>
      </div>

      <Dialog
        open={editingAccount !== null}
        onOpenChange={(open) => {
          if (!open) closeEditAccount();
        }}
      >
        <DialogContent className="sm:max-w-lg">
          <DialogHeader>
            <DialogTitle>{t('bots.connectionsEditTitle')}</DialogTitle>
            <DialogDescription>
              {t('bots.connectionsEditDescription')}
            </DialogDescription>
          </DialogHeader>
          <VaultAccountForm
            isEditing
            provider={editProvider}
            onProviderChange={setEditProvider}
            label={editLabel}
            onLabelChange={setEditLabel}
            authKind={editAuthKind}
            onAuthKindChange={setEditAuthKind}
            status={editStatus}
            onStatusChange={setEditStatus}
            secretInput={editSecretInput}
            onSecretInputChange={setEditSecretInput}
            formError={editFormError}
          />
          <DialogFooter>
            <Button
              type="button"
              variant="ghost"
              onClick={closeEditAccount}
              disabled={saveAccount.isPending}
            >
              {t('common:buttons.cancel', { defaultValue: '取消' })}
            </Button>
            <Button
              type="button"
              variant="primary"
              onClick={() => void handleSaveAccount()}
              disabled={saveAccount.isPending}
            >
              {saveAccount.isPending
                ? tBots('connectors.vault.saving')
                : tBots('connectors.vault.saveAccount')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
