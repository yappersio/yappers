// Pixel City's switch accent (design-system 2.10, 4.5 "Other transitions"):
// a 12 x 7 block mosaic of the city's sky, cloud and roof colours over the
// view, dissolving in four ordered-dither steps (the 4 x 4 Bayer order in
// four groups, one layer each) inside the 560 ms budget. Opacity only, on
// the accent element's children, created paused; in a picker card the host
// time-compresses it to 180 ms.

import type { SwitchAccent, SwitchAccentContext } from "../../../theme/themePack";
import { BAYER } from "./curves";
import { syncAnatomy } from "../../../ui/anatomy";

const COLS = 12;
const ROWS = 7;
const SWITCH_ACCENT_MS = 560;
/** The four groups' dissolve times, in fractions of the accent (each one step, held). */
const STEPS = [0.2, 0.4, 0.6, 0.8] as const;
/** The mosaic's colours by row, top to bottom: sky bands, then clouds, then the roofs. */
const ROW_COLOURS = ["#3b7bbd", "#4688c8", "#5395d1", "#7db4e2", "#fff5d8", "#2b6285", "#1e4c6b"] as const;
const ACCENT_COLOURS = ["#c8442b", "#fffcf2", "#63a2dc"] as const;

export function switchAccent(ctx: SwitchAccentContext): Promise<SwitchAccent> {
  const doc = ctx.root.ownerDocument;
  const element = doc.createElement("div");
  element.dataset.scope = "pixel-switch";
  element.dataset.part = "root";
  syncAnatomy(element);
  element.setAttribute("aria-hidden", "true");
  Object.assign(element.style, { position: "absolute", inset: "0", overflow: "hidden", pointerEvents: "none" });
  const groups = STEPS.map((_, index) => {
    const group = doc.createElement("div");
    group.dataset.scope = "pixel-switch";
    group.dataset.part = "group";
    syncAnatomy(group);
    Object.assign(group.style, { position: "absolute", inset: "0" });
    group.dataset.group = String(index);
    return group;
  });
  for (let r = 0; r < ROWS; r += 1) {
    for (let c = 0; c < COLS; c += 1) {
      const order = BAYER[(r % 4) * 4 + (c % 4)];
      const block = doc.createElement("i");
      const accent = (c * 7 + r * 3) % 11 === 0;
      Object.assign(block.style, {
        position: "absolute",
        left: `${(c * 100) / COLS}%`,
        top: `${(r * 100) / ROWS}%`,
        width: `${100 / COLS + 0.1}%`,
        height: `${100 / ROWS + 0.1}%`,
        background: accent ? ACCENT_COLOURS[(c + r) % ACCENT_COLOURS.length] : ROW_COLOURS[r],
      });
      groups[Math.floor(order / 4)].append(block);
    }
  }
  element.append(...groups);
  return Promise.resolve({
    element,
    play: () =>
      groups.map((group, index) => {
        const animation = group.animate(
          [
            { offset: 0, opacity: 1, easing: "steps(1, jump-end)" },
            { offset: STEPS[index], opacity: 0 },
            { offset: 1, opacity: 0 },
          ],
          { duration: SWITCH_ACCENT_MS, fill: "both" },
        );
        animation.pause();
        return animation;
      }),
    dispose: () => element.remove(),
  });
}
