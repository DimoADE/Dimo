import { useMemo, useState } from 'react';
import { KeyRound, MessageSquare, Plug, Plus, Webhook } from 'lucide-react';
import type {
  BotConnectorBindingRecord,
  ConnectorAccountRecord,
  ConnectorBindingKind,
  ConnectorOwnerKind,
} from 'shared/types';

import { Button } from '@/components/ui/button';
import { EmptyState } from '@/components/ui/empty-state';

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
  title: string;
  subtitle: string;
  emptyTitle: string;
  icon: React.ReactNode;
}

const SECTIONS: SectionConfig[] = [
  {
    kind: 'mcp_server',
    title: 'MCP Servers',
    subtitle: 'Exposed exclusively via per-Bot loopback relay.',
    emptyTitle: 'No MCP servers bound',
    icon: <Plug className="h-4 w-4 text-muted-foreground" />,
  },
  {
    kind: 'im_channel',
    title: 'IM Channels',
    subtitle: 'Feishu, Telegram, QQ, WeCom, and Slack with WhoCanAsk guards.',
    emptyTitle: 'No IM channels bound',
    icon: <MessageSquare className="h-4 w-4 text-muted-foreground" />,
  },
  {
    kind: 'pulse_source',
    title: 'Pulse Webhooks',
    subtitle: 'Inbound event sources routed directly to this Bot.',
    emptyTitle: 'No Pulse webhooks bound',
    icon: <Webhook className="h-4 w-4 text-muted-foreground" />,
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
  const { data: bindings = [], isLoading: loadingBindings } =
    useBotConnectorBindings(botId, ownerKind);
  const { data: accounts = [] } = useConnectorAccounts();
  const upsertBinding = useUpsertConnectorBinding();
  const deleteBinding = useDeleteConnectorBinding();

  const [bindingDialogOpen, setBindingDialogOpen] = useState(false);
  const [vaultModalOpen, setVaultModalOpen] = useState(false);
  const [dialogInitialKind, setDialogInitialKind] =
    useState<ConnectorBindingKind>('mcp_server');
  const [editingBinding, setEditingBinding] =
    useState<BotConnectorBindingRecord | null>(null);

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

  const handleDelete = (binding: BotConnectorBindingRecord) => {
    deleteBinding.mutate({
      ownerKind: binding.ownerKind,
      ownerId: binding.ownerId,
      bindingId: binding.bindingId,
    });
  };

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="min-w-0">
          <h2 className="text-base font-semibold text-foreground">
            {botName ? `${botName} · Connectors` : 'Bot Connectors'}
          </h2>
          <p className="text-xs text-muted-foreground">
            Bindings are scoped strictly to this Bot; Vault secrets stay in Host
            process memory.
          </p>
        </div>
        <div className="flex items-center gap-2">
          <Button
            variant="secondary"
            size="sm"
            onClick={() => setVaultModalOpen(true)}
          >
            <KeyRound className="h-3.5 w-3.5" />
            Vault Pool ({accounts.length})
          </Button>
          <Button
            variant="primary"
            size="sm"
            onClick={() => openCreate('mcp_server')}
          >
            <Plus className="h-3.5 w-3.5" />
            Bind Connector
          </Button>
        </div>
      </div>

      {loadingBindings ? (
        <div className="settings-surface rounded-lg p-6 text-center text-xs text-muted-foreground">
          Loading Bot connectors…
        </div>
      ) : (
        <div className="flex flex-col gap-3">
          {SECTIONS.map((section) => {
            const sectionBindings = bindings.filter(
              (b) => b.connectorKind === section.kind
            );

            return (
              <section
                key={section.kind}
                aria-label={section.title}
                className="settings-surface rounded-lg p-3.5"
              >
                <div className="mb-2.5 flex items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    {section.icon}
                    <div>
                      <div className="flex items-center gap-2">
                        <h3 className="text-sm font-semibold text-foreground">
                          {section.title}
                        </h3>
                        <span className="rounded-full bg-[var(--surface-control)] px-2 py-0.5 text-2xs font-medium text-muted-foreground">
                          {sectionBindings.length}
                        </span>
                      </div>
                      <p className="text-xs text-muted-foreground">
                        {section.subtitle}
                      </p>
                    </div>
                  </div>
                  <Button
                    variant="secondary"
                    size="xs"
                    onClick={() => openCreate(section.kind)}
                  >
                    <Plus className="h-3 w-3" />
                    Add
                  </Button>
                </div>

                {sectionBindings.length === 0 ? (
                  <EmptyState
                    size="compact"
                    title={section.emptyTitle}
                    description="No bindings attached to this Bot."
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
                        onDelete={handleDelete}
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
    </div>
  );
}
