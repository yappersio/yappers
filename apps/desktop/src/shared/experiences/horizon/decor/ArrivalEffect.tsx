// Horizon's arrival (design-system 4.4 "Arrival"; the mockup's `.arrive`):
// a light sweeps across an arriving message group (atmosphere into sun, a
// transformed gradient child crossing it once) and the group's fresh
// atmosphere tint fades out over 1.8 s. The group's own rise is the
// timeline's; this slot adds only the one-shot layers, inside the group's
// box for as long as they play. Reduced motion plays nothing.

import { useEffect, type RefObject } from "react";
import { useStore } from "zustand";

import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import { arrivalAnimations } from "../portal/curves";
import { syncAnatomy } from "../../../ui/anatomy";

export function ArrivalEffect({ targetRef }: { targetRef: RefObject<HTMLElement | null> }) {
  const reduced = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  // One arrival per mount (the timeline mounts the slot afresh for each).
  useEffect(() => {
    const target = targetRef.current;
    if (target === null || reduced) return undefined;
    // Inside the group's own box (positioned, rounded), so the page's layout never changes.
    const host = target.querySelector<HTMLElement>('[data-scope="message-group"][data-part="group"]') ?? target;
    const doc = target.ownerDocument;
    const layer = doc.createElement("i");
    layer.dataset.scope = "horizon-arrival";
    layer.dataset.part = "layer";
    syncAnatomy(layer);
    layer.setAttribute("aria-hidden", "true");
    const tint = doc.createElement("i");
    tint.dataset.part = "tint";
    syncAnatomy(tint);
    const sweep = doc.createElement("i");
    sweep.dataset.part = "sweep";
    syncAnatomy(sweep);
    layer.append(tint, sweep);
    host.append(layer);
    const animations = arrivalAnimations(tint, sweep);
    const stop = () => {
      for (const animation of animations) animation.cancel();
      layer.remove();
    };
    void Promise.all(animations.map((animation) => animation.finished)).then(stop, stop);
    return stop;
  }, [reduced, targetRef]);
  return null;
}
