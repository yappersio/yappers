// Open Sky's experience-switch accent (design-system 2.10, 4.1): a ring of
// cloud masses (the portal rim's clouds, without the turbulence edge, so it
// rasterises at once) scaling 0.2 to 3 from the trigger and fading, within
// the 560 ms budget. The animations run on the accent element's child and are
// returned paused for the caller's one start time. Raw colours and durations
// are allowed in this module (plan 6.6).

import type { SwitchAccent, SwitchAccentContext } from "../../../theme/themePack";
import { decodeImage, revokeUrl, svgUrl } from "../../../ui/art/artRaster";
import { rimSvg } from "./layers";
import { syncAnatomy } from "../../../ui/anatomy";

const ACCENT_MS = 560;

export async function switchAccent(ctx: SwitchAccentContext): Promise<SwitchAccent> {
  const doc = ctx.root.ownerDocument;
  const element = doc.createElement("div");
  element.dataset.scope = "sky-portal";
  element.dataset.part = "switch-accent";
  syncAnatomy(element);
  element.setAttribute("aria-hidden", "true");
  const url = svgUrl(rimSvg(ctx.look, false));
  const ring = await decodeImage(url);
  const size = Math.max(ctx.viewport.w, ctx.viewport.h) * 1.2;
  const centre =
    ctx.origin === null
      ? { x: ctx.viewport.w / 2, y: ctx.viewport.h / 2 }
      : { x: ctx.origin.x + ctx.origin.width / 2, y: ctx.origin.y + ctx.origin.height / 2 };
  ring.alt = "";
  ring.dataset.part = "ring";
  syncAnatomy(ring);
  ring.style.width = `${size}px`;
  ring.style.height = `${size}px`;
  ring.style.left = `${centre.x - size / 2}px`;
  ring.style.top = `${centre.y - size / 2}px`;
  element.append(ring);
  return {
    element,
    play() {
      const animation = ring.animate(
        [
          { transform: "scale(0.2)", opacity: 0 },
          { transform: "scale(1)", opacity: 1, offset: 0.3 },
          { transform: "scale(3)", opacity: 0 },
        ],
        { duration: ACCENT_MS, easing: "cubic-bezier(0.22, 1, 0.36, 1)", fill: "both" },
      );
      animation.pause();
      return [animation];
    },
    dispose() {
      element.remove();
      revokeUrl(url);
    },
  };
}
