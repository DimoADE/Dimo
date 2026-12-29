import { useQuery, useQueryClient } from '@tanstack/react-query';
import { safeDecodeURIComponent } from '@/lib/safeDecode';
import {
  AlertTriangle,
  ArrowLeft,
  ChevronDown,
  ChevronRight,
  ExternalLink,
  Loader2,
  Puzzle,
} from 'lucide-react';
import { useCallback, useEffect, useMemo, useState } from 'react';
import { useViews } from '@dimoai/plugin-sdk';
import { useTranslation } from 'react-i18next';
import { useNavigate, useParams, useSearchParams } from 'react-router-dom';

import { Button } from '@/components/ui/button';
import { toast } from '@/components/ui/toast';
import { AppSurfaceHost } from '@/components/plugins/AppSurfaceHost';
import { PluginBoundary } from '@/components/plugins/PluginBoundary';
import { syncMonorepoPluginRuntime } from '@/features/plugins/monorepoPluginBootstrap';
import {
  CORE_PLUGIN_PLANES,
  useCoreFoundationInventory,
  type CoreFoundationArtworkKey,
  type CorePluginRuntimeSnapshot,
} from '@/features/plugins/coreFoundationPlugins';
import {
  appSurfaceDescriptors,
  createBackendAppSurfaceTransport,
} from '@/lib/api/appSurfaceTransport';
import {
  type PluginContributionCatalog,
  type CatalogListing,
  type PluginControlItem,
  type PluginProductDetail,
} from '@/lib/api/plugins';
import { useBackendCapabilities, useBackendTransport } from '@/lib/transport';
import { PluginDetailLoading } from './PluginCatalogControls';
import { PluginInstallTrustDialog } from './PluginInstallTrustDialog';
import { usePluginInstallProgress } from './PluginInstallProgress';
import { findInstalledPluginForListing } from './marketplaceListing';
import { PluginConfigForm } from './PluginConfigForm';
import {
  PluginContentsView,
  PluginPackageTree,
  PluginReadmeView,
} from './PluginContentBrowser';
import { PluginInspectTabs, type PluginInspectTab } from './PluginDetailTabs';
import { PluginIdentityMeta } from './PluginIdentity';
import {
  CoreFoundationPluginIcon,
  PluginProductIcon,
} from './OfficialPluginIcon';
import {
  PluginTelemetrySidebar,
  formatPluginVersion,
} from './PluginAttributeBadges';
import {
  isOpenSourcePluginOrigin,
  officialContributionLabel,
  officialListingName,
  officialListingSummary,
  officialPluginName,
  officialPluginSummary,
} from './officialPlugins';
import {
  errorMessage,
  pluginDetailQueryKey,
  usePluginContributionCatalog,
  useProductPluginDetail,
} from './pluginQueries';
import { EmptyState } from '@/components/ui/empty-state';

import {
  activateInstalledPlugin,
  pluginsCatalogPath,
  replacePlugin,
  resolvePluginQuarantine,
  upsertPlugin,
  usePluginControl,
} from './ProductPlugins';

export function CoreFoundationInventoryView({ query }: { query: string }) {
  const { i18n } = useTranslation('settings');
  const navigate = useNavigate();
  const isZh = i18n.language.toLowerCase().startsWith('zh');
  const inventory = useCoreFoundationInventory();
  const [expandedIds, setExpandedIds] = useState<Set<string>>(() => new Set());

  const filtered = useMemo(() => {
    const needle = query.trim().toLocaleLowerCase();
    if (!needle) return inventory;
    return inventory.filter(({ descriptor }) =>
      [
        descriptor.id,
        descriptor.packageName,
        descriptor.titleZh,
        descriptor.titleEn,
        descriptor.summaryZh,
        descriptor.summaryEn,
        ...descriptor.provides,
        ...descriptor.parts.map((part) => part.moduleName),
      ]
        .join(' ')
        .toLocaleLowerCase()
        .includes(needle)
    );
  }, [inventory, query]);

  const toggleExpand = (id: string) => {
    setExpandedIds((current) => {
      const next = new Set(current);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  return (
    <div
      className="dsh-plugin-groups dsh-inventory-container"
      data-core-inventory
    >
      {CORE_PLUGIN_PLANES.map((plane) => {
        const items = filtered.filter(
          (entry) => entry.descriptor.plane === plane.id
        );
        if (items.length === 0) return null;
        return (
          <section
            key={plane.id}
            className="dsh-plugin-group dsh-inventory-plane"
            data-plane={plane.id}
          >
            <div className="dsh-plugin-group-head">
              <div className="dsh-inventory-plane-title-row">
                <h3 className="dsh-plugin-group-title">
                  {isZh ? plane.titleZh : plane.titleEn}
                </h3>
                <span className="dsh-inventory-count-pill">{items.length}</span>
              </div>
            </div>
            <div className="dsh-plugin-group-cards">
              {items.map((item) => (
                <CoreFoundationRow
                  key={item.descriptor.id}
                  snapshot={item}
                  isZh={isZh}
                  expanded={expandedIds.has(item.descriptor.id)}
                  onToggle={() => toggleExpand(item.descriptor.id)}
                  onOpenSettings={
                    item.descriptor.settingsPath
                      ? () => navigate(item.descriptor.settingsPath!)
                      : undefined
                  }
                />
              ))}
            </div>
          </section>
        );
      })}
    </div>
  );
}

function CoreFoundationRow({
  snapshot,
  isZh,
  expanded,
  onToggle,
  onOpenSettings,
}: {
  snapshot: CorePluginRuntimeSnapshot;
  isZh: boolean;
  expanded: boolean;
  onToggle: () => void;
  onOpenSettings?: () => void;
}) {
  const { t } = useTranslation('settings');
  const { descriptor, active, liveRegistrationCount } = snapshot;
  const title = isZh ? descriptor.titleZh : descriptor.titleEn;
  const summary = isZh ? descriptor.summaryZh : descriptor.summaryEn;
  return (
    <div
      className="dsh-core-item-wrap"
      data-core-plugin-id={descriptor.id}
      data-expanded={expanded ? 'true' : 'false'}
    >
      <div className="product-plugin-row dsh-plugin-card dsh-core-row">
        <button
          type="button"
          className="product-plugin-open"
          aria-expanded={expanded}
          onClick={onToggle}
        >
          <CoreFoundationPluginIcon
            artworkKey={descriptor.artworkKey as CoreFoundationArtworkKey}
            pluginId={descriptor.id}
          />
          <span className="product-plugin-row-copy">
            <span className="product-plugin-row-title">
              <strong>{title}</strong>
              <span className="product-plugin-version">
                v{descriptor.version}
              </span>
              <code className="dsh-package-chip">{descriptor.packageName}</code>
            </span>
            <span className="product-plugin-row-summary">{summary}</span>
          </span>
        </button>
        <span className="product-plugin-row-actions">
          <span
            className="dsh-state-badge"
            data-state={active ? 'done' : 'idle'}
          >
            <span
              className="dsh-state-dot"
              data-state={active ? 'done' : 'idle'}
            />
            {t('pluginsUi.core.running')}
          </span>
          <button
            type="button"
            className="dsh-core-expand-btn"
            aria-label={title}
            onClick={onToggle}
          >
            {expanded ? (
              <ChevronDown aria-hidden="true" />
            ) : (
              <ChevronRight aria-hidden="true" />
            )}
          </button>
        </span>
      </div>
      {expanded ? (
        <div className="dsh-inventory-card-details dsh-core-row-details">
          <dl className="dsh-card-facts">
            <div>
              <dt>{t('pluginsUi.core.entryId')}</dt>
              <dd>
                <code>{descriptor.id}</code>
              </dd>
            </div>
            <div>
              <dt>{t('pluginsUi.core.module')}</dt>
              <dd>
                <code>{descriptor.packageName}</code>
              </dd>
            </div>
            <div>
              <dt>{t('pluginsUi.core.provides')}</dt>
              <dd>
                <code>{descriptor.provides.join(', ')}</code>
              </dd>
            </div>
            <div>
              <dt>{t('pluginsUi.core.injects')}</dt>
              <dd>
                <code>
                  {descriptor.injects.length > 0
                    ? descriptor.injects.join(', ')
                    : t('pluginsUi.core.noInjects')}
                </code>
              </dd>
            </div>
            <div>
              <dt>{t('pluginsUi.core.activeRegistrations')}</dt>
              <dd>{liveRegistrationCount}</dd>
            </div>
          </dl>
          <div className="dsh-inventory-parts">
            <h5>
              {t('pluginsUi.core.decomposedParts', {
                count: descriptor.parts.length,
              })}
            </h5>
            <ul className="dsh-detail-rows">
              {descriptor.parts.map((part) => (
                <li key={part.id} className="dsh-detail-row" data-plugin-row>
                  <div className="dsh-row-main">
                    <div className="dsh-row-title-line">
                      <span className="dsh-row-id">
                        {isZh ? part.titleZh : part.titleEn}
                      </span>
                      <span className="dsh-status-tag">{part.kind}</span>
                    </div>
                    <code className="dsh-row-module">{part.moduleName}</code>
                    <span className="dsh-row-desc">
                      {isZh ? part.summaryZh : part.summaryEn}
                    </span>
                  </div>
                  <span className="dsh-row-state">
                    <span className="dsh-state-dot" data-state="done" />
                    <span>{t('pluginsUi.core.running')}</span>
                  </span>
                </li>
              ))}
            </ul>
          </div>
          {onOpenSettings ? (
            <div className="dsh-inventory-card-footer">
              <Button
                type="button"
                variant="outline"
                size="sm"
                onClick={onOpenSettings}
              >
                <ExternalLink aria-hidden="true" className="h-3.5 w-3.5" />
                {t('pluginsUi.core.openSettingsPanel')}
              </Button>
            </div>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

export function PluginDetailPage() {
  const { pluginId = '' } = useParams();
  const [searchParams] = useSearchParams();
  const decodedId = safeDecodeURIComponent(pluginId);
  const { t } = useTranslation('settings');
  const navigate = useNavigate();
  const transport = useBackendTransport();
  const { supports } = useBackendCapabilities();
  const queryClient = useQueryClient();
  const { api, plugins, setPlugins, loading } = usePluginControl();
  const plugin = plugins.find((candidate) => candidate.id === decodedId);
  const detailQuery = useProductPluginDetail(api, decodedId);
  const contributionsQuery = usePluginContributionCatalog(api);
  const initialTabParam = searchParams.get('tab');
  const initialTab: PluginInspectTab =
    initialTabParam === 'config' ||
    initialTabParam === 'contents' ||
    initialTabParam === 'tree'
      ? initialTabParam
      : 'readme';
  const [tab, setTab] = useState<PluginInspectTab>(initialTab);
  const [openedTabs, setOpenedTabs] = useState<Set<PluginInspectTab>>(
    () => new Set([initialTab])
  );
  const [recovering, setRecovering] = useState(false);
  const showTree = isOpenSourcePluginOrigin(plugin ?? {});
  const inspectTabs: PluginInspectTab[] = showTree
    ? ['readme', 'contents', 'tree', 'config']
    : ['readme', 'contents', 'config'];
  const detail = detailQuery.data ?? null;
  const contributions = contributionsQuery.data ?? null;
  const appSurfaceTransport = useMemo(
    () => createBackendAppSurfaceTransport(transport),
    [transport]
  );

  const handleRecover = useCallback(async () => {
    if (!plugin) return;
    const name = officialPluginName(plugin.id, plugin.name, t);
    setRecovering(true);
    try {
      const result = await activateInstalledPlugin(plugin, { api, supports });
      setPlugins((current) => replacePlugin(current, result.plugin));
      if (result.configureError) {
        toast.error(t('plugins.productEnableFailed', { name }), {
          description: errorMessage(result.configureError),
        });
        return;
      }
      toast.success(t('plugins.productEnabled', { name }));
    } catch (error) {
      toast.error(t('plugins.productEnableFailed', { name }), {
        description: errorMessage(error),
      });
    } finally {
      setRecovering(false);
    }
  }, [api, plugin, setPlugins, supports, t]);

  const openTab = (next: PluginInspectTab) => {
    setTab(next);
    setOpenedTabs((current) => {
      if (current.has(next)) return current;
      const nextTabs = new Set(current);
      nextTabs.add(next);
      return nextTabs;
    });
  };

  if (!plugin && !loading) {
    return (
      <main className="product-plugins-page">
        <Button variant="ghost" size="sm" onClick={() => navigate('/plugins')}>
          <ArrowLeft aria-hidden="true" className="h-3.5 w-3.5" />
          {t('plugins.backToPlugins')}
        </Button>
        <EmptyState
          className="min-h-[220px]"
          icon={<Puzzle />}
          title={t('plugins.productNotFound')}
        />
      </main>
    );
  }

  const quarantineState = plugin
    ? resolvePluginQuarantine(plugin)
    : { quarantined: false, reason: null };

  return (
    <main className="product-plugins-page product-plugin-detail-page dsh-detail-page">
      <div className="product-plugin-detail-nav">
        <Button variant="ghost" size="sm" onClick={() => navigate('/plugins')}>
          <ArrowLeft aria-hidden="true" className="h-3.5 w-3.5" />
          {t('plugins.backToPlugins')}
        </Button>
      </div>
      {plugin && detail ? (
        <>
          <header className="product-plugin-detail-header dsh-detail-header">
            <div className="product-plugin-detail-identity">
              <PluginProductIcon pluginId={plugin.id} />
              <div className="product-plugin-detail-copy">
                <div className="product-plugin-detail-title-row">
                  <h1>{officialPluginName(plugin.id, plugin.name, t)}</h1>
                  {quarantineState.quarantined ? (
                    <span
                      className="dsh-status-tag"
                      data-tone="danger"
                      data-plugin-quarantined-badge={plugin.id}
                    >
                      {t('plugins.statusQuarantined')}
                    </span>
                  ) : null}
                  <PluginIdentityMeta plugin={plugin} />
                </div>
                <code className="dsh-detail-package-id" data-plugin-name>
                  {plugin.id}
                </code>
                <p>
                  {officialPluginSummary(
                    plugin.id,
                    detail.summary ?? plugin.description,
                    t
                  )}
                </p>
              </div>
            </div>
          </header>

          {quarantineState.quarantined ? (
            <div
              role="alert"
              data-testid="plugin-quarantine-banner"
              className="mb-4 flex items-center justify-between gap-3 rounded-lg border border-destructive/40 bg-destructive/10 px-4 py-3 text-xs text-destructive"
            >
              <div className="flex min-w-0 items-start gap-2.5">
                <AlertTriangle
                  aria-hidden="true"
                  className="mt-0.5 h-4 w-4 shrink-0"
                />
                <div className="min-w-0 space-y-0.5">
                  <strong className="block font-medium">
                    {t('plugins.quarantinedBannerTitle')}
                  </strong>
                  {quarantineState.reason ? (
                    <p className="truncate text-destructive/90">
                      {quarantineState.reason}
                    </p>
                  ) : null}
                </div>
              </div>
              <Button
                type="button"
                size="sm"
                variant="outline"
                data-plugin-recover={plugin.id}
                disabled={
                  recovering ||
                  !supports('plugin.write') ||
                  !plugin.enableSupported
                }
                onClick={() => void handleRecover()}
              >
                {recovering ? (
                  <Loader2 className="animate-spin" aria-hidden="true" />
                ) : null}
                {t('plugins.recoverQuarantined')}
              </Button>
            </div>
          ) : null}

          <PluginInspectTabs
            value={tab}
            tabs={inspectTabs}
            onChange={openTab}
          />

          <div
            className="dsh-detail-split-layout"
            data-has-sidebar={showTree ? 'true' : 'false'}
          >
            <div className="dsh-detail-main-col">
              {tab === 'readme' ? (
                <>
                  <PluginReadmeView
                    pluginId={decodedId}
                    readme={detail.readme}
                  />
                  <PluginDetailDshSourceSection plugin={plugin} />
                </>
              ) : null}

              {tab === 'contents' ? (
                <PluginContentsView
                  contents={detail.contents}
                  pluginId={plugin.id}
                  owner={plugin.publisher}
                  plugin={plugin}
                  contributions={contributions?.items}
                />
              ) : null}

              {tab === 'tree' && showTree ? (
                <PluginPackageTree
                  contents={detail.contents}
                  pluginId={plugin.id}
                  owner={plugin.publisher}
                  sourceOrigin={plugin.sourceOrigin}
                />
              ) : null}

              {openedTabs.has('config') ? (
                <div
                  className="product-plugin-detail-body"
                  hidden={tab !== 'config'}
                >
                  <PluginDetailConfig
                    plugin={plugin}
                    pluginId={decodedId}
                    detail={detail}
                    contributions={contributions}
                    canSurface={supports('plugin.surface')}
                    transport={appSurfaceTransport}
                    onSaved={(updated) => {
                      queryClient.setQueryData(
                        pluginDetailQueryKey(decodedId),
                        updated
                      );
                    }}
                  />
                </div>
              ) : null}
            </div>
            {showTree ? (
              <PluginTelemetrySidebar
                pluginId={plugin.id}
                owner={plugin.publisher}
                version={plugin.version}
                sourceOrigin={plugin.sourceOrigin}
              />
            ) : null}
          </div>
        </>
      ) : (
        <PluginDetailLoading />
      )}
    </main>
  );
}

function PluginDetailDshSourceSection({
  plugin,
}: {
  plugin: PluginControlItem;
}) {
  const { t } = useTranslation('settings');
  const sourceValue =
    plugin.sourceOrigin ??
    plugin.sourcePath ??
    t(`plugins.sourceKind.${plugin.sourceKind}`, {
      defaultValue: plugin.sourceKind,
    });
  return (
    <section className="dsh-detail-section" data-plugin-source>
      <div className="dsh-section-head">
        <h4 className="dsh-section-title">{t('plugins.sourceSectionTitle')}</h4>
      </div>
      <dl className="dsh-detail-facts">
        <div>
          <dt>{t('plugins.packageIdLabel')}</dt>
          <dd>
            <code>{plugin.id}</code>
          </dd>
        </div>
        <div>
          <dt>{t('plugins.currentVersionLabel')}</dt>
          <dd>{plugin.version}</dd>
        </div>
        <div>
          <dt>{t('plugins.publisherLabel')}</dt>
          <dd>{plugin.publisher ?? 'dimo'}</dd>
        </div>
        <div>
          <dt>{t('plugins.codeSourceLabel')}</dt>
          <dd>
            <code>{sourceValue}</code>
          </dd>
        </div>
      </dl>
    </section>
  );
}

function PluginDetailConfig({
  plugin,
  pluginId,
  detail,
  contributions,
  canSurface,
  transport,
  onSaved,
}: {
  plugin: PluginControlItem;
  pluginId: string;
  detail: PluginProductDetail;
  contributions: PluginContributionCatalog | null;
  canSurface: boolean;
  transport: ReturnType<typeof createBackendAppSurfaceTransport>;
  onSaved: (detail: PluginProductDetail) => void;
}) {
  const { t } = useTranslation('settings');
  const allViews = useViews();
  useEffect(() => {
    if (!plugin?.enabled) return;
    void syncMonorepoPluginRuntime(pluginId, true).catch(() => undefined);
  }, [plugin?.enabled, pluginId]);

  const pluginSettingsViews = useMemo(
    () =>
      allViews.filter(
        (view) => view.pluginId === pluginId && view.slot === 'plugin.settings'
      ),
    [allViews, pluginId]
  );

  const surfaces = plugin
    ? appSurfaceDescriptors(plugin, contributions?.items ?? [])
    : [];
  if (canSurface && surfaces.length > 0) {
    return (
      <div className="product-plugin-config-surfaces">
        {surfaces.map((surface) => (
          <AppSurfaceHost
            key={`${surface.surfaceId}:${surface.generation}`}
            descriptor={surface}
            enabled={plugin.enabled}
            transport={transport}
          />
        ))}
      </div>
    );
  }
  return (
    <div className="space-y-4">
      {pluginSettingsViews.map((view) => {
        const ViewComponent = view.component;
        if (!ViewComponent) return null;
        return (
          <section
            key={view.id}
            className="settings-surface rounded-lg border border-border/60 p-4 text-foreground"
            data-testid={`plugin-settings-view-${view.id}`}
          >
            {view.title ? (
              <h4 className="mb-3 text-sm font-medium text-foreground">
                {officialContributionLabel(pluginId, view.id, view.title, t)}
              </h4>
            ) : null}
            <PluginBoundary pluginId={pluginId} slot="plugin.settings">
              <ViewComponent pluginId={pluginId} viewId={view.id} />
            </PluginBoundary>
          </section>
        );
      })}
      <PluginConfigForm pluginId={pluginId} detail={detail} onSaved={onSaved} />
    </div>
  );
}

export function MarketplacePluginDetailPage() {
  const { owner = '', pluginName = '' } = useParams();
  const decodedOwner = safeDecodeURIComponent(owner);
  const decodedName = safeDecodeURIComponent(pluginName);
  const { t } = useTranslation('settings');
  const navigate = useNavigate();
  const { supports } = useBackendCapabilities();
  const { api, plugins, setPlugins, refresh } = usePluginControl();
  const canInstall = supports('plugin.write');
  const [pendingListing, setPendingListing] = useState<CatalogListing | null>(
    null
  );
  const [installing, setInstalling] = useState(false);
  const [tab, setTab] = useState<PluginInspectTab>('readme');
  const query = useQuery({
    queryKey: ['plugin-marketplace-listing', decodedOwner, decodedName],
    queryFn: () => api.marketplaceListing(decodedOwner, decodedName),
    enabled: Boolean(decodedOwner && decodedName),
    retry: false,
  });
  const market = query.data ?? null;
  const installed = findInstalledPluginForListing(
    {
      owner: decodedOwner,
      pluginName: decodedName,
      offlinePluginId: market?.listing.offlinePluginId,
    },
    plugins
  );

  const {
    progress: installProgress,
    begin: beginInstallProgress,
    advance: advanceInstallProgress,
    reset: resetInstallProgress,
  } = usePluginInstallProgress(installing);

  const confirmInstall = async () => {
    if (!pendingListing || installing) return;
    const listing = pendingListing;
    const name = officialListingName(listing, t);
    setInstalling(true);
    beginInstallProgress('downloading', 10);
    try {
      const imported = await api.marketplaceInstall(
        listing.owner,
        listing.pluginName,
        listing.tag,
        installed ? 'replace' : 'reject'
      );
      advanceInstallProgress('activating', 92);
      setPlugins((current) => upsertPlugin(current, imported));
      await refresh(false);
      try {
        const { plugin: activated } = await activateInstalledPlugin(imported, {
          api,
          supports,
        });
        setPlugins((current) => upsertPlugin(current, activated));
      } catch (error) {
        toast.error(t('plugins.productEnableFailed', { name }), {
          description: errorMessage(error),
        });
      }
      advanceInstallProgress('completed', 100);
      toast.success(t('plugins.productInstalled', { name }));
      navigate(`/plugins/${encodeURIComponent(imported.id)}`);
    } catch (error) {
      toast.error(t('plugins.productImportFailed'), {
        description: errorMessage(error),
      });
    } finally {
      setInstalling(false);
      setPendingListing(null);
      resetInstallProgress();
    }
  };

  if (query.isError) {
    return (
      <main className="product-plugins-page">
        <Button
          variant="ghost"
          size="sm"
          onClick={() => navigate(pluginsCatalogPath('marketplace'))}
        >
          <ArrowLeft aria-hidden="true" className="h-3.5 w-3.5" />
          {t('plugins.backToPlugins')}
        </Button>
        <EmptyState
          className="min-h-[220px]"
          icon={<Puzzle />}
          title={t('plugins.productNotFound')}
        />
      </main>
    );
  }

  if (!market) {
    return (
      <main className="product-plugins-page product-plugin-detail-page">
        <PluginDetailLoading />
      </main>
    );
  }

  const showTree = isOpenSourcePluginOrigin(market.listing);
  const inspectTabs: PluginInspectTab[] = showTree
    ? ['readme', 'contents', 'tree']
    : ['readme', 'contents'];
  const pluginId = market.listing.offlinePluginId ?? market.listing.pluginName;

  return (
    <main className="product-plugins-page product-plugin-detail-page dsh-detail-page">
      <div className="product-plugin-detail-nav">
        <Button
          variant="ghost"
          size="sm"
          onClick={() => navigate(pluginsCatalogPath('marketplace'))}
        >
          <ArrowLeft aria-hidden="true" className="h-3.5 w-3.5" />
          {t('plugins.backToPlugins')}
        </Button>
      </div>
      <header className="product-plugin-detail-header dsh-detail-header">
        <div className="product-plugin-detail-identity">
          <PluginProductIcon pluginId={pluginId} />
          <div className="product-plugin-detail-copy">
            <div className="product-plugin-detail-title-row">
              <h1>{officialListingName(market.listing, t)}</h1>
              <span className="product-plugin-version">
                {formatPluginVersion(
                  market.listing.version,
                  market.listing.tag
                )}
              </span>
            </div>
            <p>{officialListingSummary(market.listing, t)}</p>
          </div>
        </div>
        {installed ? (
          <span className="product-plugin-installed">
            {t('plugins.installedStatus')}
          </span>
        ) : canInstall ? (
          <Button
            type="button"
            disabled={installing}
            onClick={() => setPendingListing(market.listing)}
          >
            {installing ? t('plugins.installingPlugin') : t('plugins.install')}
          </Button>
        ) : null}
      </header>
      <PluginInspectTabs value={tab} tabs={inspectTabs} onChange={setTab} />
      <div
        className="dsh-detail-split-layout"
        data-has-sidebar={showTree ? 'true' : 'false'}
      >
        <div className="dsh-detail-main-col">
          {tab === 'readme' ? (
            <PluginReadmeView pluginId={pluginId} readme={market.readme} />
          ) : null}
          {tab === 'contents' ? (
            <PluginContentsView
              contents={market.contents}
              pluginId={pluginId}
              owner={market.listing.owner}
              plugin={installed}
              listing={market.listing}
              preferOfficialCatalog
            />
          ) : null}
          {tab === 'tree' && showTree ? (
            <PluginPackageTree
              contents={market.contents}
              pluginId={pluginId}
              owner={market.listing.owner}
              homepage={market.listing.homepage}
              repo={market.listing.repo}
            />
          ) : null}
        </div>
        {showTree ? (
          <PluginTelemetrySidebar
            pluginId={pluginId}
            owner={market.listing.owner}
            version={market.listing.version}
            tag={market.listing.tag}
            homepage={market.listing.homepage}
            repo={market.listing.repo}
            stars={market.listing.stars}
          />
        ) : null}
      </div>
      <PluginInstallTrustDialog
        listing={pendingListing}
        installing={installing}
        progress={installProgress}
        onCancel={() => {
          if (!installing) setPendingListing(null);
        }}
        onConfirm={() => void confirmInstall()}
      />
    </main>
  );
}
