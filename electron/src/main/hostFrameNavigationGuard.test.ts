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

  it("allows initial dimo-visual:// commit and same-document hash scroll but blocks cross-frame dimo-visual navigation", () => {
    const emitter = new EventEmitter();
    registerHostFrameNavigationGuard(emitter);

    const tokenA = "a".repeat(32);
    const tokenB = "b".repeat(32);
    const urlA = `dimo-visual://localhost/frame/${tokenA}`;
    const urlB = `dimo-visual://localhost/frame/${tokenB}`;
    const visualFrame = makeFakeFrame(`${VISUAL_FRAME_NAME_PREFIX}${tokenA}`);
    emitter.emit("frame-created", {}, { frame: visualFrame });

    const initialPrevent = vi.fn();
    emitter.emit("will-frame-navigate", {
      preventDefault: initialPrevent,
      url: urlA,
      frame: visualFrame,
      isMainFrame: false,
      isSameDocument: false,
    });
    expect(initialPrevent).not.toHaveBeenCalled();

    const hashPrevent = vi.fn();
    emitter.emit("will-frame-navigate", {
      preventDefault: hashPrevent,
      url: `${urlA}#tab-2`,
      frame: visualFrame,
      isMainFrame: false,
      isSameDocument: true,
    });
    expect(hashPrevent).not.toHaveBeenCalled();

    for (const blockedUrl of [urlB, `${urlB}#tab-2`, urlA, "dimo-app://localhost/"]) {
      const preventDefault = vi.fn();
      emitter.emit("will-frame-navigate", {
        preventDefault,
        url: blockedUrl,
        frame: visualFrame,
        isMainFrame: false,
        isSameDocument: blockedUrl.includes("#"),
      });
      expect(preventDefault).toHaveBeenCalledTimes(1);
    }
  });
});
