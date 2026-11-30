import { useEffect, useMemo, useState } from 'react';
import { KeyRound, ShieldCheck } from 'lucide-react';
import type {
  BotRecord,
  ConnectorAccountRecord,
  ConnectorBindingKind,
  JsonValue,
} from 'shared/types';

import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Checkbox } from '@/components/ui/checkbox';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';

import { useUpsertConnectorBinding } from '../connectors';

const IM_PROVIDERS = new Set([
  'feishu',
  'lark',
  'telegram',
  'qq',
  'wecom',
  'slack',
  'discord',
  'whatsapp',
]);

export interface ConnectorMigrationModalProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  bots: readonly BotRecord[];
  accounts: readonly ConnectorAccountRecord[];
  onCompleted?: (appliedCount: number) => void;
  onSkip?: () => void;
}

function inferConnectorKind(account: ConnectorAccountRecord): ConnectorBindingKind {
  const provider = account.provider.trim().toLowerCase();
  if (
    IM_PROVIDERS.has(provider) ||
    account.authKind === 'bot_token' ||
    account.authKind === 'app_secret'
  ) {
    return 'im_channel';
  }
  return 'mcp_server';
}

function deriveMigratedBindingId(account: ConnectorAccountRecord): string {
  const slug = `${account.provider}-${account.label}`
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 48);
  return slug || `connector-${account.id.slice(0, 8)}`;
}

function buildMigratedConfigJson(
  account: ConnectorAccountRecord,
  kind: ConnectorBindingKind
): JsonValue {
  const provider = account.provider.trim().toLowerCase();
  return kind === 'im_channel' ? { platform: provider } : { provider };
}

const pairKey = (accountId: string, botId: string) => `${accountId}::${botId}`;

export function ConnectorMigrationModal({
  open,
  onOpenChange,
  bots,
  accounts,
  onCompleted,
  onSkip,
}: ConnectorMigrationModalProps) {
  const upsertBinding = useUpsertConnectorBinding();
  const [selected, setSelected] = useState<Set<string>>(() => new Set());
  const [isApplying, setIsApplying] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    setSelected(new Set());
    setError(null);
  }, [open]);

  const totalPairs = bots.length * accounts.length;
  const selectedCount = selected.size;
  const allSelected = totalPairs > 0 && selectedCount === totalPairs;

  const accountMeta = useMemo(
    () =>
      accounts.map((account) => ({
        account,
        kind: inferConnectorKind(account),
        bindingId: deriveMigratedBindingId(account),
      })),
    [accounts]
  );

  const togglePair = (accountId: string, botId: string, checked: boolean) => {
    setSelected((prev) => {
      const next = new Set(prev);
      const key = pairKey(accountId, botId);
      if (checked) next.add(key);
      else next.delete(key);
      return next;
    });
  };

  const toggleAll = () => {
    if (allSelected) {
      setSelected(new Set());
      return;
    }
    const next = new Set<string>();
    for (const account of accounts) {
      for (const bot of bots) next.add(pairKey(account.id, bot.id));
    }
    setSelected(next);
  };

  const handleSkip = () => {
    setError(null);
    onSkip?.();
    onOpenChange(false);
  };

  const handleApply = async () => {
    if (selectedCount === 0) {
      handleSkip();
      return;
    }
    setError(null);
    setIsApplying(true);

    try {
      let applied = 0;
      for (const { account, kind, bindingId } of accountMeta) {
        for (const bot of bots) {
          if (!selected.has(pairKey(account.id, bot.id))) continue;
          await upsertBinding.mutateAsync({
            ownerKind: 'bot',
            ownerId: bot.id,
            bindingId,
            connectorKind: kind,
            accountId: account.id,
            configJson: buildMigratedConfigJson(account, kind),
            allowedTools: [],
            inheritableByWorkers: false,
            whoCanAsk:
              kind === 'im_channel'
                ? { policy: 'owner_only', allowlist: [] }
                : null,
            enabled: true,
          });
          applied += 1;
        }
      }
      onCompleted?.(applied);
      onOpenChange(false);
    } catch (err) {
      setError(
        err instanceof Error ? err.message : 'Failed to apply connector bindings.'
      );
    } finally {
      setIsApplying(false);
    }
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange} className="max-w-xl">
      <DialogHeader>
        <DialogTitle className="flex items-center gap-2">
          <ShieldCheck className="h-4 w-4 text-foreground" />
          Assign Migrated Connectors
        </DialogTitle>
        <DialogDescription>
          Legacy global credentials were moved to Host Vault. Choose which Bots
          should inherit each connector.
        </DialogDescription>
      </DialogHeader>

      <DialogContent className="gap-3">
        <div className="flex items-center justify-between gap-2 text-xs text-muted-foreground">
          <span>
            {accounts.length} Vault {accounts.length === 1 ? 'account' : 'accounts'} ·{' '}
            {bots.length} {bots.length === 1 ? 'Bot' : 'Bots'}
          </span>
          {totalPairs > 0 && (
            <Button variant="ghost" size="xs" disabled={isApplying} onClick={toggleAll}>
              {allSelected ? 'Clear all' : 'Select all'}
            </Button>
          )}
        </div>

        {accounts.length === 0 || bots.length === 0 ? (
          <div className="settings-surface rounded-lg p-4 text-sm text-muted-foreground">
            No migrated connectors or Bots require assignment.
          </div>
        ) : (
          <div className="flex max-h-80 flex-col gap-2.5 overflow-y-auto pr-0.5">
            {accountMeta.map(({ account, kind }) => (
              <section
                key={account.id}
                aria-label={account.label}
                className="settings-surface flex flex-col gap-2 rounded-lg p-3"
              >
                <div className="flex items-center justify-between gap-2">
                  <div className="flex min-w-0 items-center gap-2">
                    <KeyRound className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
                    <span className="truncate text-sm font-medium text-foreground">
                      {account.label}
                    </span>
                    <span className="truncate font-mono text-xs text-muted-foreground">
                      {account.provider}
                    </span>
                  </div>
                  <Badge variant="secondary">
                    {kind === 'im_channel' ? 'IM Channel' : 'MCP Server'}
                  </Badge>
                </div>

                <div className="grid grid-cols-1 gap-1.5 sm:grid-cols-2">
                  {bots.map((bot) => {
                    const isChecked = selected.has(pairKey(account.id, bot.id));
                    const checkboxId = `migrate-${account.id}-${bot.id}`;
                    return (
                      <label
                        key={bot.id}
                        htmlFor={checkboxId}
                        className="flex cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 text-sm text-foreground hover:bg-muted/60"
                      >
                        <Checkbox
                          id={checkboxId}
                          checked={isChecked}
                          disabled={isApplying}
                          onCheckedChange={(checked) =>
                            togglePair(account.id, bot.id, checked)
                          }
                        />
                        <span className="truncate">{bot.name}</span>
                        <span className="ml-auto truncate font-mono text-xs text-muted-foreground">
                          {bot.slug}
                        </span>
                      </label>
                    );
                  })}
                </div>
              </section>
            ))}
          </div>
        )}

        {error && (
          <p role="alert" className="text-xs text-[var(--status-danger-text)]">
            {error}
          </p>
        )}
      </DialogContent>

      <DialogFooter>
        <Button variant="secondary" disabled={isApplying} onClick={handleSkip}>
          Skip for now
        </Button>
        <Button
          variant="primary"
          disabled={isApplying || selectedCount === 0}
          onClick={() => void handleApply()}
        >
          {isApplying
            ? 'Applying…'
            : selectedCount > 0
              ? `Apply ${selectedCount} ${selectedCount === 1 ? 'Binding' : 'Bindings'}`
              : 'Apply Bindings'}
        </Button>
      </DialogFooter>
    </Dialog>
  );
}
