// Night Transit peer portal accent (design-system 4.2 "Other transitions"):
// a light trail rides with the flying avatar clone -- a pre-painted neon
// line behind it that draws out (scaleX from the clone's centre) and fades
// as the clone lands. Created paused; the peer director starts it with
// phase A. Raw colours and durations are allowed in this module (plan 6.6).

import type { PortalContext } from "../../../theme/themePack";
import { NIGHT_EASE } from "./curves";
import { PORTAL_PAINT } from "./layers";
import { syncAnatomy } from "../../../ui/anatomy";

/** The trail's length behind the clone, and its run (the clone's 420 ms flight). */
const TRAIL_PX = 120;
const TRAIL_MS = 420;

export function peerAccent(clone: HTMLElement, _ctx: PortalContext): Animation[] {
  const doc = clone.ownerDocument;
  const trail = doc.createElement("i");
  trail.dataset.scope = "night-portal";
  trail.dataset.part = "peer-trail";
  syncAnatomy(trail);
  trail.setAttribute("aria-hidden", "true");
  Object.assign(trail.style, {
    position: "absolute",
    right: "50%",
    top: "50%",
    width: `${TRAIL_PX}px`,
    height: "3px",
    marginTop: "-1.5px",
    borderRadius: "2px",
    background: PORTAL_PAINT.accent.trail,
    boxShadow: PORTAL_PAINT.accent.trailGlow,
    transformOrigin: "100% 50%",
    transform: "scaleX(0)",
    pointerEvents: "none",
  });
  clone.append(trail);
  const animation = trail.animate(
    [
      { transform: "scaleX(0)", opacity: 1, offset: 0 },
      { transform: "scaleX(1)", opacity: 1, offset: 0.55 },
      { transform: "scaleX(.2)", opacity: 0, offset: 1 },
    ],
    { duration: TRAIL_MS, easing: NIGHT_EASE.out, fill: "forwards" },
  );
  animation.pause();
  void animation.finished.then(
    () => trail.remove(),
    () => trail.remove(),
  );
  return [animation];
}
