import { afterEach, describe, expect, it, vi } from "vitest";

import { installTouchFocus } from "./mobileRuntime";

afterEach(() => { vi.unstubAllGlobals(); });

describe("the focus ring on a phone", () => {
  it("shows for a hardware keyboard's Tab and arrows, never for touch or typing", () => {
    const window = new EventTarget();
    vi.stubGlobal("navigator", { userAgent: "Mozilla/5.0 (Linux; Android 14)" });
    vi.stubGlobal("window", window);
    const root = { dataset: {} as DOMStringMap } as HTMLElement;
    const stop = installTouchFocus(root);
    const press = (key: string) => window.dispatchEvent(Object.assign(new Event("keydown"), { key }));
    expect(root.dataset.hubTouch).toBe("");
    press("a");
    expect(root.dataset.hubTouch).toBe("");
    press("Tab");
    expect(root.dataset.hubTouch).toBeUndefined();
    window.dispatchEvent(new Event("pointerdown"));
    expect(root.dataset.hubTouch).toBe("");
    stop();
    expect(root.dataset.hubTouch).toBeUndefined();
  });
});
