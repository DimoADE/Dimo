import { useTranslation } from 'react-i18next';
import { Pencil, Shield, Trash2 } from 'lucide-react';
import type {
  BotConnectorBindingRecord,
  ConnectorAccountRecord,
  JsonValue,
} from 'shared/types';

import { Button } from '@/components/ui/button';
import { Switch } from '@/components/ui/switch';

import { translateWhoCanAsk } from '../api';
import { IM_CHANNEL_PLATFORMS } from './useBotConnectors';

function getPlatformLabel(
  configJson: JsonValue,
  t: (key: never) => string
): string | null {
  if (
    !configJson ||
    typeof configJson !== 'object' ||
    Array.isArray(configJson)
  ) {
    return null;
  }
  const raw = (configJson as Record<string, JsonValue>).platform;
  if (typeof raw !== 'string' || !raw) return null;
  const found = IM_CHANNEL_PLATFORMS.find((p) => p.id === raw);
  return found ? t(found.labelKey as never) : raw.toUpperCase();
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
  const { t } = useTranslation('bots');
  const platformLabel = getPlatformLabel(binding.configJson, t);

  const whoCanAskLabel = binding.whoCanAsk
    ? (() => {
        const policyText = translateWhoCanAsk(t, binding.whoCanAsk.policy);
        const count = binding.whoCanAsk.allowlist.length;
        return count > 0
          ? t('connectors.binding.whoCanAskWithCount', {
              policy: policyText,
              count,
            })
          : policyText;
      })()
    : null;

  return (
    <div className="flex flex-wrap items-center justify-between gap-3 rounded-md px-2.5 py-2 transition-colors hover:bg-[var(--surface-control-hover)]">
      <div className="min-w-0 flex-1">
        <div className="flex flex-wrap items-center gap-2">
          <span className="font-mono text-sm font-medium text-foreground">
            {binding.bindingId}
          </span>
          {platformLabel && (
            <span className="text-2xs text-muted-foreground">
              {platformLabel}
            </span>
          )}
          {binding.inheritableByWorkers ? (
            <span className="inline-flex items-center gap-1 text-2xs font-medium text-[var(--status-warning-text)]">
              <Shield className="h-3 w-3" aria-hidden="true" />
              {t('connectors.binding.workersInheritable')}
            </span>
          ) : (
            <span className="text-2xs text-muted-foreground">
              {t('connectors.binding.coordinatorOnly')}
            </span>
          )}
        </div>

        <div className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
          <span>
            {account
              ? t('connectors.binding.accountLabel', {
                  name: `${account.label} (${account.provider})`,
                })
              : t('connectors.binding.noAccount')}
          </span>
          {binding.allowedTools.length > 0 && (
            <span className="font-mono">
              {t('connectors.binding.toolsLabel', {
                tools: binding.allowedTools.join(', '),
              })}
            </span>
          )}
          {whoCanAskLabel && (
            <span>
              {t('connectors.binding.whoCanAskLabel', {
                policy: whoCanAskLabel,
              })}
            </span>
          )}
        </div>
      </div>

      <div className="flex items-center gap-1.5">
        <Switch
          aria-label={t('connectors.binding.toggleAria', {
            id: binding.bindingId,
          })}
          checked={binding.enabled}
          onCheckedChange={() => onToggleEnabled(binding)}
        />
        <Button
          variant="ghost"
          size="icon"
          aria-label={t('connectors.binding.editAria', {
            id: binding.bindingId,
          })}
          onClick={() => onEdit(binding)}
        >
          <Pencil className="h-3.5 w-3.5" aria-hidden="true" />
        </Button>
        <Button
          variant="ghost"
          size="icon"
          aria-label={t('connectors.binding.deleteAria', {
            id: binding.bindingId,
          })}
          onClick={() => onDelete(binding)}
        >
          <Trash2
            className="h-3.5 w-3.5 text-[var(--status-danger-text)]"
            aria-hidden="true"
          />
        </Button>
      </div>
    </div>
  );
}
