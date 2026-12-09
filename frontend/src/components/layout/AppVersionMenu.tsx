import { useEffect, useState } from 'react';
import { ExternalLink, FileText, RefreshCw } from 'lucide-react';
import { useTranslation } from 'react-i18next';

import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { toast } from '@/components/ui/toast';
import {
  checkAppUpdate,
  dismissAppUpdateVersion,
  readCachedAppUpdate,
  subscribeAppUpdate,
} from '@/lib/appUpdate';
import { APP_NAME } from '@/lib/branding';
import { getDesktopShell, openExternalUrl } from '@/lib/desktopShell';
import { cn } from '@/lib/utils';

export const GITHUB_RELEASES_URL = 'https://github.com/DimoADE/Dimo/releases';

function readBundledAppVersion(): string {
  return typeof __APP_VERSION__ === 'string' ? __APP_VERSION__.trim() : '';
}

function formatVersionLabel(raw: string | null | undefined): string {
  const trimmed = raw?.trim() ?? '';
  if (!trimmed) return APP_NAME;
  return /^[vV]/.test(trimmed) ? trimmed : `v${trimmed}`;
}

export function AppVersionMenu() {
  const { t } = useTranslation('statusbar');
  const [open, setOpen] = useState(false);
  const [checking, setChecking] = useState(false);
  const [version, setVersion] = useState<string>(
    () =>
      readCachedAppUpdate()?.currentVersion?.trim() || readBundledAppVersion()
  );

  useEffect(() => {
    let cancelled = false;
    void getDesktopShell()
      .getAppVersion()
      .then((resolved) => {
        const next = resolved?.trim();
        if (!cancelled && next) {
          setVersion(next);
        }
      })
      .catch(() => undefined);

    const unsubscribe = subscribeAppUpdate((snapshot) => {
      const next = snapshot.currentVersion?.trim();
      if (next) {
        setVersion(next);
      }
    });

    return () => {
      cancelled = true;
      unsubscribe();
    };
  }, []);

  const displayVersion = formatVersionLabel(version);

  const handleCheckForUpdates = async () => {
    if (checking) return;
    setChecking(true);
    try {
      const snapshot = await checkAppUpdate({ force: true });
      const current = snapshot.currentVersion?.trim() || version;
      if (current) {
        setVersion(current);
      }
      if (snapshot.update) {
        dismissAppUpdateVersion(null);
        toast.success(
          t('versionMenu.updateFound', {
            version: snapshot.update.version,
          })
        );
      } else if (snapshot.checked && !snapshot.error) {
        toast.success(
          t('versionMenu.upToDate', {
            version: formatVersionLabel(current),
          })
        );
      } else {
        toast.error(
          t('versionMenu.checkFailed', {
            message: snapshot.error ?? t('versionMenu.unknownError'),
          })
        );
      }
      setOpen(false);
    } catch (error) {
      const message =
        error instanceof Error && error.message
          ? error.message
          : String(error || t('versionMenu.unknownError'));
      toast.error(t('versionMenu.checkFailed', { message }));
      setOpen(false);
    } finally {
      setChecking(false);
    }
  };

  const handleViewChangelog = () => {
    setOpen(false);
    void openExternalUrl(GITHUB_RELEASES_URL);
  };

  return (
    <DropdownMenu open={open} onOpenChange={setOpen}>
      <DropdownMenuTrigger asChild>
        <button
          type="button"
          data-testid="statusbar-app-version-trigger"
          aria-label={t('versionMenu.triggerAria', {
            version: displayVersion,
          })}
          onContextMenu={(event) => {
            event.preventDefault();
            setOpen(true);
          }}
          className="inline-flex h-6 items-center rounded-sm px-1.5 font-sans text-[11px] font-medium leading-none tracking-[0.01em] tabular-nums text-muted-foreground transition-colors hover:bg-[var(--surface-control-hover)] hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)] data-[state=open]:bg-[var(--surface-control-hover)] data-[state=open]:text-foreground"
        >
          {displayVersion}
        </button>
      </DropdownMenuTrigger>
      <DropdownMenuContent
        side="top"
        align="end"
        sideOffset={6}
        data-testid="statusbar-app-version-menu"
        className="min-w-[10.5rem]"
      >
        <DropdownMenuItem
          disabled={checking}
          data-testid="statusbar-version-check-updates"
          onSelect={(event) => {
            event.preventDefault();
            void handleCheckForUpdates();
          }}
        >
          <RefreshCw
            className={cn(
              'text-muted-foreground',
              checking && 'animate-spin'
            )}
            aria-hidden="true"
          />
          <span className="min-w-0 flex-1 truncate">
            {checking
              ? t('versionMenu.checkingUpdates')
              : t('versionMenu.checkForUpdates')}
          </span>
        </DropdownMenuItem>
        <DropdownMenuItem
          data-testid="statusbar-version-view-changelog"
          onSelect={handleViewChangelog}
        >
          <FileText className="text-muted-foreground" aria-hidden="true" />
          <span className="min-w-0 flex-1 truncate">
            {t('versionMenu.viewChangelog')}
          </span>
          <ExternalLink
            className="ml-auto !size-3 text-muted-foreground/70"
            aria-hidden="true"
          />
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
