import { useEffect, useState } from 'react';
import { KeyRound, Lock, Plus, ShieldCheck } from 'lucide-react';
import type {
  ConnectorAccountRecord,
  ConnectorAccountStatus,
  ConnectorAuthKind,
} from 'shared/types';

import { Button } from '@/components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { EmptyState } from '@/components/ui/empty-state';

import {
  useConnectorAccounts,
  useSaveConnectorAccount,
} from './useBotConnectors';
import { VaultAccountForm } from './VaultAccountForm';

function statusToneClass(status: ConnectorAccountStatus): string {
  switch (status) {
    case 'active':
      return 'bg-[hsl(var(--success)/0.14)] text-[var(--status-success-text)]';
    case 'expired':
      return 'bg-[hsl(var(--warning)/0.16)] text-[var(--status-warning-text)]';
    case 'revoked':
    case 'error':
      return 'bg-[var(--color-error-muted)] text-[var(--status-danger-text)]';
  }
}

export interface ConnectorAccountPoolModalProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onAccountSaved?: (account: ConnectorAccountRecord) => void;
}

export function ConnectorAccountPoolModal({
  open,
  onOpenChange,
  onAccountSaved,
}: ConnectorAccountPoolModalProps) {
  const { data: accounts = [], isLoading } = useConnectorAccounts();
  const saveAccount = useSaveConnectorAccount();

  const [editingId, setEditingId] = useState<string | null>(null);
  const [provider, setProvider] = useState('github');
  const [label, setLabel] = useState('');
  const [authKind, setAuthKind] = useState<ConnectorAuthKind>('api_key');
  const [status, setStatus] = useState<ConnectorAccountStatus>('active');
  const [secretInput, setSecretInput] = useState('');
  const [formError, setFormError] = useState<string | null>(null);

  const resetForm = () => {
    setEditingId(null);
    setProvider('github');
    setLabel('');
    setAuthKind('api_key');
    setStatus('active');
    setSecretInput('');
    setFormError(null);
  };

  useEffect(() => {
    if (!open) {
      resetForm();
    }
  }, [open]);

  const startEdit = (account: ConnectorAccountRecord) => {
    setEditingId(account.id);
    setProvider(account.provider);
    setLabel(account.label);
    setAuthKind(account.authKind);
    setStatus(account.status);
    setSecretInput('');
    setFormError(null);
  };

  const handleSave = async () => {
    const trimmedProvider = provider.trim();
    const trimmedLabel = label.trim();
    if (!trimmedProvider || !trimmedLabel) {
      setFormError('Provider and account label are required.');
      return;
    }
    setFormError(null);

    try {
      const trimmedSecret = secretInput.trim();
      const saved = await saveAccount.mutateAsync({
        id: editingId,
        provider: trimmedProvider,
        label: trimmedLabel,
        authKind,
        status,
        secretPayload:
          authKind === 'none' || !trimmedSecret
            ? null
            : { secret: trimmedSecret },
      });
      setSecretInput('');
      setEditingId(null);
      setLabel('');
      onAccountSaved?.(saved);
    } catch (err) {
      setFormError(
        err instanceof Error ? err.message : 'Failed to save Vault account.'
      );
    }
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange} className="max-w-2xl">
      <DialogHeader>
        <DialogTitle className="flex items-center gap-2">
          <KeyRound className="h-4 w-4 text-muted-foreground" />
          Host Vault Account Pool
        </DialogTitle>
        <DialogDescription>
          Credentials stay encrypted inside Host Vault and are never written to
          Bot Home or displayed back in plaintext.
        </DialogDescription>
      </DialogHeader>

      <DialogContent className="gap-4">
        <section className="settings-surface rounded-lg p-3">
          <div className="mb-2 flex items-center justify-between">
            <span className="text-xs font-medium text-muted-foreground">
              Stored Vault Accounts ({accounts.length})
            </span>
            {editingId && (
              <Button variant="ghost" size="xs" onClick={resetForm}>
                <Plus className="h-3.5 w-3.5" />
                New Account
              </Button>
            )}
          </div>

          {isLoading ? (
            <p className="py-4 text-center text-xs text-muted-foreground">
              Loading Vault accounts…
            </p>
          ) : accounts.length === 0 ? (
            <EmptyState
              size="compact"
              icon={<Lock />}
              title="No Vault accounts yet"
              description="Add a credential below to reference it from per-Bot connectors."
            />
          ) : (
            <div className="flex flex-col gap-1.5">
              {accounts.map((account) => (
                <div
                  key={account.id}
                  className={`flex items-center justify-between gap-3 rounded-md px-2.5 py-2 transition-colors ${
                    editingId === account.id
                      ? 'bg-[var(--surface-control)]'
                      : 'hover:bg-[var(--surface-control-hover)]'
                  }`}
                >
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center gap-2">
                      <span className="truncate text-sm font-medium text-foreground">
                        {account.label}
                      </span>
                      <span className="rounded-full bg-[var(--surface-control)] px-2 py-0.5 text-2xs font-medium text-muted-foreground">
                        {account.provider}
                      </span>
                      <span
                        className={`rounded-full px-2 py-0.5 text-2xs font-medium ${statusToneClass(account.status)}`}
                      >
                        {account.status}
                      </span>
                    </div>
                    <div className="mt-0.5 flex items-center gap-2 text-xs text-muted-foreground">
                      <span>{account.authKind}</span>
                      <span className="font-mono text-xs">
                        vault:{account.vaultKey}
                      </span>
                      <span className="inline-flex items-center gap-1">
                        <ShieldCheck className="h-3 w-3" />
                        Secret write-only
                      </span>
                    </div>
                  </div>
                  <Button
                    variant="secondary"
                    size="xs"
                    onClick={() => startEdit(account)}
                  >
                    Rotate / Edit
                  </Button>
                </div>
              ))}
            </div>
          )}
        </section>

        <VaultAccountForm
          isEditing={Boolean(editingId)}
          provider={provider}
          onProviderChange={setProvider}
          label={label}
          onLabelChange={setLabel}
          authKind={authKind}
          onAuthKindChange={setAuthKind}
          status={status}
          onStatusChange={setStatus}
          secretInput={secretInput}
          onSecretInputChange={setSecretInput}
          formError={formError}
        />
      </DialogContent>

      <DialogFooter>
        <Button variant="secondary" onClick={() => onOpenChange(false)}>
          Close
        </Button>
        <Button
          variant="primary"
          disabled={saveAccount.isPending}
          onClick={() => void handleSave()}
        >
          {saveAccount.isPending
            ? 'Saving…'
            : editingId
              ? 'Save Account'
              : 'Add to Vault'}
        </Button>
      </DialogFooter>
    </Dialog>
  );
}
