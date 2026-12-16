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
import { formatFileSize } from '@/lib/utils';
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
    <div className="max-h-36 shrink-0 overflow-y-auto border-b border-border/60 bg-background">
      {items.map((item) => {
        const paused = item.state === 'paused';
        const active = paused || item.state === 'progressing';
        const complete = item.state === 'completed';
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
        const actionClass =
          'flex size-7 shrink-0 items-center justify-center rounded-md hover:bg-primary/10';
        const Icon = active ? Download : complete ? Check : AlertTriangle;
        const pauseLabel = t(
          paused ? 'browserPanel.resume' : 'browserPanel.pause'
        );
        return (
          <div
            key={item.id}
            className="flex items-center gap-2 px-2 py-1 text-xs"
          >
            <Icon className="size-4 shrink-0" />
            <div className="min-w-0 flex-1">
              <div
                className="truncate font-medium"
                title={path || item.fileName}
              >
                {item.fileName}
              </div>
              <div
                className="truncate text-muted-foreground tabular-nums"
                role="status"
              >
                {t(`browserPanel.downloadState.${item.state}`)}
                {active && (
                  <span className="ml-2">
                    {formatFileSize(item.receivedBytes) || '0 B'}
                    {percent !== null &&
                      ` / ${formatFileSize(item.totalBytes)} (${percent}%)`}
                  </span>
                )}
              </div>
              {active && (
                <progress
                  aria-label={item.fileName}
                  className="block h-1 w-full accent-primary"
                  max={100}
                  value={percent ?? undefined}
                />
              )}
            </div>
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
                    <Play className="size-4" />
                  ) : (
                    <Pause className="size-4" />
                  )}
                </button>
                <button
                  type="button"
                  className={actionClass}
                  title={t('browserPanel.cancelDownload')}
                  aria-label={t('browserPanel.cancelDownload')}
                  onClick={() => control('cancel')}
                >
                  <X className="size-4" />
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
                      onClick={() =>
                        void getDesktopShell()
                          .shell.openExternal(path)
                          .catch(reportError)
                      }
                    >
                      <ExternalLink className="size-4" />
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
                      <FolderOpen className="size-4" />
                    </button>
                  </>
                )}
                <button
                  type="button"
                  className={actionClass}
                  aria-label={t('browserPanel.dismiss')}
                  onClick={() => dismissBrowserDownload(tabId, item.id)}
                >
                  <X className="size-4" />
                </button>
              </>
            )}
          </div>
        );
      })}
    </div>
  );
}
