// Aperture's arrival (design-system 4.3 "Arrival"; the mockup's
// `.grp.is-new .av`, `lensIn`): an arriving group's avatar lens focuses in,
// scaling from 0.55 on the pack's spring over 620 ms. The group's own rise
// is the timeline's; this slot adds only the lens, a transform on the
// avatar for as long as it plays. Reduced motion plays nothing.

import { useEffect, type RefObject } from "react";
import { useStore } from "zustand";

import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import { ARRIVAL_LENS_MS, LENS_SPRING } from "../portal/curves";

export function ArrivalEffect({ targetRef }: { targetRef: RefObject<HTMLElement | null> }) {
  const reduced = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  // One arrival per mount (the timeline mounts the slot afresh for each).
  useEffect(() => {
    const target = targetRef.current;
    if (target === null || reduced) return undefined;
    const lens = target.querySelector('[data-scope="message-group"][data-part="avatar"] [data-scope="avatar"][data-part="root"]');
    if (lens === null) return undefined;
    const animation = lens.animate([{ transform: "scale(0.55)" }, { transform: "scale(1)" }], {
      duration: ARRIVAL_LENS_MS,
      easing: LENS_SPRING,
      fill: "backwards",
    });
    return () => animation.cancel();
  }, [reduced, targetRef]);
  return null;
}
