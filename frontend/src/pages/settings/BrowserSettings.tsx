import { useCallback, useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
  Bot,
  Globe,
  Plus,
  RefreshCw,
  Shield,
  Trash2,
  Users,
} from 'lucide-react';
import { Button } from '@/components/ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';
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
import { SettingsSection } from './SettingsUi';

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
  const [importDialogOpen, setImportDialogOpen] = useState(false);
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
      hostRules: [
        ...settings.hostRules,
        { pattern: trimmed, action: ruleAction },
      ],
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
    <div className="settings-content" data-testid="native-browser-settings">
      <div className="settings-sections">
        {/* Basic Settings */}
        <SettingsSection icon={Globe} title={t('browser.runtime.title')}>
          <div className="settings-row">
            <div className="min-w-0 flex-1">
              <Label htmlFor="browser-default-link-target">
                {t('browser.runtime.defaultLinkTarget')}
              </Label>
              <p className="settings-row__description">
                {t('browser.runtime.defaultLinkTargetHint')}
              </p>
            </div>
            <Select
              value={defaultLinkOpener}
              onValueChange={(value) =>
                handleDefaultLinkOpenerChange(
                  value === 'system' ? 'system' : 'builtin'
                )
              }
            >
              <SelectTrigger
                id="browser-default-link-target"
                aria-label={t('browser.runtime.defaultLinkTarget')}
                className="h-8 w-48 shrink-0 text-xs"
              >
                <SelectValue />
              </SelectTrigger>
              <SelectContent align="end">
                <SelectItem value="builtin">
                  {t('browser.runtime.defaultLinkBuiltin')}
                </SelectItem>
                <SelectItem value="system">
                  {t('browser.runtime.defaultLinkSystem')}
                </SelectItem>
              </SelectContent>
            </Select>
          </div>

          <div className="settings-row">
            <div className="min-w-0 flex-1">
              <Label htmlFor="browser-devtools" className="cursor-pointer">
                {t('browser.runtime.devtools')}
              </Label>
            </div>
            <Switch
              id="browser-devtools"
              className="settings-switch"
              checked={settings.devtools}
              onCheckedChange={(checked) =>
                void updateBrowserPrefs({ devtools: checked })
              }
            />
          </div>

          <div className="settings-row">
            <div className="min-w-0 flex-1">
              <Label
                htmlFor="browser-suspend-background-tabs"
                className="cursor-pointer"
              >
                {t('browser.runtime.suspendBackgroundTabs')}
              </Label>
              <p className="settings-row__description">
                {t('browser.runtime.suspendBackgroundTabsHint')}
              </p>
            </div>
            <Switch
              id="browser-suspend-background-tabs"
              className="settings-switch"
              checked={settings.suspendBackgroundTabs}
              onCheckedChange={(checked) =>
                void updateBrowserPrefs({ suspendBackgroundTabs: checked })
              }
            />
          </div>

          <div className="settings-row">
            <div className="min-w-0 flex-1">
              <Label
                htmlFor="browser-signin-user-agent"
                className="cursor-pointer"
              >
                {t('browser.runtime.signInUserAgent')}
              </Label>
              <p className="settings-row__description">
                {t('browser.runtime.signInUserAgentHint')}
              </p>
            </div>
            <Switch
              id="browser-signin-user-agent"
              className="settings-switch"
              checked={settings.signInUserAgent}
              onCheckedChange={(checked) =>
                void updateBrowserPrefs({ signInUserAgent: checked })
              }
            />
          </div>

          {capabilities?.downloadsDir ? (
            <div className="settings-row">
              <span className="settings-row__label">
                {t('browser.runtime.downloadsDir')}
              </span>
              <code className="max-w-[60%] truncate rounded-sm bg-muted px-2 py-1 font-mono text-[11px] text-foreground">
                {capabilities.downloadsDir}
              </code>
            </div>
          ) : null}
        </SettingsSection>

        {/* Agent Browser Control */}
        <SettingsSection
          icon={Bot}
          title={t('browser.agent.title')}
          description={t('browser.agent.description')}
        >
          <div className="settings-row">
            <div className="min-w-0 flex-1">
              <Label
                htmlFor="browser-agent-tools-enabled"
                className="cursor-pointer"
              >
                {t('browser.agent.toolsEnabled')}
              </Label>
              <p className="settings-row__description">
                {t('browser.agent.toolsEnabledHint')}
              </p>
            </div>
            <Switch
              id="browser-agent-tools-enabled"
              className="settings-switch"
              checked={settings.toolsEnabled}
              onCheckedChange={(checked) =>
                void updateBrowserPrefs({ toolsEnabled: checked })
              }
            />
          </div>

          <div className="settings-row">
            <div className="min-w-0 flex-1">
              <Label htmlFor="browser-default-grant">
                {t('browser.agent.defaultGrant')}
              </Label>
              <p className="settings-row__description">
                {t('browser.agent.defaultGrantHint')}
              </p>
            </div>
            <Select
              value={settings.defaultGrant}
              onValueChange={(value) =>
                void updateBrowserPrefs({
                  defaultGrant: value as BrowserGrantLevel,
                })
              }
            >
              <SelectTrigger
                id="browser-default-grant"
                aria-label={t('browser.agent.defaultGrant')}
                className="h-8 w-64 shrink-0 text-xs"
              >
                <SelectValue />
              </SelectTrigger>
              <SelectContent align="end">
                <SelectItem value="control">
                  {t('browser.agent.grantControl')}
                </SelectItem>
                <SelectItem value="read">
                  {t('browser.agent.grantRead')}
                </SelectItem>
                <SelectItem value="none">
                  {t('browser.agent.grantNone')}
                </SelectItem>
              </SelectContent>
            </Select>
          </div>

          <div className="settings-row">
            <div className="min-w-0 flex-1">
              <Label htmlFor="browser-eval-enabled" className="cursor-pointer">
                {t('browser.agent.evalEnabled')}
              </Label>
              <p className="settings-row__description">
                {t('browser.agent.evalEnabledHint')}
              </p>
            </div>
            <Switch
              id="browser-eval-enabled"
              className="settings-switch"
              checked={settings.evalEnabled}
              disabled={!settings.toolsEnabled}
              onCheckedChange={(checked) =>
                void updateBrowserPrefs({ evalEnabled: checked })
              }
            />
          </div>

          <div className="settings-row">
            <div className="min-w-0 flex-1">
              <Label htmlFor="browser-eval-approval">
                {t('browser.agent.evalApproval')}
              </Label>
            </div>
            <Select
              value={settings.evalApproval}
              disabled={!settings.toolsEnabled || !settings.evalEnabled}
              onValueChange={(value) =>
                void updateBrowserPrefs({
                  evalApproval: value as EvalApprovalMode,
                })
              }
            >
              <SelectTrigger
                id="browser-eval-approval"
                aria-label={t('browser.agent.evalApproval')}
                className="h-8 w-64 shrink-0 text-xs"
              >
                <SelectValue />
              </SelectTrigger>
              <SelectContent align="end">
                <SelectItem value="ask">
                  {t('browser.agent.evalApprovalAsk')}
                </SelectItem>
                <SelectItem value="silent">
                  {t('browser.agent.evalApprovalSilent')}
                </SelectItem>
              </SelectContent>
            </Select>
          </div>

          {originGrantsCount > 0 ? (
            <div className="settings-row">
              <span className="settings-row__label tabular-nums">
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

          {/* Active Tabs Quick Grant List */}
          <div className="settings-item">
            <div className="settings-row">
              <span className="settings-row__label tabular-nums">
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
                  className={`mr-1.5 h-3.5 w-3.5 ${tabsLoading ? 'animate-spin' : ''}`}
                />
                {t('browser.tabs.refresh')}
              </Button>
            </div>
            {tabs.length > 0 ? (
              <div className="mt-2 divide-y divide-[var(--settings-row-divider)]">
                {tabs.map((tab) => (
                  <div
                    key={tab.tabId}
                    className="flex items-center justify-between gap-3 py-2 first:pt-1 last:pb-0"
                  >
                    <div className="min-w-0 flex-1">
                      <div className="truncate text-[13px] font-medium text-foreground">
                        {tab.title || tab.url}
                      </div>
                      <div className="truncate text-[12px] text-muted-foreground">
                        {tab.url}
                      </div>
                    </div>
                    <Select
                      value={tab.grant?.level ?? 'none'}
                      onValueChange={(value) =>
                        void handleSetTabGrant(
                          tab.tabId,
                          value as BrowserGrantLevel
                        )
                      }
                    >
                      <SelectTrigger
                        aria-label={t('browser.tabs.grantAria', {
                          tabId: tab.tabId,
                        })}
                        className="h-8 w-56 shrink-0 text-xs"
                      >
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent align="end">
                        <SelectItem value="control">
                          {t('browser.agent.grantControl')}
                        </SelectItem>
                        <SelectItem value="read">
                          {t('browser.agent.grantRead')}
                        </SelectItem>
                        <SelectItem value="none">
                          {t('browser.agent.grantNone')}
                        </SelectItem>
                      </SelectContent>
                    </Select>
                  </div>
                ))}
              </div>
            ) : null}
          </div>
        </SettingsSection>

        {/* Site Rules */}
        <SettingsSection
          icon={Shield}
          title={t('browser.rules.title')}
          description={t('browser.rules.description')}
        >
          <div className="space-y-2">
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
              <Select
                value={ruleAction}
                onValueChange={(value) =>
                  setRuleAction(value as HostRuleAction)
                }
              >
                <SelectTrigger
                  aria-label={t('browser.rules.title')}
                  className="h-8 w-44 shrink-0 text-xs"
                >
                  <SelectValue />
                </SelectTrigger>
                <SelectContent align="end">
                  <SelectItem value="builtin">
                    {t('browser.rules.actionBuiltin')}
                  </SelectItem>
                  <SelectItem value="system">
                    {t('browser.rules.actionSystem')}
                  </SelectItem>
                  <SelectItem value="block">
                    {t('browser.rules.actionBlock')}
                  </SelectItem>
                </SelectContent>
              </Select>
              <Button type="button" size="sm" onClick={handleAddRule}>
                <Plus className="mr-1 h-3.5 w-3.5" />
                {t('browser.rules.addRule')}
              </Button>
            </div>
            {ruleError ? (
              <p className="text-[12px] text-destructive">{ruleError}</p>
            ) : null}
          </div>

          {managedRules.length > 0 ? (
            <div className="space-y-1.5">
              <div className="text-[12px] font-medium text-muted-foreground">
                {t('browser.rules.policyManaged')}
              </div>
              <div className="divide-y divide-[var(--settings-row-divider)]">
                {managedRules.map((rule, idx) => (
                  <div
                    key={`managed-${rule.pattern}-${idx}`}
                    className="flex items-center justify-between gap-2 py-1.5 text-xs first:pt-0 last:pb-0"
                  >
                    <code className="font-mono text-foreground">
                      {rule.pattern}
                    </code>
                    <span className="text-muted-foreground">
                      {ruleActionLabel(rule.action)}
                    </span>
                  </div>
                ))}
              </div>
            </div>
          ) : null}

          {settings.hostRules.length === 0 ? (
            <div className="text-[12px] text-muted-foreground">
              {t('browser.rules.empty')}
            </div>
          ) : (
            settings.hostRules.map((rule, idx) => (
              <div
                key={`${rule.pattern}-${rule.action}-${idx}`}
                className="flex items-center justify-between gap-2 text-xs"
              >
                <div className="flex min-w-0 items-center gap-2">
                  <code className="truncate font-mono text-foreground">
                    {rule.pattern}
                  </code>
                  <span className="rounded-sm bg-muted px-1.5 py-0.5 text-[11px] text-muted-foreground">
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
            ))
          )}
        </SettingsSection>

        {/* Browser Profiles & Data Isolation */}
        <SettingsSection
          icon={Users}
          title={t('browser.profiles.title')}
          description={t('browser.profiles.description')}
        >
          <div className="settings-row">
            <div className="min-w-0 flex-1">
              <Label htmlFor="browser-new-tab-profile">
                {t('browser.profiles.newTabProfile')}
              </Label>
            </div>
            <Select
              value={settings.newTabProfile}
              onValueChange={(value) =>
                void updateBrowserPrefs({ newTabProfile: value })
              }
            >
              <SelectTrigger
                id="browser-new-tab-profile"
                aria-label={t('browser.profiles.newTabProfile')}
                className="h-8 w-56 shrink-0 text-xs"
              >
                <SelectValue />
              </SelectTrigger>
              <SelectContent align="end">
                {profileOptions.map((p) => (
                  <SelectItem key={p.id} value={p.id}>
                    {p.label}
                  </SelectItem>
                ))}
                <SelectItem value="ephemeral">
                  {t('browser.profiles.ephemeralName')}
                </SelectItem>
              </SelectContent>
            </Select>
          </div>

          {settings.profiles.map((profile) => {
            const displayLabel =
              profile.id === 'default' &&
              (!profile.label || profile.label === 'Default')
                ? t('browser.profiles.defaultBadge')
                : profile.label;
            return (
              <div key={profile.id} className="settings-row flex-wrap text-xs">
                <div className="flex items-center gap-2">
                  <span className="settings-row__label">{displayLabel}</span>
                  <code className="font-mono text-[11px] text-muted-foreground">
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

          <div className="settings-row">
            <div className="min-w-0 flex-1">
              <div className="settings-row__label">
                {t('browser.import.title')}
              </div>
              <p className="settings-row__description">
                {t('browser.import.description')}
              </p>
            </div>
            <Button
              type="button"
              variant="outline"
              size="sm"
              className="shrink-0"
              onClick={() => setImportDialogOpen(true)}
            >
              {t('browser.import.openButton')}
            </Button>
          </div>
        </SettingsSection>
      </div>

      <Dialog open={importDialogOpen} onOpenChange={setImportDialogOpen}>
        <DialogContent className="max-h-[85vh] overflow-y-auto sm:max-w-2xl">
          <DialogHeader>
            <DialogTitle className="flex flex-wrap items-center gap-2 pr-8">
              <span>{t('browser.import.title')}</span>
              <span className="settings-status-pill-success px-2 py-0.5 text-[11px] font-medium">
                {t('browser.import.localOnlyBadge')}
              </span>
            </DialogTitle>
            <DialogDescription className="text-[12px]">
              {t('browser.import.description')}
            </DialogDescription>
          </DialogHeader>
          <BrowserUserDataImport
            embedded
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
        </DialogContent>
      </Dialog>
    </div>
  );
}
