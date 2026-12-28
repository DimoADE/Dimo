import { backendCall, backendListen } from '@/lib/backendTransport';
import { getBackendTransport } from '@/lib/transport/transportRegistry';

/** One `file-tree-stream` message, as the host emits it. */
export interface FileTreeChange {
  root_path: string;
  /** Root-relative, forward-slashed paths of files created in this batch. */
  added_paths?: string[] | null;
  /** Whether the host capped `added_paths` and dropped entries. */
  added_paths_truncated?: boolean | null;
  /** Root-relative, forward-slashed directory paths whose contents changed. */
  changed_dirs?: string[] | null;
  /** Whether the host capped `changed_dirs` and dropped entries. */
  changed_dirs_truncated?: boolean | null;
}

export type FileTreeChangeHandler = (change: FileTreeChange) => void;

function stripWindowsExtendedPathPrefix(path: string): string {
  return path
    .replace(/^\\\\\?\\UNC\\/i, '\\\\')
    .replace(/^\\\\\?\\/i, '')
    .replace(/^\/\?\//i, '')
    .replace(/^\\\?\\/i, '');
}

/** The root the host reports is the same directory, spelled differently. */
export function normalizeWatchedPath(path: string) {
  return stripWindowsExtendedPathPrefix(path)
    .replaceAll('\\', '/')
    .replace(/\/+$/, '');
}

function watchedPathKey(path: string): string {
  const normalized = normalizeWatchedPath(path);
  return /^[a-zA-Z]:(?:\/|$)/.test(normalized)
    ? normalized.toLowerCase()
    : normalized;
}

interface RootSubscription {
  handlers: Set<FileTreeChangeHandler>;
  matchedKeys: Set<string>;
  dispose: () => void;
}

const subscriptions = new Map<string, RootSubscription>();

/**
 * Watch one workspace root for file tree changes, shared by every caller.
 *
 * The host streams one channel per root, so a second listener would duplicate
 * the transport work — and on a remote host, where each listener opens its own
 * pump, could deliver the same change twice. Callers subscribe here instead and
 * the underlying listener lives until the last of them unsubscribes.
 */
export function subscribeFileTreeChanges(
  rootPath: string,
  handler: FileTreeChangeHandler
): () => void {
  const key = watchedPathKey(rootPath);
  const existing = subscriptions.get(key);

  if (existing) {
    existing.handlers.add(handler);
    return () => removeHandler(key, handler);
  }

  const handlers = new Set<FileTreeChangeHandler>([handler]);
  const matchedKeys = new Set<string>([key]);
  const subscription: RootSubscription = {
    handlers,
    matchedKeys,
    dispose: () => undefined,
  };
  subscriptions.set(key, subscription);

  let cancelled = false;
  let unlisten: (() => void) | null = null;

  const subscribe = () => {
    void backendCall<{ root_path?: string } | null>(
      'subscribe_file_tree_stream',
      { rootPath }
    )
      .then((result) => {
        if (cancelled) return;
        const canonicalRoot = result?.root_path?.trim();
        if (canonicalRoot) {
          matchedKeys.add(watchedPathKey(canonicalRoot));
        }
      })
      .catch((error) => {
        console.error('Failed to subscribe file tree stream:', error);
      });
  };
  const stopReconnect = getBackendTransport().onReconnected?.(() => {
    if (cancelled) return;
    subscribe();
    for (const current of handlers)
      current({
        root_path: rootPath,
        added_paths_truncated: true,
        changed_dirs_truncated: true,
      });
  });

  void backendListen<FileTreeChange>('file-tree-stream', (payload) => {
    if (cancelled) {
      return;
    }

    if (!matchedKeys.has(watchedPathKey(payload.root_path))) {
      return;
    }

    for (const current of subscription.handlers) {
      current(payload);
    }
  })
    .then((dispose) => {
      if (cancelled) {
        dispose();
        return;
      }
      unlisten = dispose;
      subscribe();
    })
    .catch((error) => {
      console.error('Failed to listen for file tree updates:', error);
    });

  subscription.dispose = () => {
    cancelled = true;
    stopReconnect?.();
    unlisten?.();
  };

  return () => removeHandler(key, handler);
}

function removeHandler(key: string, handler: FileTreeChangeHandler) {
  const subscription = subscriptions.get(key);
  if (!subscription || !subscription.handlers.delete(handler)) {
    return;
  }

  if (subscription.handlers.size === 0) {
    subscriptions.delete(key);
    subscription.dispose();
  }
}
