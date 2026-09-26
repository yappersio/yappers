// The quick block rebuild (design-system 4.5 "Portal", quick 480 ms): the
// worker dithers the old place in over 0 to 100 in four steps (covered at
// 110), steps its mosaic over to the new place's by 300 and holds; phase B
// re-resolves the new place and dithers every block out by 480, nearest to
// the origin first. No card. Prepare never waits for a picture: a missing
// one is drawn as the blueprint void.

import type { PortalDirector } from "../../../theme/themePack";
import { QUICK_COVER_AT_MS, QUICK_MS, QUICK_REVEAL_AT_MS } from "./curves";
import { createRebuildDirector } from "./spacePortal";

export const quickPortal: PortalDirector = createRebuildDirector({
  program: "quick",
  coverAt: QUICK_COVER_AT_MS,
  revealAt: QUICK_REVEAL_AT_MS,
  duration: QUICK_MS,
  card: false,
  waitForPictures: false,
});
