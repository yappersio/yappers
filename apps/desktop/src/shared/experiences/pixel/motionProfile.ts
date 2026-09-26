// Pixel City's motion profile (design-system 3.7, 4.5; the mockup's motion
// tokens): `--ease-snap` is the snappy and standard spring (stiffness 700,
// damping 30, mass .8), `--ease-out` the gentle one (420, 36); hover lifts
// and presses move in 2 steps and entrances in 4 (`--steps-pixel`); a press
// shifts a control by one pixel unit and never scales it.

import type { MotionProfile } from "../../theme/themePack";

export const PIXEL_MOTION: MotionProfile = {
  springs: {
    snappy: { stiffness: 700, damping: 30, mass: 0.8 },
    standard: { stiffness: 700, damping: 30, mass: 0.8 },
    gentle: { stiffness: 420, damping: 36, mass: 1 },
  },
  quantize: { hover: 2, enter: 4 },
  press: { scale: 1, shift: 2 },
};
