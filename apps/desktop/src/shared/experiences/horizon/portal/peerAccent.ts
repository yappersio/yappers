// Horizon's peer accent (design-system 4.4 "Other transitions", 5.3.7): the
// flying avatar clone becomes a small beacon rising to the header, a sun-lit
// halo swelling behind it and an atmosphere ring leaving it as it lands.
// Returned created (the engine pauses them and gives them phase A's start
// time); transform and opacity only. Raw durations are allowed in this
// module (plan 6.6).

import type { PortalContext } from "../../../theme/themePack";
import { EASE_OUT } from "./curves";
import { portalLayer } from "./layers";

const ACCENT_MS = 420;
/** The halo is 2.6 times the clone (the beacon's `.halo`). */
const HALO_SCALE = 2.6;

function centred(ctx: PortalContext, part: string, scale: number): HTMLDivElement {
  const layer = portalLayer(ctx.root.ownerDocument, part);
  Object.assign(layer.style, {
    inset: "auto",
    left: "50%",
    top: "50%",
    width: `${scale * 100}%`,
    height: `${scale * 100}%`,
    transform: "translate(-50%, -50%)",
    visibility: "visible",
  });
  return layer;
}

export function peerAccent(clone: HTMLElement, ctx: PortalContext): Animation[] {
  const halo = centred(ctx, "peer-halo", HALO_SCALE);
  const ring = centred(ctx, "peer-ring", 1);
  clone.prepend(halo);
  clone.append(ring);
  return [
    halo.animate(
      [
        { transform: "translate(-50%, -50%) scale(0.5)", opacity: 0 },
        { transform: "translate(-50%, -50%) scale(1)", opacity: 0.9, offset: 0.4 },
        { transform: "translate(-50%, -50%) scale(1.1)", opacity: 0 },
      ],
      { duration: ACCENT_MS, easing: EASE_OUT, fill: "both" },
    ),
    ring.animate(
      [
        { transform: "translate(-50%, -50%) scale(1)", opacity: 0.9 },
        { transform: "translate(-50%, -50%) scale(2.4)", opacity: 0 },
      ],
      { duration: ACCENT_MS, delay: ACCENT_MS / 3, easing: EASE_OUT, fill: "both" },
    ),
  ];
}
