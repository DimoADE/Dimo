import { useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import {
  AlertCircle,
  Check,
  Copy,
  ExternalLink,
  Loader2,
  Plus,
  RefreshCw,
  Upload,
} from 'lucide-react';
import type {
  GoogleSetupBlocker,
  GoogleSetupBlockerActionKind,
  GoogleSetupCardEntry,
  GoogleSetupRunRecord,
  GoogleSetupSnapshot,
  GoogleSetupStep,
} from 'shared/types';
import { openExternalUrl } from '@/lib/desktopShell';
import { cn } from '@/lib/utils';
import {
  GuidedProviderBrandIcon,
  GuidedServiceIcon,
} from '../connectors/GuidedConnectorIcons';
import { copyText } from '../lib/botUiUtils';

export const OAUTH_POLL_INTERVAL_MS = 1200;
export const DIMO_PRIVACY_URL = 'https://dimo.ai/privacy';
export const DIMO_TERMS_URL = 'https://dimo.ai/terms';

export const GOOGLE_SERVICE_OPTIONS = ['gmail', 'calendar', 'drive'] as const;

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

export function buildConsoleUrl(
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

export function formatServicesList(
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

export function isChoiceChangeable(run: GoogleSetupRunRecord): boolean {
  if (run.state !== 'running') return false;
  const projectStep = run.steps.find((s) => s.step === 'project');
  return projectStep?.status === 'pending';
}

export function stepLabel(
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

export function GoogleCircleIcon() {
  return (
    <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-full border border-[var(--border-subtle)] bg-background">
      <GuidedProviderBrandIcon
        providerId="google"
        className="h-4 w-4 text-foreground"
      />
    </span>
  );
}

export interface BlockerPanelProps {
  blocker: GoogleSetupBlocker;
  busy: boolean;
  onAction: (action: GoogleSetupBlockerActionKind) => void;
}

export function BlockerPanel({ blocker, busy, onAction }: BlockerPanelProps) {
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


export interface GoogleSetupConnectCardProps {
  run: GoogleSetupRunRecord;
  snapshot: GoogleSetupSnapshot;
  isLatestCopy: boolean;
  busy: boolean;
  error: string | null;
  oauthSessionId: string | null;
  oauthAuthorizeUrl: string | null;
  hiddenFileInput: ReactNode;
  staleNotice: ReactNode;
  handleBlockerAction: (action: GoogleSetupBlockerActionKind) => void;
  handleStartOAuth: () => Promise<void>;
}

export function GoogleSetupConnectCard({
  run,
  snapshot,
  isLatestCopy,
  busy,
  error,
  oauthSessionId,
  oauthAuthorizeUrl,
  hiddenFileInput,
  staleNotice,
  handleBlockerAction,
  handleStartOAuth,
}: GoogleSetupConnectCardProps) {
  const { t } = useTranslation('bots');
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

export interface GoogleSetupConnectedCardProps {
  run: GoogleSetupRunRecord;
  snapshot: GoogleSetupSnapshot;
  botName: string;
  isLatestCopy: boolean;
  busy: boolean;
  handleStartOver: (reset?: boolean) => Promise<void>;
  handleRecheck: () => Promise<void>;
}

export function GoogleSetupConnectedCard({
  run,
  snapshot,
  botName,
  isLatestCopy,
  busy,
  handleStartOver,
  handleRecheck,
}: GoogleSetupConnectedCardProps) {
  const { t } = useTranslation('bots');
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
