// Night Transit motion profile (design-system 3.7, 4.2). The mockup names
// its springs next to its curves: `--ease-out` is {stiffness 380, damping
// 36} and `--ease-spring` {520, 24}. Snappy and standard ride the spring,
// gentle the ease-out; presses neither scale nor shift.

import type { MotionProfile } from "../../theme/themePack";

export const NIGHT_MOTION: MotionProfile = {
  springs: {
    snappy: { stiffness: 520, damping: 24, mass: 1 },
    standard: { stiffness: 520, damping: 24, mass: 1 },
    gentle: { stiffness: 380, damping: 36, mass: 1 },
  },
  quantize: null,
  press: { scale: 1, shift: 0 },
};
