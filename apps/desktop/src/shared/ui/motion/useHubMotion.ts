// The active experience's motion (design-system 2.6, 3.7): its springs and
// Pixel City's quantisation, plus the effective reduced-motion flag. Feature
// code reads motion through this hook and never branches on the experience.

import { useStore } from "zustand";

import { appliedAppearanceStore } from "../../theme/applyAppearance";
import { getThemePack } from "../../theme/packRegistry";
import type { MotionProfile } from "../../theme/themePack";

export interface HubMotion {
  reduced: boolean;
  springs: MotionProfile["springs"];
  quantize: MotionProfile["quantize"];
}

export function useHubMotion(): HubMotion {
  const experience = useStore(appliedAppearanceStore, (state) => state.effective.experience);
  const reduced = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  const profile = getThemePack(experience).motion;
  return { reduced, springs: profile.springs, quantize: profile.quantize };
}
