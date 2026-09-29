import { describe, expect, it } from "vitest";

import { KEEP_BLOCK, KEEP_INLINE, clampDragDelta } from "./dialogDragModel";

const VIEWPORT = { width: 1440, height: 900 };
/** A 1000 x 700 window centred in the viewport. */
const START = { left: 220, top: 100, width: 1000, height: 700 };

describe("clampDragDelta", () => {
  it("lets the window move freely while it stays well on screen", () => {
    expect(clampDragDelta(START, { x: 100, y: -50 }, VIEWPORT)).toEqual({ x: 100, y: -50 });
    expect(clampDragDelta(START, { x: 0, y: 0 }, VIEWPORT)).toEqual({ x: 0, y: 0 });
  });

  it("keeps a strip of the window's width on screen at either side", () => {
    const right = clampDragDelta(START, { x: 5_000, y: 0 }, VIEWPORT);
    expect(START.left + right.x).toBe(VIEWPORT.width - KEEP_INLINE);
    const left = clampDragDelta(START, { x: -5_000, y: 0 }, VIEWPORT);
    expect(START.left + left.x + START.width).toBe(KEEP_INLINE);
  });

  it("keeps the header between the top and the bottom of the viewport", () => {
    const up = clampDragDelta(START, { x: 0, y: -5_000 }, VIEWPORT);
    expect(START.top + up.y).toBe(0);
    const down = clampDragDelta(START, { x: 0, y: 5_000 }, VIEWPORT);
    expect(START.top + down.y).toBe(VIEWPORT.height - KEEP_BLOCK);
  });

  it("still answers in a viewport smaller than the strip it keeps", () => {
    const tiny = clampDragDelta(START, { x: 40, y: 40 }, { width: 100, height: 40 });
    expect(Number.isFinite(tiny.x) && Number.isFinite(tiny.y)).toBe(true);
  });
});
