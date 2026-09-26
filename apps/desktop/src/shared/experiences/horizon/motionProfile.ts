// Horizon's motion profile (design-system 3.7, 4.4; the mockup's spring
// tokens): hover lifts and presses settle on `--spring-lift` (stiffness 500,
// damping 32), docking panels and sheets on `--spring-dock` (320, 26); no
// quantisation; a press scales to 0.94 (`.icon-btn:active`) and never shifts.

import type { MotionProfile } from "../../theme/themePack";

export const HORIZON_MOTION: MotionProfile = {
  springs: {
    snappy: { stiffness: 500, damping: 32, mass: 1 },
    standard: { stiffness: 500, damping: 32, mass: 1 },
    gentle: { stiffness: 320, damping: 26, mass: 1 },
  },
  quantize: null,
  press: { scale: 0.94, shift: 0 },
};
