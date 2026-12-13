import { describe, expect, it } from "vitest";

import { CURVE_SAMPLES, curveKeyframes, sampleCurve } from "./sampleCurve";

describe("sampleCurve (design-system 5.3.3 T11)", () => {
  it("samples 33 evenly spaced points, both ends included", () => {
    const values = sampleCurve((t) => t);
    expect(values).toHaveLength(CURVE_SAMPLES);
    expect(values[0]).toBe(0);
    expect(values[16]).toBe(0.5);
    expect(values[32]).toBe(1);
  });

  it("keeps at least two samples", () => {
    expect(sampleCurve((t) => t * 2, 1)).toEqual([0, 2]);
  });

  it("turns samples into keyframes at even offsets", () => {
    const frames = curveKeyframes([0, 0.5, 1], (value) => ({ opacity: value }));
    expect(frames).toEqual([
      { opacity: 0, offset: 0 },
      { opacity: 0.5, offset: 0.5 },
      { opacity: 1, offset: 1 },
    ]);
  });
});
