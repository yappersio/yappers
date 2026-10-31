// Open Sky's speaking ring (design-system 2.7, 4.1; the mockup's
// `.avatar.is-speaking::before` and `::after`): a solid ring 3 px outside the
// avatar (5 px on the voice stage) and a green glow that breathes with it,
// scaling 1 to 1.14 over 1.5 s, phase-locked to the document timeline so a
// mirrored avatar breathes in step. Functional, not ambient: reduced motion
// holds the glow still at 0.6. A ring that does not show (a hidden mirror,
// a collapsed strip) does not breathe; the breath stops in the same commit
// that hides the glow. The solid ring takes the look's speaking colour,
// which keeps 3:1 against the paper (the mockup's lighter green does not);
// the glow keeps the mockup's green.

import { useLayoutEffect, useRef, type CSSProperties } from "react";
import { useStore } from "zustand";

import { isRendered } from "../../../browser/isRendered";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import type { SpeakingRingProps } from "../../../theme/decorSlots";
import { breatheAnimation } from "../portal/layers";

export function SpeakingRing({ size, speaking, stage }: SpeakingRingProps) {
  const glow = useRef<HTMLSpanElement>(null);
  const reduced = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  useLayoutEffect(() => {
    const element = glow.current;
    if (!speaking || reduced || element === null) return undefined;
    if (!isRendered(element, { visibilityProperty: true })) return undefined;
    const breathe = breatheAnimation(element);
    return () => breathe.cancel();
  }, [reduced, speaking]);
  return (
    <span
      aria-hidden="true"
      data-scope="avatar"
      data-part="ring"
      data-state={speaking ? "on" : "off"}
      data-stage={stage ? "" : undefined}
      style={{ "--hub-avatar-size": `${size}px` } as CSSProperties}
      className="hub-has-scope hub-scope-avatar hub-has-part hub-part-ring"
    >
      <span ref={glow} data-scope="speaking-ring" data-part="glow"
        className="hub-has-scope hub-scope-speaking-ring hub-has-part hub-part-glow"
      />
    </span>
  );
}
