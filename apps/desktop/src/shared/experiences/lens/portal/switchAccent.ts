// Aperture's experience-switch accent (design-system 2.10, 4.3 "Other
// transitions"): nine blades open from the trigger -- the still iris,
// nearly closed, scaling from the trigger to past the window's corners while
// it turns open and fades, within the 560 ms budget. The animation runs on
// the accent element's child and is returned paused for the caller's one
// start time. Raw durations are allowed in this module (plan 6.6).

import type { SwitchAccent, SwitchAccentContext } from "../../../theme/themePack";
import { irisSvg } from "./iris";
import { syncAnatomy } from "../../../ui/anatomy";

const ACCENT_MS = 560;

export function switchAccent(ctx: SwitchAccentContext): Promise<SwitchAccent> {
  const doc = ctx.root.ownerDocument;
  const element = doc.createElement("div");
  element.dataset.scope = "lens-portal";
  element.dataset.part = "switch-accent";
  syncAnatomy(element);
  element.setAttribute("aria-hidden", "true");
  const iris = doc.createElement("div");
  iris.dataset.part = "iris";
  syncAnatomy(iris);
  iris.innerHTML = irisSvg();
  const size = Math.hypot(ctx.viewport.w, ctx.viewport.h) * 1.15;
  const centre =
    ctx.origin === null
      ? { x: ctx.viewport.w / 2, y: ctx.viewport.h / 2 }
      : { x: ctx.origin.x + ctx.origin.width / 2, y: ctx.origin.y + ctx.origin.height / 2 };
  iris.style.position = "absolute";
  iris.style.width = `${size}px`;
  iris.style.height = `${size}px`;
  iris.style.left = `${centre.x - size / 2}px`;
  iris.style.top = `${centre.y - size / 2}px`;
  element.append(iris);
  return Promise.resolve({
    element,
    play() {
      const animation = iris.animate(
        [
          { transform: "rotate(-40deg) scale(0.04)", opacity: 0 },
          { transform: "rotate(-20deg) scale(0.3)", opacity: 1, offset: 0.3 },
          { transform: "rotate(30deg) scale(2.2)", opacity: 0 },
        ],
        { duration: ACCENT_MS, easing: "cubic-bezier(0.7, 0, 0.2, 1)", fill: "both" },
      );
      animation.pause();
      return [animation];
    },
    dispose() {
      element.remove();
    },
  });
}
