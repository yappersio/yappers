import { describe, expect, it } from "vitest";

import {
  APEX_Y,
  BEACON_REACH,
  arcActionLimit,
  arcXRight,
  BEACON_SIZES,
  arcY,
  beaconPose,
  glintKeyframes,
} from "./geometry";

describe("the globe's geometry", () => {
  it("stands the focused beacon at the apex, 58 px, and the rest smaller and symmetric", () => {
    const focus = beaconPose(0, 1440);
    expect(focus).toMatchObject({ x: 720, y: APEX_Y, size: 58, scale: 1, act: 1, label: 1, reachable: true });
    const left = beaconPose(-1, 1440);
    const right = beaconPose(1, 1440);
    expect(right.size).toBe(BEACON_SIZES[1]);
    expect(right.act).toBe(0);
    expect(left.x).toBeCloseTo(1440 - right.x, 6);
    expect(right.y).toBeCloseTo(arcY(right.x, 1440), 6);
    expect(right.z).toBeLessThan(focus.z);
    expect(beaconPose(BEACON_REACH + 0.1, 1440).reachable).toBe(false);
    expect(beaconPose(BEACON_REACH + 0.1, 1440).opacity).toBe(0);
    // A narrower window draws the fan narrower in proportion.
    const narrow = beaconPose(1, 860);
    expect(narrow.x - 430).toBeLessThan(right.x - 720);
    expect(narrow.y).toBeCloseTo(arcY(narrow.x, 860), 6);
  });

  it("runs the glint once a period with its offsets in order", () => {
    const frames = glintKeyframes(1440);
    const offsets = frames.map((frame) => frame.offset as number);
    expect(offsets[0]).toBe(0);
    expect(offsets.at(-1)).toBe(1);
    for (let index = 1; index < offsets.length; index += 1) {
      expect(offsets[index]).toBeGreaterThanOrEqual(offsets[index - 1]);
    }
    expect(frames.at(-1)?.transform).toBe(frames.at(-2)?.transform);
  });
});

describe("the add tile's limit on the arc", () => {
  it("keeps the tile right of the apex, and sets no limit where the arc never comes up", () => {
    // A panel top below the apex: the arc's point at that height, less half the tile.
    const limit = arcActionLimit(APEX_Y + 40, 1440, 40);
    expect(limit).toBe(Math.floor(arcXRight(APEX_Y + 40, 1440) - 20));
    expect(limit).toBeGreaterThan(720);
    // Above the apex the inverse collapses to the apex: no limit rather than a tile thrown back.
    expect(arcActionLimit(APEX_Y - 1, 1440, 40)).toBeNull();
    expect(arcActionLimit(Number.NaN, 1440, 40)).toBeNull();
  });
});
