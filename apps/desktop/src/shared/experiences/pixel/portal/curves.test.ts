import { describe, expect, it } from "vitest";

import {
  BLINK_KEYS,
  BLOCK_SPAN,
  LAST_DITHER_OUT,
  PORTAL_COVER_AT_MS,
  PORTAL_DURATION_MS,
  PORTAL_MS,
  PORTAL_REVEAL,
  PORTAL_REVEAL_AT_MS,
  PORTAL_STILL,
  REBUILD,
  blockState,
  blockTiming,
  heldKeys,
  meterFillAt,
} from "./curves";
import { PIXEL_ART_VERSION } from "../artVersion";
import { artworkCrop, meterFill, pictureKey } from "./layers";

/** Every block's timing on the mockup's 30 x 17 grid, origin at the bottom left. */
function grid() {
  const bayer = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
  const origin = { x: 24, y: 816 - 24 };
  const maxD = Math.hypot(1440 - origin.x, origin.y);
  const timings = [];
  for (let r = 0; r < 17; r += 1) {
    for (let c = 0; c < 30; c += 1) {
      for (const j of [0, 0.5, 0.999]) {
        const b = bayer[(r % 4) * 4 + (c % 4)] / 16;
        const d = Math.hypot(c * 48 + 24 - origin.x, r * 48 + 24 - origin.y) / maxD;
        timings.push(blockTiming(b, d, j));
      }
    }
  }
  return timings;
}

describe("the block rebuild's clock", () => {
  const timings = grid();

  it("covers everything by coverAt: every block is sharp by then", () => {
    for (const timing of timings) expect(blockState(timing, PORTAL_COVER_AT_MS / PORTAL_MS)).not.toMatch(/^(none|in)/);
  });

  it("dithers nothing out before revealAt, and every block lands before its own dither-out", () => {
    for (const timing of timings) {
      expect(timing.d0).toBeGreaterThanOrEqual(PORTAL_REVEAL);
      expect(timing.d0).toBeGreaterThanOrEqual(timing.s + BLOCK_SPAN);
      expect(timing.d0).toBeLessThanOrEqual(LAST_DITHER_OUT);
      expect(blockState(timing, PORTAL_REVEAL_AT_MS / PORTAL_MS - 0.001)).not.toMatch(/^(o|gone)/);
    }
  });

  it("ends with every block gone by the duration", () => {
    for (const timing of timings) expect(blockState(timing, PORTAL_DURATION_MS / PORTAL_MS)).toBe("gone");
  });

  it("walks a block through the mockup's states in order", () => {
    const timing = { a0: 0.01, s: 0.3, d0: 0.7 };
    const seen: string[] = [];
    for (let t = 0; t <= 1; t += 0.001) {
      const state = blockState(timing, t);
      if (seen[seen.length - 1] !== state) seen.push(state);
    }
    expect(seen).toEqual(["none", "in25", "in50", "in75", ...REBUILD.map(([, name]) => name), "o75", "o50", "o25", "gone"]);
  });

  it("freezes the mockup's still inside phase A", () => {
    expect(PORTAL_STILL * PORTAL_MS).toBeLessThan(PORTAL_REVEAL_AT_MS);
  });
});

describe("the travel card's meter", () => {
  it("fills 9 segments by the still, 11 by revealAt and all 16 by 0.8", () => {
    const filled = (t: number) => Array.from({ length: 16 }, (_, k) => meterFillAt(k)).filter((at) => at <= t).length;
    expect(filled(PORTAL_STILL)).toBe(9);
    expect(filled(PORTAL_REVEAL)).toBe(11);
    expect(filled(0.8)).toBe(16);
  });
});

describe("the meter fill's poses", () => {
  it("steps a sixteenth of its own width per segment (a pitch at every scale, no pixel literal)", () => {
    expect(meterFill(0)).toBe("translateX(-100%)");
    expect(meterFill(9)).toBe("translateX(-43.75%)");
    expect(meterFill(16)).toBe("translateX(0%)");
  });
});

describe("the portal pictures' keys", () => {
  const area = { x: 0, y: 84, w: 1440, h: 816 };

  it("carry the generator's version for a generated place, never for an artwork's crop", () => {
    const generated = pictureKey({ kind: "generated", seed: "space-1", variant: 0 }, area, "pixel-light", 1);
    expect(generated).toContain(`@${PIXEL_ART_VERSION}`);
    const artwork = pictureKey({ kind: "artwork", id: "tokyo" }, area, "pixel-light", 1);
    expect(artwork).not.toContain(`@${PIXEL_ART_VERSION}`);
  });
});

describe("held keyframes", () => {
  it("hold each value until the next offset", () => {
    expect(heldKeys([[0, { opacity: 1 }]])[0]).toEqual({ offset: 0, easing: "steps(1, jump-end)", opacity: 1 });
    expect(BLINK_KEYS.map((key) => key.offset)).toEqual([0, 0.71, 1]);
  });
});

describe("the artworks' framing", () => {
  it("reproduces the mockup's geometry over its 1440 x 816 stage", () => {
    const tokyo = artworkCrop("tokyo", { w: 1440, h: 816 });
    const scaleTokyo = 1440 / tokyo.sw;
    expect(2944 * scaleTokyo).toBeCloseTo(1700, -1);
    expect(-tokyo.sx * scaleTokyo).toBeCloseTo(-12, 0);
    expect(tokyo.sy).toBeCloseTo(0, 5);
    const istanbul = artworkCrop("istanbul", { w: 1440, h: 816 });
    const scale = 1440 / istanbul.sw;
    expect(1648 * scale).toBeCloseTo(1075, 0);
    expect(-istanbul.sx * scale).toBeCloseTo(-469, 0);
    expect(-istanbul.sy * scale).toBeCloseTo(-188, 0);
  });
});
