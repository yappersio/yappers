// Open Sky's motion profile (design-system 3.7, 4.1; the mockup's motion
// tokens): controls settle on the mockup's `--ease-spring` (stiffness 380,
// damping 24), sheets and message arrivals on `--ease-spring-soft` (260,
// 28); no quantisation; a press scales to 0.96 and never shifts.

import type { MotionProfile } from "../../theme/themePack";

export const SKY_MOTION: MotionProfile = {
  springs: {
    snappy: { stiffness: 380, damping: 24, mass: 1 },
    standard: { stiffness: 380, damping: 24, mass: 1 },
    gentle: { stiffness: 260, damping: 28, mass: 1 },
  },
  quantize: null,
  press: { scale: 0.96, shift: 0 },
};
