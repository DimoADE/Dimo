import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button } from '@/components/ui/button';
import { getDesktopShell } from '@/lib/desktopShell';
import { getInvokeErrorMessage } from '@/lib/errors';

interface Extension {
  key: string;
  name: string;
  version: string;
  enabled: boolean;
  error?: string;
  popup?: string;
}

type Candidate = Pick<Extension, 'key' | 'name' | 'version'> & {
  profile: string;
};

export function BrowserExtensions({ profileId }: { profileId: string }) {
  const { t } = useTranslation('panels');
  const [items, setItems] = useState<Extension[]>([]);
  const [candidates, setCandidates] = useState<Candidate[] | null>(null);
  const [busy, setBusy] = useState(true);
  const [error, setError] = useState('');

  useEffect(() => {
    let active = true;
    void getDesktopShell()
      .invoke<Extension[]>('electron_browser_extensions', {
        profileId,
        action: 'list',
      })
      .then((list) => {
        if (active) setItems(list);
      })
      .catch((cause) => {
        if (active) setError(getInvokeErrorMessage(cause));
      })
      .finally(() => {
        if (active) setBusy(false);
      });
    return () => {
      active = false;
    };
  }, [profileId]);

  async function run(
    action: 'discover' | 'import' | 'enable' | 'disable' | 'remove' | 'open',
    key?: string
  ) {
    setBusy(true);
    setError('');
    try {
      const args = { profileId, action, key };
      const shell = getDesktopShell();
      if (action === 'discover') {
        setCandidates(
          await shell.invoke<Candidate[]>('electron_browser_extensions', args)
        );
      } else {
        setItems(
          await shell.invoke<Extension[]>('electron_browser_extensions', args)
        );
      }
    } catch (cause) {
      setError(getInvokeErrorMessage(cause));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="space-y-3 text-sm" aria-busy={busy}>
      <div className="flex flex-wrap gap-2">
        <Button disabled={busy} size="sm" onClick={() => void run('discover')}>
          {t('browserPanel.importChrome')}
        </Button>
        <Button
          disabled={busy}
          size="sm"
          variant="outline"
          onClick={() => void run('import')}
        >
          {t('browserPanel.unpacked')}
        </Button>
      </div>
      <p className="text-xs text-muted-foreground">
        {t('browserPanel.extensionHint')}
      </p>
      {error && (
        <p role="alert" className="break-words text-destructive">
          {error}
        </p>
      )}
      {candidates && (
        <div className="max-h-52 divide-y overflow-auto rounded-md border px-2">
          {candidates.length === 0 && (
            <p className="py-3">{t('browserPanel.noChrome')}</p>
          )}
          {candidates.map((candidate) => {
            const installed = items.some((item) => item.key === candidate.key);
            return (
              <div key={candidate.key} className="flex items-center gap-2 py-2">
                <span
                  className="min-w-0 flex-1 truncate"
                  title={candidate.name}
                >
                  {candidate.name}
                  <small className="ml-2 text-muted-foreground">
                    {candidate.profile} · {candidate.version}
                  </small>
                </span>
                <Button
                  size="sm"
                  variant="outline"
                  disabled={busy || installed}
                  onClick={() => void run('import', candidate.key)}
                >
                  {t(
                    installed
                      ? 'browserPanel.installed'
                      : 'browserPanel.importOne'
                  )}
                </Button>
              </div>
            );
          })}
        </div>
      )}
      {!busy && !error && items.length === 0 && (
        <p className="text-muted-foreground">
          {t('browserPanel.extensionEmpty')}
        </p>
      )}
      <div className="divide-y">
        {items.map((item) => {
          const enabled = item.enabled && !item.error;
          return (
            <div
              key={item.key}
              className="flex flex-wrap items-center gap-1 py-2"
            >
              <div className="min-w-0 flex-1">
                <div className="truncate font-medium" title={item.name}>
                  {item.name}
                </div>
                <div className="text-xs text-muted-foreground">
                  {item.version}
                </div>
                {item.error && (
                  <div className="break-all text-xs text-destructive">
                    {item.error}
                  </div>
                )}
              </div>
              {enabled && item.popup && (
                <Button
                  size="sm"
                  variant="outline"
                  disabled={busy}
                  onClick={() => void run('open', item.key)}
                >
                  {t('browserPanel.openPopup')}
                </Button>
              )}
              <Button
                size="sm"
                variant="ghost"
                disabled={busy}
                onClick={() =>
                  void run(enabled ? 'disable' : 'enable', item.key)
                }
              >
                {t(enabled ? 'browserPanel.disable' : 'browserPanel.enable')}
              </Button>
              <Button
                size="sm"
                variant="ghost"
                disabled={busy}
                onClick={() => void run('remove', item.key)}
              >
                {t('browserPanel.remove')}
              </Button>
            </div>
          );
        })}
      </div>
    </div>
  );
}
