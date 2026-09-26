// The Relay handoff (design-system 4.6.1 "Handoff", 5.3.7): the relay jump
// from the onboarding place to the Home place. The poster panel of the
// onboarding stage bursts to the covered area (everything under the 40 px
// strip, or under the pre-product window strip when the shell has not
// mounted yet), the band sweeps, and the colour window arrives at the shell
// and lifts with the scrim; there is no place card to collapse into, and the
// door column and its marker are omitted. `coverAt` 150, `revealAt` 830, `duration` 1150.

import type { PortalContext } from "../../../theme/themePack";
import { zoomedRect } from "./layers";
import { createJumpDirector } from "./spacePortal";

function poster(ctx: PortalContext): DOMRect | null {
  const element = ctx.root.ownerDocument.querySelector<HTMLElement>('[data-scope="onboarding-stage"][data-part="poster"]');
  return element === null ? null : zoomedRect(element);
}

export const handoff = createJumpDirector({ origin: poster, collapse: false });
