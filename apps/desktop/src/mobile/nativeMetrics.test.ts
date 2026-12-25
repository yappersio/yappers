import { afterEach, describe, expect, it, vi } from "vitest";

import { mobileDrawerOpeningPoint, mobileViewportHeight } from "./nativeMetrics";

describe("the phone's viewport height", () => {
  it("lets the iOS visual viewport own the keyboard, also when native insets are stale", () => {
    // The helper has already published the full height after the keyboard closed; the native
    // insets still say half. iOS must follow the visual viewport (m47).
    expect(mobileViewportHeight(844, 441, true)).toBe(844);
    expect(mobileViewportHeight(441, 441, true)).toBe(441);
  });

  it("keeps Android's native IME cap", () => {
    expect(mobileViewportHeight(844, 441, false)).toBe(441);
    expect(mobileViewportHeight(844, null, false)).toBe(844);
  });
});

describe("where a swipe may open a drawer", () => {
  const band = (left: boolean, right: boolean, api = 36) => vi.stubGlobal("window", {
    innerWidth: 400,
    HubMobile: { drawerBand: () => JSON.stringify(api < 29 ? { api } : { api, reserved: left || right, left, right, top: 200, bottom: 400, edge: 24 }) },
  });
  afterEach(() => vi.unstubAllGlobals());

  it("opens both drawers from the bands a channel keeps", () => {
    band(true, true);
    expect(mobileDrawerOpeningPoint(10, 300)).toBe(true);
    expect(mobileDrawerOpeningPoint(390, 300)).toBe(true);
    expect(mobileDrawerOpeningPoint(10, 500)).toBe(false);
  });

  it("leaves a conversation's whole left edge to the system Back", () => {
    band(false, true);
    for (const y of [10, 300, 700]) expect(mobileDrawerOpeningPoint(10, y)).toBe(false);
    expect(mobileDrawerOpeningPoint(390, 300)).toBe(true);
  });

  it("opens from either edge where the system has no Back swipe", () => {
    band(false, false, 28);
    expect(mobileDrawerOpeningPoint(10, 700)).toBe(true);
    expect(mobileDrawerOpeningPoint(200, 300)).toBe(false);
  });
});
