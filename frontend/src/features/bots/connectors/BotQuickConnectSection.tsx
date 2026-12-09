import { Check, Loader2 } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import type { BotConnectorBindingRecord } from 'shared/types';
import { GuidedProviderBrandIcon } from './GuidedConnectorIcons';
import {
  GUIDED_CONNECTOR_PROVIDERS,
  parseGuidedProviderId,
  type GuidedConnectorProviderId,
} from './guidedConnectorProviders';

export interface BotQuickConnectSectionProps {
  mcpBindings: readonly BotConnectorBindingRecord[];
  launchingProvider: GuidedConnectorProviderId | null;
  error: string | null;
  onLaunch: (providerId: GuidedConnectorProviderId) => void;
}

const DEFAULT_PROVIDER_DESCRIPTIONS: Record<GuidedConnectorProviderId, string> =
  {
    google: 'Gmail, Google Calendar, Drive, Docs, Sheets & Contacts',
    slack: 'Channels, messages, replies, and workspace search',
    linear: 'Issues, teams, status updates, and comments',
    github: 'Repositories, issues, pull requests, and Actions',
  };

export function BotQuickConnectSection({
  mcpBindings,
  launchingProvider,
  error,
  onLaunch,
}: BotQuickConnectSectionProps) {
  const { t } = useTranslation('bots');

  return (
    <section
      aria-label={t('connectors.guided.title', {
        defaultValue: 'Quick Connect',
      })}
      data-testid="bot-guided-connectors-section"
      className="space-y-2.5"
    >
      <div className="flex items-center justify-between">
        <h3 className="text-xs font-medium text-muted-foreground">
          {t('connectors.guided.title', { defaultValue: 'Quick Connect' })}{' '}
          <span className="tabular-nums">
            ({GUIDED_CONNECTOR_PROVIDERS.length})
          </span>
        </h3>
      </div>

      {error ? (
        <div
          role="alert"
          className="rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-xs text-destructive"
        >
          {error}
        </div>
      ) : null}

      <div
        data-testid="bot-guided-connectors-grid"
        className="grid grid-cols-1 gap-2.5 md:grid-cols-2"
      >
        {GUIDED_CONNECTOR_PROVIDERS.map((provider) => {
          const existing = mcpBindings.find((binding) => {
            const cfg =
              binding.configJson &&
              typeof binding.configJson === 'object' &&
              !Array.isArray(binding.configJson)
                ? (binding.configJson as Record<string, unknown>)
                : null;
            return (
              parseGuidedProviderId(binding.bindingId) === provider.id ||
              parseGuidedProviderId(String(cfg?.provider ?? '')) ===
                provider.id ||
              parseGuidedProviderId(String(cfg?.builtin_provider ?? '')) ===
                provider.id
            );
          });
          const existingCfg =
            existing?.configJson &&
            typeof existing.configJson === 'object' &&
            !Array.isArray(existing.configJson)
              ? (existing.configJson as Record<string, unknown>)
              : null;
          const accountLabel =
            typeof existingCfg?.accountLabel === 'string' &&
            existingCfg.accountLabel.trim()
              ? existingCfg.accountLabel.trim()
              : null;
          const isConnected = Boolean(existing?.enabled);
          const isLaunching = launchingProvider === provider.id;
          const description =
            accountLabel ??
            t(`connectors.guided.descriptions.${provider.id}`, {
              defaultValue: DEFAULT_PROVIDER_DESCRIPTIONS[provider.id],
            });

          return (
            <div
              key={provider.id}
              data-testid={`guided-connector-card-item-${provider.id}`}
              className="group flex items-center justify-between gap-3 rounded-xl border border-border/50 bg-muted/35 p-3 transition-colors hover:border-border hover:bg-muted/60"
            >
              <div className="flex min-w-0 items-center gap-3">
                <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg border border-border/60 bg-background">
                  <GuidedProviderBrandIcon
                    providerId={provider.id}
                    className="h-4 w-4"
                  />
                </div>
                <div className="min-w-0 flex-1">
                  <div className="truncate text-sm font-medium text-foreground">
                    {provider.displayName}
                  </div>
                  <p className="mt-0.5 line-clamp-1 text-xs text-muted-foreground">
                    {description}
                  </p>
                </div>
              </div>

              {isConnected ? (
                <button
                  type="button"
                  data-testid={`guided-connect-btn-${provider.id}`}
                  disabled={launchingProvider !== null}
                  onClick={() => onLaunch(provider.id)}
                  title={t('connectors.guided.reconfigure', {
                    defaultValue: 'Reconfigure',
                  })}
                  className="!my-0 inline-flex !h-auto !min-h-0 shrink-0 items-center gap-1 rounded-full border border-success/30 bg-success/10 px-3 py-1 text-xs font-medium text-success transition-colors hover:bg-success/20 disabled:opacity-50"
                >
                  {isLaunching ? (
                    <Loader2 className="h-3 w-3 animate-spin" />
                  ) : (
                    <Check className="h-3 w-3" aria-hidden="true" />
                  )}
                  <span>
                    {t('connectors.guided.connected', {
                      defaultValue: 'Connected',
                    })}
                  </span>
                </button>
              ) : (
                <button
                  type="button"
                  data-testid={`guided-connect-btn-${provider.id}`}
                  disabled={launchingProvider !== null}
                  onClick={() => onLaunch(provider.id)}
                  className="!my-0 inline-flex !h-auto !min-h-0 shrink-0 items-center gap-1 rounded-full border border-border/80 bg-background px-3.5 py-1 text-xs font-medium text-foreground shadow-2xs transition-colors hover:bg-accent hover:text-accent-foreground disabled:opacity-50"
                >
                  {isLaunching ? (
                    <Loader2 className="h-3 w-3 animate-spin" />
                  ) : null}
                  <span>
                    {t('connectors.guided.connect', {
                      defaultValue: 'Connect',
                    })}
                  </span>
                </button>
              )}
            </div>
          );
        })}
      </div>
    </section>
  );
}
