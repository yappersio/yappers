import { describe, expect, it } from "vitest";

import { mobileViewportHeight } from "./nativeMetrics";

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
