import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ChangeEvent,
  type FormEvent,
} from 'react';
import { useTranslation } from 'react-i18next';
import {
  Check,
  ChevronRight,
  Copy,
  ExternalLink,
  KeyRound,
  Loader2,
  Sparkles,
  Upload,
  X,
} from 'lucide-react';
import type {
  BotConnectorBindingRecord,
  BotConnectorOffer,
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
  startConnectorOAuth,
} from '../api/botV2Api';
import { copyText } from '../lib/botUiUtils';
import {
  GuidedProviderBrandIcon,
  GuidedServiceIcon,
} from '../connectors/GuidedConnectorIcons';
import {
  buildGuidedSetupAssistPrompt,
  DEFAULT_LOCAL_OAUTH_REDIRECT_URI,
  getDefaultSelectedServices,
  getGuidedProviderMeta,
  parseGoogleOAuthClientJson,
  type GuidedConnectorProviderId,
  type GuidedSetupMode,
} from '../connectors/guidedConnectorProviders';

export interface GuidedConnectorSetupCardProps {
  offer: BotConnectorOffer;
  providerId: GuidedConnectorProviderId;
  botName: string;
  suggestedConfig?: Record<string, unknown> | null;
  onConnected?: (binding: BotConnectorBindingRecord) => void;
  onDismiss?: (offerId: string) => void;
  onSendAssistMessage?: (prompt: string) => void | Promise<void>;
}

const OAUTH_POLL_INTERVAL_MS = 1200;

export function GuidedConnectorSetupCard({
  offer,
  providerId,
  botName,
  suggestedConfig,
  onConnected,
  onDismiss,
  onSendAssistMessage,
}: GuidedConnectorSetupCardProps) {
  const { t, i18n } = useTranslation('bots');
  const transport = useBackendTransport();
  const provider = useMemo(
    () => getGuidedProviderMeta(providerId),
    [providerId]
  );
  const isZh = (i18n.language || '').toLowerCase().startsWith('zh');

  const initialRedirectUri = useMemo(() => {
    const fromConfig =
      typeof suggestedConfig?.redirectUri === 'string' &&
      suggestedConfig.redirectUri.trim()
        ? suggestedConfig.redirectUri.trim()
        : null;
    return fromConfig ?? DEFAULT_LOCAL_OAUTH_REDIRECT_URI;
  }, [suggestedConfig]);

  const [mode, setMode] = useState<GuidedSetupMode | null>(null);
  const [selectedServices, setSelectedServices] = useState<string[]>(() =>
    getDefaultSelectedServices(providerId)
  );
  const [step2Confirmed, setStep2Confirmed] = useState(false);

  const [authTab, setAuthTab] = useState<'oauth' | 'token'>('oauth');
  const [redirectUri, setRedirectUri] = useState(initialRedirectUri);
  const [copiedRedirect, setCopiedRedirect] = useState(false);
  const [clientId, setClientId] = useState('');
  const [clientSecret, setClientSecret] = useState('');
  const [jsonNotice, setJsonNotice] = useState<string | null>(null);
  const [directToken, setDirectToken] = useState('');
  const [inheritableByWorkers, setInheritableByWorkers] = useState(
    offer.inheritableByWorkers
  );

  const [assistDispatched, setAssistDispatched] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [oauthSessionId, setOauthSessionId] = useState<string | null>(null);
  const [oauthAuthorizeUrl, setOauthAuthorizeUrl] = useState<string | null>(
    null
  );
  const [connectedState, setConnectedState] = useState<{
    accountLabel: string;
    binding: BotConnectorBindingRecord;
  } | null>(null);

  const fileInputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    setRedirectUri(initialRedirectUri);
  }, [initialRedirectUri]);

  const openUrlForMode = useCallback(
    (url: string) => {
      if (mode === 'guide_external') {
        void openExternalUrl(url);
        return;
      }
      const openedInApp = requestBrowserTabOpen({ url });
      if (!openedInApp) {
        void openExternalUrl(url);
      }
    },
    [mode]
  );

  // Live poll local OAuth loopback session status while awaiting user consent.
  useEffect(() => {
    if (!oauthSessionId || connectedState) return;
    let cancelled = false;

    const poll = async () => {
      try {
        const res = await getConnectorOAuthStatus(transport, oauthSessionId);
        if (cancelled) return;
        if (res.status === 'completed' && res.binding) {
          setOauthSessionId(null);
          setSubmitting(false);
          setError(null);
          setConnectedState({
            accountLabel: res.accountLabel ?? provider.displayName,
            binding: res.binding,
          });
          onConnected?.(res.binding);
        } else if (res.status === 'failed' || res.status === 'expired') {
          setOauthSessionId(null);
          setSubmitting(false);
          setError(
            res.error ??
              t('chat.guidedConnector.oauthFailed', {
                defaultValue: 'Authorization did not complete. Please retry.',
              })
          );
        }
      } catch {
        // Transient network hiccup; keep polling until session resolves or user cancels.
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
    oauthSessionId,
    onConnected,
    provider.displayName,
    t,
    transport,
  ]);

  const modeOptions = useMemo(
    () => [
      {
        id: 'assist' as const,
        title: t('chat.guidedConnector.modes.assist.title', {
          defaultValue: 'Do it for me',
        }),
        subtitle: t('chat.guidedConnector.modes.assist.subtitle', {
          botName,
          defaultValue: 'Have {{botName}} click through it for you',
        }),
      },
      {
        id: 'guide_in_app' as const,
        title: t('chat.guidedConnector.modes.guideInApp.title', {
          defaultValue: 'Guide me here',
        }),
        subtitle: t('chat.guidedConnector.modes.guideInApp.subtitle', {
          defaultValue: 'You click inside Dimo',
        }),
      },
      {
        id: 'guide_external' as const,
        title: t('chat.guidedConnector.modes.guideExternal.title', {
          defaultValue: 'Guide me in my browser',
        }),
        subtitle: t('chat.guidedConnector.modes.guideExternal.subtitle', {
          defaultValue: 'You click in your browser',
        }),
      },
    ],
    [botName, t]
  );

  const selectedModeLabel = useMemo(
    () => modeOptions.find((option) => option.id === mode)?.title ?? '',
    [mode, modeOptions]
  );

  const selectedServiceLabels = useMemo(
    () =>
      provider.services
        .filter((svc) => selectedServices.includes(svc.id))
        .map((svc) => t(svc.labelKey, { defaultValue: svc.defaultLabel })),
    [provider.services, selectedServices, t]
  );

  const toggleService = useCallback((serviceId: string) => {
    setSelectedServices((prev) =>
      prev.includes(serviceId)
        ? prev.filter((id) => id !== serviceId)
        : [...prev, serviceId]
    );
  }, []);

  const handleCopyRedirect = useCallback(() => {
    void copyText(redirectUri)
      .then(() => {
        setCopiedRedirect(true);
        window.setTimeout(() => setCopiedRedirect(false), 1800);
      })
      .catch(() => undefined);
  }, [redirectUri]);

  const applyGoogleJsonContent = useCallback(
    (rawText: string): boolean => {
      const parsed = parseGoogleOAuthClientJson(rawText);
      if (!parsed) return false;
      setClientId(parsed.clientId);
      if (parsed.clientSecret) {
        setClientSecret(parsed.clientSecret);
      }
      setJsonNotice(
        t('chat.guidedConnector.jsonImported', {
          defaultValue: 'Loaded Client ID and Client Secret from JSON.',
        })
      );
      setError(null);
      return true;
    },
    [t]
  );

  const handleClientIdChange = useCallback(
    (event: ChangeEvent<HTMLInputElement>) => {
      const next = event.target.value;
      if (provider.supportsGoogleJsonImport && next.trim().startsWith('{')) {
        if (applyGoogleJsonContent(next)) {
          return;
        }
      }
      setClientId(next);
      setJsonNotice(null);
    },
    [applyGoogleJsonContent, provider.supportsGoogleJsonImport]
  );

  const handleJsonFileSelected = useCallback(
    (event: ChangeEvent<HTMLInputElement>) => {
      const file = event.target.files?.[0];
      event.target.value = '';
      if (!file) return;
      const reader = new FileReader();
      reader.onload = () => {
        const text = typeof reader.result === 'string' ? reader.result : '';
        if (!applyGoogleJsonContent(text)) {
          setError(
            t('chat.guidedConnector.jsonInvalid', {
              defaultValue:
                'Could not find client_id in this JSON file. Please export an OAuth Client JSON from Google Cloud Console.',
            })
          );
        }
      };
      reader.readAsText(file);
    },
    [applyGoogleJsonContent, t]
  );

  const handleLaunchBotAssist = useCallback(
    async (alsoOpenConsole: boolean) => {
      if (!mode) return;
      if (alsoOpenConsole) {
        openUrlForMode(provider.consoleUrl);
      }
      if (!onSendAssistMessage) return;
      const prompt = buildGuidedSetupAssistPrompt({
        provider,
        mode,
        selectedServices,
        redirectUri,
        isZh,
      });
      setAssistDispatched(true);
      await Promise.resolve(onSendAssistMessage(prompt)).catch(() => undefined);
    },
    [
      isZh,
      mode,
      onSendAssistMessage,
      openUrlForMode,
      provider,
      redirectUri,
      selectedServices,
    ]
  );

  const handleStartOAuth = useCallback(
    async (event: FormEvent) => {
      event.preventDefault();
      const trimmedClientId = clientId.trim();
      const trimmedClientSecret = clientSecret.trim();
      if (!trimmedClientId) {
        setError(
          t('chat.guidedConnector.clientIdRequired', {
            defaultValue: 'Please enter the OAuth Client ID first.',
          })
        );
        return;
      }
      if (provider.clientSecretRequired && !trimmedClientSecret) {
        setError(
          t('chat.guidedConnector.clientSecretRequired', {
            defaultValue: 'Please enter the OAuth Client Secret.',
          })
        );
        return;
      }

      setSubmitting(true);
      setError(null);
      try {
        const started = await startConnectorOAuth(transport, {
          botId: offer.botId,
          offerId: offer.offerId,
          provider: provider.id,
          clientId: trimmedClientId,
          clientSecret: trimmedClientSecret || undefined,
          selectedServices,
          inheritableByWorkers,
        });
        setRedirectUri(started.redirectUri);
        setOauthSessionId(started.sessionId);
        setOauthAuthorizeUrl(started.authorizeUrl);
        openUrlForMode(started.authorizeUrl);
      } catch (err) {
        setSubmitting(false);
        setError(
          err instanceof Error
            ? err.message
            : t('chat.guidedConnector.oauthStartError', {
                defaultValue: 'Failed to start OAuth authorization.',
              })
        );
      }
    },
    [
      clientId,
      clientSecret,
      inheritableByWorkers,
      offer.botId,
      offer.offerId,
      openUrlForMode,
      provider.clientSecretRequired,
      provider.id,
      selectedServices,
      t,
      transport,
    ]
  );

  const handleConnectWithToken = useCallback(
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
      setSubmitting(true);
      setError(null);
      try {
        const res = await connectConnectorWithToken(transport, {
          botId: offer.botId,
          offerId: offer.offerId,
          provider: provider.id,
          token: trimmed,
          selectedServices,
          inheritableByWorkers,
        });
        setSubmitting(false);
        setDirectToken('');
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
      provider.id,
      selectedServices,
      t,
      transport,
    ]
  );

  const renderCardHeader = (stepNumber: 1 | 2 | 3, title: string, subtitle?: string) => (
    <div className="flex items-start gap-3">
      <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-full border border-[var(--border-subtle)] bg-[var(--surface-control-solid)] text-foreground">
        <GuidedProviderBrandIcon providerId={providerId} className="h-4 w-4" />
      </div>
      <div className="min-w-0 flex-1">
        <div className="flex items-center justify-between gap-2">
          <span className="text-xs text-muted-foreground">
            {t('chat.guidedConnector.connectKicker', {
              provider: provider.displayName,
              defaultValue: 'Connect {{provider}}',
            })}
          </span>
          <div className="flex items-center gap-2">
            <span className="text-xs tabular-nums text-muted-foreground">
              {t('chat.guidedConnector.stepProgress', {
                current: stepNumber,
                total: 3,
                defaultValue: 'Step {{current}} of {{total}}',
              })}
            </span>
            {stepNumber === 1 && onDismiss && !connectedState ? (
              <button
                type="button"
                onClick={() => onDismiss(offer.offerId)}
                aria-label={t('chat.offer.dismiss')}
                className="inline-flex h-5 w-5 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-[var(--surface-control-hover)] hover:text-foreground"
              >
                <X className="h-3.5 w-3.5" aria-hidden="true" />
              </button>
            ) : null}
          </div>
        </div>
        <h3 className="mt-0.5 text-[15px] font-semibold leading-snug tracking-tight text-foreground">
          {title}
        </h3>
        {subtitle ? (
          <p className="mt-1 text-xs leading-relaxed text-muted-foreground">
            {subtitle}
          </p>
        ) : null}
      </div>
    </div>
  );

  if (connectedState) {
    return (
      <div
        data-testid={`guided-connector-connected-${providerId}`}
        className="rounded-2xl border border-[var(--status-success-border)] bg-[var(--surface-card)] p-4"
      >
        <div className="flex items-center gap-3">
          <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-full bg-[var(--status-success-bg)] text-[var(--status-success-text)]">
            <Check className="h-4 w-4" aria-hidden="true" />
          </div>
          <div className="min-w-0 flex-1">
            <div className="text-sm font-semibold text-foreground">
              {t('chat.guidedConnector.connectedTitle', {
                provider: provider.displayName,
                defaultValue: 'Connected {{provider}}',
              })}
            </div>
            <div className="mt-0.5 text-xs text-muted-foreground">
              {connectedState.accountLabel}
              {selectedServiceLabels.length > 0
                ? ` · ${selectedServiceLabels.join('、')}`
                : ''}
            </div>
          </div>
        </div>
      </div>
    );
  }

  return (
    <div
      data-testid={`guided-connector-card-${offer.offerId}`}
      data-provider={providerId}
      className="space-y-2.5"
    >
      {/* STEP 1 of 3 — How would you like to set it up? */}
      <div className="rounded-2xl border border-[var(--border-subtle)] bg-[var(--surface-card)] p-4">
        {renderCardHeader(
          1,
          t('chat.guidedConnector.step1Title', {
            defaultValue: 'How should we set this up?',
          }),
          t('chat.guidedConnector.step1Subtitle', {
            provider: provider.displayName,
            defaultValue:
              'You will create your own {{provider}} app so your credentials stay on your computer.',
          })
        )}

        <div className="mt-3 space-y-2 pl-0 sm:pl-12">
          {modeOptions.map((option) => {
            const isSelected = mode === option.id;
            const isDimmed = mode !== null && !isSelected;
            return (
              <button
                key={option.id}
                type="button"
                data-testid={`guided-mode-${option.id}`}
                aria-pressed={isSelected}
                onClick={() => {
                  setMode(option.id);
                  setError(null);
                }}
                className={cn(
                  'flex w-full items-center justify-between gap-3 rounded-xl border px-3.5 py-2.5 text-left transition-all focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)]',
                  isSelected
                    ? 'border-[var(--border-strong)] bg-[var(--surface-control-solid)] text-foreground'
                    : 'border-[var(--border-subtle)] bg-transparent text-foreground hover:border-[var(--border-strong)] hover:bg-[var(--surface-control-hover)]',
                  isDimmed && 'opacity-50 hover:opacity-85'
                )}
              >
                <div className="min-w-0">
                  <div className="text-[13px] font-medium leading-snug">
                    {option.title}
                  </div>
                  <div className="mt-0.5 text-xs text-muted-foreground">
                    {option.subtitle}
                  </div>
                </div>
                {isSelected ? (
                  <Check
                    className="h-4 w-4 shrink-0 text-foreground"
                    aria-hidden="true"
                  />
                ) : (
                  <ChevronRight
                    className="h-4 w-4 shrink-0 text-muted-foreground"
                    aria-hidden="true"
                  />
                )}
              </button>
            );
          })}
        </div>
      </div>

      {mode !== null ? (
        <div
          data-testid="guided-step1-summary"
          className="flex items-center justify-end gap-1.5 px-1 text-xs text-muted-foreground"
        >
          <Check className="h-3.5 w-3.5 text-foreground" aria-hidden="true" />
          <span>
            {t('chat.guidedConnector.modeChosen', {
              mode: selectedModeLabel,
              defaultValue: 'You chose "{{mode}}"',
            })}
          </span>
          <span aria-hidden="true">·</span>
          <button
            type="button"
            onClick={() => {
              setMode(null);
              setStep2Confirmed(false);
              setOauthSessionId(null);
              setSubmitting(false);
            }}
            className="font-medium text-foreground underline underline-offset-2 hover:opacity-80"
          >
            {t('chat.guidedConnector.change', { defaultValue: 'Change' })}
          </button>
        </div>
      ) : null}

      {/* STEP 2 of 3 — Which services should I use? */}
      {mode !== null ? (
        <div
          data-testid="guided-step2-card"
          className="rounded-2xl border border-[var(--border-subtle)] bg-[var(--surface-card)] p-4"
        >
          {renderCardHeader(
            2,
            t('chat.guidedConnector.step2Title', {
              provider: provider.displayName,
              defaultValue: 'Which {{provider}} services should I use?',
            })
          )}

          <div className="mt-3 divide-y divide-[var(--border-subtle)] pl-0 sm:pl-12">
            {provider.services.map((service) => {
              const checked = selectedServices.includes(service.id);
              const label = t(service.labelKey, {
                defaultValue: service.defaultLabel,
              });
              const description = t(service.descriptionKey, {
                defaultValue: service.defaultDescription,
              });
              return (
                <button
                  key={service.id}
                  type="button"
                  role="checkbox"
                  aria-checked={checked}
                  data-testid={`guided-service-${service.id}`}
                  onClick={() => toggleService(service.id)}
                  className="flex w-full items-center justify-between gap-3 py-2.5 text-left transition-opacity hover:opacity-95 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)]"
                >
                  <div className="flex min-w-0 items-center gap-3">
                    <GuidedServiceIcon
                      providerId={providerId}
                      serviceId={service.id}
                    />
                    <div className="min-w-0">
                      <div className="text-[13px] font-medium text-foreground">
                        {label}
                      </div>
                      <div className="mt-0.5 text-xs text-muted-foreground">
                        {description}
                      </div>
                    </div>
                  </div>
                  <span
                    className={cn(
                      'inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-md border transition-colors',
                      checked
                        ? 'border-foreground bg-foreground text-background'
                        : 'border-[var(--border-strong)] bg-[var(--surface-control-solid)] text-transparent'
                    )}
                    aria-hidden="true"
                  >
                    <Check className="h-3.5 w-3.5 stroke-[2.5]" />
                  </span>
                </button>
              );
            })}
          </div>

          <div className="mt-3 space-y-3 pl-0 sm:pl-12">
            {provider.step2NoteKey ? (
              <p className="text-xs leading-relaxed text-muted-foreground">
                {t(provider.step2NoteKey, {
                  defaultValue: provider.defaultStep2Note,
                })}
              </p>
            ) : null}

            {!step2Confirmed ? (
              <div>
                <button
                  type="button"
                  data-testid="guided-step2-continue"
                  disabled={selectedServices.length === 0}
                  onClick={() => {
                    setStep2Confirmed(true);
                    setError(null);
                  }}
                  className="inline-flex items-center justify-center rounded-full bg-foreground px-5 py-1.5 text-xs font-medium text-background transition-opacity hover:opacity-90 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)] disabled:cursor-not-allowed disabled:opacity-40"
                >
                  {t('chat.guidedConnector.continue', {
                    defaultValue: 'Continue',
                  })}
                </button>
              </div>
            ) : null}
          </div>
        </div>
      ) : null}

      {mode !== null && step2Confirmed ? (
        <div
          data-testid="guided-step2-summary"
          className="flex items-center justify-end gap-1.5 px-1 text-xs text-muted-foreground"
        >
          <Check className="h-3.5 w-3.5 text-foreground" aria-hidden="true" />
          <span>
            {t('chat.guidedConnector.servicesChosen', {
              services: selectedServiceLabels.join('、'),
              defaultValue: 'Selected: {{services}}',
            })}
          </span>
          <span aria-hidden="true">·</span>
          <button
            type="button"
            onClick={() => {
              setStep2Confirmed(false);
              setOauthSessionId(null);
              setSubmitting(false);
            }}
            className="font-medium text-foreground underline underline-offset-2 hover:opacity-80"
          >
            {t('chat.guidedConnector.change', { defaultValue: 'Change' })}
          </button>
        </div>
      ) : null}

      {/* STEP 3 of 3 — Configure credentials & authorize */}
      {mode !== null && step2Confirmed ? (
        <div
          data-testid="guided-step3-card"
          className="rounded-2xl border border-[var(--border-subtle)] bg-[var(--surface-card)] p-4"
        >
          {renderCardHeader(
            3,
            t('chat.guidedConnector.step3Title', {
              provider: provider.displayName,
              defaultValue: 'Finish {{provider}} setup & sign in',
            }),
            t('chat.guidedConnector.step3Subtitle', {
              defaultValue:
                'Credentials are encrypted in your local Host Vault and never sent to chat history.',
            })
          )}

          <div className="mt-3 space-y-3 pl-0 sm:pl-12">
            {/* Mode-aware launch & Bot assistance controls */}
            <div className="flex flex-wrap items-center gap-2">
              {mode === 'assist' ? (
                <>
                  <Button
                    type="button"
                    size="sm"
                    data-testid="guided-assist-start"
                    onClick={() => void handleLaunchBotAssist(true)}
                    className="h-8 gap-1.5 rounded-full px-3.5 text-xs"
                  >
                    <Sparkles className="h-3.5 w-3.5" aria-hidden="true" />
                    {assistDispatched
                      ? t('chat.guidedConnector.assistRunning', {
                          botName,
                          defaultValue: '{{botName}} is assisting',
                        })
                      : t('chat.guidedConnector.assistStart', {
                          botName,
                          defaultValue: 'Let {{botName}} set this up',
                        })}
                  </Button>
                  <Button
                    type="button"
                    size="sm"
                    variant="secondary"
                    onClick={() => openUrlForMode(provider.consoleUrl)}
                    className="h-8 gap-1.5 rounded-full px-3 text-xs"
                  >
                    <ExternalLink className="h-3.5 w-3.5" aria-hidden="true" />
                    {t(provider.consoleLabelKey, {
                      defaultValue: provider.defaultConsoleLabel,
                    })}
                  </Button>
                </>
              ) : (
                <>
                  <Button
                    type="button"
                    size="sm"
                    onClick={() => openUrlForMode(provider.consoleUrl)}
                    className="h-8 gap-1.5 rounded-full px-3.5 text-xs"
                  >
                    <ExternalLink className="h-3.5 w-3.5" aria-hidden="true" />
                    {mode === 'guide_in_app'
                      ? t('chat.guidedConnector.openConsoleInApp', {
                          console: t(provider.consoleLabelKey, {
                            defaultValue: provider.defaultConsoleLabel,
                          }),
                          defaultValue: 'Open {{console}} in Dimo',
                        })
                      : t('chat.guidedConnector.openConsoleExternal', {
                          console: t(provider.consoleLabelKey, {
                            defaultValue: provider.defaultConsoleLabel,
                          }),
                          defaultValue: 'Open {{console}} in Browser',
                        })}
                  </Button>
                  {onSendAssistMessage ? (
                    <Button
                      type="button"
                      size="sm"
                      variant="secondary"
                      data-testid="guided-guide-start"
                      onClick={() => void handleLaunchBotAssist(false)}
                      className="h-8 gap-1.5 rounded-full px-3 text-xs"
                    >
                      <Sparkles className="h-3.5 w-3.5" aria-hidden="true" />
                      {t('chat.guidedConnector.askBotToGuide', {
                        botName,
                        defaultValue: 'Walk me through it ({{botName}})',
                      })}
                    </Button>
                  ) : null}
                </>
              )}
            </div>

            {/* Google required API quick links */}
            {provider.id === 'google' ? (
              <div className="rounded-xl border border-[var(--border-subtle)] bg-[var(--surface-control-solid)] p-2.5">
                <div className="text-[11px] font-medium text-muted-foreground">
                  {t('chat.guidedConnector.enableApisHint', {
                    defaultValue: 'Enable these Google APIs in your project:',
                  })}
                </div>
                <div className="mt-1.5 flex flex-wrap gap-1.5">
                  {provider.alwaysRequiredApis?.map((api) => (
                    <button
                      key={api.url}
                      type="button"
                      onClick={() => openUrlForMode(api.url)}
                      className="inline-flex items-center gap-1 rounded-full border border-[var(--border-subtle)] bg-[var(--surface-card)] px-2.5 py-0.5 text-[11px] font-medium text-foreground transition-colors hover:border-[var(--border-strong)]"
                    >
                      <span>{api.label}</span>
                      <ExternalLink
                        className="h-2.5 w-2.5 text-muted-foreground"
                        aria-hidden="true"
                      />
                    </button>
                  ))}
                  {provider.services
                    .filter(
                      (svc) =>
                        selectedServices.includes(svc.id) && svc.apiEnableUrl
                    )
                    .map((svc) => (
                      <button
                        key={svc.id}
                        type="button"
                        onClick={() =>
                          svc.apiEnableUrl && openUrlForMode(svc.apiEnableUrl)
                        }
                        className="inline-flex items-center gap-1 rounded-full border border-[var(--border-subtle)] bg-[var(--surface-card)] px-2.5 py-0.5 text-[11px] font-medium text-foreground transition-colors hover:border-[var(--border-strong)]"
                      >
                        <span>{svc.apiEnableLabel ?? svc.defaultLabel}</span>
                        <ExternalLink
                          className="h-2.5 w-2.5 text-muted-foreground"
                          aria-hidden="true"
                        />
                      </button>
                    ))}
                </div>
              </div>
            ) : null}

            {/* OAuth vs Direct Token mode toggle for Slack / Linear / GitHub */}
            {provider.supportsDirectToken ? (
              <div className="inline-flex rounded-lg border border-[var(--border-subtle)] bg-[var(--surface-control-solid)] p-0.5 text-xs">
                <button
                  type="button"
                  data-testid="guided-auth-tab-oauth"
                  onClick={() => {
                    setAuthTab('oauth');
                    setError(null);
                  }}
                  className={cn(
                    'rounded-md px-2.5 py-1 font-medium transition-colors',
                    authTab === 'oauth'
                      ? 'bg-[var(--surface-card)] text-foreground shadow-xs'
                      : 'text-muted-foreground hover:text-foreground'
                  )}
                >
                  {t('chat.guidedConnector.authTabOAuth', {
                    defaultValue: 'OAuth App',
                  })}
                </button>
                <button
                  type="button"
                  data-testid="guided-auth-tab-token"
                  onClick={() => {
                    setAuthTab('token');
                    setError(null);
                  }}
                  className={cn(
                    'inline-flex items-center gap-1 rounded-md px-2.5 py-1 font-medium transition-colors',
                    authTab === 'token'
                      ? 'bg-[var(--surface-card)] text-foreground shadow-xs'
                      : 'text-muted-foreground hover:text-foreground'
                  )}
                >
                  <KeyRound className="h-3 w-3" aria-hidden="true" />
                  {t('chat.guidedConnector.authTabToken', {
                    defaultValue: 'API Token',
                  })}
                </button>
              </div>
            ) : null}

            {authTab === 'oauth' ? (
              <form
                onSubmit={(event) => void handleStartOAuth(event)}
                className="space-y-2.5"
              >
                {/* Copyable local Redirect URI */}
                <div className="space-y-1">
                  <div className="text-[11px] font-medium text-muted-foreground">
                    {t('chat.guidedConnector.redirectUriLabel', {
                      defaultValue: 'Authorized Redirect URI',
                    })}
                  </div>
                  <div className="flex items-center gap-1.5 rounded-lg border border-[var(--border-subtle)] bg-[var(--surface-control-solid)] px-2.5 py-1.5">
                    <code
                      data-testid="guided-redirect-uri"
                      className="min-w-0 flex-1 truncate font-mono text-[11px] text-foreground"
                    >
                      {redirectUri}
                    </code>
                    <button
                      type="button"
                      onClick={handleCopyRedirect}
                      className="inline-flex shrink-0 items-center gap-1 rounded-md px-2 py-0.5 text-[11px] font-medium text-muted-foreground transition-colors hover:bg-[var(--surface-control-hover)] hover:text-foreground"
                    >
                      {copiedRedirect ? (
                        <>
                          <Check className="h-3 w-3 text-[var(--status-success-text)]" />
                          <span>
                            {t('chat.guidedConnector.copied', {
                              defaultValue: 'Copied',
                            })}
                          </span>
                        </>
                      ) : (
                        <>
                          <Copy className="h-3 w-3" />
                          <span>
                            {t('chat.guidedConnector.copy', {
                              defaultValue: 'Copy',
                            })}
                          </span>
                        </>
                      )}
                    </button>
                  </div>
                </div>

                {/* Google client_secret.json one-click importer */}
                {provider.supportsGoogleJsonImport ? (
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <input
                      ref={fileInputRef}
                      type="file"
                      accept=".json,application/json"
                      className="hidden"
                      onChange={handleJsonFileSelected}
                    />
                    <button
                      type="button"
                      data-testid="guided-import-google-json"
                      onClick={() => fileInputRef.current?.click()}
                      className="inline-flex items-center gap-1.5 rounded-lg border border-dashed border-[var(--border-strong)] bg-[var(--surface-control-solid)] px-2.5 py-1.5 text-xs font-medium text-foreground transition-colors hover:bg-[var(--surface-control-hover)]"
                    >
                      <Upload className="h-3.5 w-3.5" aria-hidden="true" />
                      {t('chat.guidedConnector.importJsonButton', {
                        defaultValue: 'Import client_secret.json',
                      })}
                    </button>
                    <span className="text-[11px] text-muted-foreground">
                      {t('chat.guidedConnector.importJsonHint', {
                        defaultValue: 'Or paste JSON directly into Client ID',
                      })}
                    </span>
                  </div>
                ) : null}

                {jsonNotice ? (
                  <div className="text-xs text-[var(--status-success-text)]">
                    {jsonNotice}
                  </div>
                ) : null}

                <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                  <div className="space-y-1">
                    <label
                      htmlFor={`guided-client-id-${offer.offerId}`}
                      className="block text-[11px] font-medium text-muted-foreground"
                    >
                      Client ID
                    </label>
                    <Input
                      id={`guided-client-id-${offer.offerId}`}
                      data-testid="guided-client-id-input"
                      value={clientId}
                      onChange={handleClientIdChange}
                      placeholder={
                        provider.id === 'google'
                          ? 'xxxx.apps.googleusercontent.com'
                          : 'Client ID'
                      }
                      disabled={Boolean(oauthSessionId)}
                      className="h-8 text-xs"
                    />
                  </div>
                  <div className="space-y-1">
                    <label
                      htmlFor={`guided-client-secret-${offer.offerId}`}
                      className="block text-[11px] font-medium text-muted-foreground"
                    >
                      Client Secret
                    </label>
                    <Input
                      id={`guided-client-secret-${offer.offerId}`}
                      data-testid="guided-client-secret-input"
                      type="password"
                      value={clientSecret}
                      onChange={(e) => setClientSecret(e.target.value)}
                      placeholder="Client Secret"
                      disabled={Boolean(oauthSessionId)}
                      className="h-8 text-xs"
                    />
                  </div>
                </div>

                <label className="flex cursor-pointer items-center gap-2 text-xs text-muted-foreground">
                  <input
                    type="checkbox"
                    checked={inheritableByWorkers}
                    onChange={(e) => setInheritableByWorkers(e.target.checked)}
                    disabled={Boolean(oauthSessionId)}
                    className="h-3.5 w-3.5 rounded border-[var(--border-subtle)] accent-primary"
                  />
                  <span>{t('chat.connectorOffer.inheritWorkers')}</span>
                </label>

                {oauthSessionId ? (
                  <div
                    data-testid="guided-oauth-waiting"
                    className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-[var(--border-subtle)] bg-[var(--surface-control-solid)] px-3 py-2.5 text-xs"
                  >
                    <div className="flex items-center gap-2 text-foreground">
                      <Loader2
                        className="h-3.5 w-3.5 animate-spin text-muted-foreground"
                        aria-hidden="true"
                      />
                      <span>
                        {t('chat.guidedConnector.waitingForOAuth', {
                          provider: provider.displayName,
                          defaultValue:
                            'Waiting for {{provider}} sign-in in browser…',
                        })}
                      </span>
                    </div>
                    <div className="flex items-center gap-2">
                      {oauthAuthorizeUrl ? (
                        <button
                          type="button"
                          onClick={() => openUrlForMode(oauthAuthorizeUrl)}
                          className="font-medium text-foreground underline underline-offset-2"
                        >
                          {t('chat.guidedConnector.reopenAuth', {
                            defaultValue: 'Re-open',
                          })}
                        </button>
                      ) : null}
                      <button
                        type="button"
                        onClick={() => {
                          setOauthSessionId(null);
                          setSubmitting(false);
                        }}
                        className="text-muted-foreground hover:text-foreground"
                      >
                        {t('common.cancel', { defaultValue: 'Cancel' })}
                      </button>
                    </div>
                  </div>
                ) : (
                  <div className="flex items-center gap-2 pt-0.5">
                    <button
                      type="submit"
                      data-testid="guided-oauth-submit"
                      disabled={submitting || !clientId.trim()}
                      className="inline-flex items-center gap-1.5 rounded-full bg-foreground px-4 py-1.5 text-xs font-medium text-background transition-opacity hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-40"
                    >
                      {submitting ? (
                        <Loader2 className="h-3.5 w-3.5 animate-spin" />
                      ) : null}
                      <span>
                        {t('chat.guidedConnector.authorizeButton', {
                          provider: provider.displayName,
                          defaultValue: 'Sign in & Connect {{provider}}',
                        })}
                      </span>
                    </button>
                  </div>
                )}
              </form>
            ) : (
              <form
                onSubmit={(event) => void handleConnectWithToken(event)}
                className="space-y-2.5"
              >
                {provider.tokenHintKey ? (
                  <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
                    <span>
                      {t(provider.tokenHintKey, {
                        defaultValue: provider.defaultTokenHint,
                      })}
                    </span>
                    {provider.tokenConsoleUrl ? (
                      <button
                        type="button"
                        onClick={() =>
                          provider.tokenConsoleUrl &&
                          openUrlForMode(provider.tokenConsoleUrl)
                        }
                        className="inline-flex items-center gap-1 font-medium text-foreground underline underline-offset-2"
                      >
                        <span>
                          {t('chat.guidedConnector.openTokenPage', {
                            defaultValue: 'Create Token',
                          })}
                        </span>
                        <ExternalLink className="h-3 w-3" aria-hidden="true" />
                      </button>
                    ) : null}
                  </div>
                ) : null}

                <Input
                  data-testid="guided-token-input"
                  type="password"
                  value={directToken}
                  onChange={(e) => setDirectToken(e.target.value)}
                  placeholder={provider.tokenPlaceholder ?? 'API Token'}
                  className="h-8 font-mono text-xs"
                />

                <label className="flex cursor-pointer items-center gap-2 text-xs text-muted-foreground">
                  <input
                    type="checkbox"
                    checked={inheritableByWorkers}
                    onChange={(e) => setInheritableByWorkers(e.target.checked)}
                    className="h-3.5 w-3.5 rounded border-[var(--border-subtle)] accent-primary"
                  />
                  <span>{t('chat.connectorOffer.inheritWorkers')}</span>
                </label>

                <button
                  type="submit"
                  data-testid="guided-token-submit"
                  disabled={submitting || !directToken.trim()}
                  className="inline-flex items-center gap-1.5 rounded-full bg-foreground px-4 py-1.5 text-xs font-medium text-background transition-opacity hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-40"
                >
                  {submitting ? (
                    <Loader2 className="h-3.5 w-3.5 animate-spin" />
                  ) : null}
                  <span>
                    {t('chat.guidedConnector.verifyTokenButton', {
                      provider: provider.displayName,
                      defaultValue: 'Verify & Connect {{provider}}',
                    })}
                  </span>
                </button>
              </form>
            )}

            {error ? (
              <div
                role="alert"
                className="rounded-lg border border-destructive/30 bg-destructive/10 px-2.5 py-1.5 text-xs text-destructive"
              >
                {error}
              </div>
            ) : null}
          </div>
        </div>
      ) : null}
    </div>
  );
}
