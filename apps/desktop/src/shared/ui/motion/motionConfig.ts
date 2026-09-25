// `motion/react` presets. The three springs come from the active pack's
// motion profile (design-system 2.6, 3.7) and the tiers name the standard
// transitions of design-system 5.2. Raw durations live in `springs.ts`.

import type { MotionConfigProps } from "motion/react";

import type { MotionProfile } from "../../theme/themePack";
import { MOTION_PRESETS, springTransition } from "./springs";

export const hubMotionTransitions = {
  control: MOTION_PRESETS.control,
  utility: MOTION_PRESETS.utility,
} satisfies Record<string, NonNullable<MotionConfigProps["transition"]>>;

export type HubSpringName = keyof MotionProfile["springs"];
export type HubSpringTransition = ReturnType<typeof springTransition>;

/** The snappy, standard and gentle springs of a motion profile, as `motion` transitions. */
export function hubSprings(profile: MotionProfile): Record<HubSpringName, HubSpringTransition> {
  return {
    snappy: springTransition(profile.springs.snappy),
    standard: springTransition(profile.springs.standard),
    gentle: springTransition(profile.springs.gentle),
  };
}

/**
 * The movement tiers of design-system 5.2: M0 none (colour and state),
 * M1 origin grow, M2 container transform, M3 in-place morph, M4 indicator
 * slide, M5 flight token, M6 scene (portals and the experience switch).
 */
export const MOTION_TIERS = ["M0", "M1", "M2", "M3", "M4", "M5", "M6"] as const;
export type MotionTier = (typeof MOTION_TIERS)[number];

export function hubRevealAnimation(reducedMotion: boolean) {
  if (reducedMotion) {
    return {
      initial: { opacity: 0 },
      animate: { opacity: 1 },
      exit: { opacity: 0 },
    };
  }
  return {
    initial: { opacity: 0, y: 8 },
    animate: { opacity: 1, y: 0 },
    exit: { opacity: 0, y: -4 },
  };
}

export function hubShellHandoffAnimation(reducedMotion: boolean) {
  if (reducedMotion) {
    return {
      initial: { opacity: 1 },
      animate: { opacity: 1 },
    };
  }
  return {
    initial: { opacity: 0.96, y: 6 },
    animate: { opacity: 1, y: 0 },
  };
}
