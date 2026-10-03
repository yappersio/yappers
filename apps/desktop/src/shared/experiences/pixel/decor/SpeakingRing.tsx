// Pixel City's speaking ring (design-system 4.5, 4.7 "Speaking ring"; the
// mockup's `.ring` and `.bring`): a one-unit gap in the surface's colour and
// a green ring with staircase corners, drawn by hard shadows in the skin;
// on the voice stage the gap and ring are two units and an outer, fainter
// staircase ring breathes in steps (1400 ms). Pre-painted: only opacity and
// transform animate. The breath is functional (it shows who is speaking),
// so it stops under reduced motion only; its start time is a multiple of
// its period, so every speaking tile breathes in step. It stays in forced
// colours.

import { useLayoutEffect, useRef, type CSSProperties } from "react";

import type { SpeakingRingProps } from "../../../theme/decorSlots";
import { BREATHE_KEYS, BREATHE_MS } from "../portal/curves";

export function SpeakingRing({ size, speaking, stage }: SpeakingRingProps) {
  const outer = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => {
    const element = outer.current;
    if (!speaking || element === null || document.documentElement.dataset.hubMotion === "reduced") return undefined;
    const animation = element.animate(BREATHE_KEYS, { duration: BREATHE_MS, iterations: Infinity });
    const now = document.timeline.currentTime;
    if (typeof now === "number") animation.startTime = Math.floor(now / BREATHE_MS) * BREATHE_MS;
    return () => animation.cancel();
  }, [speaking]);
  return (
    <>
      <span
        aria-hidden="true"
        data-scope="avatar"
        data-part="ring"
        data-state={speaking ? "on" : "off"}
        data-stage={stage ? "" : undefined}
        style={{ "--hub-avatar-size": `${size}px` } as CSSProperties}
        className="hub-has-scope hub-scope-avatar hub-has-part hub-part-ring"
      />
      {stage && (
        <span ref={outer} aria-hidden="true" data-scope="avatar" data-part="ring-outer" data-state={speaking ? "on" : "off"}
          className="hub-has-scope hub-scope-avatar hub-has-part hub-part-ring-outer"
        />
      )}
    </>
  );
}
