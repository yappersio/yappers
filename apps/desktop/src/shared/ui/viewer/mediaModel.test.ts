import { describe, expect, it } from "vitest";

import { formatClock, hasDuration, seekTarget, stepVolume, volumeGlyph } from "./mediaModel";

describe("formatClock", () => {
  it("writes minutes and seconds, and hours from an hour up", () => {
    expect(formatClock(0)).toBe("0:00");
    expect(formatClock(7.9)).toBe("0:07");
    expect(formatClock(187)).toBe("3:07");
    expect(formatClock(3_599)).toBe("59:59");
    expect(formatClock(3_723)).toBe("1:02:03");
  });

  it("writes a length that is not known yet as zero", () => {
    expect(formatClock(Number.NaN)).toBe("0:00");
    expect(formatClock(Number.POSITIVE_INFINITY)).toBe("0:00");
    expect(formatClock(-4)).toBe("0:00");
  });
});

describe("hasDuration", () => {
  it("is false for an unknown, infinite or empty length", () => {
    expect(hasDuration(Number.NaN)).toBe(false);
    expect(hasDuration(Number.POSITIVE_INFINITY)).toBe(false);
    expect(hasDuration(0)).toBe(false);
    expect(hasDuration(12.5)).toBe(true);
  });
});

describe("seekTarget", () => {
  it("moves by the delta and stays inside the media", () => {
    expect(seekTarget(30, 5, 100)).toBe(35);
    expect(seekTarget(30, -5, 100)).toBe(25);
    expect(seekTarget(2, -5, 100)).toBe(0);
    expect(seekTarget(98, 5, 100)).toBe(100);
  });

  it("does not run past where it is while the length is unknown", () => {
    expect(seekTarget(10, 5, Number.NaN)).toBe(10);
    expect(seekTarget(10, -5, Number.POSITIVE_INFINITY)).toBe(5);
  });
});

describe("stepVolume", () => {
  it("steps in whole percent and stays between silence and full", () => {
    expect(stepVolume(0.5, 0.05)).toBe(0.55);
    expect(stepVolume(0.7, -0.05)).toBe(0.65);
    expect(stepVolume(0.98, 0.05)).toBe(1);
    expect(stepVolume(0.02, -0.05)).toBe(0);
  });
});

describe("volumeGlyph", () => {
  it("shows a muted speaker for a mute or silence, and low or high by level", () => {
    expect(volumeGlyph(0.8, true)).toBe("muted");
    expect(volumeGlyph(0, false)).toBe("muted");
    expect(volumeGlyph(0.3, false)).toBe("low");
    expect(volumeGlyph(0.5, false)).toBe("high");
    expect(volumeGlyph(1, false)).toBe("high");
  });
});
