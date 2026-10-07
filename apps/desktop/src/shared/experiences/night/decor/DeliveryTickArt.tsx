// Night Transit delivery tick (design-system 4.2; the mockup's `.tick`): the
// default glyphs at the mockup's 2.3 stroke, and on the change to delivered
// a 700 ms flip (scale .5, 1.3, 1 on the spring curve) with a pre-painted
// neon flash fading behind the glyph. The first render never animates
// (HubDeliveryTick marks a state change with `data-changed`).

import { Check, CheckCheck, Clock, type LucideIcon } from "lucide-react";
import { AlertIcon } from "../../../ui/icons/HubIcons";
import { useLayoutEffect, useRef } from "react";
import { useStore } from "zustand";

import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import type { DeliveryTickState } from "../../../theme/decorSlots";
import { tickFlipAnimations } from "../portal/layers";

const GLYPHS: Record<DeliveryTickState, LucideIcon> = {
  sending: Clock,
  queued: Clock,
  sent: Check,
  delivered: CheckCheck,
  failed: AlertIcon,
  degraded: Check,
};

export function DeliveryTickArt({ state }: { state: DeliveryTickState }) {
  const Glyph = GLYPHS[state];
  const glyph = useRef<SVGSVGElement>(null);
  const flash = useRef<HTMLSpanElement>(null);
  const reduced = useStore(appliedAppearanceStore, (s) => s.effective.motion === "reduced");
  useLayoutEffect(() => {
    const element = glyph.current;
    if (element === null || state !== "delivered" || reduced) return undefined;
    if (element.closest("[data-changed]") === null) return undefined;
    const animations = tickFlipAnimations(element, flash.current);
    return () => animations.forEach((animation) => animation.cancel());
  }, [reduced, state]);
  return (
    <>
      {state === "delivered" && <span ref={flash} data-scope="night-tick" data-part="flash" aria-hidden="true" className="hub-has-scope hub-scope-night-tick hub-has-part hub-part-flash" />}
      <Glyph
        ref={glyph}
        aria-hidden="true"
        data-scope="delivery-tick"
        data-part="glyph"
        data-state={state}
        focusable={false}
        strokeWidth={2.3} className="hub-has-scope hub-scope-delivery-tick hub-has-part hub-part-glyph"
      />
    </>
  );
}
