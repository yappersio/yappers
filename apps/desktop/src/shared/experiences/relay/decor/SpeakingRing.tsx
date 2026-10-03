// Relay's speaking ring (design-system 4.6, 4.7 "Speaking ring"; the
// mockup's `.ring-s` and `.t-ring`): a square green ring plus an outer 1 px
// square on the voice stage, both breathing (scale and opacity, 1.6 s, the
// outer one 0.4 s behind). Pre-painted: only opacity and transform animate.
// The breathe is functional (it shows who is speaking), so it stops under
// reduced motion only; its start time is a multiple of its period, so the
// nav footer's mirror and the live footer breathe in step (5.3.9).
// Functional: it stays in forced colours.

import { useLayoutEffect, useRef, type CSSProperties } from "react";

import type { SpeakingRingProps } from "../../../theme/decorSlots";
import { BREATHE_KEYS, BREATHE_MS, BREATHE_OUTER_LAG } from "../portal/curves";

function breathe(element: Element, lag: number): Animation {
  const animation = element.animate(
    BREATHE_KEYS.map((key) => ({ offset: key.at, transform: `scale(${key.scale})`, opacity: key.opacity, easing: key.easing })),
    { duration: BREATHE_MS, iterations: Infinity, delay: -lag },
  );
  const now = document.timeline.currentTime;
  if (typeof now === "number") animation.startTime = Math.floor(now / BREATHE_MS) * BREATHE_MS;
  return animation;
}

export function SpeakingRing({ size, speaking, stage }: SpeakingRingProps) {
  const ring = useRef<HTMLSpanElement>(null);
  const outer = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => {
    if (!speaking || document.documentElement.dataset.hubMotion === "reduced") return undefined;
    const running = [ring.current, outer.current]
      .filter((element): element is HTMLSpanElement => element !== null)
      .map((element, index) => breathe(element, index === 0 ? 0 : BREATHE_OUTER_LAG));
    return () => running.forEach((animation) => animation.cancel());
  }, [speaking]);
  return (
    <>
      <span
        ref={ring}
        aria-hidden="true"
        data-scope="avatar"
        data-part="ring"
        data-state={speaking ? "on" : "off"}
        data-stage={stage ? "" : undefined}
        style={{ "--hub-avatar-size": `${size}px` } as CSSProperties}
        className="hub-has-scope hub-scope-avatar hub-has-part hub-part-ring"
      />
      {stage && (
        <span
          ref={outer}
          aria-hidden="true"
          data-scope="avatar"
          data-part="ring-outer"
          data-state={speaking ? "on" : "off"}
          className="hub-has-scope hub-scope-avatar hub-has-part hub-part-ring-outer"
        />
      )}
    </>
  );
}
