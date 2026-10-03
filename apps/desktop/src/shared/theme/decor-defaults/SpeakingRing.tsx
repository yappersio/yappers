// Default speaking ring (design-system 2.7, 6.27): a pre-painted ring part of
// the avatar that animates opacity and scale only; the avatar stylesheet
// draws it from the ring tokens. Functional, so it stays in forced colours.

import type { CSSProperties } from "react";

import type { SpeakingRingProps } from "../decorSlots";

export function SpeakingRing({ size, speaking, stage }: SpeakingRingProps) {
  return (
    <span
      aria-hidden="true"
      data-scope="avatar"
      data-part="ring"
      data-state={speaking ? "on" : "off"}
      data-stage={stage ? "" : undefined}
      style={{ "--hub-avatar-size": `${size}px` } as CSSProperties}
      className="hub-has-scope hub-scope-avatar hub-has-part hub-part-ring"
    />
  );
}
