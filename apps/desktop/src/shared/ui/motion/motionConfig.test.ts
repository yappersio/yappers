import { describe, expect, it } from "vitest";

import { EXPERIENCE_IDS } from "../../theme/experiences";
import { getThemePack } from "../../theme/packRegistry";
import {
  MOTION_TIERS,
  hubMotionTransitions,
  hubRevealAnimation,
  hubShellHandoffAnimation,
  hubSprings,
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

  it("keeps the product shell visible and static with reduced motion", () => {
    expect(hubShellHandoffAnimation(true)).toEqual({
      initial: { opacity: 1 },
      animate: { opacity: 1 },
    });
  });

  it("uses only bounded entry motion for the product shell", () => {
    expect(hubShellHandoffAnimation(false)).toEqual({
      initial: { opacity: 0.96, y: 6 },
      animate: { opacity: 1, y: 0 },
    });
  });
});

describe("springs and tiers", () => {
  it("exports the three springs of every pack's motion profile to motion/react", () => {
    for (const experience of EXPERIENCE_IDS) {
      const profile = getThemePack(experience).motion;
      const springs = hubSprings(profile);
      expect(Object.keys(springs)).toEqual(["snappy", "standard", "gentle"]);
      expect(springs.gentle).toEqual({ type: "spring", ...profile.springs.gentle });
    }
  });

  it("keeps the utility and control presets on the shared constants", () => {
    expect(hubMotionTransitions.utility).toBe(MOTION_PRESETS.utility);
    expect(hubMotionTransitions.control).toBe(MOTION_PRESETS.control);
  });

  it("names the seven movement tiers of design-system 5.2", () => {
    expect(MOTION_TIERS).toEqual(["M0", "M1", "M2", "M3", "M4", "M5", "M6"]);
  });
});
