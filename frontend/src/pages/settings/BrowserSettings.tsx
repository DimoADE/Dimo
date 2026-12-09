import { useCallback, useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Globe, Plus, RefreshCw, Trash2 } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Switch } from '@/components/ui/switch';
import { toast } from '@/components/ui/toast';
import {
  clearBrowserProfile,
  clearOriginGrants,
  createBrowserProfile,
  dispatchHostBrowser,
  loadBrowserPrefs,
  removeBrowserProfile,
  updateBrowserPrefs,
  useBrowserPrefs,
  validateHostRulePattern,
  type BrowserGrantLevel,
  type BrowserProfileRecord,
  type EvalApprovalMode,
  type HostRuleAction,
} from '@/features/host-browser/browserPrefsStore';
import {
  BrowserUserDataImport,
  type ProfileUserDataSummary,
} from './BrowserUserDataImport';

interface BrowserTabItem {
  tabId: string;
  url: string;
  title?: string;
  loading?: boolean;
  profileId?: string;
  grant?: {
    level: BrowserGrantLevel;
  } | null;
}

export function BrowserSettings() {
  const { t } = useTranslation('settings');
  const { settings, capabilities } = useBrowserPrefs();

  const [tabs, setTabs] = useState<BrowserTabItem[]>([]);
  const [tabsLoading, setTabsLoading] = useState(false);
  const [rulePattern, setRulePattern] = useState('');
  const [ruleAction, setRuleAction] = useState<HostRuleAction>('builtin');
  const [ruleError, setRuleError] = useState<string | null>(null);
  const [newProfileName, setNewProfileName] = useState('');
  const [profileBusy, setProfileBusy] = useState(false);
  const [confirmClearId, setConfirmClearId] = useState<string | null>(null);
  const [summaries, setSummaries] = useState<
    Record<string, ProfileUserDataSummary>
  >({});

  const refreshTabs = useCallback(async () => {
    setTabsLoading(true);
    try {
      const res = await dispatchHostBrowser<{ tabs?: BrowserTabItem[] }>(
        'tab.list',
        {}
      );
      setTabs(Array.isArray(res?.tabs) ? res.tabs : []);
    } catch {
      setTabs([]);
    } finally {
      setTabsLoading(false);
    }
  }, []);

  const refreshSummaries = useCallback(async () => {
    try {
      const res = await dispatchHostBrowser<{
        summaries?: ProfileUserDataSummary[];
      }>('userdata.summary.all', {});
      const map: Record<string, ProfileUserDataSummary> = {};
      for (const item of res?.summaries ?? []) {
        if (item?.profileId) map[item.profileId] = item;
      }
      setSummaries(map);
    } catch {
      /* ignore when backend userdata unavailable */
    }
  }, []);

  useEffect(() => {
    void loadBrowserPrefs(null, { force: true });
    void refreshTabs();
    void refreshSummaries();
  }, [refreshSummaries, refreshTabs]);

  const defaultLinkOpener: 'builtin' | 'system' =
    settings.defaultTarget.transcript === 'system' ? 'system' : 'builtin';

  const handleDefaultLinkOpenerChange = (next: 'builtin' | 'system') => {
    void updateBrowserPrefs({
      defaultTarget: {
        transcript: next,
        toolCard: next,
        terminal: next,
        editor: next,
        notification: next,
      },
    });
  };

  const handleAddRule = () => {
    const trimmed = rulePattern.trim();
    const err = validateHostRulePattern(trimmed);
    if (err) {
      setRuleError(t(`browser.rules.errors.${err}`));
      return;
    }
    const exists = settings.hostRules.some(
      (r) =>
        r.pattern.toLowerCase() === trimmed.toLowerCase() &&
        r.action === ruleAction
    );
    if (exists) {
      setRuleError(t('browser.rules.errors.duplicate'));
      return;
    }
    setRuleError(null);
    setRulePattern('');
    void updateBrowserPrefs({
      hostRules: [...settings.hostRules, { pattern: trimmed, action: ruleAction }],
    });
  };

  const handleRemoveRule = (index: number) => {
    const next = settings.hostRules.filter((_, idx) => idx !== index);
    void updateBrowserPrefs({ hostRules: next });
  };

  const handleSetTabGrant = async (tabId: string, level: BrowserGrantLevel) => {
    try {
      await dispatchHostBrowser('grant.set', { tabId, level });
      await refreshTabs();
    } catch (error) {
      toast.error(
        error instanceof Error
          ? error.message
          : t('browser.tabs.grantUpdateFailed')
      );
    }
  };

  const ruleActionLabel = (action: HostRuleAction): string => {
    if (action === 'block') return t('browser.rules.actionBlock');
    if (action === 'system') return t('browser.rules.actionSystem');
    return t('browser.rules.actionBuiltin');
  };

  const handleCreateProfile = async () => {
    const trimmed = newProfileName.trim();
    if (!trimmed || trimmed.length > 36) {
      toast.error(t('browser.profiles.invalidName'));
      return;
    }
    setProfileBusy(true);
    try {
      await createBrowserProfile(trimmed);
      setNewProfileName('');
      toast.success(t('browser.profiles.created', { name: trimmed }));
      await refreshSummaries();
    } catch (error) {
      toast.error(
        error instanceof Error
          ? error.message
          : t('browser.profiles.actionFailed')
      );
    } finally {
      setProfileBusy(false);
    }
  };

  const handleClearProfile = async (profile: BrowserProfileRecord) => {
    setProfileBusy(true);
    try {
      await clearBrowserProfile(profile.id);
      setConfirmClearId(null);
      toast.success(t('browser.profiles.cleared', { name: profile.label }));
      await refreshTabs();
      await refreshSummaries();
    } catch (error) {
      toast.error(
        error instanceof Error
          ? error.message
          : t('browser.profiles.actionFailed')
      );
    } finally {
      setProfileBusy(false);
    }
  };

  const handleRemoveProfile = async (profile: BrowserProfileRecord) => {
    setProfileBusy(true);
    try {
      await removeBrowserProfile(profile.id);
      toast.success(t('browser.profiles.removed', { name: profile.label }));
      await refreshSummaries();
    } catch (error) {
      toast.error(
        error instanceof Error
          ? error.message
          : t('browser.profiles.actionFailed')
      );
    } finally {
      setProfileBusy(false);
    }
  };

  const profileOptions = useMemo(
    () =>
      settings.profiles.map((p) => ({
        id: p.id,
        label:
          p.id === 'default' && (!p.label || p.label === 'Default')
            ? t('browser.profiles.defaultBadge')
            : p.label,
      })),
    [settings.profiles, t]
  );

  const originGrantsCount = Object.keys(settings.originGrants ?? {}).length;
  const managedRules = capabilities?.policy?.managedRules ?? [];

  return (
    <div
      className="mx-auto max-w-3xl space-y-6 pb-10"
      data-testid="native-browser-settings"
    >
      {/* Basic Settings */}
      <section className="space-y-3 rounded-xl border border-border/70 bg-card/50 p-4">
        <div className="flex items-center gap-2">
          <Globe className="h-4 w-4 text-muted-foreground" />
          <h2 className="text-sm font-semibold text-foreground">
            {t('browser.runtime.title')}
          </h2>
        </div>

        <div className="flex flex-wrap items-center justify-between gap-3 py-1">
          <div className="min-w-0 flex-1">
            <div className="text-xs font-medium text-foreground">
              {t('browser.runtime.defaultLinkTarget')}
            </div>
            <p className="text-xs text-muted-foreground">
              {t('browser.runtime.defaultLinkTargetHint')}
            </p>
          </div>
          <select
            aria-label={t('browser.runtime.defaultLinkTarget')}
            value={defaultLinkOpener}
            onChange={(e) =>
              handleDefaultLinkOpenerChange(
                e.target.value === 'system' ? 'system' : 'builtin'
              )
            }
            className="raised-control h-8 rounded-md border border-border bg-background px-2.5 text-xs text-foreground"
          >
            <option value="builtin">
              {t('browser.runtime.defaultLinkBuiltin')}
            </option>
            <option value="system">
              {t('browser.runtime.defaultLinkSystem')}
            </option>
          </select>
        </div>

        <div className="flex items-center justify-between gap-3 border-t border-border/50 pt-3">
          <div className="min-w-0 flex-1">
            <div className="text-xs font-medium text-foreground">
              {t('browser.runtime.devtools')}
            </div>
          </div>
          <Switch
            checked={settings.devtools}
            onCheckedChange={(checked) =>
              void updateBrowserPrefs({ devtools: checked })
            }
          />
        </div>

        <div className="flex items-center justify-between gap-3 border-t border-border/50 pt-3">
          <div className="min-w-0 flex-1">
            <div className="text-xs font-medium text-foreground">
              {t('browser.runtime.suspendBackgroundTabs')}
            </div>
            <p className="text-xs text-muted-foreground">
              {t('browser.runtime.suspendBackgroundTabsHint')}
            </p>
          </div>
          <Switch
            checked={settings.suspendBackgroundTabs}
            onCheckedChange={(checked) =>
              void updateBrowserPrefs({ suspendBackgroundTabs: checked })
            }
          />
        </div>

        <div className="flex items-center justify-between gap-3 border-t border-border/50 pt-3">
          <div className="min-w-0 flex-1">
            <div className="text-xs font-medium text-foreground">
              {t('browser.runtime.signInUserAgent')}
            </div>
            <p className="text-xs text-muted-foreground">
              {t('browser.runtime.signInUserAgentHint')}
            </p>
          </div>
          <Switch
            checked={settings.signInUserAgent}
            onCheckedChange={(checked) =>
              void updateBrowserPrefs({ signInUserAgent: checked })
            }
          />
        </div>

        {capabilities?.downloadsDir ? (
          <div className="flex items-center justify-between gap-3 border-t border-border/50 pt-3 text-xs">
            <span className="text-muted-foreground">
              {t('browser.runtime.downloadsDir')}
            </span>
            <code className="truncate rounded bg-muted px-1.5 py-0.5 text-[11px] text-foreground">
              {capabilities.downloadsDir}
            </code>
          </div>
        ) : null}
      </section>

      {/* Agent Browser Control (MCP) */}
      <section className="space-y-3 rounded-xl border border-border/70 bg-card/50 p-4">
        <div>
          <h2 className="text-sm font-semibold text-foreground">
            {t('browser.agent.title')}
          </h2>
          <p className="mt-0.5 text-xs text-muted-foreground">
            {t('browser.agent.description')}
          </p>
        </div>

        <div className="flex items-center justify-between gap-3 py-1">
          <div className="min-w-0 flex-1">
            <div className="text-xs font-medium text-foreground">
              {t('browser.agent.toolsEnabled')}
            </div>
            <p className="text-xs text-muted-foreground">
              {t('browser.agent.toolsEnabledHint')}
            </p>
          </div>
          <Switch
            checked={settings.toolsEnabled}
            onCheckedChange={(checked) =>
              void updateBrowserPrefs({ toolsEnabled: checked })
            }
          />
        </div>

        <div className="flex flex-wrap items-center justify-between gap-3 border-t border-border/50 pt-3">
          <div className="min-w-0 flex-1">
            <div className="text-xs font-medium text-foreground">
              {t('browser.agent.defaultGrant')}
            </div>
            <p className="text-xs text-muted-foreground">
              {t('browser.agent.defaultGrantHint')}
            </p>
          </div>
          <select
            aria-label={t('browser.agent.defaultGrant')}
            value={settings.defaultGrant}
            onChange={(e) =>
              void updateBrowserPrefs({
                defaultGrant: e.target.value as BrowserGrantLevel,
              })
            }
            className="raised-control h-8 rounded-md border border-border bg-background px-2.5 text-xs text-foreground"
          >
            <option value="control">{t('browser.agent.grantControl')}</option>
            <option value="read">{t('browser.agent.grantRead')}</option>
            <option value="none">{t('browser.agent.grantNone')}</option>
          </select>
        </div>

        <div className="flex items-center justify-between gap-3 border-t border-border/50 pt-3">
          <div className="min-w-0 flex-1">
            <div className="text-xs font-medium text-foreground">
              {t('browser.agent.evalEnabled')}
            </div>
            <p className="text-xs text-muted-foreground">
              {t('browser.agent.evalEnabledHint')}
            </p>
          </div>
          <Switch
            checked={settings.evalEnabled}
            disabled={!settings.toolsEnabled}
            onCheckedChange={(checked) =>
              void updateBrowserPrefs({ evalEnabled: checked })
            }
          />
        </div>

        <div className="flex flex-wrap items-center justify-between gap-3 border-t border-border/50 pt-3">
          <div className="min-w-0 flex-1">
            <div className="text-xs font-medium text-foreground">
              {t('browser.agent.evalApproval')}
            </div>
          </div>
          <select
            aria-label={t('browser.agent.evalApproval')}
            value={settings.evalApproval}
            disabled={!settings.toolsEnabled || !settings.evalEnabled}
            onChange={(e) =>
              void updateBrowserPrefs({
                evalApproval: e.target.value as EvalApprovalMode,
              })
            }
            className="raised-control h-8 rounded-md border border-border bg-background px-2.5 text-xs text-foreground disabled:opacity-50"
          >
            <option value="ask">{t('browser.agent.evalApprovalAsk')}</option>
            <option value="silent">
              {t('browser.agent.evalApprovalSilent')}
            </option>
          </select>
        </div>

        {originGrantsCount > 0 ? (
          <div className="flex items-center justify-between gap-3 border-t border-border/50 pt-3 text-xs">
            <span className="tabular-nums text-muted-foreground">
              {t('browser.agent.rememberedOriginsCount', {
                count: originGrantsCount,
              })}
            </span>
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={() => {
                void clearOriginGrants().then(() => {
                  toast.success(t('browser.agent.originsCleared'));
                });
              }}
            >
              {t('browser.agent.clearOrigins')}
            </Button>
          </div>
        ) : null}

        {/* Active Tabs Quick Grant Table */}
        <div className="space-y-2 border-t border-border/50 pt-3">
          <div className="flex items-center justify-between">
            <span className="text-xs font-medium text-foreground tabular-nums">
              {t('nav.browser')} ({tabs.length})
            </span>
            <Button
              type="button"
              variant="ghost"
              size="sm"
              disabled={tabsLoading}
              onClick={() => void refreshTabs()}
            >
              <RefreshCw
                className={`mr-1 h-3 w-3 ${tabsLoading ? 'animate-spin' : ''}`}
              />
              {t('browser.tabs.refresh')}
            </Button>
          </div>
          {tabs.length > 0 ? (
            <div className="divide-y divide-border/50 rounded-lg border border-border/60">
              {tabs.map((tab) => (
                <div
                  key={tab.tabId}
                  className="flex items-center justify-between gap-2 px-3 py-2 text-xs"
                >
                  <div className="min-w-0 flex-1">
                    <div className="truncate font-medium text-foreground">
                      {tab.title || tab.url}
                    </div>
                    <div className="truncate text-[11px] text-muted-foreground">
                      {tab.url}
                    </div>
                  </div>
                  <select
                    aria-label={t('browser.tabs.grantAria', {
                      tabId: tab.tabId,
                    })}
                    value={tab.grant?.level ?? 'none'}
                    onChange={(e) =>
                      void handleSetTabGrant(
                        tab.tabId,
                        e.target.value as BrowserGrantLevel
                      )
                    }
                    className="raised-control h-7 rounded border border-border bg-background px-2 text-xs text-foreground"
                  >
                    <option value="control">
                      {t('browser.agent.grantControl')}
                    </option>
                    <option value="read">{t('browser.agent.grantRead')}</option>
                    <option value="none">{t('browser.agent.grantNone')}</option>
                  </select>
                </div>
              ))}
            </div>
          ) : null}
        </div>
      </section>

      {/* Site Rules */}
      <section className="space-y-3 rounded-xl border border-border/70 bg-card/50 p-4">
        <div>
          <h2 className="text-sm font-semibold text-foreground">
            {t('browser.rules.title')}
          </h2>
          <p className="mt-0.5 text-xs text-muted-foreground">
            {t('browser.rules.description')}
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <Input
            value={rulePattern}
            onChange={(e) => {
              setRulePattern(e.target.value);
              if (ruleError) setRuleError(null);
            }}
            onKeyDown={(e) => {
              if (e.key === 'Enter') handleAddRule();
            }}
            placeholder={t('browser.rules.patternPlaceholder')}
            className="h-8 min-w-[200px] flex-1 text-xs"
          />
          <select
            aria-label={t('browser.rules.title')}
            value={ruleAction}
            onChange={(e) => setRuleAction(e.target.value as HostRuleAction)}
            className="raised-control h-8 rounded-md border border-border bg-background px-2.5 text-xs text-foreground"
          >
            <option value="builtin">{t('browser.rules.actionBuiltin')}</option>
            <option value="system">{t('browser.rules.actionSystem')}</option>
            <option value="block">{t('browser.rules.actionBlock')}</option>
          </select>
          <Button type="button" size="sm" onClick={handleAddRule}>
            <Plus className="mr-1 h-3.5 w-3.5" />
            {t('browser.rules.addRule')}
          </Button>
        </div>

        {ruleError ? (
          <p className="text-xs text-destructive">{ruleError}</p>
        ) : null}

        {managedRules.length > 0 ? (
          <div className="space-y-1">
            <div className="text-[11px] font-medium text-muted-foreground">
              {t('browser.rules.policyManaged')}
            </div>
            <div className="divide-y divide-border/50 rounded-lg border border-border/60 bg-muted/20">
              {managedRules.map((rule, idx) => (
                <div
                  key={`managed-${rule.pattern}-${idx}`}
                  className="flex items-center justify-between gap-2 px-3 py-1.5 text-xs"
                >
                  <code className="text-foreground">{rule.pattern}</code>
                  <span className="text-muted-foreground">
                    {ruleActionLabel(rule.action)}
                  </span>
                </div>
              ))}
            </div>
          </div>
        ) : null}

        {settings.hostRules.length === 0 ? (
          <p className="text-xs text-muted-foreground">
            {t('browser.rules.empty')}
          </p>
        ) : (
          <div className="divide-y divide-border/50 rounded-lg border border-border/60">
            {settings.hostRules.map((rule, idx) => (
              <div
                key={`${rule.pattern}-${rule.action}-${idx}`}
                className="flex items-center justify-between gap-2 px-3 py-1.5 text-xs"
              >
                <div className="flex min-w-0 items-center gap-2">
                  <code className="truncate text-foreground">
                    {rule.pattern}
                  </code>
                  <span className="rounded bg-muted px-1.5 py-0.5 text-[11px] text-muted-foreground">
                    {ruleActionLabel(rule.action)}
                  </span>
                </div>
                <Button
                  type="button"
                  variant="ghost"
                  size="icon"
                  aria-label={t('browser.rules.removeRule')}
                  onClick={() => handleRemoveRule(idx)}
                  className="h-7 w-7 text-muted-foreground hover:text-destructive"
                >
                  <Trash2 className="h-3.5 w-3.5" />
                </Button>
              </div>
            ))}
          </div>
        )}
      </section>

      {/* Browser Profiles & User Data Import */}
      <section className="space-y-3 rounded-xl border border-border/70 bg-card/50 p-4">
        <div>
          <h2 className="text-sm font-semibold text-foreground">
            {t('browser.profiles.title')}
          </h2>
          <p className="mt-0.5 text-xs text-muted-foreground">
            {t('browser.profiles.description')}
          </p>
        </div>

        <div className="flex flex-wrap items-center justify-between gap-3">
          <span className="text-xs font-medium text-foreground">
            {t('browser.profiles.newTabProfile')}
          </span>
          <select
            aria-label={t('browser.profiles.newTabProfile')}
            value={settings.newTabProfile}
            onChange={(e) =>
              void updateBrowserPrefs({ newTabProfile: e.target.value })
            }
            className="raised-control h-8 rounded-md border border-border bg-background px-2.5 text-xs text-foreground"
          >
            {profileOptions.map((p) => (
              <option key={p.id} value={p.id}>
                {p.label}
              </option>
            ))}
            <option value="ephemeral">
              {t('browser.profiles.ephemeralName')}
            </option>
          </select>
        </div>

        <div className="divide-y divide-border/50 rounded-lg border border-border/60">
          {settings.profiles.map((profile) => {
            const displayLabel =
              profile.id === 'default' &&
              (!profile.label || profile.label === 'Default')
                ? t('browser.profiles.defaultBadge')
                : profile.label;
            return (
              <div
                key={profile.id}
                className="flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-xs"
              >
                <div className="flex items-center gap-2">
                  <span className="font-medium text-foreground">
                    {displayLabel}
                  </span>
                  <code className="text-[11px] text-muted-foreground">
                    {profile.id}
                  </code>
                </div>
                <div className="flex items-center gap-1.5">
                  {confirmClearId === profile.id ? (
                    <>
                      <Button
                        type="button"
                        variant="destructive"
                        size="sm"
                        disabled={profileBusy}
                        onClick={() => void handleClearProfile(profile)}
                      >
                        {t('browser.profiles.confirmClear')}
                      </Button>
                      <Button
                        type="button"
                        variant="ghost"
                        size="sm"
                        onClick={() => setConfirmClearId(null)}
                      >
                        {t('browser.profiles.cancel')}
                      </Button>
                    </>
                  ) : (
                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      disabled={profileBusy}
                      onClick={() => setConfirmClearId(profile.id)}
                    >
                      {t('browser.profiles.clearData')}
                    </Button>
                  )}
                  {profile.id !== 'default' ? (
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      disabled={profileBusy}
                      onClick={() => void handleRemoveProfile(profile)}
                      className="text-muted-foreground hover:text-destructive"
                    >
                      {t('browser.profiles.deleteProfile')}
                    </Button>
                  ) : null}
                </div>
              </div>
            );
          })}
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <Input
            value={newProfileName}
            onChange={(e) => setNewProfileName(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter') void handleCreateProfile();
            }}
            placeholder={t('browser.profiles.createPlaceholder')}
            className="h-8 min-w-[200px] flex-1 text-xs"
          />
          <Button
            type="button"
            size="sm"
            disabled={profileBusy}
            onClick={() => void handleCreateProfile()}
          >
            <Plus className="mr-1 h-3.5 w-3.5" />
            {t('browser.profiles.createButton')}
          </Button>
        </div>

        <BrowserUserDataImport
          profiles={profileOptions}
          defaultTargetProfileId={settings.newTabProfile}
          summaries={summaries}
          dispatch={dispatchHostBrowser}
          onSummariesRefresh={refreshSummaries}
          onStatus={(tone, text) => {
            if (tone === 'danger') toast.error(text);
            else if (tone === 'success') toast.success(text);
            else toast.info(text);
          }}
        />
      </section>
    </div>
  );
}
