import { describe, expect, it } from "vitest";

import {
  BAND_KEYS,
  BLOCKS,
  BLOCK_KEYS,
  EASE,
  JUMP_COVER_AT,
  JUMP_MS,
  JUMP_REVEAL_AT,
  JUMP_TIMELINE,
  LOG_MS,
  LOG_STARTS,
  QUICK_BAND,
  QUICK_COVER_AT,
  QUICK_MS,
  QUICK_REVEAL_AT,
  SLASHES,
  SLASH_MS,
  SLICE_KEYS,
  WC_REF,
  ZOOM_KEYS,
  bandAt,
  cubicBezier,
  easingFunction,
  phaseEnds,
} from "./curves";

describe("Relay curves", () => {
  it("samples cubic Beziers like CSS", () => {
    const ease = cubicBezier(0.16, 1, 0.3, 1);
    expect(ease(0)).toBe(0);
    expect(ease(1)).toBe(1);
    expect(ease(0.5)).toBeGreaterThan(0.9);
    const linear = cubicBezier(0.5, 0.5, 0.5, 0.5);
    for (const t of [0.1, 0.3, 0.7]) expect(linear(t)).toBeCloseTo(t, 3);
    expect(easingFunction("linear")(0.25)).toBe(0.25);
    expect(easingFunction(EASE.snap)(0.5)).toBeCloseTo(0.5, 2);
  });

  it("moves the band through the mockup's pt-bx keys (1400, 700, 540, -620 px at the reference)", () => {
    expect(bandAt(0) * WC_REF).toBeCloseTo(1_400, 5);
    expect(bandAt(0.13) * WC_REF).toBeCloseTo(1_400, 5);
    expect(bandAt(0.38) * WC_REF).toBeCloseTo(700, 5);
    expect(bandAt(0.47) * WC_REF).toBeCloseTo(540, 5);
    expect(bandAt(830 / JUMP_MS) * WC_REF).toBeCloseTo(-620, 5);
    expect(bandAt(1) * WC_REF).toBeCloseTo(-620, 5);
    // The frozen still (p 0.417): the band has passed the middle of the area.
    const still = bandAt(0.417) * WC_REF;
    expect(still).toBeLessThan(700);
    expect(still).toBeGreaterThan(540);
  });

  it("keeps every band and zoom key inside phase A", () => {
    for (const key of [...BAND_KEYS, ...ZOOM_KEYS]) expect(key.at * JUMP_MS).toBeLessThanOrEqual(JUMP_REVEAL_AT + 1e-9);
    for (const key of SLICE_KEYS) expect(key.at * JUMP_MS).toBeLessThanOrEqual(JUMP_REVEAL_AT);
  });
});

describe("Relay jump phases", () => {
  it("ends every A row by revealAt and makes duration phase B's last frame", () => {
    const { a, b } = phaseEnds(JUMP_TIMELINE);
    for (const row of JUMP_TIMELINE) {
      if (row.phase === "A") expect(row.end).toBeLessThanOrEqual(JUMP_REVEAL_AT);
      else expect(row.start).toBeGreaterThanOrEqual(JUMP_REVEAL_AT);
      expect(row.end).toBeGreaterThan(row.start);
    }
    expect(a).toBe(JUMP_REVEAL_AT);
    expect(b).toBe(JUMP_MS);
  });

  it("covers at 150 and reveals at 830 of 1150 (depart 150, relay 680, arrive 320)", () => {
    expect(JUMP_COVER_AT).toBe(150);
    expect(JUMP_REVEAL_AT - JUMP_COVER_AT).toBe(680);
    expect(JUMP_MS - JUMP_REVEAL_AT).toBe(320);
  });

  it("finishes the timed A layers (log, blocks, slashes) inside phase A", () => {
    for (const start of LOG_STARTS) expect(start + LOG_MS).toBeLessThanOrEqual(JUMP_REVEAL_AT);
    for (const block of BLOCKS) {
      expect(BLOCK_KEYS[BLOCK_KEYS.length - 1].at * JUMP_MS + block.delay).toBeLessThanOrEqual(JUMP_REVEAL_AT);
    }
    for (const slash of SLASHES) expect(slash.delay + SLASH_MS).toBeLessThanOrEqual(JUMP_REVEAL_AT);
  });

  it("keeps the quick variant's phases in order and its hold covered", () => {
    expect(QUICK_COVER_AT).toBeLessThan(QUICK_REVEAL_AT);
    expect(QUICK_BAND.start).toBeLessThan(QUICK_REVEAL_AT);
    expect(QUICK_REVEAL_AT + QUICK_BAND.finish).toBeLessThanOrEqual(QUICK_MS);
    // At the hold the colour window (band + 150 + 120, slanted 200 at the top) has passed the area's start.
    expect(QUICK_BAND.hold * WC_REF + 150 + 120 + 200).toBeLessThan(0);
  });
});
