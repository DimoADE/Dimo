import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { KeyRound, ShieldAlert } from 'lucide-react';
import type { BotConnectorBindingRecord, ConnectorAccountRecord, ConnectorBindingKind, ConnectorOwnerKind, WhoCanAskPolicy } from 'shared/types';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Switch } from '@/components/ui/switch';
import { translateAccountStatus, translateConnectorKind } from '../api';
import { ImChannelWhoCanAskFields } from './ImChannelWhoCanAskFields';
import { buildConnectorConfigJson, parseConnectorTokenList, readConnectorConfigField, useUpsertConnectorBinding } from './useBotConnectors';

export interface ConnectorBindingDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  ownerId: string;
  ownerKind?: ConnectorOwnerKind;
  initialKind?: ConnectorBindingKind;
  binding?: BotConnectorBindingRecord | null;
  accounts: ConnectorAccountRecord[];
  onOpenVaultPool?: () => void;
}

export function ConnectorBindingDialog({
  open,
  onOpenChange,
  ownerId,
  ownerKind = 'bot',
  initialKind = 'mcp_server',
  binding = null,
  accounts,
  onOpenVaultPool,
}: ConnectorBindingDialogProps) {
  const { t } = useTranslation('bots');
  const upsertBinding = useUpsertConnectorBinding();
  const isEditing = binding !== null;

  const [connectorKind, setConnectorKind] =
    useState<ConnectorBindingKind>(initialKind);
  const [bindingId, setBindingId] = useState('');
  const [accountId, setAccountId] = useState('');
  const [platform, setPlatform] = useState('feishu');
  const [endpointOrChannel, setEndpointOrChannel] = useState('');
  const [allowedToolsText, setAllowedToolsText] = useState('');
  const [inheritableByWorkers, setInheritableByWorkers] = useState(false);
  const [whoCanAskPolicy, setWhoCanAskPolicy] =
    useState<WhoCanAskPolicy>('owner_only');
  const [allowedSendersText, setAllowedSendersText] = useState('');
  const [enabled, setEnabled] = useState(true);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    setConnectorKind(binding?.connectorKind ?? initialKind);
    setBindingId(binding?.bindingId ?? '');
    setAccountId(binding?.accountId ?? '');
    setPlatform(
      readConnectorConfigField(binding?.configJson, 'platform') || 'feishu'
    );
    setEndpointOrChannel(
      readConnectorConfigField(binding?.configJson, 'endpoint') ||
        readConnectorConfigField(binding?.configJson, 'channelId') ||
        readConnectorConfigField(binding?.configJson, 'webhookPath')
    );
    setAllowedToolsText(binding ? binding.allowedTools.join(', ') : '');
    setInheritableByWorkers(binding?.inheritableByWorkers ?? false);
    setWhoCanAskPolicy(binding?.whoCanAsk?.policy ?? 'owner_only');
    setAllowedSendersText((binding?.whoCanAsk?.allowlist ?? []).join(', '));
    setEnabled(binding?.enabled ?? true);
    setError(null);
  }, [open, binding, initialKind]);

  const handleSubmit = async () => {
    const trimmedId = bindingId.trim();
    if (!trimmedId) {
      setError(t('connectors.dialog.bindingIdRequired'));
      return;
    }
    setError(null);

    try {
      await upsertBinding.mutateAsync({
        ownerKind,
        ownerId,
        bindingId: trimmedId,
        connectorKind,
        accountId: accountId || null,
        configJson: buildConnectorConfigJson(binding?.configJson, connectorKind, platform, endpointOrChannel),
        allowedTools: parseConnectorTokenList(allowedToolsText),
        inheritableByWorkers,
        whoCanAsk: connectorKind === 'im_channel'
          ? { policy: whoCanAskPolicy, allowlist: parseConnectorTokenList(allowedSendersText) }
          : null,
        enabled,
      });
      onOpenChange(false);
    } catch (err) {
      setError(err instanceof Error ? err.message : t('connectors.dialog.error'));
    }
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange} className="max-w-lg">
      <DialogHeader>
        <DialogTitle>
          {isEditing
            ? t('connectors.dialog.editTitle', { id: binding.bindingId })
            : t('connectors.dialog.addTitle')}
        </DialogTitle>
        <DialogDescription>
          {t('connectors.dialog.description')}
        </DialogDescription>
      </DialogHeader>

      <DialogContent className="gap-3.5">
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
          <div className="flex flex-col gap-1.5">
            <Label htmlFor="binding-kind">
              {t('connectors.dialog.kindLabel')}
            </Label>
            <select
              id="binding-kind"
              disabled={isEditing}
              className="raised-control h-8 w-full rounded-md px-2.5 text-sm text-foreground"
              value={connectorKind}
              onChange={(e) =>
                setConnectorKind(e.target.value as ConnectorBindingKind)
              }
            >
              <option value="mcp_server">
                {translateConnectorKind(t, 'mcp_server')}
              </option>
              <option value="im_channel">
                {translateConnectorKind(t, 'im_channel')}
              </option>
              <option value="pulse_source">
                {translateConnectorKind(t, 'pulse_source')}
              </option>
            </select>
          </div>
          <div className="flex flex-col gap-1.5">
            <Label htmlFor="binding-id">
              {t('connectors.dialog.bindingIdLabel')}
            </Label>
            <Input
              id="binding-id"
              disabled={isEditing}
              className="font-mono"
              value={bindingId}
              onChange={(e) => setBindingId(e.target.value)}
              placeholder={
                connectorKind === 'im_channel'
                  ? 'feishu-oncall'
                  : connectorKind === 'pulse_source'
                    ? 'github-ci-hook'
                    : 'github-mcp'
              }
            />
          </div>
        </div>

        <div className="flex flex-col gap-1.5">
          <div className="flex items-center justify-between">
            <Label htmlFor="binding-vault-account">
              {t('connectors.dialog.accountLabel')}
            </Label>
            {onOpenVaultPool && (
              <Button variant="ghost" size="xs" onClick={onOpenVaultPool}>
                <KeyRound className="h-3.5 w-3.5" aria-hidden="true" />
                {t('connectors.manageAccounts')}
              </Button>
            )}
          </div>
          <select
            id="binding-vault-account"
            className="raised-control h-8 w-full rounded-md px-2.5 text-sm text-foreground"
            value={accountId}
            onChange={(e) => setAccountId(e.target.value)}
          >
            <option value="">{t('connectors.dialog.selectAccount')}</option>
            {accounts.map((acc) => (
              <option key={acc.id} value={acc.id}>
                {acc.label} ({acc.provider} ·{' '}
                {translateAccountStatus(t, acc.status)})
              </option>
            ))}
          </select>
        </div>

        {connectorKind === 'im_channel' ? (
          <ImChannelWhoCanAskFields
            platform={platform}
            onPlatformChange={setPlatform}
            channelId={endpointOrChannel}
            onChannelIdChange={setEndpointOrChannel}
            policy={whoCanAskPolicy}
            onPolicyChange={setWhoCanAskPolicy}
            allowedSendersText={allowedSendersText}
            onAllowedSendersChange={setAllowedSendersText}
          />
        ) : (
          <div className="flex flex-col gap-1.5">
            <Label htmlFor="binding-endpoint">
              {connectorKind === 'mcp_server'
                ? t('connectors.dialog.endpointMcpLabel')
                : t('connectors.dialog.endpointWebhookLabel')}
            </Label>
            <Input
              id="binding-endpoint"
              className="font-mono"
              value={endpointOrChannel}
              onChange={(e) => setEndpointOrChannel(e.target.value)}
              placeholder={
                connectorKind === 'mcp_server'
                  ? 'https://api.example.com/mcp'
                  : '/webhooks/github-releases'
              }
            />
          </div>
        )}

        <div className="flex flex-col gap-1.5">
          <Label htmlFor="binding-allowed-tools">
            {t('connectors.dialog.allowedToolsLabel')}
          </Label>
          <Input
            id="binding-allowed-tools"
            className="font-mono"
            value={allowedToolsText}
            onChange={(e) => setAllowedToolsText(e.target.value)}
            placeholder={t('connectors.dialog.allowedToolsPlaceholder')}
          />
          <p className="text-xs text-muted-foreground">
            {t('connectors.dialog.allowedToolsHint')}
          </p>
        </div>

        <div className="settings-surface flex items-start justify-between gap-3 rounded-lg p-3">
          <div className="min-w-0 space-y-0.5">
            <Label
              htmlFor="binding-inheritable-workers"
              className="flex items-center gap-1.5 text-sm font-medium text-foreground"
            >
              <ShieldAlert
                className="h-3.5 w-3.5 text-[var(--status-warning-text)]"
                aria-hidden="true"
              />
              {t('connectors.dialog.inheritableLabel')}
            </Label>
            <p className="text-xs text-muted-foreground">
              {t('connectors.dialog.inheritableHint')}
            </p>
          </div>
          <Switch
            id="binding-inheritable-workers"
            checked={inheritableByWorkers}
            onCheckedChange={setInheritableByWorkers}
          />
        </div>

        <div className="flex items-center justify-between px-0.5">
          <Label htmlFor="binding-enabled" className="text-sm text-foreground">
            {t('connectors.dialog.enabledLabel')}
          </Label>
          <Switch
            id="binding-enabled"
            checked={enabled}
            onCheckedChange={setEnabled}
          />
        </div>

        {error && (
          <p role="alert" className="text-xs text-[var(--status-danger-text)]">
            {error}
          </p>
        )}
      </DialogContent>

      <DialogFooter>
        <Button variant="secondary" onClick={() => onOpenChange(false)}>
          {t('common.cancel')}
        </Button>
        <Button
          variant="primary"
          disabled={upsertBinding.isPending}
          onClick={() => void handleSubmit()}
        >
          {upsertBinding.isPending
            ? t('connectors.dialog.saving')
            : isEditing
              ? t('connectors.dialog.save')
              : t('connectors.dialog.saveNew')}
        </Button>
      </DialogFooter>
    </Dialog>
  );
}
