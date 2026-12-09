import { useCallback, useEffect } from 'react';
import { toast } from '@/components/ui/toast';
import { useOptionalPanelActionsContext } from '@/contexts/PanelActionsContext';
import {
  getBrowserSettingsSnapshot,
  loadBrowserPrefs,
  resolveLinkOpenAction,
  type LinkOpenSource,
} from '@/features/host-browser/browserPrefsStore';
import i18n from '@/i18n';
import { openExternalUrl } from '@/lib/desktopShell';

/** Opens a URL with the system default browser (desktop shell, window fallback). */
export async function openInSystemBrowser(url: string): Promise<void> {
  await openExternalUrl(url);
}

export interface OpenLinkOptions {
  source?: LinkOpenSource;
  altKey?: boolean;
}

/**
 * Returns a click handler that opens external links according to the user's
 * built-in browser settings (default opener + site rules). Falls back to the
 * system browser when no workspace panel context is available.
 */
export function useOpenLink(
  defaultSource: LinkOpenSource = 'transcript'
): (url: string, options?: OpenLinkOptions) => void {
  const panelActions = useOptionalPanelActionsContext();

  useEffect(() => {
    void loadBrowserPrefs();
  }, []);

  return useCallback(
    (url: string, options?: OpenLinkOptions) => {
      const source = options?.source ?? defaultSource;
      const settings = getBrowserSettingsSnapshot();

      const forceAsk =
        source === 'terminal' &&
        Boolean(options?.altKey) &&
        settings.terminalClickMenu;
      const action = forceAsk
        ? 'ask'
        : resolveLinkOpenAction(url, source, settings);

      if (action === 'block') {
        toast.warning(i18n.t('settings:browser.rules.actionBlock'), {
          description: url,
        });
        return;
      }

      const openWebPreview =
        typeof panelActions?.openWebPreview === 'function'
          ? panelActions.openWebPreview
          : null;

      if (action === 'ask' && openWebPreview) {
        toast.info(url, {
          action: {
            label: i18n.t('settings:browser.links.targetBuiltin'),
            onClick: () => openWebPreview(url),
          },
          cancel: {
            label: i18n.t('settings:browser.links.targetSystem'),
            onClick: () => void openInSystemBrowser(url),
          },
        });
        return;
      }

      if (action === 'builtin' && openWebPreview) {
        openWebPreview(url);
        return;
      }

      void openInSystemBrowser(url);
    },
    [defaultSource, panelActions]
  );
}
