import { useEffect, useRef } from 'react';
import { useTranslation } from 'react-i18next';

import { toast } from '@/components/ui/toast';
import { resolveFileTreeAbsolutePath } from '@/components/file-tree/file-tree-utils';
import { usePanelActions } from '@/hooks/usePanelActions';
import {
  normalizeWatchedPath,
  subscribeFileTreeChanges,
} from '@/lib/fileTreeChangeStream';
import { useFileTreeStore } from '@/stores/useFileTreeStore';
import { isAutoPreviewPath } from '@/utils/filePreviewKind';

/**
 * How many previews one change batch may open on its own. A build that emits a
 * directory of pages should not bury the tabs the user was working in.
 */
export const MAX_AUTO_OPENED_PREVIEWS = 3;

function watchedRootKey(path: string): string {
  const normalized = normalizeWatchedPath(path);
  return /^[a-zA-Z]:(?:\/|$)/.test(normalized)
    ? normalized.toLowerCase()
    : normalized;
}

function isEditableElementFocused(): boolean {
  if (typeof document === 'undefined') {
    return false;
  }
  const active = document.activeElement;
  if (!(active instanceof HTMLElement)) {
    return false;
  }
  if (
    active.isContentEditable ||
    active.contentEditable === 'true' ||
    active.contentEditable === 'plaintext-only'
  ) {
    return true;
  }
  const contentEditable = active.getAttribute('contenteditable');
  if (
    contentEditable === '' ||
    contentEditable === 'true' ||
    contentEditable === 'plaintext-only'
  ) {
    return true;
  }
  const tag = active.tagName;
  return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT';
}

interface AutoOpenCreatedFilePreviewsOptions {
  /** False while the user is somewhere the file tree is not the subject. */
  enabled: boolean;
}

/**
 * Opens the preview of a newly created SVG or HTML file as it lands in the
 * workspace, so a rendered artifact an agent produced does not have to be
 * hunted down in the tree.
 *
 * Nothing is subscribed while `enabled` is false — the point is to act only
 * while the workspace page is on screen, not to collect changes in the
 * background and replay them on arrival.
 */
export function useAutoOpenCreatedFilePreviews({
  enabled,
}: AutoOpenCreatedFilePreviewsOptions): void {
  const rootPath = useFileTreeStore((state) => state.rootPath);
  const { openFilePreview } = usePanelActions();
  const { t } = useTranslation(['panels', 'common']);

  // Held in refs so the subscription is torn down and rebuilt only when the
  // things it actually watches change — an unstable identity here would
  // resubscribe on every render.
  const openFilePreviewRef = useRef(openFilePreview);
  openFilePreviewRef.current = openFilePreview;
  const translateRef = useRef(t);
  translateRef.current = t;

  // A preview is opened once per file: the user closing the tab is an answer,
  // and a later write to the same file must not overrule it.
  const openedRef = useRef<{ rootPath: string | null; paths: Set<string> }>({
    rootPath: null,
    paths: new Set(),
  });

  useEffect(() => {
    if (!enabled || !rootPath) {
      return;
    }

    if (openedRef.current.rootPath !== rootPath) {
      openedRef.current = { rootPath, paths: new Set() };
    }
    const opened = openedRef.current.paths;

    const expectedRootKey = watchedRootKey(rootPath);

    return subscribeFileTreeChanges(rootPath, (change) => {
      if (
        watchedRootKey(change.root_path) !== expectedRootKey ||
        watchedRootKey(useFileTreeStore.getState().rootPath ?? '') !==
          expectedRootKey
      ) {
        return;
      }

      const candidates = (change.added_paths ?? [])
        .filter(isAutoPreviewPath)
        .map((relativePath) =>
          resolveFileTreeAbsolutePath(rootPath, relativePath)
        )
        .filter((absolutePath) => !opened.has(absolutePath));

      if (candidates.length === 0) {
        return;
      }

      const opening = candidates.slice(0, MAX_AUTO_OPENED_PREVIEWS);

      const preserveEditableFocus = isEditableElementFocused();

      opening.forEach((absolutePath, index) => {
        // Only the first takes the focus — unless the user is actively typing
        // in an input/composer, in which case all previews open in the background.
        const result = openFilePreviewRef.current(absolutePath, {
          activate: index === 0 && !preserveEditableFocus,
        });
        if (result !== 'unavailable') {
          opened.add(absolutePath);
        }
      });

      const skipped =
        candidates.length -
        opening.length +
        (change.added_paths_truncated ? 1 : 0);
      if (skipped > 0) {
        toast.info(
          translateRef.current('fileTreePanel.autoOpenSkipped', {
            count: skipped,
          })
        );
      }
    });
  }, [enabled, rootPath]);
}
