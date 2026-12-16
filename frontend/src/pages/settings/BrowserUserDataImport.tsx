import { saveBrowserAddressHistory } from '@/features/host-browser/addressSuggestions';
import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
} from 'react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/components/ui/button';
import { Checkbox } from '@/components/ui/checkbox';
import { Label } from '@/components/ui/label';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';

export interface ProfileOption {
  id: string;
  label: string;
}

export interface ProfileUserDataSummary {
  profileId: string;
  bookmarksCount: number;
  historyCount: number;
  credentialsCount: number;
}

interface DetectedBrowserProfile {
  id: string;
  browserId: string;
  browserName: string;
  profileName: string;
  profilePath: string;
  engine: 'chromium' | 'firefox';
  hasBookmarks: boolean;
  hasHistory: boolean;
}

interface RedactedCredentialItem {
  id: string;
  name: string;
  url: string;
  origin: string;
  host: string;
  username: string;
  source: string;
  updatedAt: number;
}

interface ImportRunResult {
  profileId: string;
  bookmarksAdded: number;
  historyAdded: number;
  credentialsAdded: number;
  credentialsUpdated: number;
  credentialsSkipped: number;
  warnings?: string[];
  summary?: ProfileUserDataSummary;
}

function notifyUserDataChanged(profileId: string) {
  if (typeof window !== 'undefined') {
    window.dispatchEvent(
      new CustomEvent('dimo:browser-userdata-changed', {
        detail: { profileId },
      })
    );
  }
}

export interface BrowserUserDataImportProps {
  profiles: ProfileOption[];
  defaultTargetProfileId?: string;
  dispatch: <T = unknown>(
    operation: string,
    input?: Record<string, unknown>
  ) => Promise<T>;
  onStatus: (tone: 'success' | 'danger' | 'neutral', message: string) => void;
  /** Omit outer top divider and header when rendered inside a Dialog. */
  embedded?: boolean;
}

export function BrowserUserDataImport({
  profiles,
  defaultTargetProfileId,
  dispatch,
  onStatus,
  embedded = false,
}: BrowserUserDataImportProps) {
  const { t } = useTranslation('settings');
  const usableProfiles = useMemo(
    () => profiles.filter((p) => p.id !== 'ephemeral'),
    [profiles]
  );
  const [targetProfileId, setTargetProfileId] = useState<string>(() => {
    if (
      defaultTargetProfileId &&
      usableProfiles.some((p) => p.id === defaultTargetProfileId)
    ) {
      return defaultTargetProfileId;
    }
    return usableProfiles[0]?.id ?? 'default';
  });
  const [detected, setDetected] = useState<DetectedBrowserProfile[]>([]);
  const [detecting, setDetecting] = useState(false);
  const [detectError, setDetectError] = useState<string | null>(null);
  const [includeBookmarks, setIncludeBookmarks] = useState(true);
  const [includeHistory, setIncludeHistory] = useState(true);
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [dragActive, setDragActive] = useState(false);
  const [showExportHint, setShowExportHint] = useState(false);
  const [showCredentials, setShowCredentials] = useState(false);
  const [credentials, setCredentials] = useState<RedactedCredentialItem[]>([]);
  const [loadingCredentials, setLoadingCredentials] = useState(false);

  const htmlInputRef = useRef<HTMLInputElement | null>(null);
  const csvInputRef = useRef<HTMLInputElement | null>(null);
  const targetSelectId = useId();
  const bookmarksCheckboxId = useId();
  const historyCheckboxId = useId();

  useEffect(() => {
    if (
      usableProfiles.length > 0 &&
      !usableProfiles.some((p) => p.id === targetProfileId)
    ) {
      setTargetProfileId(usableProfiles[0].id);
    }
  }, [usableProfiles, targetProfileId]);

  const [summaries, setSummaries] = useState<
    Record<string, ProfileUserDataSummary>
  >({});
  const refreshSummaries = useCallback(async () => {
    try {
      const data = await dispatch<{
        summaries: Record<string, ProfileUserDataSummary>;
      }>('userdata.summaries', {});
      setSummaries(data?.summaries ?? {});
    } catch {
      // A failed count refresh should not turn a completed import into an error.
    }
  }, [dispatch]);

  useEffect(() => {
    void refreshSummaries();
  }, [refreshSummaries]);

  const activeSummary: ProfileUserDataSummary = summaries[targetProfileId] ?? {
    profileId: targetProfileId,
    bookmarksCount: 0,
    historyCount: 0,
    credentialsCount: 0,
  };

  const detectBrowsers = useCallback(async () => {
    setDetecting(true);
    setDetectError(null);
    try {
      const res = await dispatch<{ browsers?: DetectedBrowserProfile[] }>(
        'userdata.import.detect',
        {}
      );
      setDetected(Array.isArray(res?.browsers) ? res.browsers : []);
    } catch (err) {
      setDetectError(
        err instanceof Error ? err.message : t('browser.import.detectFailed')
      );
    } finally {
      setDetecting(false);
    }
  }, [dispatch, t]);

  useEffect(() => {
    void detectBrowsers();
  }, [detectBrowsers]);

  const loadCredentials = useCallback(
    async (profileId: string) => {
      setLoadingCredentials(true);
      try {
        const res = await dispatch<{ credentials?: RedactedCredentialItem[] }>(
          'userdata.credentials.list',
          { profileId }
        );
        setCredentials(Array.isArray(res?.credentials) ? res.credentials : []);
      } catch {
        setCredentials([]);
      } finally {
        setLoadingCredentials(false);
      }
    },
    [dispatch]
  );

  useEffect(() => {
    if (showCredentials) {
      void loadCredentials(targetProfileId);
    }
  }, [loadCredentials, showCredentials, targetProfileId]);

  const handleImportProfile = async (item: DetectedBrowserProfile) => {
    if (!includeBookmarks && !includeHistory) {
      onStatus('neutral', t('browser.import.selectAtLeastOne'));
      return;
    }
    setBusyKey(`browser:${item.id}`);
    try {
      const res = await dispatch<ImportRunResult>('userdata.import.run', {
        targetProfileId,
        sourceProfilePath: item.profilePath,
        sourceEngine: item.engine,
        includeBookmarks,
        includeHistory,
      });
      await refreshSummaries();
      notifyUserDataChanged(targetProfileId);
      const parts: string[] = [];
      if (includeBookmarks) {
        parts.push(
          t('browser.import.importedBookmarksPart', {
            count: res.bookmarksAdded ?? 0,
          })
        );
      }
      if (includeHistory) {
        parts.push(
          t('browser.import.importedHistoryPart', {
            count: res.historyAdded ?? 0,
          })
        );
      }
      const warning =
        res.warnings && res.warnings.length > 0 ? ` (${res.warnings[0]})` : '';
      onStatus(
        'success',
        t('browser.import.importedFromBrowser', {
          browser: item.browserName,
          profile: item.profileName,
          summary: parts.join(', '),
          warning,
        })
      );
    } catch (err) {
      onStatus(
        'danger',
        err instanceof Error ? err.message : t('browser.import.importFailed')
      );
    } finally {
      setBusyKey(null);
    }
  };

  const handleImportBookmarkHtml = async (file: File) => {
    setBusyKey('html');
    try {
      const bookmarkHtml = await file.text();
      const res = await dispatch<ImportRunResult>('userdata.import.run', {
        targetProfileId,
        bookmarkHtml,
      });
      await refreshSummaries();
      notifyUserDataChanged(targetProfileId);
      onStatus(
        'success',
        t('browser.import.importedFromHtml', {
          count: res.bookmarksAdded ?? 0,
        })
      );
    } catch (err) {
      onStatus(
        'danger',
        err instanceof Error ? err.message : t('browser.import.htmlFailed')
      );
    } finally {
      setBusyKey(null);
      if (htmlInputRef.current) htmlInputRef.current.value = '';
    }
  };

  const handleImportPasswordCsv = async (file: File) => {
    setBusyKey('csv');
    try {
      const passwordCsv = await file.text();
      const res = await dispatch<ImportRunResult>('userdata.import.run', {
        targetProfileId,
        passwordCsv,
        passwordSource: file.name || 'csv',
      });
      await refreshSummaries();
      if (showCredentials) {
        await loadCredentials(targetProfileId);
      }
      notifyUserDataChanged(targetProfileId);
      onStatus(
        'success',
        t('browser.import.importedFromCsv', {
          added: res.credentialsAdded ?? 0,
          updated: res.credentialsUpdated ?? 0,
        })
      );
    } catch (err) {
      onStatus(
        'danger',
        err instanceof Error ? err.message : t('browser.import.csvFailed')
      );
    } finally {
      setBusyKey(null);
      if (csvInputRef.current) csvInputRef.current.value = '';
    }
  };

  const handleRemoveCredential = async (credentialId: string) => {
    setBusyKey(`del:${credentialId}`);
    try {
      await dispatch('userdata.credentials.remove', {
        profileId: targetProfileId,
        credentialId,
      });
      await Promise.all([refreshSummaries(), loadCredentials(targetProfileId)]);
      notifyUserDataChanged(targetProfileId);
    } catch (err) {
      onStatus(
        'danger',
        err instanceof Error ? err.message : t('browser.import.removeFailed')
      );
    } finally {
      setBusyKey(null);
    }
  };

  const handleClearKind = async (
    kind: 'bookmarks' | 'history' | 'credentials'
  ) => {
    setBusyKey(`clear:${kind}`);
    try {
      await dispatch(`userdata.${kind}.clear`, { profileId: targetProfileId });
      if (kind === 'history') {
        saveBrowserAddressHistory([], undefined, targetProfileId);
      }
      await refreshSummaries();
      if (kind === 'credentials' && showCredentials) {
        setCredentials([]);
      }
      notifyUserDataChanged(targetProfileId);
      const label =
        kind === 'bookmarks'
          ? t('browser.import.bookmarks')
          : kind === 'history'
            ? t('browser.import.frequentHistory')
            : t('browser.import.encryptedPasswords');
      onStatus('success', t('browser.import.clearedKind', { label }));
    } catch (err) {
      onStatus(
        'danger',
        err instanceof Error ? err.message : t('browser.import.clearFailed')
      );
    } finally {
      setBusyKey(null);
    }
  };

  return (
    <div
      className={
        embedded
          ? 'w-full space-y-4'
          : 'mt-1 w-full space-y-3 border-t border-[var(--border-subtle,hsl(var(--border)))] pt-3'
      }
      data-testid="browser-userdata-import"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        {embedded ? (
          <Label
            htmlFor={targetSelectId}
            className="text-[13px] font-medium text-foreground"
          >
            {t('browser.import.targetLabel')}
          </Label>
        ) : (
          <div className="min-w-0">
            <div className="flex items-center gap-2 text-[13px] font-medium text-foreground">
              <span>{t('browser.import.title')}</span>
              <span className="settings-status-pill-success px-2 py-0.5 text-[11px] font-medium">
                {t('browser.import.localOnlyBadge')}
              </span>
            </div>
            <p className="mt-0.5 text-[12px] text-muted-foreground">
              {t('browser.import.description')}
            </p>
          </div>
        )}

        <div className="flex items-center gap-2">
          {!embedded ? (
            <Label
              htmlFor={targetSelectId}
              className="text-xs font-normal text-muted-foreground"
            >
              {t('browser.import.targetLabel')}
            </Label>
          ) : null}
          <Select value={targetProfileId} onValueChange={setTargetProfileId}>
            <SelectTrigger
              id={targetSelectId}
              aria-label={t('browser.import.targetAria')}
              className="h-8 w-48 shrink-0 text-xs"
            >
              <SelectValue />
            </SelectTrigger>
            <SelectContent align="end">
              {usableProfiles.map((p) => (
                <SelectItem key={p.id} value={p.id}>
                  {p.label}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
      </div>

      <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-[var(--border-subtle,hsl(var(--border)))] bg-[var(--surface-control,hsl(var(--muted)/0.25))] px-3 py-2 text-xs">
        <div className="flex flex-wrap items-center gap-3">
          <span className="tabular-nums text-muted-foreground">
            {t('browser.import.bookmarks')}{' '}
            <strong className="font-semibold text-foreground">
              {activeSummary.bookmarksCount}
            </strong>
          </span>
          <span className="tabular-nums text-muted-foreground">
            {t('browser.import.frequentHistory')}{' '}
            <strong className="font-semibold text-foreground">
              {activeSummary.historyCount}
            </strong>
          </span>
          <span className="tabular-nums text-muted-foreground">
            {t('browser.import.localPasswords')}{' '}
            <strong className="font-semibold text-foreground">
              {activeSummary.credentialsCount}
            </strong>
          </span>
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
          {activeSummary.bookmarksCount > 0 ? (
            <button
              type="button"
              disabled={busyKey !== null}
              onClick={() => void handleClearKind('bookmarks')}
              className="rounded px-1.5 py-0.5 text-[11px] text-muted-foreground transition-colors hover:bg-destructive/10 hover:text-destructive disabled:opacity-50"
            >
              {t('browser.import.clearBookmarks')}
            </button>
          ) : null}
          {activeSummary.historyCount > 0 ? (
            <button
              type="button"
              disabled={busyKey !== null}
              onClick={() => void handleClearKind('history')}
              className="rounded px-1.5 py-0.5 text-[11px] text-muted-foreground transition-colors hover:bg-destructive/10 hover:text-destructive disabled:opacity-50"
            >
              {t('browser.import.clearHistory')}
            </button>
          ) : null}
          {activeSummary.credentialsCount > 0 ? (
            <>
              <button
                type="button"
                onClick={() => setShowCredentials((prev) => !prev)}
                className="rounded px-1.5 py-0.5 text-[11px] font-medium text-primary transition-colors hover:bg-primary/10"
              >
                {showCredentials
                  ? t('browser.import.collapseAccounts')
                  : t('browser.import.manageAccounts')}
              </button>
              <button
                type="button"
                disabled={busyKey !== null}
                onClick={() => void handleClearKind('credentials')}
                className="rounded px-1.5 py-0.5 text-[11px] text-muted-foreground transition-colors hover:bg-destructive/10 hover:text-destructive disabled:opacity-50"
              >
                {t('browser.import.clearPasswords')}
              </button>
            </>
          ) : null}
        </div>
      </div>

      <div className="space-y-2">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-3 text-xs">
            <span className="text-[13px] font-medium text-foreground">
              {t('browser.import.step1Title')}
            </span>
            <div className="inline-flex items-center gap-1.5">
              <Checkbox
                id={bookmarksCheckboxId}
                checked={includeBookmarks}
                onCheckedChange={setIncludeBookmarks}
              />
              <Label
                htmlFor={bookmarksCheckboxId}
                className="cursor-pointer text-xs font-normal text-muted-foreground"
              >
                {t('browser.import.bookmarks')}
              </Label>
            </div>
            <div className="inline-flex items-center gap-1.5">
              <Checkbox
                id={historyCheckboxId}
                checked={includeHistory}
                onCheckedChange={setIncludeHistory}
              />
              <Label
                htmlFor={historyCheckboxId}
                className="cursor-pointer text-xs font-normal text-muted-foreground"
              >
                {t('browser.import.frequentHistory')}
              </Label>
            </div>
          </div>

          <div className="flex items-center gap-1.5">
            <input
              ref={htmlInputRef}
              type="file"
              accept=".html,.htm,text/html"
              className="hidden"
              onChange={(e) => {
                const file = e.target.files?.[0];
                if (file) void handleImportBookmarkHtml(file);
              }}
            />
            <Button
              type="button"
              size="xs"
              variant="secondary"
              disabled={busyKey !== null}
              onClick={() => htmlInputRef.current?.click()}
            >
              {t('browser.import.importHtml')}
            </Button>
            <Button
              type="button"
              size="xs"
              variant="secondary"
              disabled={detecting || busyKey !== null}
              onClick={() => void detectBrowsers()}
            >
              {detecting
                ? t('browser.import.scanning')
                : t('browser.import.rescan')}
            </Button>
          </div>
        </div>

        {detectError ? (
          <p className="text-xs text-destructive">{detectError}</p>
        ) : detected.length === 0 ? (
          <div className="rounded-lg border border-dashed border-[var(--border-subtle,hsl(var(--border)))] px-3 py-2.5 text-xs text-muted-foreground">
            {detecting
              ? t('browser.import.scanningHint')
              : t('browser.import.emptyDetected')}
          </div>
        ) : (
          <div
            role="list"
            aria-label={t('browser.import.detectedListAria')}
            className="w-full overflow-hidden rounded-lg border border-[var(--border-subtle,hsl(var(--border)))] bg-[var(--surface-control,hsl(var(--muted)/0.25))]"
          >
            {detected.map((item, idx) => {
              const isBusy = busyKey === `browser:${item.id}`;
              const availableParts = [
                item.hasBookmarks ? t('browser.import.bookmarks') : null,
                item.hasHistory ? t('browser.import.history') : null,
              ]
                .filter(Boolean)
                .join(' · ');
              return (
                <div
                  key={item.id}
                  role="listitem"
                  className={`flex items-center justify-between gap-2.5 px-3 py-1.5 ${
                    idx > 0
                      ? 'border-t border-[var(--border-subtle,hsl(var(--border)))]'
                      : ''
                  }`}
                >
                  <div className="min-w-0">
                    <div className="flex items-center gap-2 text-xs font-medium text-foreground">
                      <span className="truncate">{item.browserName}</span>
                      <span className="settings-meta-chip px-1.5 py-0.5 text-[11px]">
                        {item.profileName}
                      </span>
                      {availableParts ? (
                        <span className="text-[11px] font-normal text-muted-foreground">
                          {availableParts}
                        </span>
                      ) : null}
                    </div>
                  </div>

                  <Button
                    type="button"
                    size="xs"
                    variant="secondary"
                    disabled={busyKey !== null}
                    onClick={() => void handleImportProfile(item)}
                  >
                    {isBusy
                      ? t('browser.import.importing')
                      : t('browser.import.importNow')}
                  </Button>
                </div>
              );
            })}
          </div>
        )}
      </div>

      <div className="space-y-2">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <span className="text-xs font-medium text-foreground">
            {t('browser.import.step2Title')}
          </span>
          <button
            type="button"
            onClick={() => setShowExportHint((prev) => !prev)}
            className="text-[11px] text-muted-foreground underline-offset-2 hover:text-foreground hover:underline"
          >
            {showExportHint
              ? t('browser.import.hideExportGuide')
              : t('browser.import.howToExport')}
          </button>
        </div>

        {showExportHint ? (
          <div className="rounded-lg border border-[var(--border-subtle,hsl(var(--border)))] bg-[var(--surface-control,hsl(var(--muted)/0.25))] px-3 py-2 text-[11px] leading-relaxed text-muted-foreground">
            <div>{t('browser.import.exportGuideChromium')}</div>
            <div>{t('browser.import.exportGuideSafari')}</div>
          </div>
        ) : null}

        <input
          ref={csvInputRef}
          type="file"
          accept=".csv,text/csv"
          className="hidden"
          onChange={(e) => {
            const file = e.target.files?.[0];
            if (file) void handleImportPasswordCsv(file);
          }}
        />
        <div
          onDragOver={(e) => {
            e.preventDefault();
            setDragActive(true);
          }}
          onDragLeave={() => setDragActive(false)}
          onDrop={(e) => {
            e.preventDefault();
            setDragActive(false);
            const file = e.dataTransfer.files?.[0];
            if (file) void handleImportPasswordCsv(file);
          }}
          className={`flex flex-wrap items-center justify-between gap-2 rounded-lg border border-dashed px-3 py-2.5 text-xs transition-colors ${
            dragActive
              ? 'border-primary bg-primary/5'
              : 'border-[var(--border-subtle,hsl(var(--border)))] bg-[var(--surface-control,hsl(var(--muted)/0.18))]'
          }`}
        >
          <span className="text-muted-foreground">
            {t('browser.import.csvDropHint')}
          </span>
          <Button
            type="button"
            size="xs"
            variant="secondary"
            disabled={busyKey !== null}
            onClick={() => csvInputRef.current?.click()}
          >
            {busyKey === 'csv'
              ? t('browser.import.importingCsv')
              : t('browser.import.chooseCsv')}
          </Button>
        </div>
      </div>

      {showCredentials ? (
        <div
          role="list"
          aria-label={t('browser.import.accountsListAria')}
          className="max-h-56 overflow-y-auto rounded-lg border border-[var(--border-subtle,hsl(var(--border)))] bg-[var(--surface-control,hsl(var(--muted)/0.25))]"
        >
          {loadingCredentials ? (
            <div className="px-3 py-3 text-center text-xs text-muted-foreground">
              {t('browser.import.loadingAccounts')}
            </div>
          ) : credentials.length === 0 ? (
            <div className="px-3 py-3 text-center text-xs text-muted-foreground">
              {t('browser.import.emptyAccounts')}
            </div>
          ) : (
            credentials.map((cred, idx) => (
              <div
                key={cred.id}
                role="listitem"
                className={`flex items-center justify-between gap-2 px-3 py-1.5 text-xs ${
                  idx > 0
                    ? 'border-t border-[var(--border-subtle,hsl(var(--border)))]'
                    : ''
                }`}
              >
                <div className="min-w-0 flex-1">
                  <div className="truncate font-medium text-foreground">
                    {cred.name || cred.origin}
                  </div>
                  <div className="truncate text-[11px] text-muted-foreground">
                    {cred.username || t('browser.import.noUsername')} ·{' '}
                    {cred.origin}
                  </div>
                </div>
                <button
                  type="button"
                  disabled={busyKey !== null}
                  onClick={() => void handleRemoveCredential(cred.id)}
                  className="shrink-0 rounded px-2 py-0.5 text-[11px] text-muted-foreground hover:bg-destructive/10 hover:text-destructive disabled:opacity-50"
                >
                  {t('browser.import.remove')}
                </button>
              </div>
            ))
          )}
        </div>
      ) : null}
    </div>
  );
}
