import { useState } from 'react';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';
import { Check, ExternalLink, Plug, X } from 'lucide-react';
import type {
  BotConnectorBindingRecord,
  BotConnectorOffer,
  BotConnectorOfferRecord,
  ConnectorBindingKind,
} from 'shared/types';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import {
  botV2Keys,
  translateConnectorKind,
  useBotV2Api,
} from '../api';
import type { AcceptConnectorOfferInput } from '../api/botV2Api';
import {
  parseGuidedProviderId,
  type GuidedConnectorProviderId,
} from '../connectors/guidedConnectorProviders';

export function isGroupOriginOffer(
  offer: { origin?: { kind?: string; groupId?: string | null } | null }
): boolean {
  return (
    offer.origin?.kind === 'group_chat' ||
    Boolean(offer.origin?.groupId && offer.origin.groupId.trim().length > 0)
  );
}

export function extractOfferSuggestedConfig(
  raw: BotConnectorOfferRecord
): Record<string, unknown> | null {
  return raw.suggestedConfig &&
    typeof raw.suggestedConfig === 'object' &&
    !Array.isArray(raw.suggestedConfig)
    ? (raw.suggestedConfig as Record<string, unknown>)
    : null;
}

export function hasMcpEndpointOrCommand(
  config: Record<string, unknown> | null | undefined
): boolean {
  if (!config) return false;
  for (const key of [
    'endpoint',
    'endpointUrl',
    'endpoint_url',
    'url',
    'command',
  ] as const) {
    const value = config[key];
    if (typeof value === 'string' && value.trim().length > 0) {
      return true;
    }
  }
  return false;
}

export function needsSafeMcpConfig(
  connectorKind: ConnectorBindingKind,
  suggestedConfig: Record<string, unknown> | null | undefined
): boolean {
  return (
    connectorKind === 'mcp_server' && !hasMcpEndpointOrCommand(suggestedConfig)
  );
}

export function resolveGuidedOfferProvider(
  connectorKind: ConnectorBindingKind,
  provider: string | null | undefined,
  suggestedConfig: Record<string, unknown> | null | undefined
): GuidedConnectorProviderId | null {
  if (connectorKind !== 'mcp_server') return null;
  if (hasMcpEndpointOrCommand(suggestedConfig)) return null;
  const fromConfig =
    typeof suggestedConfig?.provider === 'string'
      ? parseGuidedProviderId(suggestedConfig.provider)
      : null;
  if (suggestedConfig?.guidedWizard === true) {
    return fromConfig ?? parseGuidedProviderId(provider);
  }
  return parseGuidedProviderId(provider) ?? fromConfig;
}

function tokenizeCommandLine(input: string): string[] {
  const tokens: string[] = [];
  let current = '';
  let quote: '"' | "'" | null = null;
  let escaping = false;

  for (let i = 0; i < input.length; i += 1) {
    const ch = input[i];
    if (escaping) {
      current += ch;
      escaping = false;
      continue;
    }
    if (quote === "'") {
      if (ch === "'") {
        quote = null;
      } else {
        current += ch;
      }
      continue;
    }
    if (quote === '"') {
      if (
        ch === '\\' &&
        i + 1 < input.length &&
        (input[i + 1] === '"' || input[i + 1] === '\\')
      ) {
        escaping = true;
      } else if (ch === '"') {
        quote = null;
      } else {
        current += ch;
      }
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
      continue;
    }
    if (/\s/.test(ch)) {
      if (current.length > 0) {
        tokens.push(current);
        current = '';
      }
      continue;
    }
    current += ch;
  }

  if (current.length > 0) {
    tokens.push(current);
  }
  return tokens;
}

export interface SafeMcpOfferCardProps {
  offer: BotConnectorOffer;
  suggestedConfig: Record<string, unknown> | null;
  onAccepted?: (binding: BotConnectorBindingRecord) => void;
  onDismiss?: (offerId: string) => void;
  onOpenConnectors?: () => void;
}

export function SafeMcpOfferCard({
  offer,
  suggestedConfig,
  onAccepted,
  onDismiss,
  onOpenConnectors,
}: SafeMcpOfferCardProps) {
  const { t } = useTranslation('bots');
  const api = useBotV2Api();
  const queryClient = useQueryClient();
  const acceptMutation = useMutation({
    mutationFn: (input: AcceptConnectorOfferInput) =>
      api.acceptConnectorOffer(input),
    onSuccess: (binding) => {
      void queryClient.invalidateQueries({
        queryKey: botV2Keys.connectorBindings(
          binding.ownerKind,
          binding.ownerId
        ),
      });
      void queryClient.invalidateQueries({
        queryKey: ['bot_v2', 'connector_offers', offer.botId],
      });
    },
  });
  const [endpointInput, setEndpointInput] = useState('');
  const [accepted, setAccepted] = useState(false);
  const [errorText, setErrorText] = useState<string | null>(null);

  const trimmedEndpoint = endpointInput.trim();
  const isPending = acceptMutation.isPending;

  const handleAccept = async () => {
    if (!trimmedEndpoint || isPending) return;
    setErrorText(null);
    const isHttpEndpoint = /^https?:\/\//i.test(trimmedEndpoint);
    let payload: AcceptConnectorOfferInput;
    if (isHttpEndpoint) {
      payload = {
        offerId: offer.offerId,
        botId: offer.botId,
        bindingId: offer.suggestedBindingId,
        connectorKind: offer.connectorKind,
        accountId: offer.suggestedAccountId,
        endpointUrl: trimmedEndpoint,
        configJson: {
          ...(suggestedConfig ?? {}),
          endpoint: trimmedEndpoint,
        },
        allowedTools: offer.suggestedAllowedTools,
        inheritableByWorkers: offer.inheritableByWorkers,
      };
    } else {
      const [command, ...args] = tokenizeCommandLine(trimmedEndpoint);
      if (!command) {
        setErrorText(t('chat.offer.acceptError'));
        return;
      }
      payload = {
        offerId: offer.offerId,
        botId: offer.botId,
        bindingId: offer.suggestedBindingId,
        connectorKind: offer.connectorKind,
        accountId: offer.suggestedAccountId,
        configJson: {
          ...(suggestedConfig ?? {}),
          transport: 'stdio',
          type: 'stdio',
          command,
          args,
        },
        allowedTools: offer.suggestedAllowedTools,
        inheritableByWorkers: offer.inheritableByWorkers,
      };
    }

    try {
      const acceptedBinding = await acceptMutation.mutateAsync(payload);
      setAccepted(true);
      onAccepted?.(acceptedBinding);
    } catch (error) {
      setErrorText(
        error instanceof Error ? error.message : t('chat.offer.acceptError')
      );
    }
  };

  return (
    <div
      className="rounded-lg border border-border bg-card p-3.5 text-sm shadow-sm space-y-2.5"
      data-testid={`connector-offer-card-${offer.offerId}`}
    >
      <div className="flex items-start justify-between gap-2">
        <div className="flex items-center gap-2 min-w-0">
          <Plug
            className="h-4 w-4 shrink-0 text-[var(--status-info-text)]"
            aria-hidden="true"
          />
          <div className="min-w-0">
            <div className="font-medium text-foreground truncate">
              {t('chat.offer.title', { provider: offer.provider })}
            </div>
            <div className="text-xs text-muted-foreground">
              {translateConnectorKind(t, offer.connectorKind)} ·{' '}
              <code>{offer.suggestedBindingId}</code>
            </div>
          </div>
        </div>
        {accepted && (
          <span className="inline-flex items-center gap-1 rounded-full bg-[var(--status-success-bg)] px-2 py-0.5 text-xs font-medium text-[var(--status-success-text)]">
            <Check className="h-3 w-3" aria-hidden="true" />
            {t('chat.offer.bound')}
          </span>
        )}
      </div>

      <p className="text-xs text-muted-foreground">{offer.reason}</p>

      {!accepted && (
        <div className="space-y-2">
          <label
            htmlFor={`mcp-offer-endpoint-${offer.offerId}`}
            className="block text-xs font-medium text-foreground"
          >
            {t('chat.offer.mcpEndpointLabel', {
              defaultValue: 'MCP endpoint URL or command',
            })}
          </label>
          <Input
            id={`mcp-offer-endpoint-${offer.offerId}`}
            data-testid={`connector-offer-mcp-endpoint-${offer.offerId}`}
            value={endpointInput}
            onChange={(event) => setEndpointInput(event.target.value)}
            placeholder={t('chat.offer.mcpEndpointPlaceholder', {
              defaultValue: 'https://mcp.example.com/sse or npx @org/mcp-server',
            })}
            className="h-8 text-xs"
            disabled={isPending}
          />
        </div>
      )}

      {errorText && (
        <div
          role="alert"
          className="text-xs text-[var(--status-danger-text)]"
        >
          {errorText}
        </div>
      )}

      {!accepted && (
        <div className="flex flex-wrap items-center gap-2 pt-0.5">
          <Button
            type="button"
            size="sm"
            data-testid={`connector-offer-accept-${offer.offerId}`}
            disabled={!trimmedEndpoint || isPending}
            onClick={() => void handleAccept()}
          >
            <Check className="h-3.5 w-3.5 mr-1" aria-hidden="true" />
            {isPending ? t('chat.offer.accepting') : t('chat.offer.accept')}
          </Button>
          {onOpenConnectors ? (
            <Button
              type="button"
              size="sm"
              variant="secondary"
              data-testid={`connector-offer-configure-${offer.offerId}`}
              disabled={isPending}
              onClick={onOpenConnectors}
            >
              <ExternalLink className="h-3.5 w-3.5 mr-1" aria-hidden="true" />
              {t('chat.offer.configureInConnectors', {
                defaultValue: 'Configure in Connectors',
              })}
            </Button>
          ) : null}
          {onDismiss && (
            <Button
              type="button"
              size="sm"
              variant="ghost"
              data-testid={`connector-offer-dismiss-${offer.offerId}`}
              disabled={isPending}
              onClick={() => onDismiss(offer.offerId)}
            >
              <X className="h-3.5 w-3.5 mr-1" aria-hidden="true" />
              {t('chat.offer.dismiss')}
            </Button>
          )}
        </div>
      )}
    </div>
  );
}
