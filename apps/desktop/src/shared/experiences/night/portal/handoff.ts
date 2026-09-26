// Night Transit handoff (design-system 4.2.1, 5.3.7): the full ring flight
// from the onboarding card's Continue button (c0) out of the onboarding
// place into the Home place, the card leaving as the nav body does and the
// product shell landing; there is no route bar yet, so no train light and
// no title strip copy above the flight.

import { createRingFlight } from "./spacePortal";

export const handoff = createRingFlight({ quick: false, routeBar: false, train: false });
