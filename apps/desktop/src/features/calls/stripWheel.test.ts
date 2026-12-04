import { describe, expect, it } from "vitest";

import { stripWheelDelta, type StripScrollBox } from "./stripWheel";

const row: StripScrollBox = { scrollWidth: 1200, clientWidth: 700, scrollHeight: 230, clientHeight: 230, scrollLeft: 100 };
const wheel = (deltaY: number, deltaX = 0, ctrlKey = false) => ({ deltaX, deltaY, ctrlKey });

describe("a mouse wheel over a strip that scrolls sideways", () => {
  it("moves the strip by the wheel's distance", () => {
    expect(stripWheelDelta(row, wheel(120))).toBe(120);
    expect(stripWheelDelta(row, wheel(-120))).toBe(-120);
  });

  it("leaves a strip with nothing to scroll sideways, or one that scrolls vertically", () => {
    expect(stripWheelDelta({ ...row, scrollWidth: 700 }, wheel(120))).toBeNull();
    expect(stripWheelDelta({ ...row, scrollHeight: 900 }, wheel(120))).toBeNull();
  });

  it("leaves a trackpad's sideways turn and a zoom press alone", () => {
    expect(stripWheelDelta(row, wheel(10, 60))).toBeNull();
    expect(stripWheelDelta(row, wheel(120, 0, true))).toBeNull();
  });

  it("hands the wheel on at the edge it points to", () => {
    expect(stripWheelDelta({ ...row, scrollLeft: 0 }, wheel(-120))).toBeNull();
    expect(stripWheelDelta({ ...row, scrollLeft: 500 }, wheel(120))).toBeNull();
    expect(stripWheelDelta({ ...row, scrollLeft: 0 }, wheel(120))).toBe(120);
  });
});
