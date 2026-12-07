import { EventEmitter } from "node:events";
import type { WebFrameMain } from "electron";
import { describe, expect, it, vi } from "vitest";
import {
  VISUAL_FRAME_NAME_PREFIX,
  registerHostFrameNavigationGuard,
} from "./hostFrameNavigationGuard";

function makeFakeFrame(
  name: string,
  parent: WebFrameMain | null = null
): WebFrameMain {
  return { name, parent } as unknown as WebFrameMain;
}

describe("registerHostFrameNavigationGuard", () => {
  it("allows initial about:srcdoc commit and same-document hash scroll on visual frames", () => {
    const emitter = new EventEmitter();
    registerHostFrameNavigationGuard(emitter);

    const visualFrame = makeFakeFrame(`${VISUAL_FRAME_NAME_PREFIX}abc123`);
    emitter.emit("frame-created", {}, { frame: visualFrame });

    const initialPrevent = vi.fn();
    emitter.emit("will-frame-navigate", {
      preventDefault: initialPrevent,
      url: "about:srcdoc",
      frame: visualFrame,
      isMainFrame: false,
      isSameDocument: false,
    });
    expect(initialPrevent).not.toHaveBeenCalled();

    const hashPrevent = vi.fn();
    emitter.emit("will-frame-navigate", {
      preventDefault: hashPrevent,
      url: "about:srcdoc#section-2",
      frame: visualFrame,
      isMainFrame: false,
      isSameDocument: true,
    });
    expect(hashPrevent).not.toHaveBeenCalled();
  });

  it("blocks subsequent navigations and external URLs on tracked visual frames", () => {
    const emitter = new EventEmitter();
    registerHostFrameNavigationGuard(emitter);

    const visualFrame = makeFakeFrame(`${VISUAL_FRAME_NAME_PREFIX}deadbeef`);
    emitter.emit("frame-created", {}, { frame: visualFrame });
    emitter.emit("did-start-navigation", {
      url: "about:srcdoc",
      frame: visualFrame,
    });

    for (const badUrl of [
      "https://evil.example/phish",
      "file:///etc/passwd",
      "javascript:alert(1)",
      "about:srcdoc",
    ]) {
      const preventDefault = vi.fn();
      emitter.emit("will-frame-navigate", {
        preventDefault,
        url: badUrl,
        frame: visualFrame,
        isMainFrame: false,
        isSameDocument: false,
      });
      expect(preventDefault).toHaveBeenCalledTimes(1);
    }
  });

  it("blocks all navigations inside descendant frames of a visual frame", () => {
    const emitter = new EventEmitter();
    registerHostFrameNavigationGuard(emitter);

    const visualFrame = makeFakeFrame(`${VISUAL_FRAME_NAME_PREFIX}parent1`);
    const nestedChild = makeFakeFrame("nested-inner", visualFrame);
    emitter.emit("frame-created", {}, { frame: visualFrame });
    emitter.emit("frame-created", {}, { frame: nestedChild });

    const preventDefault = vi.fn();
    emitter.emit("will-frame-navigate", {
      preventDefault,
      url: "about:srcdoc",
      frame: nestedChild,
      isMainFrame: false,
      isSameDocument: false,
    });
    expect(preventDefault).toHaveBeenCalledTimes(1);
  });

  it("does not interfere with main frame or unrelated non-visual iframes", () => {
    const emitter = new EventEmitter();
    registerHostFrameNavigationGuard(emitter);

    const regularFrame = makeFakeFrame("plugin-surface-frame");
    emitter.emit("frame-created", {}, { frame: regularFrame });

    const preventDefault = vi.fn();
    emitter.emit("will-frame-navigate", {
      preventDefault,
      url: "https://example.com/embed",
      frame: regularFrame,
      isMainFrame: false,
      isSameDocument: false,
    });
    expect(preventDefault).not.toHaveBeenCalled();
  });
});
