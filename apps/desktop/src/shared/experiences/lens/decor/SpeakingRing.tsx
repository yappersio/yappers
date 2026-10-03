// Aperture's speaking ring (design-system 4.3, 2.7; the mockup's
// `.av.is-speaking` and `.vlens.is-speaking::before` and `::after`): a green
// ring outside the lens, 2 px clear of it (on the voice stage a 3 px ring
// 9 px out, breathing 1 to 1.028), and a halo that swells from the ring and
// fades over the breath (the mockup's `ringBreathe` and `ripple`, redrawn
// as a pre-painted ring that scales and fades, so only transform and opacity
// animate). Phase-locked to the document timeline, so every ring breathes in
// step. Functional: it shows who is speaking, so it stops only under
// reduced motion, and it stays in forced colours.

import { useLayoutEffect, useRef, type CSSProperties } from "react";
import { useStore } from "zustand";

import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import type { SpeakingRingProps } from "../../../theme/decorSlots";
import { BREATH_MS } from "../portal/curves";

const IN_OUT = "cubic-bezier(0.65, 0, 0.35, 1)";
const OUT = "cubic-bezier(0.22, 0.8, 0.24, 1)";

function lockToBreath(animation: Animation): Animation {
  const now = document.timeline.currentTime;
  if (typeof now === "number") animation.startTime = Math.floor(now / BREATH_MS) * BREATH_MS;
  return animation;
}

export function SpeakingRing({ size, speaking, stage }: SpeakingRingProps) {
  const ring = useRef<HTMLSpanElement>(null);
  const halo = useRef<HTMLSpanElement>(null);
  const reduced = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  useLayoutEffect(() => {
    if (!speaking || reduced || ring.current === null || halo.current === null) return undefined;
    // The halo grows from the ring by 4 px (the stage's ripple by 16) as it fades.
    const outer = stage ? size + 18 : size + 7;
    const grow = (outer + (stage ? 32 : 8)) / outer;
    const running = [
      lockToBreath(
        halo.current.animate(
          [
            { transform: "scale(1)", opacity: stage ? 0.42 : 0.35 },
            { transform: `scale(${grow.toFixed(4)})`, opacity: 0, offset: stage ? 0.7 : 0.5, easing: stage ? OUT : IN_OUT },
            { transform: `scale(${grow.toFixed(4)})`, opacity: 0 },
          ],
          { duration: BREATH_MS, iterations: Infinity, easing: stage ? OUT : "linear" },
        ),
      ),
    ];
    if (stage) {
      running.push(
        lockToBreath(
          ring.current.animate([{ transform: "scale(1)" }, { transform: "scale(1.028)" }, { transform: "scale(1)" }], {
            duration: BREATH_MS,
            iterations: Infinity,
            easing: IN_OUT,
          }),
        ),
      );
    }
    return () => running.forEach((animation) => animation.cancel());
  }, [reduced, size, speaking, stage]);
  return (
    <span
      ref={ring}
      aria-hidden="true"
      data-scope="avatar"
      data-part="ring"
      data-state={speaking ? "on" : "off"}
      data-stage={stage ? "" : undefined}
      style={{ "--hub-avatar-size": `${size}px` } as CSSProperties}
      className="hub-has-scope hub-scope-avatar hub-has-part hub-part-ring"
    >
      <span ref={halo} data-scope="speaking-ring" data-part="halo"
        className="hub-has-scope hub-scope-speaking-ring hub-has-part hub-part-halo"
      />
    </span>
  );
}
