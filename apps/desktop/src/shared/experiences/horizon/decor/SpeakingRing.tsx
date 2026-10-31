// Horizon's speaking ring (design-system 2.7, 4.4; the mockup's
// `.vp.is-speaking .av` and `.ring-speak`): a green ring round the avatar
// (2 px; on the voice stage 3 px, 7 px out) with a soft glow that breathes
// with the voice, and on the stage a halo that widens and fades. Functional,
// not ambient: it plays while the person speaks (reduced motion holds it
// still), and a ring that is not on screen does not breathe. Transform and
// opacity only.

import { useLayoutEffect, useRef, type CSSProperties } from "react";
import { useStore } from "zustand";

import { isRendered } from "../../../browser/isRendered";
import type { SpeakingRingProps } from "../../../theme/decorSlots";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import { speakAnimations } from "../portal/curves";

export function SpeakingRing({ size, speaking, stage }: SpeakingRingProps) {
  const ring = useRef<HTMLSpanElement>(null);
  const reduced = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  useLayoutEffect(() => {
    const element = ring.current;
    if (!speaking || reduced || element === null) return undefined;
    if (!isRendered(element, { visibilityProperty: true })) return undefined;
    const animations = speakAnimations(element, stage);
    return () => {
      for (const animation of animations) animation.cancel();
    };
  }, [reduced, speaking, stage]);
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
      <span data-scope="speaking-ring" data-part="glow"
        className="hub-has-scope hub-scope-speaking-ring hub-has-part hub-part-glow"
      />
      {stage && <span data-scope="speaking-ring" data-part="halo"
        className="hub-has-scope hub-scope-speaking-ring hub-has-part hub-part-halo"
      />}
    </span>
  );
}
