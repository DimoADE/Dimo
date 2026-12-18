import type { WebContents, WebFrameMain } from "electron";
import { DESKTOP_VISUAL_SCHEME } from "../shared/ipcContract";

export const VISUAL_FRAME_NAME_PREFIX = "dimo-chat-visual:";
const VISUAL_DOCUMENT_URL_RE = new RegExp(
  `^${DESKTOP_VISUAL_SCHEME}:\\/\\/localhost\\/frame\\/[a-f0-9]{32}(?:#.*)?$`,
  "i"
);

type FrameGuardRecord = {
  kind: "visual" | "descendant";
  initialNavigationAllowed: boolean;
  initialCommitted: boolean;
  initialBaseUrl: string | null;
};

type FrameNavEvent = {
  preventDefault: () => void;
  url?: string;
  frame?: WebFrameMain | null;
  isMainFrame?: boolean;
  isSameDocument?: boolean;
};

function isVisualFrameName(name: string | undefined | null): boolean {
  return typeof name === "string" && name.startsWith(VISUAL_FRAME_NAME_PREFIX);
}

function isAllowedVisualInitialUrl(url: string | undefined | null): boolean {
  if (typeof url !== "string") return false;
  const normalized = url.trim().toLowerCase();
  if (normalized === "about:srcdoc" || normalized.startsWith("about:srcdoc#")) {
    return true;
  }
  return VISUAL_DOCUMENT_URL_RE.test(normalized);
}

function normalizeVisualBaseUrl(url: string): string {
  const trimmed = url.trim().toLowerCase();
  const hashIdx = trimmed.indexOf("#");
  return hashIdx >= 0 ? trimmed.slice(0, hashIdx) : trimmed;
}

function isVisualFrameOrDescendant(
  frame: WebFrameMain | null | undefined,
  tracked: WeakMap<WebFrameMain, FrameGuardRecord>
): FrameGuardRecord | null {
  if (!frame) return null;
  const existing = tracked.get(frame);
  if (existing) return existing;

  if (isVisualFrameName(frame.name)) {
    const rec: FrameGuardRecord = {
      kind: "visual",
      initialNavigationAllowed: false,
      initialCommitted: false,
      initialBaseUrl: null,
    };
    tracked.set(frame, rec);
    return rec;
  }

  let parent = frame.parent;
  while (parent) {
    if (tracked.has(parent) || isVisualFrameName(parent.name)) {
      const rec: FrameGuardRecord = {
        kind: "descendant",
        initialNavigationAllowed: true,
        initialCommitted: true,
        initialBaseUrl: null,
      };
      tracked.set(frame, rec);
      return rec;
    }
    parent = parent.parent;
  }
  return null;
}

/**
 * Hardens all `dimo-chat-visual:*` sandboxed visual iframes (and any attempted
 * nested child frames) inside a BrowserWindow's WebContents:
 * - Tracks visual frames on `frame-created` in a WeakMap.
 * - Allows ONLY the initial `about:srcdoc` or `dimo-visual://localhost/frame/<token>`
 *   commit (plus same-document `#hash` scroll on that exact initial URL).
 * - Marks commitment on `did-frame-navigate` (never `did-start-navigation`, which
 *   fires *before* `will-frame-navigate` for `dimo-visual://` in Chromium and would
 *   otherwise cause the guard to block its own initial frame load).
 * - Blocks all subsequent navigations, external URLs, `file:` / `javascript:`,
 *   different `dimo-visual://` frames, and any nested subframe navigations via
 *   `event.preventDefault()`.
 */
export type FrameGuardWebContents =
  | Pick<WebContents, "on" | "mainFrame">
  | {
      on: (event: string, listener: (...args: any[]) => void) => unknown;
      mainFrame?: { framesInSubtree?: readonly WebFrameMain[] } | null;
    };

function resolveFrameById(
  webContents: FrameGuardWebContents,
  frameProcessId: unknown,
  frameRoutingId: unknown
): WebFrameMain | null {
  if (typeof frameProcessId !== "number" || typeof frameRoutingId !== "number") {
    return null;
  }
  const frames = webContents.mainFrame?.framesInSubtree;
  if (!Array.isArray(frames)) {
    return null;
  }
  for (const candidate of frames) {
    if (
      candidate.processId === frameProcessId &&
      candidate.routingId === frameRoutingId
    ) {
      return candidate;
    }
  }
  return null;
}

export function registerHostFrameNavigationGuard(
  webContents: FrameGuardWebContents
): void {
  const tracked = new WeakMap<WebFrameMain, FrameGuardRecord>();
  const onEvent = (
    event: string,
    listener: (...args: unknown[]) => void
  ) => {
    (webContents as { on: (e: string, l: (...a: unknown[]) => void) => unknown }).on(
      event,
      listener
    );
  };

  onEvent("frame-created", (_event, details) => {
    const frame = (details as { frame?: WebFrameMain | null })?.frame;
    if (!frame) return;
    isVisualFrameOrDescendant(frame, tracked);
  });

  onEvent("did-start-navigation", (event) => {
    const navEvent = event as unknown as FrameNavEvent;
    const frame = navEvent.frame;
    if (!frame) return;
    // Register tracking only; do NOT mark initialCommitted here because
    // Chromium emits `did-start-navigation` before `will-frame-navigate`.
    isVisualFrameOrDescendant(frame, tracked);
  });

  onEvent(
    "did-frame-navigate",
    (
      event,
      url,
      _httpResponseCode,
      _httpStatusText,
      isMainFrame,
      frameProcessId,
      frameRoutingId
    ) => {
      if (isMainFrame) return;
      const navEvent = event as unknown as Partial<FrameNavEvent> | undefined;
      const resolvedUrl =
        typeof url === "string"
          ? url
          : typeof navEvent?.url === "string"
            ? navEvent.url
            : "";
      const frame =
        navEvent?.frame ??
        resolveFrameById(webContents, frameProcessId, frameRoutingId);
      if (!frame) return;
      const record = isVisualFrameOrDescendant(frame, tracked);
      if (!record) return;
      if (record.kind === "visual" && isAllowedVisualInitialUrl(resolvedUrl)) {
        record.initialCommitted = true;
        if (!record.initialBaseUrl) {
          record.initialBaseUrl = normalizeVisualBaseUrl(resolvedUrl);
        }
      }
    }
  );

  onEvent("will-frame-navigate", (event) => {
    const navEvent = event as unknown as FrameNavEvent;
    const frame = navEvent.frame;
    if (!frame || navEvent.isMainFrame) return;

    const record = isVisualFrameOrDescendant(frame, tracked);
    if (!record) return;

    if (record.kind === "descendant") {
      navEvent.preventDefault();
      return;
    }

    const url = navEvent.url ?? "";
    if (isAllowedVisualInitialUrl(url)) {
      const baseUrl = normalizeVisualBaseUrl(url);
      if (!record.initialNavigationAllowed && !record.initialCommitted) {
        record.initialNavigationAllowed = true;
        record.initialBaseUrl = baseUrl;
        return;
      }
      if (
        navEvent.isSameDocument &&
        url.includes("#") &&
        record.initialBaseUrl === baseUrl
      ) {
        return;
      }
    }

    navEvent.preventDefault();
  });
}
