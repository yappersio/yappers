// Aperture's quick portal (design-system 4.3, 5.3.6: rapid travel, keyboard
// shortcuts, `portals: "quick"`, a Prepare that missed its 150 ms): the
// full portal's pass compressed into one move. Phase A: the cover (the
// frame colour, no defocused picture) comes in over the old regions by
// `coverAt` 200; the lens flies from the activated lens and opens through
// the window (the mockup's phases a to c in 300 ms), then holds. Phase B
// (`revealAt` 300): the cover gives way over 160 ms while the lens fades
// from 360. No caption; it never waits for a bake (what is cached shows,
// the rest bakes on for the next travel).

import type { PortalContext, PortalDirector, PortalRequest, PreparedPortal } from "../../../theme/themePack";
import type { LayerAnimation } from "../../../ui/motion/choreograph";
import { LENS_QUICK_TIMING, PH } from "./curves";
import { ABANDONED, buildLensScene, discardScene, passLayers, preparedLens, type LensScene } from "./spacePortal";

const { duration, coverAt, revealAt } = LENS_QUICK_TIMING;
const EASE_OUT = "cubic-bezier(0.33, 1, 0.68, 1)";
/** The lens gives way from here (360 ms). */
const FADE_FROM = 60;

/** The quick pass: phase A's ms onto the full portal's progress through phases a to c. */
function quickT(ms: number): number {
  return (ms / revealAt) * PH.d[0];
}

/** Phase A of the quick portal (exported for the phase tests); its first layer ends at `coverAt`. */
export function quickPhaseA(scene: LensScene): LayerAnimation[] {
  return [
    {
      element: scene.cover,
      keyframes: [{ opacity: 0 }, { opacity: 1 }],
      timing: { duration: coverAt, easing: EASE_OUT, fill: "both" },
    },
    ...passLayers(scene, revealAt, quickT),
  ];
}

/** Phase B of the quick portal (exported for the phase tests). */
export function quickPhaseB(scene: LensScene): LayerAnimation[] {
  const span = duration - revealAt;
  return [
    {
      element: scene.cover,
      keyframes: [{ opacity: 1 }, { opacity: 0 }],
      timing: { duration: span, easing: EASE_OUT, fill: "both" },
    },
    {
      element: scene.lens,
      keyframes: [{ opacity: 1 }, { opacity: 0 }],
      timing: { delay: FADE_FROM, duration: span - FADE_FROM, easing: "linear", fill: "both" },
    },
  ];
}

export const quickPortal: PortalDirector = {
  ...LENS_QUICK_TIMING,
  async prepare(req: PortalRequest, ctx: PortalContext): Promise<PreparedPortal> {
    const scene = await buildLensScene(req, ctx, { variant: "quick", wait: false });
    if (!ctx.root.isConnected) {
      discardScene(scene);
      return ABANDONED;
    }
    return preparedLens(scene, quickPhaseA(scene), () => quickPhaseB(scene));
  },
};
