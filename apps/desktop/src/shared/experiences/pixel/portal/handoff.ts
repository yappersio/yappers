// The Pixel City handoff (design-system 4.5.1 "Handoff", 5.3.7): the block
// rebuild from the onboarding place to the arriving place, the worker's
// canvas covering everything under the pre-product strip (or the skyline
// bar once the shell is up), with the travel card; the skyline's beacon is
// omitted (the switcher is not there yet). `coverAt` 260, `revealAt` 693,
// `duration` 1100.

import type { PortalDirector } from "../../../theme/themePack";
import { PORTAL_COVER_AT_MS, PORTAL_DURATION_MS, PORTAL_REVEAL_AT_MS } from "./curves";
import { cardWords, createRebuildDirector } from "./spacePortal";

export const handoff: PortalDirector = createRebuildDirector({
  program: "space",
  coverAt: PORTAL_COVER_AT_MS,
  revealAt: PORTAL_REVEAL_AT_MS,
  duration: PORTAL_DURATION_MS,
  card: true,
  waitForPictures: true,
  cardText: cardWords,
});
