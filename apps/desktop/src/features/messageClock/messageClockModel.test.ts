import { describe, expect, it } from "vitest";

import {
  MACOS_DATE_TIME_URL,
  WINDOWS_DATE_TIME_URL,
  clockAmountParts,
  clockNoticeDue,
  clockSettingsTarget,
} from "./messageClockModel";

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

  it("opens each platform's date and time settings where it can", () => {
    expect(clockSettingsTarget("windows")).toEqual({ kind: "url", url: "ms-settings:dateandtime" });
    expect(WINDOWS_DATE_TIME_URL).toBe("ms-settings:dateandtime");
    expect(clockSettingsTarget("macos")).toEqual({ kind: "url", url: MACOS_DATE_TIME_URL });
    expect(clockSettingsTarget("android")).toEqual({ kind: "android" });
    expect(clockSettingsTarget("linux")).toBeNull();
    expect(clockSettingsTarget("ios")).toBeNull();
  });
});
