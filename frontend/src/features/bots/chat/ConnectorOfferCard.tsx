import { useState } from 'react';
import { Check, Plug, ShieldCheck, X } from 'lucide-react';
import type {
  BotConnectorBindingRecord,
  BotConnectorOffer,
} from 'shared/types';
import { Button } from '@/components/ui/button';
import { useAcceptConnectorOfferMutation } from '../api';

export interface ConnectorOfferCardProps {
  offer: BotConnectorOffer;
  onAccepted?: (binding: BotConnectorBindingRecord) => void;
  onDismiss?: (offerId: string) => void;
}

const CONNECTOR_KIND_LABELS: Record<BotConnectorOffer['connectorKind'], string> =
  {
    mcp_server: 'MCP Server',
    im_channel: 'IM Channel',
    pulse_source: 'Pulse Source',
  };

export function ConnectorOfferCard({
  offer,
  onAccepted,
  onDismiss,
}: ConnectorOfferCardProps) {
  const [inheritableByWorkers, setInheritableByWorkers] = useState(
    offer.inheritableByWorkers
  );
  const [acceptedBinding, setAcceptedBinding] =
    useState<BotConnectorBindingRecord | null>(null);
  const [errorText, setErrorText] = useState<string | null>(null);

  const acceptMutation = useAcceptConnectorOfferMutation();

  const handleAccept = async () => {
    setErrorText(null);
    try {
      const binding = await acceptMutation.mutateAsync({
        botId: offer.botId,
        offerId: offer.offerId,
        bindingId: offer.suggestedBindingId,
        connectorKind: offer.connectorKind,
        accountId: offer.suggestedAccountId,
        allowedTools: offer.suggestedAllowedTools,
        inheritableByWorkers,
      });
      setAcceptedBinding(binding);
      onAccepted?.(binding);
    } catch (error) {
      setErrorText(
        error instanceof Error
          ? error.message
          : 'Failed to bind connector to this bot.'
      );
    }
  };

  return (
    <div
      data-testid={`connector-offer-card-${offer.offerId}`}
      className="settings-surface rounded-lg border border-[var(--border-subtle)] p-3.5 space-y-2.5"
    >
      <div className="flex items-start justify-between gap-2">
        <div className="flex items-center gap-2 min-w-0">
          <span className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-md bg-[var(--surface-control)] text-foreground">
            <Plug className="h-3.5 w-3.5" aria-hidden="true" />
          </span>
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="text-sm font-semibold text-foreground">
                {offer.provider}
              </span>
              <span className="rounded-full bg-[var(--surface-control)] px-2 py-0.5 text-xs text-muted-foreground">
                {CONNECTOR_KIND_LABELS[offer.connectorKind]}
              </span>
            </div>
            <div className="font-mono text-xs text-muted-foreground truncate">
              {offer.suggestedBindingId}
            </div>
          </div>
        </div>

        {acceptedBinding && (
          <span className="inline-flex items-center gap-1 rounded-full bg-[hsl(var(--success)/0.14)] px-2 py-0.5 text-xs font-medium text-[var(--status-success-text)]">
            <ShieldCheck className="h-3 w-3" aria-hidden="true" />
            Bound
          </span>
        )}
      </div>

      <p className="text-xs leading-relaxed text-muted-foreground">
        {offer.reason}
      </p>

      {offer.suggestedAllowedTools.length > 0 && (
        <div className="flex flex-wrap items-center gap-1.5">
          <span className="text-xs text-muted-foreground">Tools:</span>
          {offer.suggestedAllowedTools.map((tool) => (
            <span
              key={tool}
              className="rounded-sm bg-[var(--surface-control)] px-1.5 py-0.5 font-mono text-xs text-foreground"
            >
              {tool}
            </span>
          ))}
        </div>
      )}

      {!acceptedBinding && (
        <label className="flex items-center gap-2 text-xs text-muted-foreground cursor-pointer select-none">
          <input
            type="checkbox"
            checked={inheritableByWorkers}
            onChange={(event) => setInheritableByWorkers(event.target.checked)}
            className="h-3.5 w-3.5 rounded-sm border border-[var(--border-strong)]"
          />
          <span>Allow dispatched Workers to inherit this connector</span>
        </label>
      )}

      {errorText && (
        <p className="text-xs text-[var(--status-danger-text)]" role="alert">
          {errorText}
        </p>
      )}

      {!acceptedBinding && (
        <div className="flex items-center justify-end gap-2 pt-0.5">
          {onDismiss && (
            <Button
              type="button"
              variant="ghost"
              size="sm"
              disabled={acceptMutation.isPending}
              onClick={() => onDismiss(offer.offerId)}
            >
              <X className="h-3.5 w-3.5" aria-hidden="true" />
              Dismiss
            </Button>
          )}
          <Button
            type="button"
            variant="primary"
            size="sm"
            disabled={acceptMutation.isPending}
            onClick={() => void handleAccept()}
          >
            <Check className="h-3.5 w-3.5" aria-hidden="true" />
            Accept
          </Button>
        </div>
      )}
    </div>
  );
}
