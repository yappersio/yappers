// Night Transit arrival (design-system 4.2 Arrival; the mockup's `.arrive`):
// when a message arrives in the open channel, a light sweeps across its
// group's rounded box (1.2 s, clipped to it) and a neon edge fades on its
// start side (1.8 s), and a train light runs down the channel line to the
// open channel's stop (the channel list decoration listens for it).
// Transform and opacity only; nothing under reduced motion.

import { useEffect } from "react";
import { useStore } from "zustand";

import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import type { DecorSlotProps } from "../../../theme/decorSlots";
import { arrivalAnimations } from "../portal/layers";
import { syncAnatomy } from "../../../ui/anatomy";

const listeners = new Set<() => void>();

/** Calls `listener` on every arrival in the open channel; returns the unsubscribe. */
export function onNightArrival(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function ArrivalEffect({ targetRef }: DecorSlotProps["ArrivalEffect"]) {
  const reduced = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  useEffect(() => {
    const target = targetRef.current;
    if (target === null || reduced) return undefined;
    const doc = target.ownerDocument;
    // Inside the arrived message's rounded box (the mockup's `.msg`), clipped to it.
    const host = target.querySelector<HTMLElement>('[data-scope="message-group"][data-part="group"]') ?? target;
    const clip = doc.createElement("i");
    clip.dataset.scope = "night-arrival";
    clip.dataset.part = "clip";
    syncAnatomy(clip);
    clip.setAttribute("aria-hidden", "true");
    const sweep = doc.createElement("i");
    sweep.dataset.scope = "night-arrival";
    sweep.dataset.part = "sweep";
    syncAnatomy(sweep);
    const edge = doc.createElement("i");
    edge.dataset.scope = "night-arrival";
    edge.dataset.part = "edge";
    syncAnatomy(edge);
    clip.append(sweep, edge);
    host.append(clip);
    const animations = arrivalAnimations(sweep, edge);
    for (const listener of [...listeners]) listener();
    let done = false;
    const remove = () => {
      if (done) return;
      done = true;
      for (const animation of animations) animation.cancel();
      clip.remove();
    };
    void Promise.all(animations.map((animation) => animation.finished)).then(remove, remove);
    return remove;
  }, [reduced, targetRef]);
  return null;
}
