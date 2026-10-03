// Night Transit speaking ring (design-system 4.2; the mockup's `.vp` and
// `.rider.is-speaking`): the avatar's pre-painted ring part in the signal
// colour; on the voice stage a speaking avatar also breathes (its glow's
// scale and opacity, 1.8 s) and sends two ripples out (2.4 s). Functional:
// it follows reduced motion (static), never the ambient setting.

import { useLayoutEffect, useRef, type CSSProperties } from "react";
import { useStore } from "zustand";

import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import type { SpeakingRingProps } from "../../../theme/decorSlots";
import { breatheAnimation, rippleAnimations } from "../portal/layers";

export function SpeakingRing({ size, speaking, stage }: SpeakingRingProps) {
  const glow = useRef<HTMLSpanElement>(null);
  const first = useRef<HTMLSpanElement>(null);
  const second = useRef<HTMLSpanElement>(null);
  const reduced = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  const live = stage && speaking && !reduced;
  useLayoutEffect(() => {
    if (!live || glow.current === null || first.current === null || second.current === null) return undefined;
    const animations = [breatheAnimation(glow.current), ...rippleAnimations([first.current, second.current])];
    return () => animations.forEach((animation) => animation.cancel());
  }, [live]);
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
      {stage && (
        <>
          <span ref={glow} data-scope="night-ring" data-part="glow"
            className="hub-has-scope hub-scope-night-ring hub-has-part hub-part-glow"
          />
          <span ref={first} data-scope="night-ring" data-part="ripple"
            className="hub-has-scope hub-scope-night-ring hub-has-part hub-part-ripple"
          />
          <span ref={second} data-scope="night-ring" data-part="ripple"
            className="hub-has-scope hub-scope-night-ring hub-has-part hub-part-ripple"
          />
        </>
      )}
    </span>
  );
}
