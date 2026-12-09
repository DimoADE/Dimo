import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ChangeEvent,
} from 'react';
import { useTranslation } from 'react-i18next';
import {
  AlertCircle,
  Check,
  ChevronRight,
  Copy,
  ExternalLink,
  FolderSearch,
  Loader2,
  Plus,
  RefreshCw,
  Upload,
} from 'lucide-react';
import type {
  GoogleSetupBlocker,
  GoogleSetupBlockerActionKind,
  GoogleSetupCardEntry,
  GoogleSetupMode,
  GoogleSetupRunRecord,
  GoogleSetupSnapshot,
  GoogleSetupStep,
  GoogleSetupStepEntry,
} from 'shared/types';
import { requestBrowserTabOpen } from '@/features/host-browser/openBrowserTab';
import { openExternalUrl } from '@/lib/desktopShell';
import { useBackendTransport } from '@/lib/transport';
import { cn } from '@/lib/utils';
import {
  answerGoogleSetup,
  checkGoogleSetupReadiness,
  getConnectorOAuthStatus,
  importGoogleSetupKey,
  startGoogleSetup,
  startGoogleSetupOAuth,
  stopGoogleSetup,
} from '../api/botV2Api';
import {
  GuidedProviderBrandIcon,
  GuidedServiceIcon,
} from '../connectors/GuidedConnectorIcons';
import { copyText } from '../lib/botUiUtils';

const OAUTH_POLL_INTERVAL_MS = 1200;
const DIMO_PRIVACY_URL = 'https://dimo.ai/privacy';
const DIMO_TERMS_URL = 'https://dimo.ai/terms';

const GOOGLE_SERVICE_OPTIONS = ['gmail', 'calendar', 'drive'] as const;

export interface GoogleSetupCardProps {
  snapshot: GoogleSetupSnapshot;
  card: GoogleSetupCardEntry;
  botName: string;
  /** True if this card is the latest emitted copy of its kind+step. */
  isLatestCopy: boolean;
  onSnapshotChange: (next: GoogleSetupSnapshot) => void;
}

export interface GoogleSetupFlowCardsProps {
  snapshot: GoogleSetupSnapshot;
  botName: string;
  onSnapshotChange: (next: GoogleSetupSnapshot) => void;
}

function buildConsoleUrl(
  step: GoogleSetupStep,
  projectId: string | null | undefined,
  services: readonly string[]
): string {
  const proj = projectId?.trim() || '';
  const suffix = proj ? `?project=${encodeURIComponent(proj)}` : '';
  switch (step) {
    case 'account':
      return 'https://console.cloud.google.com/';
    case 'project':
      return 'https://console.cloud.google.com/projectcreate';
    case 'apis': {
      const apiIds = new Set<string>(['people.googleapis.com']);
      for (const svc of services) {
        if (svc === 'gmail') apiIds.add('gmail.googleapis.com');
        if (svc === 'calendar') apiIds.add('calendar-json.googleapis.com');
        if (svc === 'drive') {
          apiIds.add('drive.googleapis.com');
          apiIds.add('docs.googleapis.com');
          apiIds.add('sheets.googleapis.com');
        }
      }
      const joined = Array.from(apiIds).join(',');
      return proj
        ? `https://console.cloud.google.com/apis/enableflow?apiid=${joined}&project=${encodeURIComponent(proj)}`
        : `https://console.cloud.google.com/apis/enableflow?apiid=${joined}`;
    }
    case 'branding':
      return `https://console.cloud.google.com/auth/overview${suffix}`;
    case 'links':
      return `https://console.cloud.google.com/auth/branding${suffix}`;
    case 'publish':
      return `https://console.cloud.google.com/auth/audience${suffix}`;
    case 'client':
      return `https://console.cloud.google.com/auth/clients/create${suffix}`;
    case 'connect':
      return `https://console.cloud.google.com/auth/clients${suffix}`;
  }
}

function formatServicesList(
  services: readonly string[],
  t: ReturnType<typeof useTranslation<'bots'>>['t']
): string {
  const labels = services.map((svc) => {
    switch (svc) {
      case 'gmail':
        return t('chat.guidedConnector.services.google.gmail.label', {
          defaultValue: 'Gmail',
        });
      case 'calendar':
        return t('chat.guidedConnector.services.google.calendar.label', {
          defaultValue: 'Google Calendar',
        });
      case 'drive':
        return t('chat.guidedConnector.services.google.drive.label', {
          defaultValue: 'Drive, Docs & Sheets',
        });
      default:
        return svc;
    }
  });
  return labels.join('、');
}

function isChoiceChangeable(run: GoogleSetupRunRecord): boolean {
  if (run.state !== 'running') return false;
  const projectStep = run.steps.find((s) => s.step === 'project');
  return projectStep?.status === 'pending';
}

function stepLabel(
  step: GoogleSetupStep,
  services: readonly string[],
  t: ReturnType<typeof useTranslation<'bots'>>['t']
): string {
  if (step === 'apis') {
    if (services.length > 0) {
      return t('chat.googleSetup.progress.steps.apis', {
        services: formatServicesList(services, t),
        defaultValue: `Turn on ${services.join(', ')}`,
      });
    }
    return t('chat.googleSetup.progress.steps.apisFallback', {
      defaultValue: 'Turn on selected services',
    });
  }
  return t(`chat.googleSetup.progress.steps.${step}`, { defaultValue: step });
}

function GoogleCircleIcon() {
  return (
    <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-full border border-[var(--border-subtle)] bg-background">
      <GuidedProviderBrandIcon
        providerId="google"
        className="h-4 w-4 text-foreground"
      />
    </span>
  );
}

interface BlockerPanelProps {
  blocker: GoogleSetupBlocker;
  busy: boolean;
  onAction: (action: GoogleSetupBlockerActionKind) => void;
}

function BlockerPanel({ blocker, busy, onAction }: BlockerPanelProps) {
  const { t } = useTranslation('bots');
  const [copiedAdmin, setCopiedAdmin] = useState(false);

  const servicesStr = formatServicesList(blocker.missingServices, t);
  const apisStr = blocker.disabledApis.join(', ');

  const titleKeyMap: Record<GoogleSetupBlocker['kind'], string> = {
    stopped: 'stoppedTitle',
    paused: 'pausedTitle',
    'needs-user': 'needsUserTitle',
    'no-key': 'noKeyTitle',
    'key-gone': 'keyGoneTitle',
    'key-other-project': 'keyOtherProjectTitle',
    'other-account': 'otherAccountTitle',
    'signed-out': 'signedOutTitle',
    'needs-permission': 'needsPermissionTitle',
    'api-off': 'apiOffTitle',
    'admin-blocked': 'adminBlockedTitle',
    'check-failed': 'checkFailedTitle',
  };
  const bodyKeyMap: Record<GoogleSetupBlocker['kind'], string> = {
    stopped: 'stoppedBody',
    paused: 'pausedBody',
    'needs-user': 'needsUserBody',
    'no-key': 'noKeyBody',
    'key-gone': 'keyGoneBody',
    'key-other-project': 'keyOtherProjectBody',
    'other-account': 'otherAccountBody',
    'signed-out': 'signedOutBody',
    'needs-permission': 'needsPermissionBody',
    'api-off': 'apiOffBody',
    'admin-blocked': 'adminBlockedBody',
    'check-failed': 'checkFailedBody',
  };

  const title = t(`chat.googleSetup.blocker.${titleKeyMap[blocker.kind]}`);
  const body = t(`chat.googleSetup.blocker.${bodyKeyMap[blocker.kind]}`, {
    signedIn: blocker.signedInEmail ?? '',
    wanted: blocker.wantedEmail ?? '',
    services: servicesStr,
    apis: apisStr,
  });

  const actionLabel = (action: GoogleSetupBlockerActionKind): string => {
    switch (action) {
      case 'resume':
        return t('chat.googleSetup.blocker.actions.resume', {
          defaultValue: 'Resume',
        });
      case 'start-over':
        return t('chat.googleSetup.blocker.actions.startOver', {
          defaultValue: 'Start over',
        });
      case 'redo-client':
        return t('chat.googleSetup.blocker.actions.redoClient', {
          defaultValue: 'Make a new key',
        });
      case 'import-key':
        return t('chat.googleSetup.blocker.actions.importKey', {
          defaultValue: 'Import key file',
        });
      case 'keep-account':
        return t('chat.googleSetup.blocker.actions.keepAccount', {
          email: blocker.signedInEmail ?? '',
          defaultValue: `Keep ${blocker.signedInEmail ?? ''}`,
        });
      case 'sign-in-wanted':
        return t('chat.googleSetup.blocker.actions.signInWanted', {
          email: blocker.wantedEmail ?? '',
          defaultValue: `Sign in as ${blocker.wantedEmail ?? ''}`,
        });
      case 'sign-in-again':
        return t('chat.googleSetup.blocker.actions.signInAgain', {
          defaultValue: 'Sign in again',
        });
      case 'allow-services':
        return t('chat.googleSetup.blocker.actions.allowServices', {
          services: servicesStr,
          defaultValue: `Allow ${servicesStr}`,
        });
      case 'continue-without':
        return t('chat.googleSetup.blocker.actions.continueWithout', {
          defaultValue: 'Continue without them',
        });
      case 'open-api':
        return t('chat.googleSetup.blocker.actions.openApi', {
          defaultValue: 'Open API settings',
        });
      case 'recheck':
        return t('chat.googleSetup.blocker.actions.recheck', {
          defaultValue: 'Check again',
        });
      case 'copy-admin':
        return copiedAdmin
          ? t('chat.googleSetup.blocker.actions.copiedAdmin', {
              defaultValue: 'Copied for admin',
            })
          : t('chat.googleSetup.blocker.actions.copyAdmin', {
              defaultValue: 'Copy note for admin',
            });
    }
  };

  return (
    <div
      role="status"
      data-testid={`google-setup-blocker-${blocker.kind}`}
      className="mt-3 rounded-xl border border-[var(--border-subtle)] bg-muted/45 px-3.5 py-3 text-xs"
    >
      <div className="flex items-start gap-2">
        <AlertCircle
          className="mt-0.5 h-3.5 w-3.5 shrink-0 text-[var(--status-warning-text)]"
          aria-hidden="true"
        />
        <div className="min-w-0 flex-1 space-y-1">
          <p className="font-medium text-foreground">{title}</p>
          <p className="leading-relaxed text-muted-foreground">{body}</p>
          {blocker.detail ? (
            <p className="truncate font-mono text-[11px] text-muted-foreground/90">
              {blocker.detail}
            </p>
          ) : null}
          {blocker.kind === 'admin-blocked' && blocker.clientId ? (
            <p className="break-all rounded bg-background/80 px-2 py-1 font-mono text-[11px] text-foreground">
              {blocker.clientId}
            </p>
          ) : null}
        </div>
      </div>

      {blocker.actions.length > 0 ? (
        <div className="mt-2.5 flex flex-wrap items-center gap-2 pl-5">
          {blocker.actions.map((action, index) => {
            const isPrimary = index === 0;
            return (
              <button
                key={action}
                type="button"
                disabled={busy}
                data-testid={`google-setup-blocker-action-${action}`}
                onClick={() => {
                  if (action === 'copy-admin') {
                    const note = `Please trust this Google OAuth Desktop App Client ID in Google Workspace Admin:\n${blocker.clientId ?? '(client_id)'}`;
                    void copyText(note);
                    setCopiedAdmin(true);
                    window.setTimeout(() => setCopiedAdmin(false), 2000);
                    return;
                  }
                  onAction(action);
                }}
                className={cn(
                  'inline-flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-medium transition-colors disabled:pointer-events-none disabled:opacity-50',
                  isPrimary
                    ? 'bg-foreground text-background hover:opacity-90'
                    : 'border border-[var(--border-subtle)] bg-background text-foreground hover:bg-muted'
                )}
              >
                {action === 'open-api' ? (
                  <ExternalLink className="h-3 w-3" aria-hidden="true" />
                ) : action === 'recheck' ? (
                  <RefreshCw className="h-3 w-3" aria-hidden="true" />
                ) : action === 'import-key' ? (
                  <Upload className="h-3 w-3" aria-hidden="true" />
                ) : action === 'copy-admin' ? (
                  <Copy className="h-3 w-3" aria-hidden="true" />
                ) : null}
                <span>{actionLabel(action)}</span>
              </button>
            );
          })}
        </div>
      ) : null}
    </div>
  );
}

export function GoogleSetupSingleCard({
  snapshot,
  card,
  botName,
  isLatestCopy,
  onSnapshotChange,
}: GoogleSetupCardProps) {
  const { t } = useTranslation('bots');
  const transport = useBackendTransport();
  const run = snapshot.run;

  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [editing, setEditing] = useState(false);
  const [selectedServices, setSelectedServices] = useState<string[]>(() =>
    run && run.services.length > 0 ? run.services : ['gmail']
  );
  const [oauthSessionId, setOauthSessionId] = useState<string | null>(null);
  const [oauthAuthorizeUrl, setOauthAuthorizeUrl] = useState<string | null>(
    null
  );
  const [copiedField, setCopiedField] = useState<string | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (run && run.services.length > 0) {
      setSelectedServices(run.services);
    }
  }, [run]);

  // Poll local OAuth session while ConnectCard waits for Google callback.
  useEffect(() => {
    if (!oauthSessionId || !run) return;
    let cancelled = false;
    const poll = async () => {
      try {
        const status = await getConnectorOAuthStatus(transport, oauthSessionId);
        if (cancelled) return;
        if (status.status === 'completed') {
          setOauthSessionId(null);
          setOauthAuthorizeUrl(null);
          const refreshed = await checkGoogleSetupReadiness(
            transport,
            run.botId
          );
          if (!cancelled) {
            onSnapshotChange(refreshed);
          }
        } else if (
          status.status === 'failed' ||
          status.status === 'expired'
        ) {
          setOauthSessionId(null);
          setError(
            status.error ??
              t('chat.guidedConnector.oauthFailed', {
                defaultValue: 'Authorization did not complete. Please retry.',
              })
          );
        }
      } catch {
        // Ignore transient poll errors while browser is open.
      }
    };
    const timer = window.setInterval(() => void poll(), OAUTH_POLL_INTERVAL_MS);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [oauthSessionId, onSnapshotChange, run, t, transport]);

  const handleAnswer = useCallback(
    async (
      cardKind: string,
      values: string[],
      step?: GoogleSetupStep | null
    ) => {
      if (!run) return;
      setBusy(true);
      setError(null);
      try {
        const next = await answerGoogleSetup(transport, {
          botId: run.botId,
          card: cardKind,
          values,
          ...(step ? { step } : {}),
        });
        setEditing(false);
        onSnapshotChange(next);
      } catch (err) {
        setError(err instanceof Error ? err.message : String(err));
      } finally {
        setBusy(false);
      }
    },
    [onSnapshotChange, run, transport]
  );

  const handleStop = useCallback(async () => {
    if (!run) return;
    setBusy(true);
    setError(null);
    try {
      const next = await stopGoogleSetup(transport, {
        botId: run.botId,
        runId: run.id,
      });
      onSnapshotChange(next);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  }, [onSnapshotChange, run, transport]);

  const handleImportFile = useCallback(
    async (event: ChangeEvent<HTMLInputElement>) => {
      const file = event.target.files?.[0];
      event.target.value = '';
      if (!file || !run) return;
      setBusy(true);
      setError(null);
      try {
        const text = await file.text();
        const res = await importGoogleSetupKey(transport, {
          botId: run.botId,
          jsonText: text,
        });
        onSnapshotChange(res.snapshot);
        if (!res.imported && res.error) {
          setError(res.error);
        }
      } catch (err) {
        setError(err instanceof Error ? err.message : String(err));
      } finally {
        setBusy(false);
      }
    },
    [onSnapshotChange, run, transport]
  );

  const handleScanDownloads = useCallback(async () => {
    if (!run) return;
    setBusy(true);
    setError(null);
    try {
      const res = await importGoogleSetupKey(transport, {
        botId: run.botId,
        scanDownloads: true,
      });
      onSnapshotChange(res.snapshot);
      if (!res.imported && res.error) {
        setError(res.error);
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  }, [onSnapshotChange, run, transport]);

  const handleStartOAuth = useCallback(
    async (opts?: { loginHint?: string | null; services?: string[] }) => {
      if (!run) return;
      setBusy(true);
      setError(null);
      try {
        const res = await startGoogleSetupOAuth(transport, {
          botId: run.botId,
          ...(opts?.services && opts.services.length > 0
            ? { services: opts.services }
            : {}),
          ...(opts?.loginHint ? { loginHint: opts.loginHint } : {}),
        });
        setOauthSessionId(res.sessionId);
        setOauthAuthorizeUrl(res.authorizeUrl);
        await openExternalUrl(res.authorizeUrl);
      } catch (err) {
        setError(err instanceof Error ? err.message : String(err));
      } finally {
        setBusy(false);
      }
    },
    [run, transport]
  );

  const handleRecheck = useCallback(async () => {
    if (!run) return;
    setBusy(true);
    setError(null);
    try {
      const next = await checkGoogleSetupReadiness(transport, run.botId);
      onSnapshotChange(next);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  }, [onSnapshotChange, run, transport]);

  const handleStartOver = useCallback(
    async (newApp = true) => {
      if (!run) return;
      setBusy(true);
      setError(null);
      try {
        const next = await startGoogleSetup(transport, {
          botId: run.botId,
          newApp,
        });
        onSnapshotChange(next);
      } catch (err) {
        setError(err instanceof Error ? err.message : String(err));
      } finally {
        setBusy(false);
      }
    },
    [onSnapshotChange, run, transport]
  );

  const handleBlockerAction = useCallback(
    (action: GoogleSetupBlockerActionKind) => {
      const blocker = snapshot.blocker;
      switch (action) {
        case 'resume':
          void handleAnswer('progress', ['resume']);
          return;
        case 'start-over':
          void handleStartOver(true);
          return;
        case 'redo-client':
          void handleAnswer('progress', ['redo-client']);
          return;
        case 'import-key':
          fileInputRef.current?.click();
          return;
        case 'keep-account':
          void handleAnswer('connect', ['keep-account']);
          return;
        case 'sign-in-wanted':
          void handleStartOAuth({ loginHint: blocker?.wantedEmail });
          return;
        case 'sign-in-again':
          void handleStartOAuth();
          return;
        case 'allow-services':
          void handleStartOAuth({
            services:
              blocker && blocker.missingServices.length > 0
                ? Array.from(
                    new Set([...(run?.services ?? []), ...blocker.missingServices])
                  )
                : undefined,
          });
          return;
        case 'continue-without':
          void handleAnswer('connect', ['continue-without']);
          return;
        case 'open-api':
          if (blocker?.enableUrl) {
            void openExternalUrl(blocker.enableUrl);
          }
          return;
        case 'recheck':
          void handleRecheck();
          return;
        case 'copy-admin':
          return;
      }
    },
    [
      handleAnswer,
      handleRecheck,
      handleStartOAuth,
      handleStartOver,
      run?.services,
      snapshot.blocker,
    ]
  );

  const visibleSteps = useMemo<GoogleSetupStepEntry[]>(() => {
    if (!run) return [];
    return run.steps.filter((s) => s.status !== 'skipped');
  }, [run]);

  if (!run) return null;

  const hiddenFileInput = (
    <input
      ref={fileInputRef}
      type="file"
      accept=".json,application/json"
      className="hidden"
      data-testid={`google-setup-key-input-${card.cardId}`}
      onChange={(event) => void handleImportFile(event)}
    />
  );

  const staleNotice = !isLatestCopy ? (
    <p className="mt-2 text-right text-[11px] text-muted-foreground">
      {t('chat.googleSetup.continuedFurtherDown', {
        defaultValue: 'Continued further down.',
      })}
    </p>
  ) : null;

  const changeable = isChoiceChangeable(run) && isLatestCopy;

  // ---------------------------------------------------------------------------
  // Card 1: PathCard (Step 1 of 3)
  // ---------------------------------------------------------------------------
  if (card.kind === 'path') {
    const answer = run.answers.path;
    const locked = Boolean(answer) && !editing;
    const chosenValue = answer?.values?.[0] ?? null;
    const modeLabel = (val: string | null): string => {
      if (val === 'do-it-for-me') return t('chat.googleSetup.path.doItForMe');
      if (val === 'guide-here') return t('chat.googleSetup.path.guideHere');
      if (val === 'guide-browser')
        return t('chat.googleSetup.path.guideBrowser');
      if (val === 'import') return t('chat.googleSetup.path.importedLabel');
      if (val === 'not-now') return t('chat.googleSetup.notNow');
      return val ?? '';
    };

    const modeOptions: Array<{
      id: GoogleSetupMode;
      title: string;
      desc: string;
    }> = [
      {
        id: 'do-it-for-me',
        title: t('chat.googleSetup.path.doItForMe'),
        desc: t('chat.googleSetup.path.doItForMeDesc', { botName }),
      },
      {
        id: 'guide-here',
        title: t('chat.googleSetup.path.guideHere'),
        desc: t('chat.googleSetup.path.guideHereDesc'),
      },
      {
        id: 'guide-browser',
        title: t('chat.googleSetup.path.guideBrowser'),
        desc: t('chat.googleSetup.path.guideBrowserDesc'),
      },
    ];

    return (
      <div data-testid="google-setup-card-path">
        {hiddenFileInput}
        <div
          className={cn(
            'rounded-2xl border border-[var(--border-subtle)] bg-[var(--surface-card)] px-5 py-4 shadow-2xs transition-opacity',
            !isLatestCopy && 'opacity-60'
          )}
        >
          <div className="flex items-start justify-between gap-3">
            <div className="flex items-center gap-3">
              <GoogleCircleIcon />
              <div>
                <div className="text-xs text-muted-foreground">
                  {t('chat.googleSetup.path.kicker', {
                    defaultValue: 'Connect Google',
                  })}
                </div>
                <h4 className="text-sm font-semibold text-foreground">
                  {t('chat.googleSetup.path.title', {
                    defaultValue: 'How should we set this up?',
                  })}
                </h4>
              </div>
            </div>
            <span className="shrink-0 tabular-nums text-xs text-muted-foreground">
              {t('chat.guidedConnector.stepProgress', {
                current: 1,
                total: 3,
              })}
            </span>
          </div>

          <p className="mt-2.5 text-xs text-muted-foreground">
            {t('chat.googleSetup.path.subtitle')}
          </p>

          <div className="mt-3.5 space-y-2">
            {modeOptions.map((opt) => {
              const isSelected = chosenValue === opt.id;
              return (
                <button
                  key={opt.id}
                  type="button"
                  disabled={busy || locked || !isLatestCopy}
                  data-testid={`google-setup-path-option-${opt.id}`}
                  onClick={() => void handleAnswer('path', [opt.id])}
                  className={cn(
                    'flex w-full items-center justify-between gap-3 rounded-xl border px-3.5 py-3 text-left transition-colors',
                    isSelected
                      ? 'border-foreground/35 bg-muted/50'
                      : 'border-[var(--border-subtle)] bg-background hover:border-foreground/30 hover:bg-muted/35',
                    (locked || !isLatestCopy) &&
                      !isSelected &&
                      'pointer-events-none opacity-45',
                    locked && isSelected && 'pointer-events-none'
                  )}
                >
                  <div className="min-w-0">
                    <div className="text-sm font-medium text-foreground">
                      {opt.title}
                    </div>
                    <div className="mt-0.5 text-xs text-muted-foreground">
                      {opt.desc}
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

          {!locked && isLatestCopy ? (
            <div className="mt-3.5 flex items-center justify-between gap-2 pt-1 text-xs">
              <button
                type="button"
                disabled={busy}
                data-testid="google-setup-path-import"
                onClick={() => fileInputRef.current?.click()}
                className="inline-flex items-center gap-1.5 font-medium text-muted-foreground transition-colors hover:text-foreground disabled:opacity-50"
              >
                <Upload className="h-3.5 w-3.5" aria-hidden="true" />
                <span>
                  {t('chat.googleSetup.importConfigFile', {
                    defaultValue: 'Import config file',
                  })}
                </span>
              </button>
              <button
                type="button"
                disabled={busy}
                data-testid="google-setup-path-not-now"
                onClick={() => void handleAnswer('path', ['not-now'])}
                className="font-medium text-muted-foreground transition-colors hover:text-foreground disabled:opacity-50"
              >
                {t('chat.googleSetup.notNow', { defaultValue: 'Not now' })}
              </button>
            </div>
          ) : null}

          {error ? (
            <p
              role="alert"
              className="mt-2.5 text-xs text-[var(--status-danger-text)]"
            >
              {error}
            </p>
          ) : null}
          {staleNotice}
        </div>

        {locked && chosenValue ? (
          <div
            data-testid="google-setup-path-receipt"
            className="mt-1.5 flex items-center justify-end gap-1.5 pr-1 text-xs text-muted-foreground"
          >
            <Check className="h-3.5 w-3.5" aria-hidden="true" />
            <span>
              {t('chat.googleSetup.chosenReceipt', {
                value: modeLabel(chosenValue),
              })}
            </span>
            {changeable ? (
              <>
                <span aria-hidden="true">·</span>
                <button
                  type="button"
                  onClick={() => setEditing(true)}
                  className="font-medium text-foreground underline-offset-2 hover:underline"
                >
                  {t('chat.googleSetup.change', { defaultValue: 'Change' })}
                </button>
              </>
            ) : null}
          </div>
        ) : null}
      </div>
    );
  }

  // ---------------------------------------------------------------------------
  // Card 2: ServicesCard (Step 2 of 3)
  // ---------------------------------------------------------------------------
  if (card.kind === 'services') {
    const answer = run.answers.services;
    const locked = Boolean(answer) && !editing;
    const displayedServices = locked ? answer?.values ?? run.services : selectedServices;

    const toggleService = (svc: string) => {
      if (locked || busy || !isLatestCopy) return;
      setSelectedServices((prev) =>
        prev.includes(svc) ? prev.filter((item) => item !== svc) : [...prev, svc]
      );
    };

    return (
      <div data-testid="google-setup-card-services">
        <div
          className={cn(
            'rounded-2xl border border-[var(--border-subtle)] bg-[var(--surface-card)] px-5 py-4 shadow-2xs transition-opacity',
            !isLatestCopy && 'opacity-60'
          )}
        >
          <div className="flex items-start justify-between gap-3">
            <div className="flex items-center gap-3">
              <GoogleCircleIcon />
              <div>
                <div className="text-xs text-muted-foreground">
                  {t('chat.googleSetup.services.kicker', {
                    defaultValue: 'Connect Google',
                  })}
                </div>
                <h4 className="text-sm font-semibold text-foreground">
                  {t('chat.googleSetup.services.title', {
                    defaultValue: 'Which Google services should I use?',
                  })}
                </h4>
              </div>
            </div>
            <span className="shrink-0 tabular-nums text-xs text-muted-foreground">
              {t('chat.guidedConnector.stepProgress', {
                current: 2,
                total: 3,
              })}
            </span>
          </div>

          <div
            className={cn(
              'mt-3.5 space-y-2.5',
              locked && 'opacity-55'
            )}
          >
            {GOOGLE_SERVICE_OPTIONS.map((svc) => {
              const checked = displayedServices.includes(svc);
              return (
                <button
                  key={svc}
                  type="button"
                  role="checkbox"
                  aria-checked={checked}
                  disabled={busy || locked || !isLatestCopy}
                  data-testid={`google-setup-service-${svc}`}
                  onClick={() => toggleService(svc)}
                  className={cn(
                    'flex w-full items-center justify-between gap-3 rounded-xl px-2 py-1.5 text-left transition-colors',
                    !locked &&
                      isLatestCopy &&
                      'hover:bg-muted/40'
                  )}
                >
                  <div className="flex min-w-0 items-center gap-3">
                    <GuidedServiceIcon providerId="google" serviceId={svc} />
                    <div className="min-w-0">
                      <div className="text-sm font-medium text-foreground">
                        {t(`chat.guidedConnector.services.google.${svc}.label`)}
                      </div>
                      <div className="text-xs text-muted-foreground">
                        {t(
                          `chat.guidedConnector.services.google.${svc}.description`
                        )}
                      </div>
                    </div>
                  </div>
                  <span
                    className={cn(
                      'flex h-4 w-4 shrink-0 items-center justify-center rounded border transition-colors',
                      checked
                        ? locked
                          ? 'border-muted-foreground/50 bg-muted-foreground/50 text-background'
                          : 'border-foreground bg-foreground text-background'
                        : 'border-border bg-background'
                    )}
                  >
                    {checked ? (
                      <Check className="h-3 w-3 stroke-[2.5]" aria-hidden="true" />
                    ) : null}
                  </span>
                </button>
              );
            })}
          </div>

          <p className="mt-3 text-xs text-muted-foreground">
            {t('chat.googleSetup.services.contactsNote')}
          </p>

          {!locked && isLatestCopy ? (
            <div className="mt-3.5 flex items-center justify-end">
              <button
                type="button"
                disabled={busy || selectedServices.length === 0}
                data-testid="google-setup-services-continue"
                onClick={() => void handleAnswer('services', selectedServices)}
                className="inline-flex items-center gap-1.5 rounded-lg bg-foreground px-4 py-1.5 text-xs font-medium text-background transition-opacity hover:opacity-90 disabled:pointer-events-none disabled:opacity-50"
              >
                {busy ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
                ) : null}
                <span>
                  {t('chat.googleSetup.services.continue', {
                    defaultValue: 'Continue',
                  })}
                </span>
              </button>
            </div>
          ) : null}

          {error ? (
            <p
              role="alert"
              className="mt-2 text-xs text-[var(--status-danger-text)]"
            >
              {error}
            </p>
          ) : null}
          {staleNotice}
        </div>

        {locked && displayedServices.length > 0 ? (
          <div
            data-testid="google-setup-services-receipt"
            className="mt-1.5 flex items-center justify-end gap-1.5 pr-1 text-xs text-muted-foreground"
          >
            <Check className="h-3.5 w-3.5" aria-hidden="true" />
            <span>
              {t('chat.googleSetup.chosenReceipt', {
                value: formatServicesList(displayedServices, t),
              })}
            </span>
            {changeable ? (
              <>
                <span aria-hidden="true">·</span>
                <button
                  type="button"
                  onClick={() => setEditing(true)}
                  className="font-medium text-foreground underline-offset-2 hover:underline"
                >
                  {t('chat.googleSetup.change', { defaultValue: 'Change' })}
                </button>
              </>
            ) : null}
          </div>
        ) : null}
      </div>
    );
  }

  // ---------------------------------------------------------------------------
  // Card 3: AccountCard (Multiple Google accounts picker)
  // ---------------------------------------------------------------------------
  if (card.kind === 'account') {
    const answer = run.answers.account;
    const locked = Boolean(answer) && !editing;
    const chosenEmail = answer?.values?.[0] ?? run.account ?? null;

    return (
      <div data-testid="google-setup-card-account">
        <div
          className={cn(
            'rounded-2xl border border-[var(--border-subtle)] bg-[var(--surface-card)] px-5 py-4 shadow-2xs transition-opacity',
            !isLatestCopy && 'opacity-60'
          )}
        >
          <div className="flex items-center gap-3">
            <GoogleCircleIcon />
            <div>
              <div className="text-xs text-muted-foreground">
                {t('chat.googleSetup.account.kicker')}
              </div>
              <h4 className="text-sm font-semibold text-foreground">
                {t('chat.googleSetup.account.title')}
              </h4>
            </div>
          </div>

          <p className="mt-2 text-xs text-muted-foreground">
            {t('chat.googleSetup.account.subtitle')}
          </p>

          <div className="mt-3 space-y-2">
            {run.accounts.map((acct) => {
              const selected =
                chosenEmail?.toLowerCase() === acct.email.toLowerCase();
              return (
                <button
                  key={acct.email}
                  type="button"
                  disabled={busy || locked || !isLatestCopy}
                  data-testid={`google-setup-account-${acct.email}`}
                  onClick={() => void handleAnswer('account', [acct.email])}
                  className={cn(
                    'flex w-full items-center justify-between gap-2 rounded-xl border px-3.5 py-2.5 text-left text-xs transition-colors',
                    selected
                      ? 'border-foreground/35 bg-muted/50'
                      : 'border-[var(--border-subtle)] bg-background hover:bg-muted/35',
                    locked && !selected && 'opacity-45'
                  )}
                >
                  <div className="flex min-w-0 items-center gap-2">
                    <span className="truncate font-medium text-foreground">
                      {acct.email}
                    </span>
                    {acct.kind ? (
                      <span className="rounded-full bg-muted px-2 py-0.5 text-[10px] text-muted-foreground">
                        {acct.kind === 'work'
                          ? t('chat.googleSetup.account.workBadge')
                          : t('chat.googleSetup.account.personalBadge')}
                      </span>
                    ) : null}
                  </div>
                  {selected ? (
                    <Check className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                  ) : (
                    <ChevronRight
                      className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
                      aria-hidden="true"
                    />
                  )}
                </button>
              );
            })}
            {!locked && isLatestCopy ? (
              <button
                type="button"
                disabled={busy}
                data-testid="google-setup-account-other"
                onClick={() => void handleAnswer('account', ['other'])}
                className="flex w-full items-center justify-between rounded-xl border border-dashed border-[var(--border-subtle)] px-3.5 py-2.5 text-left text-xs font-medium text-muted-foreground transition-colors hover:border-foreground/30 hover:text-foreground"
              >
                <span>{t('chat.googleSetup.account.useOther')}</span>
                <ChevronRight className="h-3.5 w-3.5" aria-hidden="true" />
              </button>
            ) : null}
          </div>
          {staleNotice}
        </div>

        {locked && chosenEmail ? (
          <div className="mt-1.5 flex items-center justify-end gap-1.5 pr-1 text-xs text-muted-foreground">
            <Check className="h-3.5 w-3.5" aria-hidden="true" />
            <span>
              {t('chat.googleSetup.chosenReceipt', { value: chosenEmail })}
            </span>
          </div>
        ) : null}
      </div>
    );
  }

  // ---------------------------------------------------------------------------
  // Card 4: ProgressCard ("正在设置 Google", numbered steps, live status)
  // ---------------------------------------------------------------------------
  if (card.kind === 'progress') {
    const activeEntry = run.steps.find(
      (s) =>
        s.status === 'active' ||
        s.status === 'needs-user' ||
        s.status === 'failed'
    );
    const showLetMeDoThis =
      isLatestCopy &&
      run.state === 'running' &&
      run.mode === 'do-it-for-me' &&
      !run.personStep &&
      activeEntry &&
      activeEntry.step !== 'connect';
    const showStop = isLatestCopy && run.state === 'running';

    const statusBadge = (() => {
      if (run.state === 'done') {
        return (
          <span className="inline-flex items-center gap-1.5 text-xs text-success">
            <Check className="h-3.5 w-3.5" aria-hidden="true" />
            {t('chat.googleSetup.progress.statusDone', {
              defaultValue: 'Done',
            })}
          </span>
        );
      }
      if (run.state === 'cancelled') {
        return (
          <span className="text-xs text-muted-foreground">
            {t('chat.googleSetup.progress.statusStopped', {
              defaultValue: 'Stopped',
            })}
          </span>
        );
      }
      if (run.state === 'failed') {
        return (
          <span className="text-xs text-[var(--status-warning-text)]">
            {t('chat.googleSetup.progress.statusPaused', {
              defaultValue: 'Paused',
            })}
          </span>
        );
      }
      if (
        run.personStep ||
        activeEntry?.status === 'needs-user'
      ) {
        return (
          <span className="inline-flex items-center gap-1.5 text-xs text-[var(--status-warning-text)]">
            <span className="h-2 w-2 rounded-full bg-[var(--status-warning-text)]" />
            {t('chat.googleSetup.progress.statusNeedsUser', {
              defaultValue: 'Waiting for you',
            })}
          </span>
        );
      }
      return (
        <span className="inline-flex items-center gap-1.5 text-xs text-muted-foreground">
          <Loader2 className="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
          {t('chat.googleSetup.progress.statusWorking', {
            defaultValue: 'Working',
          })}
        </span>
      );
    })();

    const progressBlocker =
      isLatestCopy &&
      snapshot.blocker &&
      (snapshot.blocker.kind === 'stopped' ||
        snapshot.blocker.kind === 'paused' ||
        (snapshot.blocker.kind === 'no-key' &&
          snapshot.blocker.step === 'client'))
        ? snapshot.blocker
        : null;

    return (
      <div
        data-testid="google-setup-card-progress"
        className={cn(
          'rounded-2xl border border-[var(--border-subtle)] bg-[var(--surface-card)] px-5 py-4 shadow-2xs transition-opacity',
          !isLatestCopy && 'opacity-60'
        )}
      >
        {hiddenFileInput}
        <div className="flex items-start gap-3">
          <GoogleCircleIcon />
          <div className="min-w-0 flex-1">
            <div className="flex items-center justify-between gap-2">
              <h4 className="text-sm font-medium text-foreground">
                {t('chat.googleSetup.progress.title', {
                  defaultValue: 'Setting up Google',
                })}
              </h4>
              {statusBadge}
            </div>

            <ol className="mt-3 space-y-2.5">
              {visibleSteps.map((entry, idx) => {
                const num = idx + 1;
                const isDone = entry.status === 'done';
                const isActive = entry.status === 'active';
                const isNeedsUser = entry.status === 'needs-user';
                const isFailed = entry.status === 'failed';
                return (
                  <li
                    key={entry.step}
                    data-testid={`google-setup-progress-step-${entry.step}`}
                    className="flex items-start gap-2.5 text-xs"
                  >
                    <span
                      className={cn(
                        'mt-0.5 flex h-5 w-5 shrink-0 items-center justify-center rounded-full text-[11px] font-medium',
                        isDone
                          ? 'bg-success/15 text-success'
                          : isActive
                            ? 'bg-foreground/10 text-foreground'
                            : isNeedsUser
                              ? 'bg-[var(--status-warning-bg)] text-[var(--status-warning-text)]'
                              : isFailed
                                ? 'bg-destructive/15 text-destructive'
                                : 'bg-muted text-muted-foreground'
                      )}
                    >
                      {isDone ? (
                        <Check className="h-3 w-3 stroke-[2.5]" aria-hidden="true" />
                      ) : isActive ? (
                        <Loader2
                          className="h-3 w-3 animate-spin"
                          aria-hidden="true"
                        />
                      ) : (
                        num
                      )}
                    </span>

                    <div className="min-w-0 flex-1 pt-0.5">
                      <div className="flex flex-wrap items-center gap-2">
                        <span
                          className={cn(
                            isDone
                              ? 'text-foreground'
                              : isActive || isNeedsUser
                                ? 'font-medium text-foreground'
                                : 'text-muted-foreground'
                          )}
                        >
                          {stepLabel(entry.step, run.services, t)}
                        </span>

                        {entry.by ? (
                          <span className="text-[11px] text-muted-foreground">
                            {entry.by === 'owner'
                              ? t('chat.googleSetup.progress.byYou', {
                                  defaultValue: 'You',
                                })
                              : botName}
                          </span>
                        ) : null}

                        {entry.step === 'account' &&
                        run.account &&
                        changeable ? (
                          <button
                            type="button"
                            disabled={busy}
                            data-testid="google-setup-switch-account"
                            onClick={() =>
                              void handleAnswer('progress', ['switch-account'])
                            }
                            className="text-[11px] font-medium text-muted-foreground underline-offset-2 hover:text-foreground hover:underline"
                          >
                            {t('chat.googleSetup.progress.switchAccount', {
                              defaultValue: 'Switch account',
                            })}
                          </button>
                        ) : null}

                        {entry.step === 'client' &&
                        isLatestCopy &&
                        (isActive || isNeedsUser || run.keyMissed) &&
                        !run.hasClientKey ? (
                          <button
                            type="button"
                            disabled={busy}
                            data-testid="google-setup-progress-import-key"
                            onClick={() => fileInputRef.current?.click()}
                            className="inline-flex items-center gap-1 text-[11px] font-medium text-foreground underline-offset-2 hover:underline"
                          >
                            <Upload className="h-3 w-3" aria-hidden="true" />
                            {t('chat.googleSetup.progress.importKeyFile', {
                              defaultValue: 'Import key file',
                            })}
                          </button>
                        ) : null}
                      </div>

                      {entry.note ? (
                        <p className="mt-0.5 text-[11px] leading-relaxed text-muted-foreground">
                          {entry.note}
                        </p>
                      ) : null}
                    </div>
                  </li>
                );
              })}
            </ol>

            {progressBlocker ? (
              <BlockerPanel
                blocker={progressBlocker}
                busy={busy}
                onAction={handleBlockerAction}
              />
            ) : null}

            {showLetMeDoThis || showStop ? (
              <div className="mt-4 flex flex-col items-start gap-2 pt-1 text-xs">
                {showLetMeDoThis ? (
                  <button
                    type="button"
                    disabled={busy}
                    data-testid="google-setup-let-me-do-this"
                    onClick={() =>
                      void handleAnswer(
                        'progress',
                        ['let-me-do-this'],
                        activeEntry.step
                      )
                    }
                    className="font-medium text-foreground transition-opacity hover:opacity-75 disabled:opacity-50"
                  >
                    {t('chat.googleSetup.progress.letMeDoThis', {
                      defaultValue: 'Let me do this one',
                    })}
                  </button>
                ) : null}
                {showStop ? (
                  <button
                    type="button"
                    disabled={busy}
                    data-testid="google-setup-stop"
                    onClick={() => void handleStop()}
                    className="font-medium text-muted-foreground transition-colors hover:text-foreground disabled:opacity-50"
                  >
                    {t('chat.googleSetup.progress.stopSetup', {
                      defaultValue: 'Stop setup',
                    })}
                  </button>
                ) : null}
              </div>
            ) : null}

            {error ? (
              <p
                role="alert"
                className="mt-2 text-xs text-[var(--status-danger-text)]"
              >
                {error}
              </p>
            ) : null}
            {staleNotice}
          </div>
        </div>
      </div>
    );
  }

  // ---------------------------------------------------------------------------
  // Card 5: StepCard ("轮到你 · 第 N 步，共 M 步")
  // ---------------------------------------------------------------------------
  if (card.kind === 'step' && card.step) {
    const step = card.step;
    const entry = run.steps.find((s) => s.step === step);
    const stepIndex = visibleSteps.findIndex((s) => s.step === step);
    const stepNum = stepIndex >= 0 ? stepIndex + 1 : 1;
    const totalSteps = Math.max(visibleSteps.length, 1);
    const isCompleted = entry?.status === 'done' || entry?.status === 'skipped';
    const consoleUrl = buildConsoleUrl(step, run.projectId, run.services);
    const isGuideBrowser = run.mode === 'guide-browser';
    const isGuideHere = run.mode === 'guide-here';
    // Orca safety rule: Bot can NEVER take over `branding` (User Data Policy checkbox).
    const canTakeOver = step !== 'branding' && !isCompleted && isLatestCopy;

    const handleOpenConsole = () => {
      if (isGuideBrowser) {
        void openExternalUrl(consoleUrl);
      } else {
        requestBrowserTabOpen({ url: consoleUrl });
      }
    };

    return (
      <div data-testid={`google-setup-card-step-${step}`}>
        {hiddenFileInput}
        <div
          className={cn(
            'rounded-2xl border border-[var(--border-subtle)] bg-[var(--surface-card)] px-5 py-4 shadow-2xs transition-opacity',
            (!isLatestCopy || isCompleted) && 'opacity-65'
          )}
        >
          <div className="flex items-start justify-between gap-3">
            <div className="flex items-center gap-3">
              <GoogleCircleIcon />
              <div>
                <div className="text-xs text-muted-foreground">
                  {t('chat.googleSetup.step.yourTurn', {
                    defaultValue: 'Your turn',
                  })}{' '}
                  ·{' '}
                  {t('chat.googleSetup.step.stepCount', {
                    current: stepNum,
                    total: totalSteps,
                  })}
                </div>
                <h4 className="text-sm font-semibold text-foreground">
                  {stepLabel(step, run.services, t)}
                </h4>
              </div>
            </div>
            {isGuideHere && !isCompleted && isLatestCopy ? (
              <span className="inline-flex shrink-0 items-center gap-1.5 rounded-full bg-muted px-2.5 py-0.5 text-[11px] text-muted-foreground">
                <span className="h-1.5 w-1.5 rounded-full bg-success" />
                {t('chat.googleSetup.step.watchingPage', {
                  defaultValue: 'Watching page',
                })}
              </span>
            ) : null}
          </div>

          <p className="mt-2.5 text-xs leading-relaxed text-muted-foreground">
            {entry?.note ||
              t(`chat.googleSetup.step.instructions.${step}`, {
                defaultValue: '',
              })}
          </p>

          {step === 'links' ? (
            <div className="mt-3 space-y-2">
              {[
                {
                  key: 'privacy',
                  label: t('chat.googleSetup.step.privacyUrlLabel'),
                  value: DIMO_PRIVACY_URL,
                },
                {
                  key: 'terms',
                  label: t('chat.googleSetup.step.termsUrlLabel'),
                  value: DIMO_TERMS_URL,
                },
              ].map((field) => (
                <div
                  key={field.key}
                  className="flex items-center justify-between gap-2 rounded-lg border border-[var(--border-subtle)] bg-background px-3 py-1.5 text-xs"
                >
                  <div className="min-w-0">
                    <span className="text-[11px] text-muted-foreground">
                      {field.label}:{' '}
                    </span>
                    <span className="font-mono text-foreground">
                      {field.value}
                    </span>
                  </div>
                  <button
                    type="button"
                    onClick={() => {
                      void copyText(field.value);
                      setCopiedField(field.key);
                      window.setTimeout(() => setCopiedField(null), 1500);
                    }}
                    className="inline-flex shrink-0 items-center gap-1 text-[11px] font-medium text-muted-foreground hover:text-foreground"
                  >
                    <Copy className="h-3 w-3" aria-hidden="true" />
                    {copiedField === field.key
                      ? t('chat.googleSetup.step.copied')
                      : t('chat.googleSetup.step.copy')}
                  </button>
                </div>
              ))}
            </div>
          ) : null}

          {!isCompleted && isLatestCopy ? (
            <div className="mt-3.5 flex flex-wrap items-center justify-between gap-2">
              <div className="flex flex-wrap items-center gap-2">
                <button
                  type="button"
                  disabled={busy}
                  data-testid={`google-setup-step-open-${step}`}
                  onClick={handleOpenConsole}
                  className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border-subtle)] bg-background px-3 py-1.5 text-xs font-medium text-foreground transition-colors hover:bg-muted disabled:opacity-50"
                >
                  <ExternalLink className="h-3.5 w-3.5" aria-hidden="true" />
                  <span>
                    {isGuideBrowser
                      ? t('chat.googleSetup.step.openInBrowser', {
                          defaultValue: 'Open in browser',
                        })
                      : t('chat.googleSetup.step.openInDimo', {
                          defaultValue: 'Open in Dimo',
                        })}
                  </span>
                </button>

                {step === 'client' ? (
                  <>
                    <button
                      type="button"
                      disabled={busy}
                      data-testid="google-setup-step-import-key"
                      onClick={() => fileInputRef.current?.click()}
                      className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border-subtle)] bg-background px-3 py-1.5 text-xs font-medium text-foreground transition-colors hover:bg-muted disabled:opacity-50"
                    >
                      <Upload className="h-3.5 w-3.5" aria-hidden="true" />
                      <span>
                        {t('chat.googleSetup.step.importKeyFile', {
                          defaultValue: 'Import key file',
                        })}
                      </span>
                    </button>
                    <button
                      type="button"
                      disabled={busy}
                      data-testid="google-setup-step-scan-downloads"
                      onClick={() => void handleScanDownloads()}
                      className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border-subtle)] bg-background px-3 py-1.5 text-xs font-medium text-muted-foreground transition-colors hover:bg-muted hover:text-foreground disabled:opacity-50"
                    >
                      <FolderSearch className="h-3.5 w-3.5" aria-hidden="true" />
                      <span>
                        {t('chat.googleSetup.step.scanDownloads', {
                          defaultValue: 'Import from Downloads',
                        })}
                      </span>
                    </button>
                  </>
                ) : null}
              </div>

              <div className="flex items-center gap-2">
                {canTakeOver ? (
                  <button
                    type="button"
                    disabled={busy}
                    data-testid={`google-setup-step-takeover-${step}`}
                    onClick={() =>
                      void handleAnswer('step', ['take-over'], step)
                    }
                    className="rounded-lg border border-[var(--border-subtle)] bg-background px-3 py-1.5 text-xs font-medium text-foreground transition-colors hover:bg-muted disabled:opacity-50"
                  >
                    {t('chat.googleSetup.step.takeOverFromHere', {
                      defaultValue: 'Take over from here',
                    })}
                  </button>
                ) : null}
                <button
                  type="button"
                  disabled={busy}
                  data-testid={`google-setup-step-done-${step}`}
                  onClick={() => void handleAnswer('step', ['done'], step)}
                  className="inline-flex items-center gap-1.5 rounded-lg bg-foreground px-3.5 py-1.5 text-xs font-medium text-background transition-opacity hover:opacity-90 disabled:opacity-50"
                >
                  {busy ? (
                    <Loader2
                      className="h-3.5 w-3.5 animate-spin"
                      aria-hidden="true"
                    />
                  ) : null}
                  <span>
                    {t('chat.googleSetup.step.done', { defaultValue: 'Done' })}
                  </span>
                </button>
              </div>
            </div>
          ) : null}

          {error ? (
            <p
              role="alert"
              className="mt-2.5 text-xs text-[var(--status-danger-text)]"
            >
              {error}
            </p>
          ) : null}
          {staleNotice}
        </div>

        {isCompleted ? (
          <div className="mt-1.5 flex items-center justify-end gap-1.5 pr-1 text-xs text-muted-foreground">
            <Check className="h-3.5 w-3.5" aria-hidden="true" />
            <span>
              {t('chat.googleSetup.progress.statusDone', {
                defaultValue: 'Done',
              })}
            </span>
          </div>
        ) : null}
      </div>
    );
  }

  // ---------------------------------------------------------------------------
  // Card 6: ConnectCard (Step 3 of 3 — Clean OAuth Sign-In + Connect Blockers)
  // ---------------------------------------------------------------------------
  if (card.kind === 'connect') {
    const isConnectedDone = run.state === 'done' && Boolean(run.connectedEmail);
    const connectBlocker =
      isLatestCopy &&
      snapshot.blocker &&
      snapshot.blocker.kind !== 'stopped' &&
      snapshot.blocker.kind !== 'paused' &&
      snapshot.blocker.kind !== 'needs-user'
        ? snapshot.blocker
        : null;

    const canSignIn =
      isLatestCopy &&
      !isConnectedDone &&
      run.hasClientKey &&
      connectBlocker?.kind !== 'no-key' &&
      connectBlocker?.kind !== 'key-gone' &&
      connectBlocker?.kind !== 'key-other-project';

    return (
      <div data-testid="google-setup-card-connect">
        {hiddenFileInput}
        <div
          className={cn(
            'rounded-2xl border border-[var(--border-subtle)] bg-[var(--surface-card)] px-5 py-4 shadow-2xs transition-opacity',
            (!isLatestCopy || isConnectedDone) && 'opacity-65'
          )}
        >
          <div className="flex items-start justify-between gap-3">
            <div className="flex items-center gap-3">
              <GoogleCircleIcon />
              <div>
                <div className="text-xs text-muted-foreground">
                  {t('chat.googleSetup.connect.kicker')}
                </div>
                <h4 className="text-sm font-semibold text-foreground">
                  {t('chat.googleSetup.connect.title')}
                </h4>
              </div>
            </div>
            <span className="shrink-0 tabular-nums text-xs text-muted-foreground">
              {t('chat.guidedConnector.stepProgress', {
                current: 3,
                total: 3,
              })}
            </span>
          </div>

          <p className="mt-2.5 text-xs text-muted-foreground">
            {t('chat.googleSetup.connect.subtitle')}
          </p>

          {connectBlocker ? (
            <BlockerPanel
              blocker={connectBlocker}
              busy={busy}
              onAction={handleBlockerAction}
            />
          ) : null}

          {canSignIn && !connectBlocker ? (
            <div className="mt-4 flex flex-wrap items-center gap-2.5">
              {oauthSessionId ? (
                <div className="flex w-full items-center justify-between gap-2 rounded-xl border border-[var(--border-subtle)] bg-muted/40 px-3.5 py-2.5 text-xs">
                  <span className="inline-flex items-center gap-2 text-foreground">
                    <Loader2
                      className="h-3.5 w-3.5 animate-spin"
                      aria-hidden="true"
                    />
                    {t('chat.googleSetup.connect.waiting')}
                  </span>
                  {oauthAuthorizeUrl ? (
                    <button
                      type="button"
                      onClick={() => void openExternalUrl(oauthAuthorizeUrl)}
                      className="font-medium text-foreground underline-offset-2 hover:underline"
                    >
                      {t('chat.googleSetup.connect.reopen')}
                    </button>
                  ) : null}
                </div>
              ) : (
                <button
                  type="button"
                  disabled={busy}
                  data-testid="google-setup-sign-in-btn"
                  onClick={() => void handleStartOAuth()}
                  className="inline-flex items-center gap-2 rounded-lg bg-foreground px-4 py-2 text-xs font-medium text-background transition-opacity hover:opacity-90 disabled:opacity-50"
                >
                  {busy ? (
                    <Loader2
                      className="h-3.5 w-3.5 animate-spin"
                      aria-hidden="true"
                    />
                  ) : (
                    <GuidedProviderBrandIcon
                      providerId="google"
                      colored
                      className="h-3.5 w-3.5"
                    />
                  )}
                  <span>{t('chat.googleSetup.connect.signInButton')}</span>
                </button>
              )}
            </div>
          ) : null}

          {error ? (
            <p
              role="alert"
              className="mt-2.5 text-xs text-[var(--status-danger-text)]"
            >
              {error}
            </p>
          ) : null}
          {staleNotice}
        </div>

        {isConnectedDone && run.connectedEmail ? (
          <div
            data-testid="google-setup-connect-receipt"
            className="mt-1.5 flex items-center justify-end gap-1.5 pr-1 text-xs text-muted-foreground"
          >
            <Check className="h-3.5 w-3.5" aria-hidden="true" />
            <span>
              {t('chat.googleSetup.connect.signedInReceipt', {
                email: run.connectedEmail,
              })}
            </span>
          </div>
        ) : null}
      </div>
    );
  }

  // ---------------------------------------------------------------------------
  // Card 7: ConnectedCard ("Google 已连接")
  // ---------------------------------------------------------------------------
  if (card.kind === 'connected') {
    const email = run.connectedEmail ?? snapshot.botConnectedEmail ?? '';
    const connectedServices =
      run.services.length > 0 ? run.services : snapshot.botConnectedServices;
    const warnings = run.readiness.filter((r) => r.state !== 'ready');

    return (
      <div
        data-testid="google-setup-card-connected"
        className="rounded-2xl border border-success/30 bg-[var(--surface-card)] px-5 py-4 shadow-2xs"
      >
        <div className="flex items-start justify-between gap-3">
          <div className="flex items-center gap-3">
            <GoogleCircleIcon />
            <div>
              <div className="flex items-center gap-2">
                <h4 className="text-sm font-semibold text-foreground">
                  {t('chat.googleSetup.connected.title', {
                    defaultValue: 'Google connected',
                  })}
                </h4>
                <span className="inline-flex items-center gap-1 rounded-full bg-success/15 px-2 py-0.5 text-[11px] font-medium text-success">
                  <Check className="h-3 w-3" aria-hidden="true" />
                  {t('chat.serviceOffer.connected', {
                    defaultValue: 'Connected',
                  })}
                </span>
              </div>
              {email ? (
                <p className="mt-0.5 text-xs text-muted-foreground">{email}</p>
              ) : null}
            </div>
          </div>
        </div>

        {connectedServices.length > 0 ? (
          <div className="mt-3.5 flex flex-wrap items-center gap-2.5">
            {connectedServices.map((svc) => (
              <div
                key={svc}
                className="inline-flex items-center gap-2 rounded-full border border-[var(--border-subtle)] bg-background py-1 pl-1.5 pr-3 text-xs text-foreground"
              >
                <GuidedServiceIcon providerId="google" serviceId={svc} />
                <span>
                  {t(`chat.guidedConnector.services.google.${svc}.label`, {
                    defaultValue: svc,
                  })}
                </span>
              </div>
            ))}
          </div>
        ) : null}

        <p className="mt-3 text-xs text-muted-foreground">
          {t('chat.googleSetup.connected.canUse', {
            botName,
            services: formatServicesList(connectedServices, t),
          })}
        </p>

        {warnings.length > 0 ? (
          <div className="mt-3 space-y-1.5">
            {warnings.map((w) => (
              <div
                key={w.service}
                className="flex items-center justify-between gap-2 rounded-lg border border-[var(--status-warning-border)] bg-[var(--status-warning-bg)] px-3 py-1.5 text-xs"
              >
                <span className="text-foreground">
                  {w.service}: {w.detail ?? w.state}
                </span>
                {w.enableUrl ? (
                  <button
                    type="button"
                    onClick={() => void openExternalUrl(w.enableUrl!)}
                    className="shrink-0 font-medium text-foreground underline-offset-2 hover:underline"
                  >
                    {t('chat.googleSetup.blocker.actions.openApi')}
                  </button>
                ) : null}
              </div>
            ))}
          </div>
        ) : null}

        {isLatestCopy ? (
          <div className="mt-3.5 flex items-center gap-2">
            <button
              type="button"
              disabled={busy}
              data-testid="google-setup-add-more-services"
              onClick={() => void handleStartOver(false)}
              className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border-subtle)] bg-background px-3 py-1.5 text-xs font-medium text-foreground transition-colors hover:bg-muted disabled:opacity-50"
            >
              <Plus className="h-3.5 w-3.5" aria-hidden="true" />
              <span>
                {t('chat.googleSetup.connected.addMoreServices', {
                  defaultValue: 'Add more services',
                })}
              </span>
            </button>
            {warnings.length > 0 ? (
              <button
                type="button"
                disabled={busy}
                onClick={() => void handleRecheck()}
                className="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border-subtle)] bg-background px-3 py-1.5 text-xs font-medium text-muted-foreground transition-colors hover:bg-muted hover:text-foreground disabled:opacity-50"
              >
                <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
                <span>{t('chat.googleSetup.connected.recheck')}</span>
              </button>
            ) : null}
          </div>
        ) : null}
      </div>
    );
  }

  return null;
}

export function GoogleSetupFlowCards({
  snapshot,
  botName,
  onSnapshotChange,
}: GoogleSetupFlowCardsProps) {
  const cards = snapshot.run?.cards ?? [];
  if (cards.length === 0) return null;

  const latestCopyByKey = new Map<string, number>();
  for (const card of cards) {
    const key = `${card.kind}:${card.step ?? ''}`;
    const prev = latestCopyByKey.get(key) ?? 0;
    if (card.copy > prev) {
      latestCopyByKey.set(key, card.copy);
    }
  }

  return (
    <div
      data-testid="google-setup-flow-cards"
      className="space-y-3 py-2"
    >
      {cards.map((card) => {
        const key = `${card.kind}:${card.step ?? ''}`;
        const isLatestCopy = card.copy === latestCopyByKey.get(key);
        return (
          <GoogleSetupSingleCard
            key={card.cardId}
            snapshot={snapshot}
            card={card}
            botName={botName}
            isLatestCopy={isLatestCopy}
            onSnapshotChange={onSnapshotChange}
          />
        );
      })}
    </div>
  );
}
