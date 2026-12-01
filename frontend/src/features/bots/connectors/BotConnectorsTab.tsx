import { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { KeyRound, MessageSquare, Plug, Plus, Webhook } from 'lucide-react';
import type {
  BotConnectorBindingRecord,
  ConnectorAccountRecord,
  ConnectorBindingKind,
  ConnectorOwnerKind,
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
import { ConnectorAccountPoolModal } from './ConnectorAccountPoolModal';
import { ConnectorBindingDialog } from './ConnectorBindingDialog';
import { ConnectorBindingRow } from './ConnectorBindingRow';
import {
  useBotConnectorBindings,
  useConnectorAccounts,
  useDeleteConnectorBinding,
  useUpsertConnectorBinding,
} from './useBotConnectors';

interface SectionConfig {
  kind: ConnectorBindingKind;
  titleKey: string;
  icon: React.ReactNode;
}

const SECTIONS: SectionConfig[] = [
  {
    kind: 'mcp_server',
    titleKey: 'connectors.section.mcp.title',
    icon: (
      <Plug className="h-3.5 w-3.5 text-muted-foreground" aria-hidden="true" />
    ),
  },
  {
    kind: 'im_channel',
    titleKey: 'connectors.section.im.title',
    icon: (
      <MessageSquare
        className="h-3.5 w-3.5 text-muted-foreground"
        aria-hidden="true"
      />
    ),
  },
  {
    kind: 'pulse_source',
    titleKey: 'connectors.section.webhook.title',
    icon: (
      <Webhook
        className="h-3.5 w-3.5 text-muted-foreground"
        aria-hidden="true"
      />
    ),
  },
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
    <div className="flex flex-col gap-2.5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h3 className="text-xs font-semibold text-foreground">
          {botName
            ? t('connectors.titleWithBot', { botName })
            : t('connectors.title')}
        </h3>
        <div className="flex items-center gap-1.5">
          <Button
            variant="secondary"
            size="xs"
            onClick={() => setVaultModalOpen(true)}
          >
            <KeyRound className="h-3 w-3" aria-hidden="true" />
            {t('connectors.manageAccountsCount', { count: accounts.length })}
          </Button>
          <Button
            variant="primary"
            size="xs"
            onClick={() => openCreate('mcp_server')}
          >
            <Plus className="h-3 w-3" aria-hidden="true" />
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
        <div className="settings-surface rounded-lg px-3.5 py-5 text-center text-xs text-muted-foreground">
          {t('connectors.loading')}
        </div>
      ) : (
        <div className="settings-surface divide-y divide-[var(--border-subtle)] overflow-hidden rounded-lg">
          {SECTIONS.map((section) => {
            const sectionBindings = bindings.filter(
              (b) => b.connectorKind === section.kind
            );
            const title = t(section.titleKey as never);

            return (
              <section
                key={section.kind}
                aria-label={title}
                className="flex flex-col gap-2 px-3.5 py-2.5"
              >
                <div className="flex items-center justify-between gap-2">
                  <div className="flex min-w-0 items-center gap-2">
                    {section.icon}
                    <h4 className="truncate text-xs font-medium text-foreground">
                      {title}
                    </h4>
                    {sectionBindings.length > 0 ? (
                      <span className="font-mono text-2xs tabular-nums text-muted-foreground">
                        {sectionBindings.length}
                      </span>
                    ) : null}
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

                {sectionBindings.length > 0 ? (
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
                ) : null}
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
