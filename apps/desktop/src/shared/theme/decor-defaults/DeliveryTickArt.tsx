// Default delivery tick glyphs (design-system 2.7, 6.48): lucide glyphs per
// state, coloured by the delivery tick's stylesheet. Functional, so they keep
// their shapes in forced colours.

import { Check, CheckCheck, CircleAlert, Clock, TriangleAlert, type LucideIcon } from "lucide-react";

import type { DeliveryTickState } from "../decorSlots";

const GLYPHS: Record<DeliveryTickState, LucideIcon> = {
  sending: Clock,
  queued: Clock,
  sent: Check,
  delivered: CheckCheck,
  failed: CircleAlert,
  degraded: TriangleAlert,
};

export function DeliveryTickArt({ state }: { state: DeliveryTickState }) {
  const Glyph = GLYPHS[state];
  return (
    <Glyph
      aria-hidden="true"
      data-scope="delivery-tick"
      data-part="glyph"
      data-state={state}
      focusable={false}
    />
  );
}
