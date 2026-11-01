import type { MotionProfile } from "../../theme/themePack";

export const TERMINAL_MOTION: MotionProfile = {
  springs: {
    snappy: { stiffness: 380, damping: 30, mass: 1 },
    standard: { stiffness: 380, damping: 30, mass: 1 },
    gentle: { stiffness: 300, damping: 30, mass: 1 },
  },
  quantize: { hover: 2, enter: 1 },
  press: { scale: 1, shift: 0 },
};
