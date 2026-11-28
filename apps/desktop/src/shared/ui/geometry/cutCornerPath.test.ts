import { describe, expect, it } from "vitest";

import { cutCornerRingPath } from "./cutCornerPath";

describe("Relay's cut-corner path", () => {
  it("turns corner lengths and the line width into one inset ring", () => {
    expect(
      cutCornerRingPath(100, 50, { tl: 10, tr: 0, br: 10, bl: 0 }, 1),
    ).toBe(
      "M10.207 0.5L99.5 0.5L99.5 39.793L89.793 49.5L0.5 49.5L0.5 10.207L10.207 0.5Z",
    );
  });

  it("keeps every square corner square and insets all four sides", () => {
    expect(cutCornerRingPath(20, 10, { tl: 0, tr: 0, br: 0, bl: 0 }, 2)).toBe(
      "M1 1L19 1L19 9L1 9L1 1Z",
    );
  });

  it("leaves a shared side to the pane gap", () => {
    expect(
      cutCornerRingPath(100, 50, { tl: 10, tr: 0, br: 10, bl: 0 }, 1, ["top", "left"]),
    ).toBe("M99.5 0.5L99.5 39.793L89.793 49.5L0.5 49.5");
  });

  it("clips an over-long cut and tolerates missing values", () => {
    expect(
      cutCornerRingPath(10, 10, { tl: 100, tr: Number.NaN, br: -4, bl: 0 }, 1),
    ).toBe("M5.207 0.5L9.5 0.5L9.5 9.5L0.5 9.5L0.5 5.207L5.207 0.5Z");
  });
});
