import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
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

import { translateAccountStatus, translateAuthKind } from '../api';
import {
  useConnectorAccounts,
  useSaveConnectorAccount,
} from './useBotConnectors';
import { VaultAccountForm } from './VaultAccountForm';

function statusToneClass(status: ConnectorAccountStatus): string {
  switch (status) {
    case 'active':
      return 'text-[var(--status-success-text)]';
    case 'expired':
      return 'text-[var(--status-warning-text)]';
    case 'revoked':
    case 'error':
      return 'text-[var(--status-danger-text)]';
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
  const { t } = useTranslation('bots');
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
      setFormError(t('connectors.vault.requiredError'));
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
        err instanceof Error ? err.message : t('connectors.vault.error')
      );
    }
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange} className="max-w-2xl">
      <DialogHeader>
        <DialogTitle className="flex items-center gap-2">
          <KeyRound
            className="h-4 w-4 text-muted-foreground"
            aria-hidden="true"
          />
          {t('connectors.vault.title')}
        </DialogTitle>
        <DialogDescription>{t('connectors.vault.subtitle')}</DialogDescription>
      </DialogHeader>

      <DialogContent className="gap-4">
        <section className="settings-surface rounded-lg p-3">
          <div className="mb-2 flex items-center justify-between">
            <span className="text-xs font-medium text-muted-foreground">
              {t('connectors.vault.storedCount', { count: accounts.length })}
            </span>
            {editingId && (
              <Button variant="ghost" size="xs" onClick={resetForm}>
                <Plus className="h-3.5 w-3.5" aria-hidden="true" />
                {t('connectors.vault.newAccount')}
              </Button>
            )}
          </div>

          {isLoading ? (
            <p className="py-4 text-center text-xs text-muted-foreground">
              {t('connectors.vault.loading')}
            </p>
          ) : accounts.length === 0 ? (
            <EmptyState
              size="compact"
              icon={<Lock />}
              title={t('connectors.vault.empty')}
              description={t('connectors.vault.emptyHint')}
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
                      <span className="font-mono text-2xs text-muted-foreground">
                        {account.provider}
                      </span>
                      <span
                        className={`text-2xs font-medium ${statusToneClass(account.status)}`}
                      >
                        {translateAccountStatus(t, account.status)}
                      </span>
                    </div>
                    <div className="mt-0.5 flex items-center gap-2 text-xs text-muted-foreground">
                      <span>{translateAuthKind(t, account.authKind)}</span>
                      <span className="font-mono text-xs">
                        {account.vaultKey}
                      </span>
                      <span className="inline-flex items-center gap-1">
                        <ShieldCheck className="h-3 w-3" aria-hidden="true" />
                        {t('connectors.vault.secretWriteOnly')}
                      </span>
                    </div>
                  </div>
                  <Button
                    variant="secondary"
                    size="xs"
                    onClick={() => startEdit(account)}
                  >
                    {t('connectors.vault.rotateEdit')}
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
          {t('common.close')}
        </Button>
        <Button
          variant="primary"
          disabled={saveAccount.isPending}
          onClick={() => void handleSave()}
        >
          {saveAccount.isPending
            ? t('connectors.vault.saving')
            : editingId
              ? t('connectors.vault.saveAccount')
              : t('connectors.vault.addToVault')}
        </Button>
      </DialogFooter>
    </Dialog>
  );
}
