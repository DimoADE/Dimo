import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog';
import { toast } from '@/components/ui/toast';
import {
  ZoomableImagePreview,
  type ImagePreviewHandle,
} from '@/components/previews/ZoomableImagePreview';
import { BrowserUserDataImport } from '@/pages/settings/BrowserUserDataImport';
import { requestComposerImageInsert } from '@/lib/composerInsert';
import { getDesktopShell } from '@/lib/desktopShell';
import { getInvokeErrorMessage } from '@/lib/errors';
import {
  dispatchHostBrowser,
  type BrowserProfileRecord,
} from '../browserPrefsStore';
import { saveBrowserAddressHistory } from '../addressSuggestions';
import type { BrowserFrequentHistoryItem } from '../BrowserUserDataControls';
import type { ViewportSize } from './types';
import { BrowserExtensions } from './BrowserExtensions';

export type MenuDialog =
  | 'importData'
  | 'extensions'
  | 'history'
  | 'custom'
  | 'draw'
  | 'switchTitle';

interface Props {
  dialog: MenuDialog;
  profileId: string;
  profiles: BrowserProfileRecord[];
  target?: BrowserProfileRecord;
  onSwitchProfile: (id: string) => void;
  onNavigate: (url: string) => void;
  onViewport: (size: ViewportSize) => void;
  viewport: ViewportSize | null;
  image: string;
  close: () => void;
}

function reportError(cause: unknown) {
  toast.error(getInvokeErrorMessage(cause));
}

function ImportBrowserData({
  profileId,
  profiles,
}: Pick<Props, 'profileId' | 'profiles'>) {
  return (
    <BrowserUserDataImport
      embedded
      profiles={profiles}
      defaultTargetProfileId={profileId}
      dispatch={dispatchHostBrowser}
      onStatus={(tone, text) => {
        if (tone === 'danger') toast.error(text);
        else if (tone === 'success') toast.success(text);
        else toast.info(text);
      }}
    />
  );
}

function BrowserHistory({
  profileId,
  onNavigate,
  close,
}: Pick<Props, 'profileId' | 'onNavigate' | 'close'>) {
  const { t } = useTranslation('panels');
  const [rows, setRows] = useState<BrowserFrequentHistoryItem[]>([]);
  const [query, setQuery] = useState('');
  const [confirm, setConfirm] = useState(false);
  const [loading, setLoading] = useState(true);
  useEffect(() => {
    let active = true;
    void dispatchHostBrowser<{ history: BrowserFrequentHistoryItem[] }>(
      'userdata.history.list',
      { profileId }
    )
      .then((data) => {
        if (active)
          setRows(
            [...(data?.history ?? [])].sort(
              (a, b) => b.lastVisitedAt - a.lastVisitedAt
            )
          );
      })
      .catch(reportError)
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [profileId]);
  const visible = rows.filter((row) =>
    (row.title + ' ' + row.url)
      .toLowerCase()
      .includes(query.trim().toLowerCase())
  );
  async function clear() {
    if (!confirm) return setConfirm(true);
    await dispatchHostBrowser('userdata.history.clear', { profileId });
    saveBrowserAddressHistory([], undefined, profileId);
    setRows([]);
    setConfirm(false);
    window.dispatchEvent(
      new CustomEvent('dimo:browser-userdata-changed', {
        detail: { profileId },
      })
    );
  }
  return (
    <>
      <div className="flex items-center gap-2">
        <Input
          aria-label={t('browserPanel.searchHistory')}
          placeholder={t('browserPanel.searchHistory')}
          value={query}
          onChange={(event) => {
            setQuery(event.target.value);
            setConfirm(false);
          }}
        />
        <Button
          variant={confirm ? 'destructive' : 'outline'}
          size="sm"
          disabled={!rows.length}
          onClick={() => void clear().catch(reportError)}
        >
          {t(
            confirm ? 'browserPanel.confirmClear' : 'browserPanel.clearHistory'
          )}
        </Button>
      </div>
      <div className="max-h-[55vh] overflow-y-auto">
        {!visible.length && (
          <p className="py-4 text-sm text-muted-foreground">
            {t(loading ? 'browserPanel.loading' : 'browserPanel.noHistory')}
          </p>
        )}
        {visible.map((row) => (
          <button
            type="button"
            key={row.url}
            className="flex w-full items-center gap-3 rounded-md p-2 text-left hover:bg-accent"
            onClick={() => {
              close();
              onNavigate(row.url);
            }}
          >
            <span className="min-w-0 flex-1">
              <span className="block truncate text-sm">
                {row.title || row.url}
              </span>
              <span className="block truncate text-xs text-muted-foreground">
                {row.url}
              </span>
            </span>
            {row.lastVisitedAt > 0 && (
              <time className="text-xs text-muted-foreground tabular-nums">
                {new Date(row.lastVisitedAt).toLocaleString()}
              </time>
            )}
          </button>
        ))}
      </div>
    </>
  );
}

function BrowserScreenshot({ image, close }: Pick<Props, 'image' | 'close'>) {
  const { t } = useTranslation('panels');
  const ref = useRef<ImagePreviewHandle>(null);
  const [busy, setBusy] = useState(false);
  async function exportImage(save: boolean) {
    if (!ref.current) return;
    setBusy(true);
    try {
      const file = await ref.current.exportImage();
      if (save) {
        const shell = getDesktopShell();
        const path = await shell.dialog.save({
          defaultPath: file.name,
          filters: [{ name: 'PNG', extensions: ['png'] }],
        });
        if (!path) return;
        await shell.fs.writeFile(
          path,
          new Uint8Array(await file.arrayBuffer())
        );
      } else {
        requestComposerImageInsert(file);
      }
      close();
    } catch (cause) {
      reportError(cause);
    } finally {
      setBusy(false);
    }
  }
  return (
    <>
      <div className="h-[62vh] overflow-hidden rounded-md bg-muted">
        <ZoomableImagePreview ref={ref} src={image} alt="page.png" annotate />
      </div>
      <div className="flex justify-end gap-2">
        <Button
          variant="outline"
          disabled={busy}
          onClick={() => void exportImage(true)}
        >
          {t('browserPanel.saveImage')}
        </Button>
        <Button disabled={busy} onClick={() => void exportImage(false)}>
          {t('browserPanel.sendImage')}
        </Button>
      </div>
    </>
  );
}

export function BrowserMenuDialogs(props: Props) {
  const { t } = useTranslation('panels');
  const { dialog, target, profileId, viewport, close } = props;
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) close();
      }}
    >
      <DialogContent
        className={
          dialog === 'draw'
            ? 'max-w-[92vw] sm:max-w-5xl'
            : 'max-h-[85vh] overflow-y-auto sm:max-w-2xl'
        }
      >
        <DialogHeader>
          <DialogTitle>{t(`browserPanel.${dialog}`)}</DialogTitle>
        </DialogHeader>
        {dialog === 'importData' && <ImportBrowserData {...props} />}
        {dialog === 'history' && <BrowserHistory {...props} />}
        {dialog === 'extensions' && <BrowserExtensions profileId={profileId} />}
        {dialog === 'draw' && <BrowserScreenshot {...props} />}
        {dialog === 'switchTitle' && target && (
          <>
            <p className="text-sm">
              {t('browserPanel.switchBody', { name: target.label })}
            </p>
            <div className="flex justify-end gap-2">
              <Button variant="outline" onClick={close}>
                {t('browserPanel.dismiss')}
              </Button>
              <Button
                onClick={() => {
                  close();
                  props.onSwitchProfile(target.id);
                }}
              >
                {t('browserPanel.switchProfile')}
              </Button>
            </div>
          </>
        )}
        {dialog === 'custom' && (
          <form
            className="flex flex-wrap items-end gap-3"
            onSubmit={(event) => {
              event.preventDefault();
              const data = new FormData(event.currentTarget);
              props.onViewport({
                width: Number(data.get('width')),
                height: Number(data.get('height')),
              });
              close();
            }}
          >
            {(['width', 'height'] as const).map((axis) => (
              <label key={axis} className="flex-1 text-sm">
                {t(`browserPanel.${axis}`)}
                <Input
                  className="mt-1 tabular-nums"
                  type="number"
                  required
                  min={100}
                  max={7680}
                  name={axis}
                  defaultValue={
                    viewport?.[axis] ?? (axis === 'width' ? 1280 : 720)
                  }
                />
              </label>
            ))}
            <Button type="submit">{t('browserPanel.apply')}</Button>
          </form>
        )}
      </DialogContent>
    </Dialog>
  );
}
