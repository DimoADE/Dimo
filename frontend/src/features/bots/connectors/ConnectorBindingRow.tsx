import { Pencil, Shield, Trash2 } from 'lucide-react';
import type {
  BotConnectorBindingRecord,
  ConnectorAccountRecord,
  JsonValue,
} from 'shared/types';

import { Button } from '@/components/ui/button';
import { Switch } from '@/components/ui/switch';

import {
  IM_CHANNEL_PLATFORMS,
  WHO_CAN_ASK_POLICY_OPTIONS,
} from './useBotConnectors';

function formatPlatform(configJson: JsonValue): string | null {
  if (!configJson || typeof configJson !== 'object' || Array.isArray(configJson)) {
    return null;
  }
  const raw = (configJson as Record<string, JsonValue>).platform;
  if (typeof raw !== 'string' || !raw) return null;
  return (
    IM_CHANNEL_PLATFORMS.find((p) => p.id === raw)?.label ?? raw.toUpperCase()
  );
}

function formatWhoCanAsk(binding: BotConnectorBindingRecord): string | null {
  if (!binding.whoCanAsk) return null;
  const label =
    WHO_CAN_ASK_POLICY_OPTIONS.find(
      (opt) => opt.value === binding.whoCanAsk?.policy
    )?.label ?? binding.whoCanAsk.policy;
  const count = binding.whoCanAsk.allowlist.length;
  return count > 0 ? `${label} (${count})` : label;
}

export interface ConnectorBindingRowProps {
  binding: BotConnectorBindingRecord;
  account: ConnectorAccountRecord | null;
  onToggleEnabled: (binding: BotConnectorBindingRecord) => void;
  onEdit: (binding: BotConnectorBindingRecord) => void;
  onDelete: (binding: BotConnectorBindingRecord) => void;
}

export function ConnectorBindingRow({
  binding,
  account,
  onToggleEnabled,
  onEdit,
  onDelete,
}: ConnectorBindingRowProps) {
  const platformLabel = formatPlatform(binding.configJson);
  const whoCanAskLabel = formatWhoCanAsk(binding);

  return (
    <div className="flex flex-wrap items-center justify-between gap-3 rounded-md px-2.5 py-2 transition-colors hover:bg-[var(--surface-control-hover)]">
      <div className="min-w-0 flex-1">
        <div className="flex flex-wrap items-center gap-1.5">
          <span className="font-mono text-sm font-medium text-foreground">
            {binding.bindingId}
          </span>
          {platformLabel && (
            <span className="rounded-full bg-[var(--surface-control)] px-2 py-0.5 text-2xs font-medium text-muted-foreground">
              {platformLabel}
            </span>
          )}
          {binding.inheritableByWorkers ? (
            <span className="inline-flex items-center gap-1 rounded-full bg-[hsl(var(--warning)/0.16)] px-2 py-0.5 text-2xs font-medium text-[var(--status-warning-text)]">
              <Shield className="h-3 w-3" />
              Workers inheritable
            </span>
          ) : (
            <span className="rounded-full bg-[var(--surface-control)] px-2 py-0.5 text-2xs font-medium text-muted-foreground">
              Coordinator only
            </span>
          )}
        </div>

        <div className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
          <span>
            Vault:{' '}
            {account ? `${account.label} (${account.provider})` : 'Unlinked'}
          </span>
          {binding.allowedTools.length > 0 && (
            <span className="font-mono">
              Tools: {binding.allowedTools.join(', ')}
            </span>
          )}
          {whoCanAskLabel && <span>WhoCanAsk: {whoCanAskLabel}</span>}
        </div>
      </div>

      <div className="flex items-center gap-1.5">
        <Switch
          aria-label={`Toggle ${binding.bindingId}`}
          checked={binding.enabled}
          onCheckedChange={() => onToggleEnabled(binding)}
        />
        <Button
          variant="ghost"
          size="icon"
          aria-label={`Edit ${binding.bindingId}`}
          onClick={() => onEdit(binding)}
        >
          <Pencil className="h-3.5 w-3.5" />
        </Button>
        <Button
          variant="ghost"
          size="icon"
          aria-label={`Remove ${binding.bindingId}`}
          onClick={() => onDelete(binding)}
        >
          <Trash2 className="h-3.5 w-3.5 text-[var(--status-danger-text)]" />
        </Button>
      </div>
    </div>
  );
}
