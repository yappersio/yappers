// Aperture's peer accent (design-system 4.3 "Other transitions", 5.3.7):
// the flying avatar lens carries a small iris over it, whose blades close
// and reopen as it flies to the header -- the still iris turning a third of
// a blade's angle and scaling in and out of the glass, fading as the lens
// lands. Returned created (the engine pauses them and gives them phase A's
// start time); transform and opacity only. Raw durations are allowed in
// this module (plan 6.6).

import type { PortalContext } from "../../../theme/themePack";
import { irisSvg } from "./iris";
import { portalLayer } from "./layers";

const ACCENT_MS = 420;
const EASE = "cubic-bezier(0.65, 0, 0.35, 1)";

export function peerAccent(clone: HTMLElement, ctx: PortalContext): Animation[] {
  const iris = portalLayer(ctx.root.ownerDocument, "peer-iris");
  iris.style.visibility = "visible";
  iris.style.borderRadius = "50%";
  iris.style.overflow = "hidden";
  iris.innerHTML = irisSvg();
  clone.append(iris);
  return [
    iris.animate(
      [
        { transform: "rotate(-14deg) scale(1.4)", opacity: 0 },
        { transform: "rotate(0deg) scale(1)", opacity: 1, offset: 0.45 },
        { transform: "rotate(14deg) scale(1.4)", opacity: 0 },
      ],
      { duration: ACCENT_MS, easing: EASE, fill: "both" },
    ),
  ];
}
