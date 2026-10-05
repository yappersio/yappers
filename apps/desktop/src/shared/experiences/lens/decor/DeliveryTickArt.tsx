import { anatomyProps } from "../../../ui/anatomy";
// Aperture's delivery tick (design-system 4.3 "Delivery tick"; the mockup's
// `.tick`): lucide's check when sent; delivered, the check slides 2 units
// left while the second stroke comes in beside it (lucide's check-check),
// in the accent. The two strokes are two layers, so the change is a
// transform and an opacity (the mockup's stroke draw-in would repaint every
// frame); it plays only when a message turns delivered on screen, never
// under reduced motion. A clock while sending or queued, an alert when
// failed; HubDeliveryTick draws the queued and degraded dots itself.

import { Clock } from "lucide-react";
import { AlertIcon } from "../../../ui/icons/HubIcons";
import { useEffect, useRef } from "react";
import { useStore } from "zustand";

import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import type { DeliveryTickState } from "../../../theme/decorSlots";
import { TICK_DRAW_DELAY, TICK_DRAW_MS, TICK_SLIDE_MS } from "../portal/curves";

const EASE_OUT = "cubic-bezier(0.22, 0.8, 0.24, 1)";

function Stroke({ d, part }: { d: string; part: string }) {
  return (
    <svg
      {...anatomyProps("svg", {
"data-scope": "delivery-tick",
"data-part": part,
"viewBox": "0 0 24 24",
"fill": "none",
"stroke": "currentColor",
"strokeWidth": "2",
"strokeLinecap": "round",
"strokeLinejoin": "round",
"focusable": "false",
"aria-hidden": "true"
})}
    >
      <path d={d} />
    </svg>
  );
}

export function DeliveryTickArt({ state }: { state: DeliveryTickState }) {
  const root = useRef<HTMLSpanElement>(null);
  const previous = useRef(state);
  const reduced = useStore(appliedAppearanceStore, (appearance) => appearance.effective.motion === "reduced");
  useEffect(() => {
    const before = previous.current;
    previous.current = state;
    const element = root.current;
    if (state !== "delivered" || before === "delivered" || reduced || element === null) return undefined;
    const first = element.querySelector('[data-part="first"]');
    const second = element.querySelector('[data-part="second"]');
    if (first === null || second === null) return undefined;
    const running = [
      first.animate([{ transform: "translateX(1.33px)" }, { transform: "translateX(0)" }], {
        duration: TICK_SLIDE_MS,
        easing: EASE_OUT,
      }),
      second.animate([{ opacity: 0, transform: "translateX(-2px)" }, { opacity: 1, transform: "translateX(0)" }], {
        duration: TICK_DRAW_MS,
        delay: TICK_DRAW_DELAY,
        easing: EASE_OUT,
        fill: "backwards",
      }),
    ];
    return () => running.forEach((animation) => animation.cancel());
  }, [reduced, state]);

  if (state === "sending" || state === "queued") {
    return <Clock aria-hidden="true" focusable={false} data-scope="delivery-tick" data-part="glyph" data-state={state} className="hub-has-scope hub-scope-delivery-tick hub-has-part hub-part-glyph" />;
  }
  if (state === "failed") {
    return <AlertIcon aria-hidden="true" focusable={false} data-scope="delivery-tick" data-part="glyph" data-state={state} className="hub-has-scope hub-scope-delivery-tick hub-has-part hub-part-glyph" />;
  }
  const delivered = state === "delivered";
  return (
    <span ref={root} data-scope="delivery-tick" data-part="glyph" data-state={state} aria-hidden="true" className="hub-has-scope hub-scope-delivery-tick hub-has-part hub-part-glyph">
      <Stroke part="first" d="M20 6 9 17l-5-5" />
      {delivered && <Stroke part="second" d="M13 16l1.5 1.5L22 10" />}
    </span>
  );
}
