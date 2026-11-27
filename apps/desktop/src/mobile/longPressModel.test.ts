import { describe, expect, it } from "vitest";

import { LONG_PRESS_MS, LONG_PRESS_SLOP_PX, movedPastSlop, startsLongPress } from "./longPressModel";

describe("startsLongPress", () => {
  it("accepts the first touch or pen contact with the main button only", () => {
    expect(startsLongPress({ isPrimary: true, pointerType: "touch", button: 0 })).toBe(true);
    expect(startsLongPress({ isPrimary: true, pointerType: "pen", button: 0 })).toBe(true);
    expect(startsLongPress({ isPrimary: true, pointerType: "mouse", button: 0 })).toBe(false);
    expect(startsLongPress({ isPrimary: false, pointerType: "touch", button: 0 })).toBe(false);
    expect(startsLongPress({ isPrimary: true, pointerType: "touch", button: 2 })).toBe(false);
  });
});

describe("movedPastSlop", () => {
  it("lets the finger rest within the slop and cancels beyond it, in any direction", () => {
    const from = { x: 100, y: 100 };
    expect(movedPastSlop(from, { x: 100, y: 100 })).toBe(false);
    expect(movedPastSlop(from, { x: 100 + LONG_PRESS_SLOP_PX, y: 100 })).toBe(false);
    expect(movedPastSlop(from, { x: 100, y: 100 + LONG_PRESS_SLOP_PX + 1 })).toBe(true);
    expect(movedPastSlop(from, { x: 92, y: 92 })).toBe(true);
    expect(movedPastSlop(from, { x: 106, y: 106 }, 20)).toBe(false);
  });

  it("holds for half a second", () => {
    expect(LONG_PRESS_MS).toBe(500);
  });
});
