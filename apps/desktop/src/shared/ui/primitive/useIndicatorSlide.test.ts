import { describe, expect, it } from "vitest";

import { HANDOFF_MS, invertBox, isHandoff } from "./useIndicatorSlide";

const box = (left: number, top: number, width: number, height: number) => ({ left, top, width, height });

describe("invertBox", () => {
  it("moves an indicator laid out at the new link back to where the old one was", () => {
    // From the Home link to the People link, two 36 px buttons apart.
    expect(invertBox(box(100, 8, 36, 32), box(140, 8, 36, 32))).toEqual({ x: -40, y: 0, scaleX: 1, scaleY: 1 });
    expect(invertBox(box(140, 8, 36, 32), box(100, 8, 36, 32))).toEqual({ x: 40, y: 0, scaleX: 1, scaleY: 1 });
  });

  it("scales about the corner when the targets differ in size (Relay's tabs)", () => {
    expect(invertBox(box(10, 30, 60, 2), box(90, 30, 90, 2))).toEqual({ x: -80, y: 0, scaleX: 60 / 90, scaleY: 1 });
  });

  it("moves along both axes (rows of a list)", () => {
    expect(invertBox(box(0, 200, 300, 44), box(0, 100, 300, 56))).toEqual({
      x: 0,
      y: 100,
      scaleX: 1,
      scaleY: 44 / 56,
    });
  });

  it("is null when nothing moved or either box is empty (a look that hides its indicator)", () => {
    expect(invertBox(box(5, 5, 20, 20), box(5, 5, 20, 20))).toBeNull();
    expect(invertBox(box(0, 0, 0, 0), box(5, 5, 20, 20))).toBeNull();
    expect(invertBox(box(5, 5, 20, 20), box(0, 0, 0, 20))).toBeNull();
  });
});

describe("isHandoff", () => {
  it("is a handoff when the previous indicator left within the window, and not after it", () => {
    expect(isHandoff(1_000, 1_000)).toBe(true);
    expect(isHandoff(1_000, 1_000 + HANDOFF_MS)).toBe(true);
    expect(isHandoff(1_000, 1_000 + HANDOFF_MS + 1)).toBe(false);
  });
});
