// Open Sky's arrival (design-system 4.1 "Arrival"; the mockup's
// `.mrow.is-arriving::after`): an arriving message group is washed in the
// sky-100 tint (multiplied over it), which fades out over 1.6 s. The group's
// own rise is the timeline's; this slot adds only the one-shot tint, a layer
// inside the group's box for as long as it plays. Reduced motion plays
// nothing.

import { useEffect, type RefObject } from "react";
import { useStore } from "zustand";

import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import { arrivalTintAnimation } from "../portal/layers";
import { syncAnatomy } from "../../../ui/anatomy";

export function ArrivalEffect({ targetRef }: { targetRef: RefObject<HTMLElement | null> }) {
  const reduced = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  // One arrival per mount (the timeline mounts the slot afresh for each).
  useEffect(() => {
    const target = targetRef.current;
    if (target === null || reduced) return undefined;
    // Inside the group's own box (positioned, rounded), so the page's layout never changes.
    const host = target.querySelector<HTMLElement>('[data-scope="message-group"][data-part="group"]') ?? target;
    const tint = target.ownerDocument.createElement("i");
    tint.dataset.scope = "sky-arrival";
    tint.dataset.part = "tint";
    syncAnatomy(tint);
    tint.setAttribute("aria-hidden", "true");
    host.append(tint);
    const animation = arrivalTintAnimation(tint);
    const stop = () => {
      animation.cancel();
      tint.remove();
    };
    void animation.finished.then(stop, stop);
    return stop;
  }, [reduced, targetRef]);
  return null;
}
