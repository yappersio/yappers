import { afterEach, describe, expect, it, vi } from "vitest";
import { installIosKeyboardViewport } from "./iosKeyboardViewport";

vi.mock("./iosRuntime", () => ({ isIosRuntime: () => true }));

afterEach(() => vi.unstubAllGlobals());

describe("iOS keyboard viewport", () => {
  it("keeps the keyboard inset after correcting WKWebView focus scrolling", () => {
    const properties = new Map<string, string>();
    const root = {
      clientHeight: 844,
      dataset: { mobileKeyboard: "" },
      style: { setProperty: (key: string, value: string) => properties.set(key, value) },
    };
    const viewport = Object.assign(new EventTarget(), { height: 844 });
    const host = Object.assign(new EventTarget(), {
      visualViewport: viewport,
      innerHeight: 844,
      scrollX: 0,
      scrollY: 0,
      scrollTo: vi.fn((x: number, y: number) => { host.scrollX = x; host.scrollY = y; }),
    });
    let scheduled: FrameRequestCallback | undefined;
    vi.stubGlobal("window", host);
    vi.stubGlobal("document", Object.assign(new EventTarget(), { documentElement: root }));
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
      scheduled = callback;
      return 1;
    });
    const publish = (event: string) => {
      viewport.dispatchEvent(new Event(event));
      const callback = scheduled;
      scheduled = undefined;
      callback?.(0);
    };
    const expectInset = (height: number, inset: number, state: string) => {
      expect(properties.get("--hub-mobile-viewport-height")).toBe(`${height}px`);
      expect(properties.get("--hub-mobile-keyboard-inset")).toBe(`${inset}px`);
      expect(root.dataset.mobileKeyboard).toBe(state);
    };

    installIosKeyboardViewport();
    expectInset(844, 0, "closed");
    // Recorded on iPhone 12: focus shrinks innerHeight and scrolls the outer view.
    host.innerHeight = viewport.height = 441;
    host.scrollY = 403;
    publish("resize");
    expectInset(441, 403, "open");
    expect(host.scrollY).toBe(0);
    publish("scroll");
    expectInset(441, 403, "open");

    host.innerHeight = viewport.height = 844;
    publish("resize");
    expectInset(844, 0, "closed");
    // Rotation must use the new layout viewport, not a cached portrait height.
    root.clientHeight = 390;
    host.innerHeight = viewport.height = 190;
    publish("resize");
    expectInset(190, 200, "open");
    host.innerHeight = viewport.height = 390;
    publish("resize");
    expectInset(390, 0, "closed");
  });
});
