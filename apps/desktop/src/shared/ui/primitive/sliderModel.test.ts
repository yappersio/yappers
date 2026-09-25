import { describe, expect, it } from "vitest";

import {
  sliderApplyKeyIntent,
  sliderClamp,
  sliderKeyIntent,
  sliderPageDelta,
  sliderRatioToValue,
  sliderSnap,
  sliderValueText,
  sliderValueToRatio,
  type SliderConfig,
} from "./sliderModel";

const CONFIG: SliderConfig = { min: 0, max: 100, step: 10 };

describe("sliderClamp / sliderSnap", () => {
  it("clamps into [min, max]", () => {
    expect(sliderClamp(-5, CONFIG)).toBe(0);
    expect(sliderClamp(500, CONFIG)).toBe(100);
  });

  it("snaps to the nearest step and clamps the result", () => {
    expect(sliderSnap(24, CONFIG)).toBe(20);
    expect(sliderSnap(26, CONFIG)).toBe(30);
    expect(sliderSnap(97, CONFIG)).toBe(100);
  });

  it("is a no-op when step is 0", () => {
    expect(sliderSnap(24, { min: 0, max: 100, step: 0 })).toBe(24);
  });
});

describe("sliderValueToRatio / sliderRatioToValue", () => {
  it("round-trips a value through its ratio", () => {
    expect(sliderValueToRatio(40, CONFIG)).toBeCloseTo(0.4);
    expect(sliderRatioToValue(0.4, CONFIG)).toBe(40);
  });

  it("clamps ratios outside [0, 1]", () => {
    expect(sliderRatioToValue(-1, CONFIG)).toBe(0);
    expect(sliderRatioToValue(2, CONFIG)).toBe(100);
  });

  it("never divides by zero for a collapsed span", () => {
    expect(sliderValueToRatio(5, { min: 5, max: 5, step: 1 })).toBe(0);
  });
});

describe("sliderPageDelta", () => {
  it("is 10% of the track's span", () => {
    expect(sliderPageDelta(CONFIG)).toBe(10);
    expect(sliderPageDelta({ min: 0, max: 200, step: 1 })).toBe(20);
  });
});

describe("sliderKeyIntent", () => {
  it.each([
    ["ArrowRight", false, { kind: "step", steps: 1 }],
    ["ArrowUp", false, { kind: "step", steps: 1 }],
    ["ArrowLeft", false, { kind: "step", steps: -1 }],
    ["ArrowDown", false, { kind: "step", steps: -1 }],
    ["ArrowRight", true, { kind: "step", steps: 10 }],
    ["ArrowLeft", true, { kind: "step", steps: -10 }],
    ["PageUp", false, { kind: "page", direction: 1 }],
    ["PageDown", false, { kind: "page", direction: -1 }],
    ["Home", false, { kind: "min" }],
    ["End", false, { kind: "max" }],
  ] as const)("maps %s (shift=%s) to %o", (key, shiftKey, expected) => {
    expect(sliderKeyIntent(key, shiftKey)).toEqual(expected);
  });

  it("returns null for a key the slider does not handle", () => {
    expect(sliderKeyIntent("Tab", false)).toBeNull();
    expect(sliderKeyIntent("a", false)).toBeNull();
  });
});

describe("sliderApplyKeyIntent", () => {
  it("steps by one step, or ten with Shift, clamped at the bounds", () => {
    expect(sliderApplyKeyIntent(50, CONFIG, { kind: "step", steps: 1 })).toBe(60);
    expect(sliderApplyKeyIntent(50, CONFIG, { kind: "step", steps: -1 })).toBe(40);
    expect(sliderApplyKeyIntent(95, CONFIG, { kind: "step", steps: 10 })).toBe(100);
    expect(sliderApplyKeyIntent(5, CONFIG, { kind: "step", steps: -10 })).toBe(0);
  });

  it("pages by 10% of the span, snapped to the nearest step", () => {
    expect(sliderApplyKeyIntent(50, CONFIG, { kind: "page", direction: 1 })).toBe(60);
    expect(sliderApplyKeyIntent(50, CONFIG, { kind: "page", direction: -1 })).toBe(40);
  });

  it("jumps straight to the bounds for Home/End", () => {
    expect(sliderApplyKeyIntent(50, CONFIG, { kind: "min" })).toBe(0);
    expect(sliderApplyKeyIntent(50, CONFIG, { kind: "max" })).toBe(100);
  });

  it("a full keydown -> intent -> value pipeline matches the spec end to end", () => {
    const intent = sliderKeyIntent("ArrowUp", false);
    expect(intent).not.toBeNull();
    expect(sliderApplyKeyIntent(0, CONFIG, intent!)).toBe(10);
  });
});

describe("sliderValueText", () => {
  it("falls back to a plain string without a formatter", () => {
    expect(sliderValueText(42)).toBe("42");
  });

  it("uses the formatter when given one", () => {
    expect(sliderValueText(42, (v) => `${v}%`)).toBe("42%");
  });
});

describe("precision and page moves (review Y16)", () => {
  it("rounds a snapped value to the step's precision, never float noise", () => {
    const fine: SliderConfig = { min: 0, max: 1, step: 0.01 };
    expect(sliderApplyKeyIntent(0.4, fine, { kind: "step", steps: 1 })).toBe(0.41);
    expect(sliderSnap(0.30000000000000004, fine)).toBe(0.3);
    expect(sliderRatioToValue(0.123456, fine)).toBe(0.12);
  });

  it("pages by at least one step, so a coarse slider still moves", () => {
    expect(sliderPageDelta({ min: 0, max: 100, step: 30 })).toBe(30);
    expect(sliderApplyKeyIntent(0, { min: 0, max: 100, step: 30 }, { kind: "page", direction: 1 })).toBe(30);
    expect(sliderApplyKeyIntent(0, { min: 0, max: 7, step: 5 }, { kind: "page", direction: 1 })).toBe(5);
  });

  it("a page is 10% of the span in whole steps", () => {
    expect(sliderPageDelta({ min: 0, max: 1, step: 0.01 })).toBe(0.1);
    expect(sliderPageDelta({ min: 0, max: 200, step: 1 })).toBe(20);
  });

  it("never snaps past max", () => {
    expect(sliderSnap(10, { min: 0, max: 10, step: 4 })).toBe(10);
  });
});
