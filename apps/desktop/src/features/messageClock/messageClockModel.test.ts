import { describe, expect, it } from "vitest";

import { clockAmountParts, clockCorrected, clockNoticeDue, clockPlatform } from "./messageClockModel";

describe("the clock notice (#37)", () => {
  it("shows from 10 s on, at most once a day", () => {
    const day = 24 * 60 * 60 * 1_000;
    expect(clockNoticeDue(null, null, 0)).toBe(false);
    expect(clockNoticeDue(9_999, null, 0)).toBe(false);
    expect(clockNoticeDue(-10_000, null, 0)).toBe(true);
    expect(clockNoticeDue(45_000, 1_000, 1_000 + day - 1)).toBe(false);
    expect(clockNoticeDue(45_000, 1_000, 1_000 + day)).toBe(true);
    // A last time in the future (the clock was set back) does not hold it off.
    expect(clockNoticeDue(45_000, 5 * day, day)).toBe(true);
  });

  it("says the offset in one rounded unit", () => {
    expect(clockAmountParts(45_400)).toEqual({ unit: "second", value: 45 });
    expect(clockAmountParts(-119_000)).toEqual({ unit: "second", value: 119 });
    expect(clockAmountParts(150_000)).toEqual({ unit: "minute", value: 3 });
    expect(clockAmountParts(3 * 3_600_000)).toEqual({ unit: "hour", value: 3 });
  });

  it("tells a day or more apart: messages then keep this device's time", () => {
    const day = 24 * 60 * 60 * 1_000;
    expect(clockCorrected(day - 1)).toBe(true);
    expect(clockCorrected(-(day - 1))).toBe(true);
    expect(clockCorrected(day)).toBe(false);
    expect(clockCorrected(-3 * day)).toBe(false);
  });

  it("finds the platform whose steps help", () => {
    expect(clockPlatform("Mozilla/5.0 (Linux; Android 14; Pixel 8)")).toBe("android");
    expect(clockPlatform("Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X)")).toBe("ios");
    expect(clockPlatform("Mozilla/5.0 (Windows NT 10.0; Win64; x64)")).toBe("windows");
    expect(clockPlatform("Mozilla/5.0 (Macintosh; Intel Mac OS X 14_0)")).toBe("macos");
    expect(clockPlatform("Mozilla/5.0 (X11; Linux x86_64)")).toBe("linux");
  });
});
