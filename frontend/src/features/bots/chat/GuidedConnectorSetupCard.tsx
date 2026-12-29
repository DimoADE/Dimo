import {
  useCallback,
  useEffect,
  useMemo,
  useState,
  type FormEvent,
} from 'react';
import { useTranslation } from 'react-i18next';
import {
  AlertTriangle,
  Check,
  ChevronDown,
  ChevronRight,
  Copy,
  ExternalLink,
  Globe,
  KeyRound,
  Loader2,
  Monitor,
  RefreshCw,
  X,
} from 'lucide-react';
import type {
  BotConnectorBindingRecord,
  BotConnectorOffer,
  ConnectorProviderProbeResponse,
} from 'shared/types';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { requestBrowserTabOpen } from '@/features/host-browser/openBrowserTab';
import { openExternalUrl } from '@/lib/desktopShell';
import { useBackendTransport } from '@/lib/transport';
import { cn } from '@/lib/utils';
import {
  connectConnectorWithToken,
  getConnectorOAuthStatus,
  probeConnectorProvider,
  quickConnectConnector,
} from '../api/botV2Api';
import { copyText } from '../lib/botUiUtils';
import {
  GuidedProviderBrandIcon,
  GuidedServiceIcon,
} from '../connectors/GuidedConnectorIcons';
import {
  classifySlackConfigToken,
  getDefaultSelectedServices,
  getGuidedProviderMeta,
  matchesDirectTokenPrefix,
  type GuidedConnectorProviderId,
} from '../connectors/guidedConnectorProviders';

export interface GuidedConnectorSetupCardProps {
  offer: BotConnectorOffer;
  providerId: GuidedConnectorProviderId;
  botName: string;
  suggestedConfig?: Record<string, unknown> | null;
  onConnected?: (binding: BotConnectorBindingRecord) => void;
  onDismiss?: (offerId: string) => void;
}

type BrowserTarget = 'in_app' | 'external';

const OAUTH_POLL_INTERVAL_MS = 1200;
const SLACK_APPS_URL = 'https://api.slack.com/apps';

export function GuidedConnectorSetupCard({
  offer,
  providerId,
  botName,
  onConnected,
  onDismiss,
}: GuidedConnectorSetupCardProps) {
  const { t } = useTranslation('bots');
  const transport = useBackendTransport();
  const provider = useMemo(
    () => getGuidedProviderMeta(providerId),
    [providerId]
  );

  const [probe, setProbe] = useState<ConnectorProviderProbeResponse | null>(
    null
  );
  const [probing, setProbing] = useState(true);
  const [browserTarget, setBrowserTarget] = useState<BrowserTarget>('in_app');
  const [selectedServices, setSelectedServices] = useState<string[]>(() =>
    getDefaultSelectedServices(providerId)
  );
  const [inheritableByWorkers, setInheritableByWorkers] = useState(
    offer.inheritableByWorkers
  );

  // Slack configuration token state (Orca SlackConfigTokenForm pattern)
  const [slackConfigToken, setSlackConfigToken] = useState('');
  const [slackTokenMistake, setSlackTokenMistake] = useState(false);
  const [replacingSlackConfigToken, setReplacingSlackConfigToken] =
    useState(false);

  // Collapsed PAT / API Key fallback state
  const [showTokenFallback, setShowTokenFallback] = useState(false);
  const [directToken, setDirectToken] = useState('');
  const [clipboardHint, setClipboardHint] = useState<string | null>(null);

  // Async authorization state (browser OAuth or GitHub device flow)
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [pendingSessionId, setPendingSessionId] = useState<string | null>(null);
  const [pendingAuthUrl, setPendingAuthUrl] = useState<string | null>(null);
  const [pendingDeviceCode, setPendingDeviceCode] = useState<string | null>(
    null
  );
  const [copiedDeviceCode, setCopiedDeviceCode] = useState(false);
  const [connectedState, setConnectedState] = useState<{
    accountLabel: string;
    binding: BotConnectorBindingRecord;
  } | null>(null);

  // Probe Host readiness on mount so we present the shortest zero-secret path.
  useEffect(() => {
    let cancelled = false;
    setProbing(true);
    void probeConnectorProvider(transport, {
      botId: offer.botId,
      provider: providerId,
    })
      .then((res) => {
        if (cancelled) return;
        setProbe(res);
        // Auto-expand PAT fallback only for GitHub when neither gh CLI nor reusable account exists.
        if (
          providerId === 'github' &&
          !res.ghCliInstalled &&
          !res.detectedAccountLabel &&
          !res.reusableAccountId
        ) {
          setShowTokenFallback(true);
        }
      })
      .catch(() => {
        if (cancelled) return;
        setProbe(null);
      })
      .finally(() => {
        if (!cancelled) {
          setProbing(false);
        }
      });

    return () => {
      cancelled = true;
    };
  }, [offer.botId, providerId, transport]);

  const openUrl = useCallback(
    (url: string) => {
      if (browserTarget === 'external') {
        void openExternalUrl(url);
        return;
      }
      const openedInApp = requestBrowserTabOpen({ url });
      if (!openedInApp) {
        void openExternalUrl(url);
      }
    },
    [browserTarget]
  );

  // Live poll local OAuth / GitHub device login session until settled.
  useEffect(() => {
    if (!pendingSessionId || connectedState) return;
    let cancelled = false;

    const poll = async () => {
      try {
        const res = await getConnectorOAuthStatus(transport, pendingSessionId);
        if (cancelled) return;
        if (res.status === 'completed' && res.binding) {
          setPendingSessionId(null);
          setPendingAuthUrl(null);
          setPendingDeviceCode(null);
          setSubmitting(false);
          setError(null);
          setConnectedState({
            accountLabel: res.accountLabel ?? provider.displayName,
            binding: res.binding,
          });
          onConnected?.(res.binding);
        } else if (res.status === 'failed' || res.status === 'expired') {
          setPendingSessionId(null);
          setPendingAuthUrl(null);
          setPendingDeviceCode(null);
          setSubmitting(false);
          setError(
            res.error ??
              t('chat.guidedConnector.oauthFailed', {
                defaultValue: 'Authorization did not complete. Please retry.',
              })
          );
        }
      } catch {
        // Transient network error; continue polling.
      }
    };

    const interval = window.setInterval(() => {
      void poll();
    }, OAUTH_POLL_INTERVAL_MS);

    return () => {
      cancelled = true;
      window.clearInterval(interval);
    };
  }, [
    connectedState,
    onConnected,
    pendingSessionId,
    provider.displayName,
    t,
    transport,
  ]);

  const runQuickConnect = useCallback(
    async (params: {
      action:
        | 'reuse_account'
        | 'github_gh_cli'
        | 'github_device_login'
        | 'linear_auto_oauth'
        | 'slack_manifest_oauth';
      accountId?: string;
      configToken?: string;
    }) => {
      setError(null);
      setSlackTokenMistake(false);
      setSubmitting(true);
      try {
        const res = await quickConnectConnector(transport, {
          botId: offer.botId,
          offerId: offer.offerId,
          provider: providerId,
          action: params.action,
          accountId: params.accountId,
          configToken: params.configToken,
          selectedServices,
          inheritableByWorkers,
        });

        if (res.status === 'completed' && res.binding) {
          setSubmitting(false);
          setConnectedState({
            accountLabel: res.accountLabel ?? provider.displayName,
            binding: res.binding,
          });
          onConnected?.(res.binding);
          return;
        }

        if (
          res.status === 'pending_browser' &&
          res.sessionId &&
          res.authorizeUrl
        ) {
          setPendingSessionId(res.sessionId);
          setPendingAuthUrl(res.authorizeUrl);
          setPendingDeviceCode(null);
          setSubmitting(false);
          openUrl(res.authorizeUrl);
          return;
        }

        if (
          res.status === 'pending_device' &&
          res.sessionId &&
          res.authorizeUrl &&
          res.userCode
        ) {
          setPendingSessionId(res.sessionId);
          setPendingAuthUrl(res.authorizeUrl);
          setPendingDeviceCode(res.userCode);
          setSubmitting(false);
          void copyText(res.userCode)
            .then(() => {
              setCopiedDeviceCode(true);
              window.setTimeout(() => setCopiedDeviceCode(false), 2500);
            })
            .catch(() => undefined);
          openUrl(res.authorizeUrl);
          return;
        }

        setSubmitting(false);
        if (res.errorCode === 'slack_access_token_pasted') {
          setSlackTokenMistake(true);
        }
        setError(
          res.error ??
            t('chat.guidedConnector.oauthStartError', {
              defaultValue: 'Failed to start authorization.',
            })
        );
      } catch (err) {
        setSubmitting(false);
        setError(
          err instanceof Error
            ? err.message
            : t('chat.guidedConnector.oauthStartError', {
                defaultValue: 'Failed to start authorization.',
              })
        );
      }
    },
    [
      inheritableByWorkers,
      offer.botId,
      offer.offerId,
      onConnected,
      openUrl,
      provider.displayName,
      providerId,
      selectedServices,
      t,
      transport,
    ]
  );

  // Window-focus clipboard auto-read (matches Orca's SlackConfigTokenForm & token fallback ergonomics).
  useEffect(() => {
    if (connectedState || pendingSessionId || submitting) return;
    const handleFocus = async () => {
      if (!navigator.clipboard?.readText) return;
      try {
        const text = (await navigator.clipboard.readText()).trim();
        if (!text) return;

        const needsSlackToken =
          providerId === 'slack' &&
          (!probe?.hasSavedSlackConfigToken || replacingSlackConfigToken);
        if (needsSlackToken && !slackConfigToken) {
          const kind = classifySlackConfigToken(text);
          if (kind === 'refresh') {
            setSlackConfigToken(text);
            setSlackTokenMistake(false);
            setClipboardHint(
              t('chat.guidedConnector.quick.clipboardFilled', {
                defaultValue: 'Filled from clipboard',
              })
            );
            return;
          }
          if (kind === 'access') {
            setSlackConfigToken(text);
            setSlackTokenMistake(true);
            return;
          }
        }

        if (
          showTokenFallback &&
          !directToken &&
          matchesDirectTokenPrefix(providerId, text)
        ) {
          setDirectToken(text);
          setClipboardHint(
            t('chat.guidedConnector.quick.clipboardFilled', {
              defaultValue: 'Filled from clipboard',
            })
          );
        }
      } catch {
        // Clipboard permission unavailable; ignore silently.
      }
    };

    window.addEventListener('focus', handleFocus);
    return () => window.removeEventListener('focus', handleFocus);
  }, [
    connectedState,
    directToken,
    pendingSessionId,
    probe?.hasSavedSlackConfigToken,
    providerId,
    replacingSlackConfigToken,
    showTokenFallback,
    slackConfigToken,
    submitting,
    t,
  ]);

  const toggleService = useCallback((serviceId: string) => {
    setSelectedServices((prev) => {
      if (prev.includes(serviceId)) {
        if (prev.length <= 1) return prev;
        return prev.filter((id) => id !== serviceId);
      }
      return [...prev, serviceId];
    });
  }, []);

  const handleSlackConfigTokenChange = useCallback(
    (nextValue: string, autoSubmitOnValid: boolean) => {
      const trimmed = nextValue.trim();
      setSlackConfigToken(nextValue);
      setClipboardHint(null);
      setError(null);
      const kind = classifySlackConfigToken(trimmed);
      setSlackTokenMistake(kind === 'access');
      if (autoSubmitOnValid && kind === 'refresh' && !submitting) {
        void runQuickConnect({
          action: 'slack_manifest_oauth',
          configToken: trimmed,
        });
      }
    },
    [runQuickConnect, submitting]
  );

  const handleSlackConfigSubmit = useCallback(
    (event: FormEvent) => {
      event.preventDefault();
      const trimmed = slackConfigToken.trim();
      const kind = classifySlackConfigToken(trimmed);
      if (kind === 'access') {
        setSlackTokenMistake(true);
        return;
      }
      if (kind !== 'refresh') {
        setError(
          t('chat.guidedConnector.quick.slackTokenInvalid', {
            defaultValue:
              'Please paste a Slack App Configuration Refresh Token starting with xoxe-1-.',
          })
        );
        return;
      }
      void runQuickConnect({
        action: 'slack_manifest_oauth',
        configToken: trimmed,
      });
    },
    [runQuickConnect, slackConfigToken, t]
  );

  const handleDirectTokenSubmit = useCallback(
    async (event: FormEvent) => {
      event.preventDefault();
      const trimmed = directToken.trim();
      if (!trimmed) {
        setError(
          t('chat.guidedConnector.tokenRequired', {
            defaultValue: 'Please paste a valid API token.',
          })
        );
        return;
      }
      setError(null);
      setSubmitting(true);
      try {
        const res = await connectConnectorWithToken(transport, {
          botId: offer.botId,
          offerId: offer.offerId,
          provider: providerId,
          token: trimmed,
          selectedServices,
          inheritableByWorkers,
        });
        setSubmitting(false);
        setConnectedState({
          accountLabel: res.accountLabel,
          binding: res.binding,
        });
        onConnected?.(res.binding);
      } catch (err) {
        setSubmitting(false);
        setError(
          err instanceof Error
            ? err.message
            : t('chat.guidedConnector.tokenConnectError', {
                defaultValue: 'Failed to verify token.',
              })
        );
      }
    },
    [
      directToken,
      inheritableByWorkers,
      offer.botId,
      offer.offerId,
      onConnected,
      providerId,
      selectedServices,
      t,
      transport,
    ]
  );

  const handleCopyDeviceCode = useCallback(async () => {
    if (!pendingDeviceCode) return;
    try {
      await copyText(pendingDeviceCode);
      setCopiedDeviceCode(true);
      window.setTimeout(() => setCopiedDeviceCode(false), 2000);
    } catch {
      // Clipboard unavailable.
    }
  }, [pendingDeviceCode]);

  const handleCancelPending = useCallback(() => {
    setPendingSessionId(null);
    setPendingAuthUrl(null);
    setPendingDeviceCode(null);
    setSubmitting(false);
  }, []);

  // Connected receipt card (aligned with GoogleSetupFlowCards Connected card)
  if (connectedState) {
    return (
      <section
        aria-label={t('chat.guidedConnector.connectedTitle', {
          provider: provider.displayName,
          defaultValue: `Connected ${provider.displayName}`,
        })}
        data-testid={`guided-connector-connected-${providerId}`}
        className="rounded-2xl border border-[var(--border-subtle)] bg-[var(--surface-card)] px-5 py-4 shadow-2xs"
      >
        <div className="flex items-start gap-3">
          <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-full border border-[var(--border-subtle)] bg-background">
            <GuidedProviderBrandIcon
              providerId={providerId}
              className="h-4 w-4 text-foreground"
            />
          </span>
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-1.5 text-sm font-semibold text-foreground">
              <Check className="h-4 w-4 text-success" aria-hidden="true" />
              <span>
                {t('chat.guidedConnector.connectedTitle', {
                  provider: provider.displayName,
                  defaultValue: `Connected ${provider.displayName}`,
                })}
              </span>
            </div>
            <p className="mt-0.5 text-xs text-muted-foreground">
              {connectedState.accountLabel}
            </p>
            <div className="mt-2 flex flex-wrap gap-1.5">
              {selectedServices.map((serviceId) => {
                const svc = provider.services.find((s) => s.id === serviceId);
                return (
                  <span
                    key={serviceId}
                    className="inline-flex items-center gap-1 rounded-full border border-[var(--border-subtle)] bg-background px-2.5 py-0.5 text-[11px] font-medium text-foreground"
                  >
                    <GuidedServiceIcon
                      providerId={providerId}
                      serviceId={serviceId}
                    />
                    {svc
                      ? t(svc.labelKey, { defaultValue: svc.defaultLabel })
                      : serviceId}
                  </span>
                );
              })}
            </div>
          </div>
        </div>
      </section>
    );
  }

  const showSlackSavedFlow =
    providerId === 'slack' &&
    Boolean(probe?.hasSavedSlackConfigToken) &&
    !replacingSlackConfigToken;
  const showBrowserPicker =
    providerId === 'linear' ||
    providerId === 'slack' ||
    (providerId === 'github' && Boolean(probe?.ghCliInstalled));

  return (
    <section
      aria-label={t('chat.guidedConnector.connectKicker', {
        provider: provider.displayName,
        defaultValue: `Connect ${provider.displayName}`,
      })}
      data-testid={`guided-connector-card-${providerId}`}
      className="rounded-2xl border border-[var(--border-subtle)] bg-[var(--surface-card)] px-5 py-4 shadow-2xs"
    >
      {/* Header */}
      <div className="flex items-start justify-between gap-3">
        <div className="flex min-w-0 items-center gap-3">
          <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-full border border-[var(--border-subtle)] bg-background">
            <GuidedProviderBrandIcon
              providerId={providerId}
              className="h-4 w-4 text-foreground"
            />
          </span>
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-sm font-semibold text-foreground">
                {t('chat.guidedConnector.connectKicker', {
                  provider: provider.displayName,
                  defaultValue: `Connect ${provider.displayName}`,
                })}
              </span>
              {probe?.botConnectedLabel ? (
                <span className="inline-flex items-center gap-1 rounded-full bg-success/10 px-2 py-0.5 text-[11px] font-medium text-success">
                  <Check className="h-3 w-3" aria-hidden="true" />
                  {probe.botConnectedLabel}
                </span>
              ) : null}
            </div>
            <p className="mt-0.5 text-xs text-muted-foreground">
              {t(`chat.guidedConnector.quick.subtitle.${providerId}`, {
                botName,
                defaultValue:
                  providerId === 'linear'
                    ? 'Sign in with Linear directly — no manual Client ID or Secret needed.'
                    : providerId === 'slack'
                      ? `Creates a dedicated Slack app for ${botName} automatically and installs it in one click.`
                      : 'Connect using your local GitHub login or sign in with your browser.',
              })}
            </p>
          </div>
        </div>

        {onDismiss ? (
          <button
            type="button"
            onClick={() => onDismiss(offer.offerId)}
            aria-label={t('chat.serviceOffer.notNow', {
              defaultValue: 'Not now',
            })}
            data-testid={`guided-connector-dismiss-${providerId}`}
            className="rounded-lg p-1 text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
          >
            <X className="h-4 w-4" />
          </button>
        ) : null}
      </div>

      {/* Scope / Permission checkboxes */}
      <div className="mt-3.5 space-y-1.5">
        <div className="flex items-center justify-between gap-2">
          <span className="text-[11px] font-medium text-muted-foreground">
            {t('chat.guidedConnector.quick.permissionsLabel', {
              defaultValue: 'Permissions',
            })}
          </span>
          {showBrowserPicker ? (
            <div
              className="inline-flex items-center rounded-lg border border-[var(--border-subtle)] bg-background p-0.5 text-[11px]"
              role="group"
              aria-label={t('chat.guidedConnector.quick.browserTarget', {
                defaultValue: 'Browser',
              })}
            >
              <button
                type="button"
                data-testid={`guided-browser-in-app-${providerId}`}
                onClick={() => setBrowserTarget('in_app')}
                className={cn(
                  'inline-flex items-center gap-1 rounded-md px-2 py-0.5 font-medium transition-colors',
                  browserTarget === 'in_app'
                    ? 'bg-muted text-foreground'
                    : 'text-muted-foreground hover:text-foreground'
                )}
              >
                <Monitor className="h-3 w-3" aria-hidden="true" />
                <span>
                  {t('chat.guidedConnector.quick.browserDimo', {
                    defaultValue: 'Dimo browser',
                  })}
                </span>
              </button>
              <button
                type="button"
                data-testid={`guided-browser-external-${providerId}`}
                onClick={() => setBrowserTarget('external')}
                className={cn(
                  'inline-flex items-center gap-1 rounded-md px-2 py-0.5 font-medium transition-colors',
                  browserTarget === 'external'
                    ? 'bg-muted text-foreground'
                    : 'text-muted-foreground hover:text-foreground'
                )}
              >
                <Globe className="h-3 w-3" aria-hidden="true" />
                <span>
                  {t('chat.guidedConnector.quick.browserSystem', {
                    defaultValue: 'System browser',
                  })}
                </span>
              </button>
            </div>
          ) : null}
        </div>

        <div className="grid grid-cols-1 gap-1.5 sm:grid-cols-2">
          {provider.services.map((service) => {
            const checked = selectedServices.includes(service.id);
            return (
              <button
                key={service.id}
                type="button"
                disabled={Boolean(pendingSessionId) || submitting}
                data-testid={`guided-service-${providerId}-${service.id}`}
                onClick={() => toggleService(service.id)}
                className={cn(
                  'flex items-start gap-2.5 rounded-xl border px-3 py-2 text-left transition-colors disabled:opacity-60',
                  checked
                    ? 'border-foreground/30 bg-background'
                    : 'border-[var(--border-subtle)] bg-background/50 opacity-75 hover:opacity-100'
                )}
              >
                <span
                  className={cn(
                    'mt-0.5 flex h-4 w-4 shrink-0 items-center justify-center rounded border transition-colors',
                    checked
                      ? 'border-foreground bg-foreground text-background'
                      : 'border-muted-foreground/40 bg-background'
                  )}
                >
                  {checked ? <Check className="h-3 w-3" /> : null}
                </span>
                <span className="min-w-0 flex-1">
                  <span className="flex items-center gap-1.5 text-xs font-medium text-foreground">
                    <GuidedServiceIcon
                      providerId={providerId}
                      serviceId={service.id}
                    />
                    <span className="truncate">
                      {t(service.labelKey, {
                        defaultValue: service.defaultLabel,
                      })}
                    </span>
                  </span>
                  <span className="mt-0.5 block line-clamp-1 text-[11px] text-muted-foreground">
                    {t(service.descriptionKey, {
                      defaultValue: service.defaultDescription,
                    })}
                  </span>
                </span>
              </button>
            );
          })}
        </div>
      </div>

      {/* Waiting state: Browser OAuth or GitHub Device Flow */}
      {pendingSessionId ? (
        <div
          data-testid={`guided-oauth-waiting-${providerId}`}
          className="mt-3.5 rounded-xl border border-[var(--border-subtle)] bg-background p-3.5"
        >
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-center gap-2 text-xs font-medium text-foreground">
              <Loader2 className="h-3.5 w-3.5 animate-spin text-muted-foreground" />
              <span>
                {pendingDeviceCode
                  ? t('chat.guidedConnector.quick.waitingDevice', {
                      defaultValue:
                        'Paste the code in GitHub to finish sign-in…',
                    })
                  : t('chat.guidedConnector.waitingForOAuth', {
                      provider: provider.displayName,
                      defaultValue: `Waiting for ${provider.displayName} sign-in in browser…`,
                    })}
              </span>
            </div>
            <div className="flex items-center gap-1.5">
              {pendingAuthUrl ? (
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  className="h-7 px-2.5 text-xs"
                  onClick={() => openUrl(pendingAuthUrl)}
                >
                  <ExternalLink className="mr-1 h-3 w-3" />
                  {t('chat.guidedConnector.reopenAuth', {
                    defaultValue: 'Re-open',
                  })}
                </Button>
              ) : null}
              <Button
                type="button"
                size="sm"
                variant="ghost"
                className="h-7 px-2 text-xs text-muted-foreground"
                onClick={handleCancelPending}
              >
                {t('chat.guidedConnector.quick.cancel', {
                  defaultValue: 'Cancel',
                })}
              </Button>
            </div>
          </div>

          {pendingDeviceCode ? (
            <div className="mt-3 flex items-center justify-between gap-2 rounded-lg border border-[var(--border-subtle)] bg-muted/40 px-3 py-2">
              <div>
                <div className="text-[11px] text-muted-foreground">
                  {t('chat.guidedConnector.quick.deviceCodeLabel', {
                    defaultValue: 'One-time code',
                  })}
                </div>
                <div
                  data-testid="github-device-code"
                  className="font-mono text-base font-semibold tracking-wider text-foreground"
                >
                  {pendingDeviceCode}
                </div>
              </div>
              <Button
                type="button"
                size="sm"
                variant="outline"
                className="h-7 px-2.5 text-xs"
                onClick={() => void handleCopyDeviceCode()}
              >
                {copiedDeviceCode ? (
                  <>
                    <Check className="mr-1 h-3 w-3 text-success" />
                    {t('chat.guidedConnector.copied', {
                      defaultValue: 'Copied',
                    })}
                  </>
                ) : (
                  <>
                    <Copy className="mr-1 h-3 w-3" />
                    {t('chat.guidedConnector.copy', { defaultValue: 'Copy' })}
                  </>
                )}
              </Button>
            </div>
          ) : null}
        </div>
      ) : (
        /* Primary zero-secret provider actions */
        <div className="mt-3.5 space-y-2.5">
          {probing ? (
            <div className="flex items-center gap-2 text-xs text-muted-foreground">
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
              <span>
                {t('chat.guidedConnector.quick.checkingHost', {
                  defaultValue: 'Checking local accounts…',
                })}
              </span>
            </div>
          ) : (
            <>
              {/* 1-click Host Vault account reuse (all providers) */}
              {probe?.reusableAccountId && probe?.reusableAccountLabel ? (
                <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-[var(--border-subtle)] bg-background px-3 py-2.5">
                  <div className="min-w-0">
                    <div className="text-xs font-medium text-foreground">
                      {t('chat.guidedConnector.quick.reuseAccountTitle', {
                        account: probe.reusableAccountLabel,
                        defaultValue: `Reuse ${probe.reusableAccountLabel}`,
                      })}
                    </div>
                    <div className="text-[11px] text-muted-foreground">
                      {t('chat.guidedConnector.quick.reuseAccountHint', {
                        defaultValue:
                          'Already connected on this computer — no sign-in needed.',
                      })}
                    </div>
                  </div>
                  <Button
                    type="button"
                    size="sm"
                    disabled={submitting}
                    data-testid={`guided-reuse-account-btn-${providerId}`}
                    onClick={() =>
                      void runQuickConnect({
                        action: 'reuse_account',
                        accountId: probe.reusableAccountId ?? undefined,
                      })
                    }
                  >
                    {submitting ? (
                      <Loader2 className="mr-1.5 h-3.5 w-3.5 animate-spin" />
                    ) : null}
                    {t('chat.guidedConnector.quick.reuseAccountBtn', {
                      defaultValue: 'Use this account',
                    })}
                  </Button>
                </div>
              ) : null}

              {/* Provider-specific zero-secret flow */}
              {providerId === 'github' ? (
                <div className="flex flex-wrap items-center gap-2">
                  {probe?.detectedAccountLabel ? (
                    <Button
                      type="button"
                      size="sm"
                      disabled={submitting}
                      data-testid="github-gh-cli-connect-btn"
                      onClick={() =>
                        void runQuickConnect({ action: 'github_gh_cli' })
                      }
                    >
                      {submitting ? (
                        <Loader2 className="mr-1.5 h-3.5 w-3.5 animate-spin" />
                      ) : null}
                      {t('chat.guidedConnector.quick.githubUseLocal', {
                        account: probe.detectedAccountLabel,
                        defaultValue: `Connect as ${probe.detectedAccountLabel}`,
                      })}
                    </Button>
                  ) : null}

                  {probe?.ghCliInstalled ? (
                    <Button
                      type="button"
                      size="sm"
                      variant={
                        probe.detectedAccountLabel ? 'outline' : 'default'
                      }
                      disabled={submitting}
                      data-testid="github-device-login-btn"
                      onClick={() =>
                        void runQuickConnect({ action: 'github_device_login' })
                      }
                    >
                      {submitting && !probe.detectedAccountLabel ? (
                        <Loader2 className="mr-1.5 h-3.5 w-3.5 animate-spin" />
                      ) : (
                        <ExternalLink className="mr-1.5 h-3.5 w-3.5" />
                      )}
                      {probe.detectedAccountLabel
                        ? t('chat.guidedConnector.quick.githubSignInOther', {
                            defaultValue: 'Sign in with another account',
                          })
                        : t('chat.guidedConnector.quick.githubSignInBrowser', {
                            defaultValue: 'Sign in with GitHub',
                          })}
                    </Button>
                  ) : null}
                </div>
              ) : null}

              {providerId === 'linear' ? (
                <div className="flex flex-wrap items-center gap-2">
                  <Button
                    type="button"
                    size="sm"
                    disabled={submitting}
                    data-testid="linear-auto-oauth-btn"
                    onClick={() =>
                      void runQuickConnect({ action: 'linear_auto_oauth' })
                    }
                  >
                    {submitting ? (
                      <Loader2 className="mr-1.5 h-3.5 w-3.5 animate-spin" />
                    ) : (
                      <ExternalLink className="mr-1.5 h-3.5 w-3.5" />
                    )}
                    {t('chat.guidedConnector.quick.linearConnectBtn', {
                      defaultValue: 'Connect Linear',
                    })}
                  </Button>
                </div>
              ) : null}

              {providerId === 'slack' ? (
                showSlackSavedFlow ? (
                  <div className="flex flex-wrap items-center gap-2">
                    <Button
                      type="button"
                      size="sm"
                      disabled={submitting}
                      data-testid="slack-saved-manifest-connect-btn"
                      onClick={() =>
                        void runQuickConnect({ action: 'slack_manifest_oauth' })
                      }
                    >
                      {submitting ? (
                        <Loader2 className="mr-1.5 h-3.5 w-3.5 animate-spin" />
                      ) : (
                        <ExternalLink className="mr-1.5 h-3.5 w-3.5" />
                      )}
                      {t('chat.guidedConnector.quick.slackCreateInstallBtn', {
                        botName,
                        defaultValue: `Create & install Slack app for ${botName}`,
                      })}
                    </Button>
                    <Button
                      type="button"
                      size="sm"
                      variant="ghost"
                      className="text-xs text-muted-foreground"
                      data-testid="slack-replace-config-token-btn"
                      onClick={() => {
                        setReplacingSlackConfigToken(true);
                        setError(null);
                      }}
                    >
                      <RefreshCw className="mr-1 h-3 w-3" />
                      {t('chat.guidedConnector.quick.slackChangeConfigToken', {
                        defaultValue: 'Use another workspace token',
                      })}
                    </Button>
                  </div>
                ) : (
                  <form
                    onSubmit={handleSlackConfigSubmit}
                    className="space-y-2.5 rounded-xl border border-[var(--border-subtle)] bg-background p-3"
                    data-testid="slack-config-token-form"
                  >
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="text-xs text-muted-foreground">
                        {t('chat.guidedConnector.quick.slackStepHint', {
                          defaultValue:
                            '1. Open Slack API Apps → "Your App Configuration Tokens" → Generate Token → copy the Refresh Token (xoxe-1-…).',
                        })}
                      </div>
                      <Button
                        type="button"
                        size="sm"
                        variant="outline"
                        className="h-7 shrink-0 px-2.5 text-xs"
                        data-testid="slack-open-apps-btn"
                        onClick={() => openUrl(SLACK_APPS_URL)}
                      >
                        <ExternalLink className="mr-1 h-3 w-3" />
                        {t('chat.guidedConnector.quick.slackOpenApps', {
                          defaultValue: 'Open Slack Apps',
                        })}
                      </Button>
                    </div>

                    <div className="flex flex-col gap-2 sm:flex-row">
                      <Input
                        type="password"
                        value={slackConfigToken}
                        data-testid="slack-config-token-input"
                        placeholder="xoxe-1-..."
                        autoComplete="off"
                        disabled={submitting}
                        onChange={(e) =>
                          handleSlackConfigTokenChange(e.target.value, false)
                        }
                        onPaste={(e) => {
                          const pasted = e.clipboardData.getData('text');
                          if (pasted) {
                            e.preventDefault();
                            handleSlackConfigTokenChange(pasted, true);
                          }
                        }}
                        className="h-8 flex-1 font-mono text-xs"
                      />
                      <Button
                        type="submit"
                        size="sm"
                        disabled={submitting || !slackConfigToken.trim()}
                        data-testid="slack-config-token-submit"
                        className="h-8 shrink-0"
                      >
                        {submitting ? (
                          <Loader2 className="mr-1.5 h-3.5 w-3.5 animate-spin" />
                        ) : null}
                        {t('chat.guidedConnector.quick.slackSubmitConfigBtn', {
                          defaultValue: 'Create & Install',
                        })}
                      </Button>
                    </div>

                    {clipboardHint && !slackTokenMistake ? (
                      <p className="text-[11px] text-muted-foreground">
                        {clipboardHint}
                      </p>
                    ) : null}

                    {slackTokenMistake ? (
                      <div
                        role="alert"
                        data-testid="slack-access-token-warning"
                        className="flex items-start gap-1.5 text-xs text-[var(--status-warning-text)]"
                      >
                        <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                        <span>
                          {t(
                            'chat.guidedConnector.quick.slackAccessTokenMistake',
                            {
                              defaultValue:
                                'That is the Access Token (xoxe.xoxp-). Please copy the Refresh Token (xoxe-1-) next to it instead.',
                            }
                          )}
                        </span>
                      </div>
                    ) : null}

                    {probe?.hasSavedSlackConfigToken ? (
                      <button
                        type="button"
                        className="text-[11px] text-muted-foreground underline hover:text-foreground"
                        onClick={() => {
                          setReplacingSlackConfigToken(false);
                          setSlackConfigToken('');
                          setSlackTokenMistake(false);
                        }}
                      >
                        {t('chat.guidedConnector.quick.slackUseSavedToken', {
                          defaultValue: 'Back to saved workspace token',
                        })}
                      </button>
                    ) : null}
                  </form>
                )
              ) : null}
            </>
          )}

          {/* Worker inheritance toggle + collapsed API Token fallback */}
          <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
            <label className="inline-flex cursor-pointer items-center gap-1.5 text-[11px] text-muted-foreground">
              <input
                type="checkbox"
                checked={inheritableByWorkers}
                onChange={(e) => setInheritableByWorkers(e.target.checked)}
                className="h-3.5 w-3.5 rounded border-border accent-foreground"
              />
              <span>
                {t('chat.guidedConnector.quick.inheritableByWorkers', {
                  defaultValue: 'Allow workers to use this connector',
                })}
              </span>
            </label>

            {provider.supportsDirectToken ? (
              <button
                type="button"
                data-testid={`guided-toggle-token-fallback-${providerId}`}
                onClick={() => setShowTokenFallback((prev) => !prev)}
                className="inline-flex items-center gap-1 text-[11px] font-medium text-muted-foreground transition-colors hover:text-foreground"
              >
                {showTokenFallback ? (
                  <ChevronDown className="h-3 w-3" />
                ) : (
                  <ChevronRight className="h-3 w-3" />
                )}
                <KeyRound className="h-3 w-3" />
                <span>
                  {t('chat.guidedConnector.quick.useTokenFallback', {
                    defaultValue: 'Use API token instead',
                  })}
                </span>
              </button>
            ) : null}
          </div>

          {showTokenFallback && provider.supportsDirectToken ? (
            <form
              onSubmit={(e) => void handleDirectTokenSubmit(e)}
              data-testid={`guided-token-fallback-form-${providerId}`}
              className="space-y-2 rounded-xl border border-[var(--border-subtle)] bg-background p-3"
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <p className="text-[11px] text-muted-foreground">
                  {provider.tokenHintKey
                    ? t(provider.tokenHintKey, {
                        defaultValue: provider.defaultTokenHint ?? '',
                      })
                    : provider.defaultTokenHint}
                </p>
                {provider.tokenConsoleUrl ? (
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    className="h-7 shrink-0 px-2.5 text-xs"
                    onClick={() => openUrl(provider.tokenConsoleUrl!)}
                  >
                    <ExternalLink className="mr-1 h-3 w-3" />
                    {t('chat.guidedConnector.openTokenPage', {
                      defaultValue: 'Create Token',
                    })}
                  </Button>
                ) : null}
              </div>

              <div className="flex flex-col gap-2 sm:flex-row">
                <Input
                  type="password"
                  value={directToken}
                  data-testid={`guided-direct-token-input-${providerId}`}
                  placeholder={provider.tokenPlaceholder ?? 'Token...'}
                  autoComplete="off"
                  disabled={submitting}
                  onChange={(e) => {
                    setDirectToken(e.target.value);
                    setError(null);
                  }}
                  className="h-8 flex-1 font-mono text-xs"
                />
                <Button
                  type="submit"
                  size="sm"
                  disabled={submitting || !directToken.trim()}
                  data-testid={`guided-direct-token-submit-${providerId}`}
                  className="h-8 shrink-0"
                >
                  {submitting ? (
                    <Loader2 className="mr-1.5 h-3.5 w-3.5 animate-spin" />
                  ) : null}
                  {t('chat.guidedConnector.verifyTokenButton', {
                    provider: provider.displayName,
                    defaultValue: `Verify & Connect ${provider.displayName}`,
                  })}
                </Button>
              </div>
            </form>
          ) : null}
        </div>
      )}

      {error && !slackTokenMistake ? (
        <p
          role="alert"
          data-testid={`guided-connector-error-${providerId}`}
          className="mt-2.5 text-xs text-[var(--status-danger-text)]"
        >
          {error}
        </p>
      ) : null}
    </section>
  );
}
