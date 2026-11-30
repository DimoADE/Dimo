import { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { KeyRound, MessageSquare, Plug, Plus, Webhook } from 'lucide-react';
import type { BotConnectorBindingRecord, ConnectorAccountRecord, ConnectorBindingKind, ConnectorOwnerKind } from 'shared/types';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { EmptyState } from '@/components/ui/empty-state';
import { ConnectorAccountPoolModal } from './ConnectorAccountPoolModal';
import { ConnectorBindingDialog } from './ConnectorBindingDialog';
import { ConnectorBindingRow } from './ConnectorBindingRow';
import { useBotConnectorBindings, useConnectorAccounts, useDeleteConnectorBinding, useUpsertConnectorBinding } from './useBotConnectors';

interface SectionConfig {
  kind: ConnectorBindingKind;
  titleKey: string;
  subtitleKey: string;
  emptyTitleKey: string;
  icon: React.ReactNode;
}

const SECTIONS: SectionConfig[] = [
  { kind: 'mcp_server', titleKey: 'connectors.section.mcp.title', subtitleKey: 'connectors.section.mcp.desc', emptyTitleKey: 'connectors.section.mcp.empty', icon: <Plug className="h-4 w-4 text-muted-foreground" aria-hidden="true" /> },
  { kind: 'im_channel', titleKey: 'connectors.section.im.title', subtitleKey: 'connectors.section.im.desc', emptyTitleKey: 'connectors.section.im.empty', icon: <MessageSquare className="h-4 w-4 text-muted-foreground" aria-hidden="true" /> },
  { kind: 'pulse_source', titleKey: 'connectors.section.webhook.title', subtitleKey: 'connectors.section.webhook.desc', emptyTitleKey: 'connectors.section.webhook.empty', icon: <Webhook className="h-4 w-4 text-muted-foreground" aria-hidden="true" /> },
];

export interface BotConnectorsTabProps {
  botId: string;
  botName?: string;
  ownerKind?: ConnectorOwnerKind;
}

export function BotConnectorsTab({
  botId,
  botName,
  ownerKind = 'bot',
}: BotConnectorsTabProps) {
  const { t } = useTranslation('bots');
  const {
    data: bindings = [],
    isLoading: loadingBindings,
    error: bindingsError,
  } = useBotConnectorBindings(botId, ownerKind);
  const { data: accounts = [] } = useConnectorAccounts();
  const upsertBinding = useUpsertConnectorBinding();
  const deleteBinding = useDeleteConnectorBinding();

  const [bindingDialogOpen, setBindingDialogOpen] = useState(false);
  const [vaultModalOpen, setVaultModalOpen] = useState(false);
  const [dialogInitialKind, setDialogInitialKind] =
    useState<ConnectorBindingKind>('mcp_server');
  const [editingBinding, setEditingBinding] =
    useState<BotConnectorBindingRecord | null>(null);
  const [pendingDelete, setPendingDelete] =
    useState<BotConnectorBindingRecord | null>(null);

  useEffect(() => {
    setPendingDelete(null);
    setEditingBinding(null);
    setBindingDialogOpen(false);
  }, [botId]);

  const accountsById = useMemo(() => {
    const map = new Map<string, ConnectorAccountRecord>();
    for (const acc of accounts) {
      map.set(acc.id, acc);
    }
    return map;
  }, [accounts]);

  const openCreate = (kind: ConnectorBindingKind) => {
    setEditingBinding(null);
    setDialogInitialKind(kind);
    setBindingDialogOpen(true);
  };

  const openEdit = (binding: BotConnectorBindingRecord) => {
    setEditingBinding(binding);
    setDialogInitialKind(binding.connectorKind);
    setBindingDialogOpen(true);
  };

  const handleToggleEnabled = (binding: BotConnectorBindingRecord) => {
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
      enabled: !binding.enabled,
    });
  };

  const handleConfirmDelete = async () => {
    if (!pendingDelete) return;
    try {
      await deleteBinding.mutateAsync({
        ownerKind: pendingDelete.ownerKind,
        ownerId: pendingDelete.ownerId,
        bindingId: pendingDelete.bindingId,
      });
      setPendingDelete(null);
    } catch {
      // Error surfaced via deleteBinding.error alert.
    }
  };

  const actionError = upsertBinding.error ?? deleteBinding.error;

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="min-w-0">
          <h2 className="text-base font-semibold text-foreground">
            {botName
              ? t('connectors.titleWithBot', { botName })
              : t('connectors.title')}
          </h2>
          <p className="text-xs text-muted-foreground">
            {t('connectors.subtitle')}
          </p>
        </div>
        <div className="flex items-center gap-2">
          <Button
            variant="secondary"
            size="sm"
            onClick={() => setVaultModalOpen(true)}
          >
            <KeyRound className="h-3.5 w-3.5" aria-hidden="true" />
            {t('connectors.manageAccountsCount', { count: accounts.length })}
          </Button>
          <Button
            variant="primary"
            size="sm"
            onClick={() => openCreate('mcp_server')}
          >
            <Plus className="h-3.5 w-3.5" aria-hidden="true" />
            {t('connectors.addConnector')}
          </Button>
        </div>
      </div>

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
        <div className="settings-surface rounded-lg p-6 text-center text-xs text-muted-foreground">
          {t('connectors.loading')}
        </div>
      ) : (
        <div className="flex flex-col gap-3">
          {SECTIONS.map((section) => {
            const sectionBindings = bindings.filter(
              (b) => b.connectorKind === section.kind
            );
            const title = t(section.titleKey as never);

            return (
              <section
                key={section.kind}
                aria-label={title}
                className="settings-surface rounded-lg p-3.5"
              >
                <div className="mb-2.5 flex items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    {section.icon}
                    <div>
                      <div className="flex items-center gap-2">
                        <h3 className="text-sm font-semibold text-foreground">
                          {title}
                        </h3>
                        <span className="rounded-full bg-[var(--surface-control)] px-2 py-0.5 text-2xs font-medium text-muted-foreground">
                          {sectionBindings.length}
                        </span>
                      </div>
                      <p className="text-xs text-muted-foreground">
                        {t(section.subtitleKey as never)}
                      </p>
                    </div>
                  </div>
                  <Button
                    variant="secondary"
                    size="xs"
                    onClick={() => openCreate(section.kind)}
                  >
                    <Plus className="h-3 w-3" aria-hidden="true" />
                    {t('common.add')}
                  </Button>
                </div>

                {sectionBindings.length === 0 ? (
                  <EmptyState
                    size="compact"
                    title={t(section.emptyTitleKey as never)}
                    description={t('connectors.empty')}
                  />
                ) : (
                  <div className="flex flex-col gap-1.5">
                    {sectionBindings.map((binding) => (
                      <ConnectorBindingRow
                        key={binding.id}
                        binding={binding}
                        account={
                          binding.accountId
                            ? (accountsById.get(binding.accountId) ?? null)
                            : null
                        }
                        onToggleEnabled={handleToggleEnabled}
                        onEdit={openEdit}
                        onDelete={setPendingDelete}
                      />
                    ))}
                  </div>
                )}
              </section>
            );
          })}
        </div>
      )}

      <ConnectorBindingDialog
        open={bindingDialogOpen}
        onOpenChange={setBindingDialogOpen}
        ownerId={botId}
        ownerKind={ownerKind}
        initialKind={dialogInitialKind}
        binding={editingBinding}
        accounts={accounts}
        onOpenVaultPool={() => setVaultModalOpen(true)}
      />

      <ConnectorAccountPoolModal
        open={vaultModalOpen}
        onOpenChange={setVaultModalOpen}
      />

      <Dialog
        open={pendingDelete !== null}
        onOpenChange={(open) => {
          if (!open) setPendingDelete(null);
        }}
        className="max-w-sm"
      >
        <DialogHeader>
          <DialogTitle>{t('connectors.binding.confirmDeleteTitle')}</DialogTitle>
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
