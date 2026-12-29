import { Check, Loader2 } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import type { BotConnectorOffer } from 'shared/types';
import { cn } from '@/lib/utils';
import { GuidedProviderBrandIcon } from '../connectors/GuidedConnectorIcons';
import {
  getGuidedProviderMeta,
  type GuidedConnectorProviderId,
} from '../connectors/guidedConnectorProviders';

export interface ConnectorServiceOfferCardProps {
  offer: BotConnectorOffer;
  providerId: GuidedConnectorProviderId;
  /** Connected account label (e.g. Gmail address) if this provider is already connected. */
  connectedLabel?: string | null;
  /** True when setup has already been started from this offer (locks buttons cleanly). */
  started?: boolean;
  /** True while the start/dismiss request is in flight. */
  busy?: boolean;
  onConnect: () => void;
  onDismiss?: (offerId: string) => void;
}

export function ConnectorServiceOfferCard({
  offer,
  providerId,
  connectedLabel = null,
  started = false,
  busy = false,
  onConnect,
  onDismiss,
}: ConnectorServiceOfferCardProps) {
  const { t } = useTranslation('bots');
  const provider = getGuidedProviderMeta(providerId);
  const isConnected = Boolean(connectedLabel);

  const description = t(`chat.serviceOffer.descriptions.${providerId}`, {
    defaultValue: offer.reason,
  });

  return (
    <div
      data-testid={`connector-service-offer-${providerId}`}
      className={cn(
        'overflow-hidden rounded-xl border border-[var(--border-subtle)] bg-[var(--surface-card)] shadow-2xs transition-opacity',
        started && !isConnected && 'opacity-80'
      )}
    >
      <div className="flex items-start gap-3.5 px-4 py-3.5">
        <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl border border-[var(--border-subtle)] bg-background shadow-2xs">
          <GuidedProviderBrandIcon
            providerId={providerId}
            colored
            className="h-5 w-5"
          />
        </div>

        <div className="min-w-0 flex-1">
          <div className="flex items-center justify-between gap-2">
            <span className="text-xs text-muted-foreground">
              {t('chat.serviceOffer.eyebrow', {
                defaultValue: 'Connect service',
              })}
            </span>
            {isConnected ? (
              <span
                data-testid={`connector-service-offer-connected-${providerId}`}
                className="inline-flex items-center gap-1 rounded-full bg-success/15 px-2 py-0.5 text-[11px] font-medium text-success"
              >
                <Check className="h-3 w-3" aria-hidden="true" />
                {t('chat.serviceOffer.connected', {
                  defaultValue: 'Connected',
                })}
              </span>
            ) : started ? (
              <span className="inline-flex items-center gap-1 rounded-full bg-muted px-2 py-0.5 text-[11px] font-medium text-muted-foreground">
                {t('chat.serviceOffer.settingUp', {
                  defaultValue: 'Setting up',
                })}
              </span>
            ) : null}
          </div>

          <div className="mt-0.5 truncate text-sm font-semibold text-foreground">
            {provider.displayName}
            {connectedLabel ? (
              <span className="ml-1.5 font-normal text-muted-foreground">
                · {connectedLabel}
              </span>
            ) : null}
          </div>

          <p className="mt-1 text-xs leading-relaxed text-muted-foreground">
            {description}
          </p>
        </div>
      </div>

      {!isConnected && !started ? (
        <div className="flex items-center justify-end gap-2 border-t border-[var(--border-subtle)] bg-muted/25 px-4 py-2.5">
          {onDismiss ? (
            <button
              type="button"
              data-testid={`connector-service-offer-dismiss-${providerId}`}
              disabled={busy}
              onClick={() => onDismiss(offer.offerId)}
              className="rounded-lg border border-[var(--border-subtle)] bg-background px-3.5 py-1.5 text-xs font-medium text-foreground transition-colors hover:bg-muted disabled:pointer-events-none disabled:opacity-50"
            >
              {t('chat.serviceOffer.notNow', { defaultValue: 'Not now' })}
            </button>
          ) : null}
          <button
            type="button"
            data-testid={`connector-service-offer-connect-${providerId}`}
            disabled={busy}
            onClick={onConnect}
            className="inline-flex items-center gap-1.5 rounded-lg bg-foreground px-4 py-1.5 text-xs font-medium text-background transition-opacity hover:opacity-90 disabled:pointer-events-none disabled:opacity-50"
          >
            {busy ? (
              <Loader2
                className="h-3.5 w-3.5 animate-spin"
                aria-hidden="true"
              />
            ) : null}
            <span>
              {t('chat.serviceOffer.connect', {
                provider: provider.displayName,
                defaultValue: `Connect ${provider.displayName}`,
              })}
            </span>
          </button>
        </div>
      ) : null}
    </div>
  );
}
