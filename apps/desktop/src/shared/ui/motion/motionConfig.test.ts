import { describe, expect, it } from "vitest";

import {
  MOTION_TIERS,
  hubMotionTransitions,
  hubRevealAnimation,
} from "./motionConfig";
import { MOTION_PRESETS } from "./springs";

describe("shared motion fallback", () => {
  it("removes spatial travel when reduced motion is active", () => {
    expect(hubRevealAnimation(true)).toEqual({
      initial: { opacity: 0 },
      animate: { opacity: 1 },
      exit: { opacity: 0 },
    });
  });

  it("keeps bounded travel for normal presentation motion", () => {
    expect(hubRevealAnimation(false).initial).toEqual({ opacity: 0, y: 8 });
  });
});

describe("presets and tiers", () => {
  it("keeps the utility and control presets on the shared constants", () => {
    expect(hubMotionTransitions.utility).toBe(MOTION_PRESETS.utility);
    expect(hubMotionTransitions.control).toBe(MOTION_PRESETS.control);
  });

  it("names the seven movement tiers of design-system 5.2", () => {
    expect(MOTION_TIERS).toEqual(["M0", "M1", "M2", "M3", "M4", "M5", "M6"]);
  });
});
