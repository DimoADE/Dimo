import crypto from 'node:crypto';

import {
  shell,
  type DownloadItem,
  type Session,
  type WebContents,
} from 'electron';

import {
  BrowserRpcError,
  isAllowedBrowserUrl,
  isSafeBrowserPermission,
  resolveUniqueDownloadPath,
  type BrowserNavigationPolicy,
} from './policy';

const DOWNLOAD_PROGRESS_THROTTLE_MS = 200;

export interface BaseWebContentsHooksContext {
  webRequestHookedSessions: WeakSet<Session>;
  approvedNavigations: Set<string>;
  baseHookedWebContents: WeakSet<WebContents>;
  baseWebContentsCleanups: Map<number, () => void>;
  checkNavigation?: (url: string) => Promise<BrowserNavigationPolicy>;
  resolveContext: () => { tabId: string; profileId: string };
  addApprovedNavigation: (key: string) => void;
  clearApprovedNavigationsForPrefix: (prefix: string) => void;
  onEvent: (payload: Record<string, unknown>) => void;
}

export function installBaseWebContentsNavigationHooks(
  wc: WebContents,
  ctx: BaseWebContentsHooksContext
): void {
  const enforceNavigationFallback = (event: Electron.Event, url: string) => {
    const { tabId } = ctx.resolveContext();
    if (!isAllowedBrowserUrl(url)) {
      event.preventDefault();
      ctx.onEvent({
        kind: 'navigation.blocked',
        tabId,
        url,
      });
      return;
    }
    // When session.webRequest.onBeforeRequest is active, async policy checks
    // run at the network layer so POST form submissions and 3xx redirects are
    // never downgraded to GET via loadURL().
    if (
      !ctx.checkNavigation ||
      url === 'about:blank' ||
      ctx.webRequestHookedSessions.has(wc.session)
    ) {
      return;
    }
    const approvalKey = `${tabId || `wc:${wc.id}`}\0${url}`;
    if (ctx.approvedNavigations.delete(approvalKey)) {
      return;
    }
    event.preventDefault();
    void ctx
      .checkNavigation(url)
      .then((policy) => {
        if (wc.isDestroyed()) {
          return;
        }
        if (policy.preferSystem) {
          void shell.openExternal(url).catch(() => undefined);
          return;
        }
        if (!policy.allowed) {
          ctx.onEvent({
            kind: 'navigation.blocked',
            tabId: ctx.resolveContext().tabId,
            url,
          });
          return;
        }
        ctx.addApprovedNavigation(approvalKey);
        void wc.loadURL(url).catch(() => {
          ctx.approvedNavigations.delete(approvalKey);
        });
      })
      .catch(() => {
        if (!wc.isDestroyed()) {
          ctx.addApprovedNavigation(approvalKey);
          void wc.loadURL(url).catch(() => {
            ctx.approvedNavigations.delete(approvalKey);
          });
        }
      });
  };

  const onWillNavigate = (event: Electron.Event, url: string) => {
    enforceNavigationFallback(event, url);
  };

  const onWillRedirect = (event: Electron.Event, url: string) => {
    enforceNavigationFallback(event, url);
  };

  wc.setWindowOpenHandler(({ url }) => {
    const { tabId, profileId } = ctx.resolveContext();
    if (!isAllowedBrowserUrl(url)) {
      ctx.onEvent({
        kind: 'popup.denied',
        tabId,
        url,
      });
      return { action: 'deny' };
    }
    const openInTab = () => {
      const latest = ctx.resolveContext();
      const newTabId = crypto.randomUUID();
      ctx.onEvent({
        kind: 'tab.open',
        tabId: newTabId,
        sourceTabId: latest.tabId || tabId,
        url,
        profileId: latest.profileId || profileId,
      });
    };
    if (!ctx.checkNavigation || url === 'about:blank') {
      openInTab();
      return { action: 'deny' };
    }
    void ctx
      .checkNavigation(url)
      .then((policy) => {
        if (policy.preferSystem) {
          void shell.openExternal(url).catch(() => undefined);
          return;
        }
        if (!policy.allowed) {
          ctx.onEvent({
            kind: 'popup.denied',
            tabId: ctx.resolveContext().tabId || tabId,
            url,
          });
          return;
        }
        openInTab();
      })
      .catch(() => {
        openInTab();
      });
    return { action: 'deny' };
  });

  const onBaseDestroyed = () => {
    ctx.baseWebContentsCleanups.delete(wc.id);
    ctx.baseHookedWebContents.delete(wc);
    ctx.clearApprovedNavigationsForPrefix(`wc:${wc.id}\0`);
  };

  wc.on('will-navigate', onWillNavigate);
  wc.on('will-redirect', onWillRedirect);
  wc.once('destroyed', onBaseDestroyed);

  ctx.baseWebContentsCleanups.set(wc.id, () => {
    ctx.baseWebContentsCleanups.delete(wc.id);
    ctx.baseHookedWebContents.delete(wc);
    ctx.clearApprovedNavigationsForPrefix(`wc:${wc.id}\0`);
    if (!wc.isDestroyed()) {
      wc.removeListener('will-navigate', onWillNavigate);
      wc.removeListener('will-redirect', onWillRedirect);
      wc.removeListener('destroyed', onBaseDestroyed);
    }
  });
}

export interface SessionHooksContext {
  webRequestHookedSessions: WeakSet<Session>;
  tabIdByWebContentsId: Map<number, string>;
  reservedDownloadPaths: Set<string>;
  checkNavigation?: (url: string) => Promise<BrowserNavigationPolicy>;
  getDownloadsDir: () => string | undefined;
  resolveFallbackTabIdForSession: (sess: Session) => string;
  onEvent: (payload: Record<string, unknown>) => void;
}

export function installSessionSecurityAndDownloadHooks(
  sess: Session,
  ctx: SessionHooksContext
): void {
  // Allow only low-risk browser permissions; deny sensitive device/OS prompts.
  sess.setPermissionRequestHandler?.((_wc, permission, callback) => {
    callback(isSafeBrowserPermission(permission));
  });
  sess.setPermissionCheckHandler?.((_wc, permission) =>
    isSafeBrowserPermission(permission)
  );

  if (sess.webRequest?.onBeforeRequest) {
    ctx.webRequestHookedSessions.add(sess);
    sess.webRequest.onBeforeRequest(
      { urls: ['http://*/*', 'https://*/*'], types: ['mainFrame'] },
      (details, callback) => {
        if (!ctx.checkNavigation) {
          callback({ cancel: false });
          return;
        }
        const wcId = details.webContentsId;
        const tabId =
          (wcId !== undefined ? ctx.tabIdByWebContentsId.get(wcId) : undefined) ??
          ctx.resolveFallbackTabIdForSession(sess);
        const url = details.url;
        void ctx
          .checkNavigation(url)
          .then((policy) => {
            if (policy.preferSystem) {
              void shell.openExternal(url).catch(() => undefined);
              callback({ cancel: true });
              return;
            }
            if (!policy.allowed) {
              ctx.onEvent({
                kind: 'navigation.blocked',
                tabId,
                url,
              });
              callback({ cancel: true });
              return;
            }
            callback({ cancel: false });
          })
          .catch(() => {
            callback({ cancel: false });
          });
      }
    );
  }

  sess.on('will-download', (_event, item: DownloadItem, wc: WebContents) => {
    const tabId =
      ctx.tabIdByWebContentsId.get(wc.id) ??
      (ctx.resolveFallbackTabIdForSession(sess) || undefined);
    const downloadId = crypto.randomUUID();
    const rawFilename = item.getFilename();
    const downloadsDir = ctx.getDownloadsDir();
    let filename = rawFilename;
    let reservedPath: string | null = null;
    if (downloadsDir) {
      const resolved = resolveUniqueDownloadPath(
        downloadsDir,
        rawFilename,
        ctx.reservedDownloadPaths
      );
      filename = resolved.filename;
      reservedPath = resolved.savePath;
      ctx.reservedDownloadPaths.add(reservedPath);
      item.setSavePath(resolved.savePath);
    }
    ctx.onEvent({
      kind: 'download',
      tabId,
      id: downloadId,
      filename,
      url: item.getURL(),
      totalBytes: item.getTotalBytes(),
      receivedBytes: item.getReceivedBytes(),
      state: 'progressing',
    });
    let lastUpdateAt = Date.now();
    let lastState: 'progressing' | 'paused' = 'progressing';
    item.on('updated', () => {
      const state: 'progressing' | 'paused' = item.isPaused()
        ? 'paused'
        : 'progressing';
      const now = Date.now();
      if (
        state === lastState &&
        now - lastUpdateAt < DOWNLOAD_PROGRESS_THROTTLE_MS
      ) {
        return;
      }
      lastUpdateAt = now;
      lastState = state;
      ctx.onEvent({
        kind: 'download',
        tabId,
        id: downloadId,
        filename,
        url: item.getURL(),
        totalBytes: item.getTotalBytes(),
        receivedBytes: item.getReceivedBytes(),
        state,
      });
    });
    item.once('done', (_doneEvent, state) => {
      if (reservedPath) {
        ctx.reservedDownloadPaths.delete(reservedPath);
      }
      ctx.onEvent({
        kind: 'download',
        tabId,
        id: downloadId,
        filename,
        path: item.getSavePath(),
        url: item.getURL(),
        totalBytes: item.getTotalBytes(),
        receivedBytes: item.getReceivedBytes(),
        state,
      });
    });
  });
}

export async function findInWebContents(
  wc: WebContents,
  query: string,
  forward: boolean
): Promise<boolean> {
  if (query.trim().length === 0) {
    wc.stopFindInPage('clearSelection');
    return false;
  }
  return new Promise<boolean>((resolve) => {
    let settled = false;
    const cleanup = () => {
      clearTimeout(timer);
      if (!wc.isDestroyed()) {
        wc.removeListener('found-in-page', onFound);
        wc.removeListener('destroyed', onDestroyed);
      }
    };
    const settle = (found: boolean) => {
      if (settled) {
        return;
      }
      settled = true;
      cleanup();
      resolve(found);
    };
    const timer = setTimeout(() => {
      settle(false);
    }, 1_500);
    const onFound = (
      _event: Electron.Event,
      result: Electron.Result
    ) => {
      if (result.finalUpdate) {
        settle(result.matches > 0);
      }
    };
    const onDestroyed = () => {
      settle(false);
    };
    wc.on('found-in-page', onFound);
    wc.once('destroyed', onDestroyed);
    try {
      wc.findInPage(query, { forward });
    } catch {
      settle(false);
    }
  });
}

export async function executeBrowserCookiesRpc(
  wc: WebContents,
  fallbackUrl: string,
  params: Record<string, unknown>
): Promise<Record<string, unknown>> {
  const cookieJar = wc.session?.cookies;
  if (!cookieJar) {
    throw new BrowserRpcError(
      'capability_unimplemented',
      'session.cookies is not available for this tab'
    );
  }

  const request =
    params.request && typeof params.request === 'object'
      ? (params.request as Record<string, unknown>)
      : params;
  const action =
    typeof request.action === 'string'
      ? request.action.trim().toLowerCase()
      : 'list';
  const name =
    typeof request.name === 'string' && request.name.trim().length > 0
      ? request.name.trim()
      : undefined;
  const value = typeof request.value === 'string' ? request.value : undefined;
  const domain =
    typeof request.domain === 'string' && request.domain.trim().length > 0
      ? request.domain.trim()
      : undefined;
  const requestedUrl =
    typeof request.url === 'string' && request.url.trim().length > 0
      ? request.url.trim()
      : undefined;
  const activeUrl = requestedUrl || wc.getURL() || fallbackUrl;
  const validHttpUrl =
    activeUrl && /^https?:\/\//i.test(activeUrl) ? activeUrl : undefined;

  const serializeCookie = (c: Electron.Cookie) => ({
    name: c.name,
    value: c.value,
    domain: c.domain ?? null,
    path: c.path ?? '/',
    secure: Boolean(c.secure),
    httpOnly: Boolean(c.httpOnly),
    session: Boolean(c.session),
    sameSite: c.sameSite ?? null,
    expirationDate:
      typeof c.expirationDate === 'number' ? c.expirationDate : null,
  });

  if (action === 'list') {
    const filter: Electron.CookiesGetFilter = {};
    if (domain) {
      filter.domain = domain;
    } else if (validHttpUrl) {
      filter.url = validHttpUrl;
    }
    if (name) {
      filter.name = name;
    }
    const list = await cookieJar.get(filter);
    return {
      ok: true,
      url: activeUrl,
      cookies: list.map(serializeCookie),
    };
  }

  if (action === 'get') {
    if (!name) {
      throw new BrowserRpcError(
        'browser_invalid',
        'cookie action "get" requires name'
      );
    }
    const filter: Electron.CookiesGetFilter = { name };
    if (domain) {
      filter.domain = domain;
    } else if (validHttpUrl) {
      filter.url = validHttpUrl;
    }
    const matches = await cookieJar.get(filter);
    const found = matches[0] ?? null;
    return {
      ok: true,
      url: activeUrl,
      name,
      found: found !== null,
      value: found ? found.value : null,
      cookie: found ? serializeCookie(found) : null,
    };
  }

  if (action === 'set') {
    if (!name || value === undefined) {
      throw new BrowserRpcError(
        'browser_invalid',
        'cookie action "set" requires both name and value'
      );
    }
    const targetUrl =
      validHttpUrl ??
      (domain ? `https://${domain.replace(/^\./, '')}/` : undefined);
    if (!targetUrl) {
      throw new BrowserRpcError(
        'browser_invalid',
        'cookie action "set" requires an http(s) tab URL or explicit --url/--domain'
      );
    }
    const details: Electron.CookiesSetDetails = {
      url: targetUrl,
      name,
      value,
      path: '/',
    };
    if (domain) {
      details.domain = domain;
    }
    await cookieJar.set(details);
    return {
      ok: true,
      url: targetUrl,
      name,
    };
  }

  if (action === 'clear') {
    const filter: Electron.CookiesGetFilter = {};
    if (domain) {
      filter.domain = domain;
    } else if (validHttpUrl) {
      filter.url = validHttpUrl;
    }
    if (name) {
      filter.name = name;
    }
    const targets = await cookieJar.get(filter);
    let cleared = 0;
    for (const cookie of targets) {
      const host = (cookie.domain ?? '').replace(/^\./, '');
      const scheme = cookie.secure ? 'https' : 'http';
      const cookiePath = cookie.path?.startsWith('/') ? cookie.path : '/';
      const removalUrl = host
        ? `${scheme}://${host}${cookiePath}`
        : validHttpUrl;
      if (!removalUrl) {
        continue;
      }
      await cookieJar.remove(removalUrl, cookie.name);
      cleared += 1;
    }
    return {
      ok: true,
      url: activeUrl,
      name: name ?? null,
      cleared,
    };
  }

  throw new BrowserRpcError(
    'browser_invalid',
    `unsupported cookie action "${action}"`
  );
}
