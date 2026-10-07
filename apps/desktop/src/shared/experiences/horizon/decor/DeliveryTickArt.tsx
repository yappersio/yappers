// Horizon's delivery ticks (design-system 4.4 "Delivery tick"; the mockup's
// `.tick`): a clock while sending or queued, a check when sent (tertiary),
// two checks when delivered (atmosphere blue), an alert when failed. When a
// message turns delivered on screen, the first stroke slides 2 units back
// while the second appears beside it, then the glyph pops to 1.35 on the
// lift spring. The two strokes are two outer SVGs, so every change is a
// transform or an opacity the compositor runs (the mockup's stroke draw-in
// would repaint every frame, so the second stroke fades in instead).
// HubDeliveryTick draws the queued and degraded dots itself.

import { Clock } from "lucide-react";
import { AlertIcon } from "../../../ui/icons/HubIcons";
import { useEffect, useRef } from "react";
import { useStore } from "zustand";

import type { DeliveryTickState } from "../../../theme/decorSlots";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import { tickAnimations } from "../portal/curves";
import { anatomyProps } from "../../../ui/anatomy";

function Stroke({ d, part }: { d: string; part: "first" | "second" }) {
  return (
    <svg {...anatomyProps("svg", {
        "data-scope": "delivery-tick",
        "data-part": part,
        "viewBox": "0 0 24 24",
        "fill": "none",
        "stroke": "currentColor",
        "strokeWidth": "2.2",
        "strokeLinecap": "round",
        "strokeLinejoin": "round",
        "focusable": "false",
        "aria-hidden": "true",
      })} >
      <path d={d} />
    </svg>
  );
}

export function DeliveryTickArt({ state }: { state: DeliveryTickState }) {
  const glyph = useRef<HTMLSpanElement>(null);
  const previous = useRef(state);
  const reduced = useStore(
    appliedAppearanceStore,
    (appearance) => appearance.effective.motion === "reduced",
  );
  useEffect(() => {
    const before = previous.current;
    previous.current = state;
    const element = glyph.current;
    if (state !== "delivered" || before === "delivered" || reduced || element === null) {
      return undefined;
    }
    const animations = tickAnimations(element);
    return () => {
      for (const animation of animations) animation.cancel();
    };
  }, [reduced, state]);
  const hooks = { "data-scope": "delivery-tick", "data-part": "glyph", "data-state": state };
  if (state === "sending" || state === "queued") {
    return <Clock {...anatomyProps("svg", {
        "aria-hidden": "true",
        ...hooks,
        "focusable": false,
      })} />;
  }
  if (state === "failed") return <AlertIcon {...anatomyProps("svg", {
        "aria-hidden": "true",
        ...hooks,
        "focusable": false,
      })} />;
  return (
    <span ref={glyph} {...anatomyProps("span", {
        "aria-hidden": "true",
        ...hooks,
      })} >
      <Stroke part="first" d="M20 6 9 17l-5-5" />
      {state === "delivered" && <Stroke part="second" d="m22 10-7.5 7.5L13 16" />}
    </span>
  );
}
