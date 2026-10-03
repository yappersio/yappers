// Pixel City's arrival (design-system 4.5 "Arrival"; the mockup's
// `.dither-in` and `.flash`): an arriving message group dithers in -- three
// static dither covers in the page's colour step away (25, 50, 75 % of the
// group shown, then all of it, 280 ms in 4 steps) -- and a cream wash behind
// it steps out over 1400 ms. Pre-built layers inside the group's box; only
// opacity animates; they leave when they end. Reduced motion plays nothing.

import { useEffect, type RefObject } from "react";
import { useStore } from "zustand";

import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import { ARRIVAL_MS, FLASH_MS, heldKeys } from "../portal/curves";
import { syncAnatomy } from "../../../ui/anatomy";

/** Each cover shows for one quarter of the entrance: covers 1, 2, 3 in turn, then none. */
const COVERS = [1, 2, 3] as const;

function layer(doc: Document, part: string, cover?: number): HTMLElement {
  const element = doc.createElement("i");
  element.dataset.scope = "pixel-arrival";
  element.dataset.part = part;
  syncAnatomy(element);
  if (cover !== undefined) element.dataset.cover = String(cover);
  element.setAttribute("aria-hidden", "true");
  return element;
}

export function ArrivalEffect({ targetRef }: { targetRef: RefObject<HTMLElement | null> }) {
  const reduced = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  // One arrival per mount (the timeline mounts the slot afresh for each).
  useEffect(() => {
    const target = targetRef.current;
    if (target === null || reduced) return undefined;
    const host = target.querySelector<HTMLElement>('[data-scope="message-group"][data-part="group"]') ?? target;
    const doc = target.ownerDocument;
    const flash = layer(doc, "flash");
    const covers = COVERS.map((cover) => layer(doc, "cover", cover));
    host.prepend(flash);
    host.append(...covers);
    const animations = [
      flash.animate(
        heldKeys([
          [0, { opacity: 1 }],
          [0.25, { opacity: 0.75 }],
          [0.5, { opacity: 0.5 }],
          [0.75, { opacity: 0.25 }],
          [1, { opacity: 0 }],
        ]),
        { duration: FLASH_MS, fill: "forwards" },
      ),
      ...covers.map((cover, index) =>
        cover.animate(
          heldKeys([
            [0, { opacity: index === 0 ? 1 : 0 }],
            [0.25, { opacity: index === 1 ? 1 : 0 }],
            [0.5, { opacity: index === 2 ? 1 : 0 }],
            [0.75, { opacity: 0 }],
            [1, { opacity: 0 }],
          ]),
          { duration: ARRIVAL_MS, fill: "forwards" },
        ),
      ),
    ];
    const stop = () => {
      for (const animation of animations) animation.cancel();
      flash.remove();
      for (const cover of covers) cover.remove();
    };
    void Promise.all(animations.map((animation) => animation.finished)).then(stop, stop);
    return stop;
  }, [reduced, targetRef]);
  return null;
}
