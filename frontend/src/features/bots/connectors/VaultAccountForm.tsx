import { useMemo } from 'react';
import { useTranslation } from 'react-i18next';
import type {
  ConnectorAccountStatus,
  ConnectorAuthKind,
} from 'shared/types';

import {
  AstryxSelect,
  type AstryxSelectOption,
} from '@/components/ui/astryx-select';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';

import { translateAccountStatus, translateAuthKind } from '../api';

const AUTH_KIND_VALUES: ConnectorAuthKind[] = [
  'api_key',
  'oauth',
  'bot_token',
  'app_secret',
  'none',
];

const STATUS_VALUES: ConnectorAccountStatus[] = [
  'active',
  'expired',
  'revoked',
  'error',
];

const PROVIDER_SUGGESTIONS = [
  'github',
  'feishu',
  'telegram',
  'qq',
  'wecom',
  'slack',
  'linear',
  'webhook',
];

export interface VaultAccountFormProps {
  isEditing: boolean;
  provider: string;
  onProviderChange: (value: string) => void;
  label: string;
  onLabelChange: (value: string) => void;
  authKind: ConnectorAuthKind;
  onAuthKindChange: (value: ConnectorAuthKind) => void;
  status: ConnectorAccountStatus;
  onStatusChange: (value: ConnectorAccountStatus) => void;
  secretInput: string;
  onSecretInputChange: (value: string) => void;
  formError: string | null;
}

export function VaultAccountForm({
  isEditing,
  provider,
  onProviderChange,
  label,
  onLabelChange,
  authKind,
  onAuthKindChange,
  status,
  onStatusChange,
  secretInput,
  onSecretInputChange,
  formError,
}: VaultAccountFormProps) {
  const { t } = useTranslation('bots');
  const authKindOptions = useMemo<AstryxSelectOption[]>(
    () =>
      AUTH_KIND_VALUES.map((value) => ({
        value,
        label: translateAuthKind(t, value),
      })),
    [t]
  );
  const statusOptions = useMemo<AstryxSelectOption[]>(
    () =>
      STATUS_VALUES.map((value) => ({
        value,
        label: translateAccountStatus(t, value),
      })),
    [t]
  );

  return (
    <section className="settings-surface flex flex-col gap-3 rounded-lg p-3.5">
      <div className="text-xs font-semibold text-foreground">
        {isEditing
          ? t('connectors.vault.updateTitle')
          : t('connectors.vault.addTitle')}
      </div>

      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <div className="flex flex-col gap-1.5">
          <Label htmlFor="vault-provider">
            {t('connectors.vault.providerLabel')}
          </Label>
          <Input
            id="vault-provider"
            list="vault-provider-suggestions"
            value={provider}
            onChange={(e) => onProviderChange(e.target.value)}
            placeholder={t('connectors.vault.providerPlaceholder')}
          />
          <datalist id="vault-provider-suggestions">
            {PROVIDER_SUGGESTIONS.map((item) => (
              <option key={item} value={item} />
            ))}
          </datalist>
        </div>

        <div className="flex flex-col gap-1.5">
          <Label htmlFor="vault-label">
            {t('connectors.vault.displayNameLabel')}
          </Label>
          <Input
            id="vault-label"
            value={label}
            onChange={(e) => onLabelChange(e.target.value)}
            placeholder={t('connectors.vault.displayNamePlaceholder')}
          />
        </div>

        <div className="flex flex-col gap-1.5">
          <Label htmlFor="vault-auth-kind">
            {t('connectors.vault.authKindLabel')}
          </Label>
          <AstryxSelect
            id="vault-auth-kind"
            ariaLabel={t('connectors.vault.authKindLabel')}
            value={authKind}
            options={authKindOptions}
            onChange={(next) => onAuthKindChange(next as ConnectorAuthKind)}
          />
        </div>

        <div className="flex flex-col gap-1.5">
          <Label htmlFor="vault-status">
            {t('connectors.vault.statusLabel')}
          </Label>
          <AstryxSelect
            id="vault-status"
            ariaLabel={t('connectors.vault.statusLabel')}
            value={status}
            options={statusOptions}
            onChange={(next) => onStatusChange(next as ConnectorAccountStatus)}
          />
        </div>
      </div>

      {authKind !== 'none' && (
        <div className="flex flex-col gap-1.5">
          <Label htmlFor="vault-secret">
            {isEditing
              ? t('connectors.vault.secretReplaceLabel')
              : t('connectors.vault.secretLabel')}
          </Label>
          <Input
            id="vault-secret"
            type="password"
            autoComplete="new-password"
            value={secretInput}
            onChange={(e) => onSecretInputChange(e.target.value)}
            placeholder={
              isEditing
                ? t('connectors.vault.secretReplacePlaceholder')
                : t('connectors.vault.secretPlaceholder')
            }
          />
        </div>
      )}

      {formError && (
        <p role="alert" className="text-xs text-[var(--status-danger-text)]">
          {formError}
        </p>
      )}
    </section>
  );
}
