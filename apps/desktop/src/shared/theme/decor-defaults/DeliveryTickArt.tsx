// Default delivery tick glyphs (design-system 2.7, 6.48): lucide glyphs per
// state, coloured by the delivery tick's stylesheet (delivered in the accent,
// failed in danger). Functional, so they keep their shapes in forced colours.
//
// Division of labour, for every pack's DeliveryTickArt: the slot draws only
// the base glyph (sending and queued a clock, sent a check, delivered a
// check-check, failed an alert, degraded a check). HubDeliveryTick (P1E) draws
// the dot overlay itself for queued (clock with a dot) and degraded (check
// with a warning dot), so a pack never draws that dot.

import { Check, CheckCheck, Clock, type LucideIcon } from "lucide-react";
import { AlertIcon } from "../../ui/icons/HubIcons";

import type { DeliveryTickState } from "../decorSlots";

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
  return (
    <Glyph
      aria-hidden="true"
      data-scope="delivery-tick"
      data-part="glyph"
      data-state={state}
      focusable={false} className="hub-has-scope hub-scope-delivery-tick hub-has-part hub-part-glyph"
    />
  );
}
