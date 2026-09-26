// Aperture's motion profile (design-system 3.7, 4.3; the mockup's motion
// tokens): controls and lenses settle on the mockup's `--ease-spring`
// (stiffness 380, damping 30), message arrivals and panels on the softer
// spring (300, 30); no quantisation; a press scales to 0.94 (`.lens:active`,
// `.vbtn:active`) and never shifts.

import type { MotionProfile } from "../../theme/themePack";

export const LENS_MOTION: MotionProfile = {
  springs: {
    snappy: { stiffness: 380, damping: 30, mass: 1 },
    standard: { stiffness: 380, damping: 30, mass: 1 },
    gentle: { stiffness: 300, damping: 30, mass: 1 },
  },
  quantize: null,
  press: { scale: 0.94, shift: 0 },
};
