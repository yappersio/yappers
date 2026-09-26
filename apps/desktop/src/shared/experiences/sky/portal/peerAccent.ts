// Open Sky's peer accent (design-system 4.1 "Other transitions", 5.3.7): the
// flying avatar clone opens a round window, a 64 px iris ringed in white
// with a warm glow, that widens and fades as it lands. Returned created (the
// engine pauses them and gives them phase A's start time); transform and
// opacity only. Raw durations are allowed in this module (plan 6.6).

import type { PortalContext } from "../../../theme/themePack";
import { portalLayer } from "./layers";

/** The iris the clone opens (design-system 4.1). */
const IRIS_PX = 64;
const ACCENT_MS = 420;

export function peerAccent(clone: HTMLElement, ctx: PortalContext): Animation[] {
  const iris = portalLayer(ctx.root.ownerDocument, "peer-iris");
  iris.style.inset = "auto";
  iris.style.left = "50%";
  iris.style.top = "50%";
  iris.style.width = `${IRIS_PX}px`;
  iris.style.height = `${IRIS_PX}px`;
  iris.style.margin = `${-IRIS_PX / 2}px 0 0 ${-IRIS_PX / 2}px`;
  iris.style.visibility = "visible";
  clone.append(iris);
  return [
    iris.animate(
      [
        { transform: "scale(0.6)", opacity: 0 },
        { transform: "scale(1)", opacity: 1, offset: 0.35 },
        { transform: "scale(1.25)", opacity: 0 },
      ],
      { duration: ACCENT_MS, easing: "cubic-bezier(0.22, 1, 0.36, 1)", fill: "both" },
    ),
  ];
}
