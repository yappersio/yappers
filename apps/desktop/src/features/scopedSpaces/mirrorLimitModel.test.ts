import { describe, expect, it } from "vitest";

import {
  CUSTOM_STOP,
  DEFAULT_MIRROR_LIMIT_GB,
  GIB,
  MAX_CUSTOM_LIMIT_GB,
  MIRROR_LIMIT_PRESETS_GB,
  UNLIMITED_STOP,
  customGbFor,
  customLimitBytes,
  limitForStop,
  stopForLimit,
} from "./mirrorLimitModel";

describe("mirror limit stops", () => {
  it("are the presets, then Unlimited, then Custom", () => {
    expect(MIRROR_LIMIT_PRESETS_GB).toEqual([5, 10, 25, 50, 100, 250]);
    expect(UNLIMITED_STOP).toBe(6);
    expect(CUSTOM_STOP).toBe(7);
  });

  it("show a preset's limit at its stop, no limit at Unlimited and any other value at Custom", () => {
    MIRROR_LIMIT_PRESETS_GB.forEach((gb, stop) => {
      expect(stopForLimit(gb * GIB, false)).toBe(stop);
      expect(limitForStop(stop, 1)).toBe(gb * GIB);
    });
    expect(stopForLimit(null, false)).toBe(UNLIMITED_STOP);
    expect(stopForLimit(null, true)).toBe(UNLIMITED_STOP);
    expect(stopForLimit(7 * GIB, false)).toBe(CUSTOM_STOP);
    expect(stopForLimit(25 * GIB + 1, false)).toBe(CUSTOM_STOP);
    expect(limitForStop(UNLIMITED_STOP, 7)).toBeNull();
  });

  it("keep Custom chosen on a preset's value while the user is on it", () => {
    expect(stopForLimit(25 * GIB, true)).toBe(CUSTOM_STOP);
    expect(limitForStop(CUSTOM_STOP, 25)).toBe(25 * GIB);
  });
});

describe("a custom mirror limit", () => {
  it("starts at the current limit in whole GB, rounded up, or the default from Unlimited", () => {
    expect(customGbFor(null)).toBe(DEFAULT_MIRROR_LIMIT_GB);
    expect(customGbFor(10 * GIB)).toBe(10);
    expect(customGbFor(10 * GIB + 1)).toBe(11);
    expect(customGbFor(1)).toBe(1);
    expect(limitForStop(CUSTOM_STOP, customGbFor(null))).toBe(25 * GIB);
  });

  it("takes any whole number of GB from 1 up, with no cap below the exact byte bound", () => {
    expect(customLimitBytes(1)).toBe(GIB);
    expect(customLimitBytes(4_000)).toBe(4_000 * GIB);
    expect(customLimitBytes(MAX_CUSTOM_LIMIT_GB)).toBe(MAX_CUSTOM_LIMIT_GB * GIB);
    expect(Number.isSafeInteger(MAX_CUSTOM_LIMIT_GB * GIB)).toBe(true);
    for (const refused of [0, -1, 1.5, Number.NaN, Number.POSITIVE_INFINITY, MAX_CUSTOM_LIMIT_GB + 1]) {
      expect(customLimitBytes(refused)).toBeNull();
    }
    expect(limitForStop(CUSTOM_STOP, 0)).toBe(DEFAULT_MIRROR_LIMIT_GB * GIB);
  });
});
