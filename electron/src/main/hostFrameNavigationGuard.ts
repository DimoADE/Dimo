import type { WebContents, WebFrameMain } from "electron";

export const VISUAL_FRAME_NAME_PREFIX = "dimo-chat-visual:";

type FrameGuardRecord = {
  kind: "visual" | "descendant";
  initialSrcdocCommitted: boolean;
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

function isAboutSrcdocUrl(url: string | undefined | null): boolean {
  if (typeof url !== "string") return false;
  const normalized = url.trim().toLowerCase();
  return normalized === "about:srcdoc" || normalized.startsWith("about:srcdoc#");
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
      initialSrcdocCommitted: false,
    };
    tracked.set(frame, rec);
    return rec;
  }

  let parent = frame.parent;
  while (parent) {
    if (tracked.has(parent) || isVisualFrameName(parent.name)) {
      const rec: FrameGuardRecord = {
        kind: "descendant",
        initialSrcdocCommitted: true,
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
 * - Allows ONLY the initial `about:srcdoc` commit (or same-document `#hash`
 *   scroll on `about:srcdoc`) on a visual frame.
 * - Blocks all subsequent navigations, external URLs, `file:` / `javascript:`,
 *   and any nested subframe navigations via `event.preventDefault()`.
 */
export type FrameGuardWebContents =
  | Pick<WebContents, "on">
  | {
      on: (event: string, listener: (...args: any[]) => void) => unknown;
    };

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
    const record = isVisualFrameOrDescendant(frame, tracked);
    if (!record) return;
    if (record.kind === "visual" && isAboutSrcdocUrl(navEvent.url)) {
      record.initialSrcdocCommitted = true;
    }
  });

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
    if (isAboutSrcdocUrl(url)) {
      if (!record.initialSrcdocCommitted) {
        record.initialSrcdocCommitted = true;
        return;
      }
      if (navEvent.isSameDocument && url.toLowerCase().startsWith("about:srcdoc#")) {
        return;
      }
    }

    navEvent.preventDefault();
  });
}
