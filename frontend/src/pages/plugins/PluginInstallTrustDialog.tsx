import { Loader2, ShieldAlert } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import type { TFunction } from 'i18next';

import { Button } from '@/components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import type { CatalogListing } from '@/lib/api/plugins';
import {
  LEGACY_SITE_HOST,
  getMarketplaceHost,
  getSiteHost,
} from '@/lib/branding';
import { officialListingName } from './officialPlugins';
import {
  PluginInstallProgressBar,
  type PluginInstallProgress,
} from './PluginInstallProgress';

export function listingSourceLabel(
  listing: CatalogListing,
  t: TFunction<'settings'>
) {
  const kind = (listing.sourceKind ?? '').toLowerCase();
  if (kind === 'official' || kind === 'offline') {
    return t('plugins.installPreviewSourceOfficial');
  }
  if (kind === 'snapshot' || kind === 'archive' || kind === 'upload') {
    return t('plugins.installPreviewSourceLocal');
  }
  const origin = `${listing.repo ?? ''}\n${listing.homepage ?? ''}`;
  const github = origin.match(/github\.com\/([^/\s]+\/[^/\s]+)/i);
  if (kind === 'github' || github) {
    return github
      ? `GitHub ${github[1].replace(/\.git$/, '')}`
      : t('plugins.installPreviewSourceGithub');
  }
  const raw = listing.homepage || listing.downloadUrl || '';
  const rawLower = raw.toLowerCase();
  const marketplaceHost = getMarketplaceHost();
  const siteHost = getSiteHost();
  if (
    rawLower.includes('marketplace') ||
    (marketplaceHost && rawLower.includes(marketplaceHost)) ||
    (siteHost && rawLower.includes(siteHost)) ||
    rawLower.includes(LEGACY_SITE_HOST)
  ) {
    return t('plugins.installPreviewSourceOfficial');
  }
  if (
    raw.startsWith('/') ||
    raw.startsWith('file:') ||
    /^[A-Za-z]:[\\/]/.test(raw)
  ) {
    return t('plugins.installPreviewSourceLocal');
  }
  try {
    return new URL(raw).host;
  } catch {
    return raw || t('plugins.installPreviewSourceLocal');
  }
}

export function PluginInstallTrustDialog({
  listing,
  installing = false,
  progress = null,
  onCancel,
  onConfirm,
}: {
  listing: CatalogListing | null;
  installing?: boolean;
  progress?: PluginInstallProgress | null;
  onCancel: () => void;
  onConfirm: () => void;
}) {
  const { t } = useTranslation(['settings', 'common']);
  const name = listing ? officialListingName(listing, t) : '';
  const source = listing ? listingSourceLabel(listing, t) : '';

  return (
    <Dialog
      open={Boolean(listing)}
      className="product-plugin-trust-dialog !max-w-[22rem]"
      onOpenChange={(open) => {
        if (!open && !installing) onCancel();
      }}
    >
      <DialogContent>
        <DialogHeader>
          <DialogTitle>
            {t(
              installing
                ? 'plugins.installingPluginTitle'
                : 'plugins.installPreviewTitle'
            )}
          </DialogTitle>
          <DialogDescription className="sr-only">
            {t('plugins.fullTrustConfirm')}
          </DialogDescription>
        </DialogHeader>
        {listing ? (
          <div className="product-plugin-trust">
            <div className="product-plugin-trust-identity">
              <p className="product-plugin-trust-name">{name}</p>
              <dl className="product-plugin-trust-source">
                <div>
                  <dt>{t('plugins.installPreviewSourceLabel')}</dt>
                  <dd>{source}</dd>
                </div>
              </dl>
            </div>
            {installing ? (
              <PluginInstallProgressBar progress={progress} />
            ) : (
              <div className="product-plugin-trust-callout" role="note">
                <ShieldAlert aria-hidden="true" />
                <div>
                  <strong>{t('plugins.installPreviewPermissionLabel')}</strong>
                  <p>{t('plugins.fullTrustConfirm')}</p>
                </div>
              </div>
            )}
          </div>
        ) : null}
        <DialogFooter>
          <Button
            type="button"
            variant="outline"
            disabled={installing}
            onClick={onCancel}
          >
            {t('common:cancel')}
          </Button>
          <Button type="button" disabled={installing} onClick={onConfirm}>
            {installing ? (
              <>
                <Loader2
                  className="h-3.5 w-3.5 animate-spin"
                  aria-hidden="true"
                />
                {t('plugins.installingStatus')}
              </>
            ) : (
              t('plugins.install')
            )}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
