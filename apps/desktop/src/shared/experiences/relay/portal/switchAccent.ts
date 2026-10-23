// Relay's switch accent (design-system 2.10, 4.6 "Other transitions"): the
// skewed hazard band sweeps right to left across the picker card with its
// orange hairline and a lime edge, inside the 560 ms budget. The children of
// the accent element animate (transform only), created paused; the card's
// host time-compresses it to 180 ms.

import type { SwitchAccent, SwitchAccentContext } from "../../../theme/themePack";
import { BAND_SKEW_DEG, BAND_SLANT, BAND_W, EASE, HC_REF, SWITCH_ACCENT_MS, WC_REF } from "./curves";
import { BAND, el, LIME, ORANGE } from "./layers";

export function switchAccent(ctx: SwitchAccentContext): Promise<SwitchAccent> {
  const doc = ctx.root.ownerDocument;
  const { w, h } = ctx.viewport;
  const bw = (BAND_W * w) / WC_REF;
  const slant = (BAND_SLANT * h) / HC_REF;
  const element = el(doc, "div", { position: "absolute", inset: "0", overflow: "hidden", pointerEvents: "none" }, "switch-accent");
  element.setAttribute("aria-hidden", "true");
  const strip = (width: number, background: string) =>
    el(doc, "div", { position: "absolute", top: "-12px", bottom: "-12px", left: "0", width: `${width}px`, background });
  const band = strip(bw, BAND);
  const hairline = strip(7, ORANGE);
  const edge = strip(3, LIME);
  element.append(band, hairline, edge);
  const from = w + slant;
  const to = -bw - slant - 16;
  const skew = `skewX(${BAND_SKEW_DEG}deg)`;
  const pieces: Array<[HTMLElement, number]> = [
    [band, 0],
    [hairline, bw],
    [edge, bw + 6],
  ];
  return Promise.resolve({
    element,
    play: () =>
      pieces.map(([piece, offset]) => {
        const animation = piece.animate(
          [{ transform: `translateX(${from + offset}px) ${skew}` }, { transform: `translateX(${to + offset}px) ${skew}` }],
          { duration: SWITCH_ACCENT_MS, easing: EASE.snap, fill: "both" },
        );
        animation.pause();
        return animation;
      }),
    dispose: () => element.remove(),
  });
}
