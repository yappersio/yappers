// Aperture's handoff from onboarding into Home (design-system 4.3.1
// "Handoff", 5.3.7): the full portal's rack focus from the Continue button
// (the glass sized from it), onto the Home place; the onboarding card is the
// Space being left. Its phase B has no header window to settle into (the
// scene's `settle` is null): the new shell develops, from 1.012 over 286 ms,
// while the view gives way. `coverAt` 460, `revealAt` 814, `duration` 1100.

import type { PortalContext, PortalDirector, PortalRequest, PreparedPortal } from "../../../theme/themePack";
import { LENS_HANDOFF_TIMING } from "./curves";
import { ABANDONED, buildLensScene, discardScene, fullPhaseA, fullPhaseB, preparedLens } from "./spacePortal";

export const handoff: PortalDirector = {
  ...LENS_HANDOFF_TIMING,
  async prepare(req: PortalRequest, ctx: PortalContext): Promise<PreparedPortal> {
    const scene = await buildLensScene(req, ctx, { variant: "handoff", wait: true });
    if (!ctx.root.isConnected) {
      discardScene(scene);
      return ABANDONED;
    }
    return preparedLens(scene, fullPhaseA(scene), () => fullPhaseB(scene));
  },
};
