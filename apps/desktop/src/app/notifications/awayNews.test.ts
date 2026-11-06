import { describe, expect, it } from "vitest";

import { CATCH_UP_LAG_MS, createAwayWindows, quietDelivery } from "./awayNews";

describe("away and catch-up news (m2, m12)", () => {
  it("counts news written before the run started as away", () => {
    const away = createAwayWindows();
    expect(away.isAway(999, null, 1_000)).toBe(true);
    expect(away.isAway(1_000, null, 1_000)).toBe(false);
  });

  it("counts news written while the app was hidden as away once it is back", () => {
    const away = createAwayWindows();
    away.hidden(2_000);
    // Still hidden: an iOS webview that runs in the background keeps notifying.
    expect(away.isAway(2_500, null, 0)).toBe(false);
    away.shown(3_000);
    expect(away.isAway(1_999, null, 0)).toBe(false);
    expect(away.isAway(2_000, null, 0)).toBe(true);
    expect(away.isAway(3_000, null, 0)).toBe(true);
    expect(away.isAway(3_001, null, 0)).toBe(false);
  });

  it("counts news received long after it was written as catch-up, and live news as live", () => {
    const away = createAwayWindows();
    expect(away.isAway(10_000, 10_000 + CATCH_UP_LAG_MS + 1, 0)).toBe(true);
    expect(away.isAway(10_000, 10_000 + CATCH_UP_LAG_MS, 0)).toBe(false);
    // A sender clock ahead of this device is not a catch-up.
    expect(away.isAway(10_000, 9_000, 0)).toBe(false);
  });

  it("keeps the first hide of a period and ignores a show without a hide", () => {
    const away = createAwayWindows();
    away.shown(500);
    expect(away.isAway(500, null, 0)).toBe(false);
    away.hidden(1_000);
    away.hidden(1_500);
    away.shown(2_000);
    expect(away.isAway(1_200, null, 0)).toBe(true);
  });

  it("remembers a bounded number of periods", () => {
    const away = createAwayWindows();
    for (let index = 0; index < 20; index += 1) {
      away.hidden(index * 10);
      away.shown(index * 10 + 5);
    }
    expect(away.isAway(2, null, 0)).toBe(false);
    expect(away.isAway(192, null, 0)).toBe(true);
  });

  it("silences a delivery and leaves nothing as nothing", () => {
    expect(quietDelivery({ toast: true, sound: "direct" })).toEqual({ toast: false, sound: null });
    expect(quietDelivery(null)).toBeNull();
  });
});
