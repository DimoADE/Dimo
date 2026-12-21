import { useSyncExternalStore } from 'react';
import { useTranslation } from 'react-i18next';
import {
  AlertTriangle,
  Check,
  Download,
  FolderOpen,
  ExternalLink,
  Pause,
  Play,
  ShieldAlert,
  X,
} from 'lucide-react';

import {
  dismissBrowserDownload,
  getBrowserDownloads,
  getBrowserNotice,
  setBrowserNotice,
  subscribeBrowserChrome,
} from './browserChromeStore';
import { toast } from '@/components/ui/toast';
import { getInvokeErrorMessage } from '@/lib/errors';
import { cn, formatFileSize } from '@/lib/utils';
import { dispatchHostBrowser } from './browserPrefsStore';
import { getDesktopShell } from '@/lib/desktopShell';
import { requestBrowserTabOpen } from './openBrowserTab';

export function BrowserNoticeBar({ tabId }: { tabId: string | null }) {
  const { t } = useTranslation('panels');
  const notice = useSyncExternalStore(
    subscribeBrowserChrome,
    () => (tabId ? getBrowserNotice(tabId) : null),
    () => null
  );
  if (!tabId || !notice) return null;
  const host = notice.url.replace(/^https?:\/\//, '') || notice.url;
  const text =
    notice.kind === 'popup-denied'
      ? t('browserPanel.popupDenied', { host })
      : t('browserPanel.navigationBlocked', { host });
  return (
    <div className="flex h-8 shrink-0 items-center gap-2 border-b border-warning/30 bg-warning/10 px-3 text-xs">
      <ShieldAlert className="h-3.5 w-3.5 shrink-0 text-warning" />
      <span className="min-w-0 flex-1 truncate">{text}</span>
      {notice.kind === 'popup-denied' && notice.reason !== 'blocked-host' ? (
        <button
          type="button"
          className="shrink-0 rounded px-1.5 py-0.5 font-medium text-primary hover:bg-primary/8"
          onClick={() => {
            requestBrowserTabOpen({ url: notice.url, sourceTabId: tabId });
            setBrowserNotice(tabId, null);
          }}
        >
          {t('browserPanel.popupOpenAnyway')}
        </button>
      ) : null}
      <button
        type="button"
        className="flex h-6 w-6 shrink-0 items-center justify-center rounded hover:bg-primary/8"
        aria-label={t('browserPanel.dismiss')}
        onClick={() => setBrowserNotice(tabId, null)}
      >
        <X className="h-3.5 w-3.5" />
      </button>
    </div>
  );
}

export function BrowserDownloadBar({ tabId }: { tabId: string | null }) {
  const { t } = useTranslation('panels');
  const items = useSyncExternalStore(
    subscribeBrowserChrome,
    () => getBrowserDownloads(tabId ?? ''),
    () => getBrowserDownloads('')
  );
  if (!tabId || items.length === 0) return null;
  const reportError = (cause: unknown) =>
    toast.error(getInvokeErrorMessage(cause));
  return (
    <div className="max-h-40 shrink-0 overflow-y-auto border-b border-border/60 bg-[var(--surface-topbar)] px-2.5 py-1.5">
      <div className="divide-y divide-border/40 overflow-hidden rounded-lg border border-border/50 bg-[var(--surface-card-strong)]">
        {items.map((item) => {
          const paused = item.state === 'paused';
          const active = paused || item.state === 'progressing';
          const complete = item.state === 'completed';
          const failed = item.state === 'interrupted';
          const percent =
            item.totalBytes > 0
              ? Math.min(
                  100,
                  Math.floor((item.receivedBytes * 100) / item.totalBytes)
                )
              : null;
          const control = (action: 'pause' | 'resume' | 'cancel') => {
            void dispatchHostBrowser('download.control', {
              tabId,
              id: item.id,
              action,
            }).catch(reportError);
          };
          const path = item.path;
          const openDownloadedFile = () => {
            if (!path) return;
            void getDesktopShell()
              .shell.openExternal(path)
              .catch(reportError);
          };
          const actionClass =
            'flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-[var(--surface-control-hover)] hover:text-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring';
          const cancelClass =
            'flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-destructive/10 hover:text-destructive focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring';
          const Icon = paused
            ? Pause
            : active
              ? Download
              : complete
                ? Check
                : AlertTriangle;
          const badgeClass = paused
            ? 'bg-warning/15 text-warning'
            : active
              ? 'bg-primary/10 text-primary'
              : complete
                ? 'bg-[hsl(var(--success)/0.12)] text-[hsl(var(--success))]'
                : failed
                  ? 'bg-destructive/10 text-destructive'
                  : 'bg-muted text-muted-foreground';
          const pauseLabel = t(
            paused ? 'browserPanel.resume' : 'browserPanel.pause'
          );
          const completedSize =
            item.totalBytes > 0
              ? formatFileSize(item.totalBytes)
              : item.receivedBytes > 0
                ? formatFileSize(item.receivedBytes)
                : '';

          return (
            <div
              key={item.id}
              className="flex items-center gap-2.5 px-2.5 py-1.5 text-xs transition-colors hover:bg-[var(--surface-control-hover)]/45"
            >
              <div
                className={cn(
                  'flex size-7 shrink-0 items-center justify-center rounded-md',
                  badgeClass
                )}
                aria-hidden="true"
              >
                <Icon className="size-3.5" />
              </div>

              <div className="min-w-0 flex-1">
                <div className="flex items-baseline justify-between gap-2">
                  {complete && path ? (
                    <button
                      type="button"
                      className="min-w-0 truncate text-left text-[12px] font-medium leading-4 text-foreground hover:underline focus-visible:outline-none focus-visible:underline"
                      title={path}
                      onClick={openDownloadedFile}
                    >
                      {item.fileName}
                    </button>
                  ) : (
                    <span
                      className="min-w-0 truncate text-[12px] font-medium leading-4 text-foreground"
                      title={path || item.fileName}
                    >
                      {item.fileName}
                    </span>
                  )}

                  <div
                    className="flex shrink-0 items-center gap-1.5 text-[11px] leading-4 text-muted-foreground tabular-nums"
                    role="status"
                  >
                    <span
                      className={cn(
                        complete && 'text-[hsl(var(--success))]',
                        failed && 'text-destructive',
                        paused && 'text-warning'
                      )}
                    >
                      {t(`browserPanel.downloadState.${item.state}`)}
                    </span>
                    {active ? (
                      <>
                        <span aria-hidden="true">·</span>
                        <span>
                          {formatFileSize(item.receivedBytes) || '0 B'}
                          {percent !== null &&
                            ` / ${formatFileSize(item.totalBytes)}`}
                        </span>
                        {percent !== null ? (
                          <span className="font-medium text-foreground">
                            {percent}%
                          </span>
                        ) : null}
                      </>
                    ) : complete && completedSize ? (
                      <>
                        <span aria-hidden="true">·</span>
                        <span>{completedSize}</span>
                      </>
                    ) : null}
                  </div>
                </div>

                {active && (
                  <div
                    role="progressbar"
                    aria-label={item.fileName}
                    aria-valuemin={0}
                    aria-valuemax={100}
                    aria-valuenow={percent ?? undefined}
                    className="mt-1.5 h-1 w-full overflow-hidden rounded-full bg-muted/80"
                  >
                    {percent !== null ? (
                      <div
                        className={cn(
                          'h-full rounded-full transition-[width] duration-200 ease-out',
                          paused ? 'bg-warning/80' : 'bg-primary'
                        )}
                        style={{ width: `${percent}%` }}
                      />
                    ) : (
                      <div
                        className={cn(
                          'h-full w-1/3 rounded-full',
                          paused
                            ? 'bg-warning/60'
                            : 'animate-pulse bg-primary/80'
                        )}
                      />
                    )}
                  </div>
                )}
              </div>

              <div className="flex shrink-0 items-center gap-0.5">
                {active ? (
                  <>
                    <button
                      className={actionClass}
                      type="button"
                      title={pauseLabel}
                      aria-label={pauseLabel}
                      onClick={() => control(paused ? 'resume' : 'pause')}
                    >
                      {paused ? (
                        <Play className="size-3.5" />
                      ) : (
                        <Pause className="size-3.5" />
                      )}
                    </button>
                    <button
                      type="button"
                      className={cancelClass}
                      title={t('browserPanel.cancelDownload')}
                      aria-label={t('browserPanel.cancelDownload')}
                      onClick={() => control('cancel')}
                    >
                      <X className="size-3.5" />
                    </button>
                  </>
                ) : (
                  <>
                    {complete && path && (
                      <>
                        <button
                          type="button"
                          className={actionClass}
                          title={t('browserPanel.openFile')}
                          aria-label={t('browserPanel.openFile')}
                          onClick={openDownloadedFile}
                        >
                          <ExternalLink className="size-3.5" />
                        </button>
                        <button
                          type="button"
                          className={actionClass}
                          title={t('browserPanel.downloadReveal')}
                          aria-label={t('browserPanel.downloadReveal')}
                          onClick={() =>
                            void getDesktopShell()
                              .invoke('reveal_in_file_manager', { path })
                              .catch(reportError)
                          }
                        >
                          <FolderOpen className="size-3.5" />
                        </button>
                      </>
                    )}
                    <button
                      type="button"
                      className={actionClass}
                      title={t('browserPanel.dismiss')}
                      aria-label={t('browserPanel.dismiss')}
                      onClick={() => dismissBrowserDownload(tabId, item.id)}
                    >
                      <X className="size-3.5" />
                    </button>
                  </>
                )}
              </div>
            </div>
          );
        })}
      </div>
    </div>
  );
}
