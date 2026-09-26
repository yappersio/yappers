// Night Transit quick ring flight (design-system 4.2: 440 ms, coverAt 120,
// revealAt 280): the lens and ring grow from the activated station (ease-in
// cubic) and hold at 280 while the old panels fade by 120; phase B opens the
// lens to the window's corners, fades the ring and lands the new panels. It
// never waits for pictures: a destination not yet painted shows the lens's
// ink until it lands. The layers pass under the title strip's copy.

import { createRingFlight } from "./spacePortal";

export const quickPortal = createRingFlight({ quick: true, routeBar: true, train: false });
