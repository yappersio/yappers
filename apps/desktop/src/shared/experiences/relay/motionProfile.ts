// Relay's motion profile (design-system 3.7, 4.6; the mockup's motion
// tokens): rows and chips settle on a stiff spring (stiffness 520, damping
// 40), panels and message entrances on a softer one (300, 32); no
// quantisation; a press shifts controls 1 px and never scales them.

import type { MotionProfile } from "../../theme/themePack";

export const RELAY_MOTION: MotionProfile = {
  springs: {
    snappy: { stiffness: 520, damping: 40, mass: 1 },
    standard: { stiffness: 520, damping: 40, mass: 1 },
    gentle: { stiffness: 300, damping: 32, mass: 1 },
  },
  quantize: null,
  press: { scale: 1, shift: 1 },
};
