import type {
  ConnectorAccountStatus,
  ConnectorAuthKind,
} from 'shared/types';

import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';

const AUTH_KIND_OPTIONS: Array<{ value: ConnectorAuthKind; label: string }> = [
  { value: 'api_key', label: 'API Key' },
  { value: 'oauth', label: 'OAuth Token' },
  { value: 'bot_token', label: 'Bot Token' },
  { value: 'app_secret', label: 'App Secret' },
  { value: 'none', label: 'No Secret' },
];

const STATUS_OPTIONS: Array<{ value: ConnectorAccountStatus; label: string }> = [
  { value: 'active', label: 'Active' },
  { value: 'expired', label: 'Expired' },
  { value: 'revoked', label: 'Revoked' },
  { value: 'error', label: 'Error' },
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
  return (
    <section className="settings-surface flex flex-col gap-3 rounded-lg p-3.5">
      <div className="text-xs font-semibold text-foreground">
        {isEditing ? 'Update Vault Account' : 'Add Vault Account'}
      </div>

      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <div className="flex flex-col gap-1.5">
          <Label htmlFor="vault-provider">Provider</Label>
          <Input
            id="vault-provider"
            list="vault-provider-suggestions"
            value={provider}
            onChange={(e) => onProviderChange(e.target.value)}
            placeholder="github, feishu, slack…"
          />
          <datalist id="vault-provider-suggestions">
            {PROVIDER_SUGGESTIONS.map((item) => (
              <option key={item} value={item} />
            ))}
          </datalist>
        </div>

        <div className="flex flex-col gap-1.5">
          <Label htmlFor="vault-label">Account Label</Label>
          <Input
            id="vault-label"
            value={label}
            onChange={(e) => onLabelChange(e.target.value)}
            placeholder="e.g. Ops GitHub PAT"
          />
        </div>

        <div className="flex flex-col gap-1.5">
          <Label htmlFor="vault-auth-kind">Auth Kind</Label>
          <select
            id="vault-auth-kind"
            className="raised-control h-8 w-full rounded-md px-2.5 text-sm text-foreground"
            value={authKind}
            onChange={(e) =>
              onAuthKindChange(e.target.value as ConnectorAuthKind)
            }
          >
            {AUTH_KIND_OPTIONS.map((opt) => (
              <option key={opt.value} value={opt.value}>
                {opt.label}
              </option>
            ))}
          </select>
        </div>

        <div className="flex flex-col gap-1.5">
          <Label htmlFor="vault-status">Status</Label>
          <select
            id="vault-status"
            className="raised-control h-8 w-full rounded-md px-2.5 text-sm text-foreground"
            value={status}
            onChange={(e) =>
              onStatusChange(e.target.value as ConnectorAccountStatus)
            }
          >
            {STATUS_OPTIONS.map((opt) => (
              <option key={opt.value} value={opt.value}>
                {opt.label}
              </option>
            ))}
          </select>
        </div>
      </div>

      {authKind !== 'none' && (
        <div className="flex flex-col gap-1.5">
          <Label htmlFor="vault-secret">
            {isEditing
              ? 'Replace Secret (write-only, leave blank to keep current)'
              : 'Secret Value (write-only)'}
          </Label>
          <Input
            id="vault-secret"
            type="password"
            autoComplete="new-password"
            value={secretInput}
            onChange={(e) => onSecretInputChange(e.target.value)}
            placeholder={
              isEditing
                ? '•••••••• (stored safely in Host Vault)'
                : 'Paste API key, OAuth token, or app secret'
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
