import { lazy, Suspense, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
  Bug,
  Check,
  Copy,
  ExternalLink,
  FileInput,
  History,
  Minus,
  Monitor,
  MoreVertical,
  MousePointerClick,
  Paintbrush,
  Palette,
  Plus,
  Puzzle,
  RefreshCw,
  Scaling,
  Search,
  Settings,
  UserRound,
  MoveHorizontal,
} from 'lucide-react';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuShortcut,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { toast } from '@/components/ui/toast';
import { settingsWindowApi } from '@/lib/api/settingsWindow';
import { getDesktopShell, hasElectronDesktopRuntime } from '@/lib/desktopShell';
import { getInvokeErrorMessage } from '@/lib/errors';
import { isMac } from '@/utils/platform';
import { writeClipboardViaBridge } from '@/vscode/bridge';
import {
  dispatchHostBrowser,
  loadBrowserPrefs,
  useBrowserPrefs,
  type BrowserProfileRecord,
} from '../browserPrefsStore';
import {
  updateElectronBrowserTab,
  useElectronBrowserSurfaceStore,
} from '../electronBrowserSurfaceStore';
import type { MenuDialog } from './BrowserMenuDialogs';
import {
  DEVICE_PRESETS,
  ICON_BTN,
  ZOOM_PRESETS,
  stepZoom,
  type BrowserDisplay,
  type BrowserDevice,
  type BrowserTab,
  type FreezePayload,
} from './types';

const BrowserMenuDialogs = lazy(() =>
  import('./BrowserMenuDialogs').then((module) => ({
    default: module.BrowserMenuDialogs,
  }))
);

interface BrowserMoreMenuProps {
  tab: BrowserTab | null;
  currentUrl: string;
  profileId: string;
  zoom: number;
  device: BrowserDevice;
  historyOpen: boolean;
  setHistoryOpen: (open: boolean) => void;
  onFind: () => void;
  onTogglePick: () => void;
  onSwitchProfile: (id: string) => void;
  onNavigate: (url: string) => void;
  onApplyZoom: (factor: number) => void;
  onApplyDevice: (device: BrowserDevice) => void;
  onCopyRequestInfo: () => void;
  runTab: (operation: string, input?: Record<string, unknown>) => void;
}

const defaultDisplay: BrowserDisplay = {
  scheme: 'system',
  fitWidth: false,
  viewport: null,
};

const subMenu = 'z-[20000] min-w-40';
const mark = <Check className="ml-auto" aria-hidden />;

export function BrowserMoreMenu({
  tab,
  currentUrl,
  profileId,
  zoom,
  device,
  historyOpen,
  setHistoryOpen,
  onFind,
  onTogglePick,
  onSwitchProfile,
  onNavigate,
  onApplyZoom,
  onApplyDevice,
  onCopyRequestInfo,
  runTab,
}: BrowserMoreMenuProps) {
  const { t } = useTranslation('panels');
  const { settings } = useBrowserPrefs();
  const [dialog, setDialog] = useState<MenuDialog | null>(null);
  const [target, setTarget] = useState<BrowserProfileRecord>();
  const [image, setImage] = useState('');
  const display = useElectronBrowserSurfaceStore(
    (state) => (tab && state.tabs[tab.tabId]?.display) || defaultDisplay
  );
  const [pending, setPending] = useState(false);
  const desktop = hasElectronDesktopRuntime();
  const temporary = profileId === 'ephemeral';
  const shortcut = isMac() ? '⌘' : 'Ctrl+';
  const profiles = settings.profiles.map((profile) =>
    profile.id === 'default' && profile.label === 'Default'
      ? { ...profile, label: t('browserPanel.defaultProfile') }
      : profile
  );
  const options = [
    ...profiles,
    { id: 'ephemeral', label: t('browserPanel.ephemeral') },
  ];
  const currentProfile = options.find((profile) => profile.id === profileId);
  const deviceNames = {
    desktop: t('browserPanel.deviceDesktop'),
    phone: t('browserPanel.devicePhone'),
    tablet: t('browserPanel.deviceTablet'),
  };
  const disabled = !tab;
  const focusFind = useRef(false);
  const report = (cause: unknown) => toast.error(getInvokeErrorMessage(cause));

  async function updateDisplay(patch: Partial<BrowserDisplay>) {
    if (!tab || pending) return;
    const next = { ...display, ...patch };
    setPending(true);
    try {
      await dispatchHostBrowser('tab.display', {
        tabId: tab.tabId,
        display: next,
      });
      updateElectronBrowserTab(tab.tabId, { display: next });
      return true;
    } catch (cause) {
      report(cause);
      return false;
    } finally {
      setPending(false);
    }
  }

  async function annotate() {
    if (!tab) return;
    const frame = await dispatchHostBrowser<FreezePayload>('surface.freeze', {
      tabId: tab.tabId,
    });
    if (!frame?.data || !frame.mime)
      throw new Error(t('browserPanel.captureFailed'));
    setImage(`data:${frame.mime};base64,${frame.data}`);
    setDialog('draw');
  }

  const activeDialog = historyOpen && !temporary ? 'history' : dialog;
  return (
    <>
      <DropdownMenu
        modal={false}
        onOpenChange={(open) => {
          if (open) void loadBrowserPrefs().catch(report);
        }}
      >
        <DropdownMenuTrigger asChild>
          <button
            type="button"
            className={ICON_BTN}
            title={t('browserPanel.more')}
            aria-label={t('browserPanel.more')}
          >
            <MoreVertical className="size-3.5" />
          </button>
        </DropdownMenuTrigger>
        <DropdownMenuContent
          align="end"
          className="z-[20000] w-64 max-w-[95vw]"
          onCloseAutoFocus={(event) => {
            if (focusFind.current) {
              event.preventDefault();
              focusFind.current = false;
              onFind();
            }
          }}
        >
          <DropdownMenuItem onSelect={() => setDialog('importData')}>
            <FileInput />
            {t('browserPanel.importData')}
          </DropdownMenuItem>
          <DropdownMenuSub>
            <DropdownMenuSubTrigger disabled={disabled}>
              <UserRound />
              {t('browserPanel.profile')}
              <span className="ml-auto max-w-24 truncate text-muted-foreground">
                {currentProfile?.label}
              </span>
            </DropdownMenuSubTrigger>
            <DropdownMenuSubContent className={subMenu}>
              {options.map((profile) => (
                <DropdownMenuItem
                  key={profile.id}
                  onSelect={() => {
                    if (profile.id !== profileId) {
                      setTarget(profile);
                      setDialog('switchTitle');
                    }
                  }}
                >
                  <span className="max-w-52 truncate">{profile.label}</span>
                  {profile.id === profileId && mark}
                </DropdownMenuItem>
              ))}
            </DropdownMenuSubContent>
          </DropdownMenuSub>
          <DropdownMenuSeparator />
          <DropdownMenuItem disabled={disabled} onSelect={onTogglePick}>
            <MousePointerClick />
            {t('browserPanel.pick')}
          </DropdownMenuItem>
          <DropdownMenuItem
            disabled={disabled}
            onSelect={() => void annotate().catch(report)}
          >
            <Paintbrush />
            {t('browserPanel.draw')}
          </DropdownMenuItem>
          <DropdownMenuItem
            disabled={disabled}
            onSelect={() => {
              focusFind.current = true;
            }}
          >
            <Search />
            {t('browserPanel.findPlaceholder')}
            <DropdownMenuShortcut>{shortcut}F</DropdownMenuShortcut>
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          <div className="flex items-center">
            <DropdownMenuSub>
              <DropdownMenuSubTrigger className="flex-1" disabled={disabled}>
                <Scaling />
                {t('browserPanel.zoom')}
              </DropdownMenuSubTrigger>
              <DropdownMenuSubContent className={subMenu}>
                {ZOOM_PRESETS.map((factor) => (
                  <DropdownMenuItem
                    key={factor}
                    onSelect={() => onApplyZoom(factor)}
                  >
                    {Math.round(factor * 100)}%{zoom === factor && mark}
                  </DropdownMenuItem>
                ))}
              </DropdownMenuSubContent>
            </DropdownMenuSub>
            {(['zoom-out', 'zoom-reset', 'zoom-in'] as const).map((action) => {
              const label = t(
                action === 'zoom-out'
                  ? 'browserPanel.zoomOut'
                  : action === 'zoom-in'
                    ? 'browserPanel.zoomIn'
                    : 'browserPanel.zoomReset'
              );
              const factor = stepZoom(zoom, action);
              return (
                <DropdownMenuItem
                  key={action}
                  className="justify-center px-2 tabular-nums"
                  title={label}
                  aria-label={label}
                  disabled={disabled || factor === zoom}
                  onSelect={(event) => {
                    event.preventDefault();
                    onApplyZoom(factor);
                  }}
                >
                  {action === 'zoom-out' ? (
                    <Minus />
                  ) : action === 'zoom-in' ? (
                    <Plus />
                  ) : (
                    Math.round(zoom * 100) + '%'
                  )}
                </DropdownMenuItem>
              );
            })}
          </div>
          {desktop && (
            <DropdownMenuItem
              disabled={disabled || pending}
              onSelect={() =>
                void updateDisplay({ fitWidth: !display.fitWidth })
              }
            >
              <MoveHorizontal />
              {t('browserPanel.fitWidth')}
              {display.fitWidth && mark}
            </DropdownMenuItem>
          )}
          <DropdownMenuSub>
            <DropdownMenuSubTrigger disabled={disabled || pending}>
              <Monitor />
              {t('browserPanel.device')}
            </DropdownMenuSubTrigger>
            <DropdownMenuSubContent className={subMenu}>
              {DEVICE_PRESETS.map((preset) => (
                <DropdownMenuItem
                  key={preset}
                  onSelect={() => {
                    if (display.viewport) {
                      void updateDisplay({ viewport: null }).then((ok) => {
                        if (ok) onApplyDevice(preset);
                      });
                    } else onApplyDevice(preset);
                  }}
                >
                  {deviceNames[preset]}
                  {device === preset && !display.viewport && mark}
                </DropdownMenuItem>
              ))}
              {desktop && (
                <DropdownMenuItem onSelect={() => setDialog('custom')}>
                  {display.viewport
                    ? `${display.viewport.width} × ${display.viewport.height}`
                    : t('browserPanel.custom')}
                  {display.viewport && mark}
                </DropdownMenuItem>
              )}
            </DropdownMenuSubContent>
          </DropdownMenuSub>
          {desktop && (
            <DropdownMenuSub>
              <DropdownMenuSubTrigger disabled={disabled || pending}>
                <Palette />
                {t('browserPanel.appearance')}
              </DropdownMenuSubTrigger>
              <DropdownMenuSubContent className={subMenu}>
                {(['system', 'light', 'dark'] as const).map((scheme) => (
                  <DropdownMenuItem
                    key={scheme}
                    onSelect={() => void updateDisplay({ scheme })}
                  >
                    {t(`browserPanel.${scheme}`)}
                    {display.scheme === scheme && mark}
                  </DropdownMenuItem>
                ))}
              </DropdownMenuSubContent>
            </DropdownMenuSub>
          )}
          <DropdownMenuSeparator />
          <DropdownMenuItem
            disabled={disabled}
            onSelect={() => runTab('tab.reload', { ignoreCache: true })}
          >
            <RefreshCw />
            {t('browserPanel.hardReload')}
            <DropdownMenuShortcut>{shortcut}Shift+R</DropdownMenuShortcut>
          </DropdownMenuItem>
          {settings.devtools && (
            <DropdownMenuItem
              disabled={disabled}
              onSelect={() => runTab('tab.devtools')}
            >
              <Bug />
              {t('browserPanel.openInspector')}
            </DropdownMenuItem>
          )}
          <DropdownMenuItem
            disabled={!currentUrl}
            onSelect={() =>
              void getDesktopShell()
                .shell.openExternal(currentUrl)
                .catch(report)
            }
          >
            <ExternalLink />
            {t('browserPanel.openInSystem')}
          </DropdownMenuItem>
          <DropdownMenuItem
            disabled={!currentUrl}
            onSelect={() =>
              void writeClipboardViaBridge(currentUrl)
                .then((copied) => {
                  if (copied) toast.success(t('browserPanel.copied'));
                })
                .catch(report)
            }
          >
            <Copy />
            {t('browserPanel.copyUrl')}
          </DropdownMenuItem>
          <DropdownMenuItem disabled={disabled} onSelect={onCopyRequestInfo}>
            <Copy />
            {t('browserPanel.copyRequest')}
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          {desktop && (
            <DropdownMenuItem
              disabled={temporary}
              onSelect={() => setDialog('extensions')}
            >
              <Puzzle />
              {t('browserPanel.extensions')}
            </DropdownMenuItem>
          )}
          <DropdownMenuItem
            disabled={temporary}
            onSelect={() => setHistoryOpen(true)}
          >
            <History />
            {t('browserPanel.history')}
            <DropdownMenuShortcut>Ctrl+H</DropdownMenuShortcut>
          </DropdownMenuItem>
          {desktop && (
            <DropdownMenuItem
              onSelect={() =>
                void settingsWindowApi.open('/settings/browser').catch(report)
              }
            >
              <Settings />
              {t('browserPanel.browserSettings')}
            </DropdownMenuItem>
          )}
        </DropdownMenuContent>
      </DropdownMenu>
      {activeDialog && (
        <Suspense fallback={null}>
          <BrowserMenuDialogs
            dialog={activeDialog}
            profileId={profileId}
            profiles={profiles}
            image={image}
            target={target}
            onSwitchProfile={onSwitchProfile}
            onNavigate={onNavigate}
            viewport={display.viewport}
            onViewport={(viewport) => void updateDisplay({ viewport })}
            close={() => {
              setDialog(null);
              setImage('');
              setHistoryOpen(false);
            }}
          />
        </Suspense>
      )}
    </>
  );
}
