// Night Transit switch accent (design-system 4.2 "Other transitions", 2.10):
// a neon ring with a sodium fringe opening from the switch's origin (the
// card or the window's centre), scaling 0.2 to 4 while it fades in and out,
// within the 560 ms budget. Transform and opacity on the accent element's
// child only. Raw colours and durations are allowed in this module (plan 6.6).

import type { SwitchAccent, SwitchAccentContext } from "../../../theme/themePack";
import { NIGHT_EASE, NIGHT_LOOPS } from "./curves";
import { PORTAL_PAINT } from "./layers";
import { syncAnatomy } from "../../../ui/anatomy";

/** The ring's resting radius; it scales from 0.2x to 4x of it. */
const RING_PX = 120;

export function switchAccent(ctx: SwitchAccentContext): Promise<SwitchAccent> {
  const doc = ctx.root.ownerDocument;
  const element = doc.createElement("div");
  element.dataset.scope = "night-portal";
  element.dataset.part = "switch-accent";
  syncAnatomy(element);
  element.setAttribute("aria-hidden", "true");
  Object.assign(element.style, { position: "absolute", inset: "0", overflow: "hidden", pointerEvents: "none" });
  const rootBox = ctx.root.getBoundingClientRect();
  const cx = ctx.origin === null ? ctx.viewport.w / 2 : ctx.origin.left + ctx.origin.width / 2 - rootBox.left;
  const cy = ctx.origin === null ? ctx.viewport.h / 2 : ctx.origin.top + ctx.origin.height / 2 - rootBox.top;
  const ring = doc.createElement("i");
  Object.assign(ring.style, {
    position: "absolute",
    left: `${cx - RING_PX}px`,
    top: `${cy - RING_PX}px`,
    width: `${RING_PX * 2}px`,
    height: `${RING_PX * 2}px`,
    borderRadius: "50%",
    boxShadow: PORTAL_PAINT.accent.ring,
    opacity: "0",
    transform: "scale(.2)",
  });
  element.append(ring);
  return Promise.resolve({
    element,
    play() {
      const animation = ring.animate(
        [
          { transform: "scale(.2)", opacity: 0, offset: 0 },
          { transform: "scale(1.2)", opacity: 1, offset: 0.3 },
          { transform: "scale(4)", opacity: 0, offset: 1 },
        ],
        { duration: NIGHT_LOOPS.switchAccent, easing: NIGHT_EASE.out, fill: "forwards" },
      );
      animation.pause();
      return [animation];
    },
    dispose() {
      element.remove();
    },
  });
}
