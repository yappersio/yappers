// Horizon's experience-switch accent (design-system 2.10, 4.4 "Other
// transitions"): a meridian of light sweeping across from the trigger's side,
// the portal's seam in miniature (its beam and core), fading in and out
// within the 560 ms budget. The animations run on the accent element's
// children and are returned paused for the caller's one start time. Raw
// durations are allowed in this module (plan 6.6).

import type { SwitchAccent, SwitchAccentContext } from "../../../theme/themePack";
import { easeInOutSine } from "./curves";
import { syncAnatomy } from "../../../ui/anatomy";

const ACCENT_MS = 560;
const SAMPLES = 17;

export function switchAccent(ctx: SwitchAccentContext): Promise<SwitchAccent> {
  const doc = ctx.root.ownerDocument;
  const element = doc.createElement("div");
  element.dataset.scope = "horizon-portal";
  element.dataset.part = "switch-accent";
  syncAnatomy(element);
  element.setAttribute("aria-hidden", "true");
  const seam = doc.createElement("div");
  seam.dataset.part = "seam";
  syncAnatomy(seam);
  const beam = doc.createElement("div");
  beam.dataset.part = "beam";
  syncAnatomy(beam);
  const core = doc.createElement("div");
  core.dataset.part = "core";
  syncAnatomy(core);
  seam.append(beam, core);
  element.append(seam);
  const { w } = ctx.viewport;
  const start = ctx.origin === null ? 0 : ctx.origin.x + ctx.origin.width / 2;
  // From the trigger toward the farther edge, 170 px past it.
  const end = start < w / 2 ? w + 170 : -170;
  return Promise.resolve({
    element,
    play() {
      const keyframes: Keyframe[] = [];
      for (let index = 0; index < SAMPLES; index += 1) {
        const q = index / (SAMPLES - 1);
        const x = start + (end - start) * easeInOutSine(q);
        const opacity = Math.min(1, q / 0.15, (1 - q) / 0.25);
        keyframes.push({
          offset: q,
          transform: `translateX(${Math.round(x)}px)`,
          opacity: Math.round(opacity * 1000) / 1000,
        });
      }
      const animation = seam.animate(keyframes, {
        duration: ACCENT_MS,
        easing: "linear",
        fill: "both",
      });
      animation.pause();
      return [animation];
    },
    dispose() {
      element.remove();
    },
  });
}
