// Pixel City's delivery ticks (design-system 4.5 "Delivery tick"; the
// mockup's `.tick`): a clock while sending or queued, a check when sent, a
// check-check when delivered, an alert when failed. When a message turns
// delivered on screen, the glyph pops in 3 steps (`tick-pop`, 360 ms: up 3
// px at 1.3, then home). HubDeliveryTick draws the queued and degraded dots.

import { Check, CheckCheck, Clock, type LucideIcon } from "lucide-react";
import { AlertIcon } from "../../../ui/icons/HubIcons";
import { useEffect, useRef } from "react";
import { useStore } from "zustand";

import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import type { DeliveryTickState } from "../../../theme/decorSlots";

const GLYPHS: Record<DeliveryTickState, LucideIcon> = {
  sending: Clock,
  queued: Clock,
  sent: Check,
  delivered: CheckCheck,
  failed: AlertIcon,
  degraded: Check,
};

const POP_MS = 360;

export function DeliveryTickArt({ state }: { state: DeliveryTickState }) {
  const glyph = useRef<SVGSVGElement>(null);
  const previous = useRef(state);
  const reduced = useStore(appliedAppearanceStore, (appearance) => appearance.effective.motion === "reduced");
  useEffect(() => {
    const before = previous.current;
    previous.current = state;
    if (state !== "delivered" || before === "delivered" || reduced || glyph.current === null) return undefined;
    const pop = glyph.current.animate(
      [{ transform: "translateY(-3px) scale(1.3)" }, { transform: "none" }],
      { duration: POP_MS, easing: "steps(3, jump-end)" },
    );
    return () => pop.cancel();
  }, [reduced, state]);
  const Glyph = GLYPHS[state];
  return (
    <Glyph ref={glyph} aria-hidden="true" data-scope="delivery-tick" data-part="glyph" data-state={state} focusable={false} className="hub-has-scope hub-scope-delivery-tick hub-has-part hub-part-glyph" />
  );
}
