// Open Sky's delivery ticks (design-system 4.1 "Delivery tick"; the mockup's
// `.mstatus`): a clock while sending or queued, a check when sent (tertiary),
// a check-check when delivered (the accent), an alert when failed. When a
// message turns delivered on screen, the glyph pops from 0.7 on the spring
// (a transform; the mockup's stroke draw-in would repaint every frame, so it
// is left out). HubDeliveryTick draws the queued and degraded dots itself.

import { Check, CheckCheck, Clock, type LucideIcon } from "lucide-react";
import { AlertIcon } from "../../../ui/icons/HubIcons";
import { useEffect, useRef } from "react";
import { useStore } from "zustand";

import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import type { DeliveryTickState } from "../../../theme/decorSlots";
import { tickPopAnimation } from "../portal/layers";

const GLYPHS: Record<DeliveryTickState, LucideIcon> = {
  sending: Clock,
  queued: Clock,
  sent: Check,
  delivered: CheckCheck,
  failed: AlertIcon,
  degraded: Check,
};

export function DeliveryTickArt({ state }: { state: DeliveryTickState }) {
  const glyph = useRef<SVGSVGElement>(null);
  const previous = useRef(state);
  const reduced = useStore(appliedAppearanceStore, (appearance) => appearance.effective.motion === "reduced");
  useEffect(() => {
    const before = previous.current;
    previous.current = state;
    if (state !== "delivered" || before === "delivered" || reduced || glyph.current === null) return undefined;
    const pop = tickPopAnimation(glyph.current);
    return () => pop.cancel();
  }, [reduced, state]);
  const Glyph = GLYPHS[state];
  return (
    <Glyph
      ref={glyph}
      aria-hidden="true"
      data-scope="delivery-tick"
      data-part="glyph"
      data-state={state}
      focusable={false} className="hub-has-scope hub-scope-delivery-tick hub-has-part hub-part-glyph"
    />
  );
}
