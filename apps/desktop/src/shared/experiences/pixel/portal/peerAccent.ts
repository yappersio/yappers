// Pixel City's peer portal accent (design-system 4.5 "Other transitions"):
// the flying sprite hops to the header in two steps -- up one block's
// quarter and down again, `steps(2)` -- on top of the engine's flight
// (the hop moves the clone inside its flying layer). Transform only,
// created paused; the engine starts it with phase A.

import type { PortalContext } from "../../../theme/themePack";

const HOP_MS = 240;
const HOP_PX = 12;

export function peerAccent(clone: HTMLElement, _ctx: PortalContext): Animation[] {
  const hop = clone.animate(
    [
      { offset: 0, transform: "translateY(0px)", easing: "steps(1, jump-end)" },
      { offset: 0.5, transform: `translateY(${-HOP_PX}px)`, easing: "steps(1, jump-end)" },
      { offset: 1, transform: "translateY(0px)" },
    ],
    { duration: HOP_MS },
  );
  hop.pause();
  return [hop];
}
