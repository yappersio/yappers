import { animate } from "motion";
import { activeMobileMotion } from "../shared/theme/mobileKit";

export function mobileReducedMotion(): boolean {
  return document.documentElement.dataset.hubMotion === "reduced" ||
    window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

/** Pointer tracking stays direct. Only release settling uses the existing spring engine. */
export function settleMobileSpring(from: number, to: number, velocity: number,
  update: (value: number) => void, complete: () => void = () => undefined): { stop(): void } {
  if (mobileReducedMotion() || Math.abs(from - to) < 0.25) {
    update(to);
    complete();
    return { stop() {} };
  }
  const { stiffness, damping, mass } = activeMobileMotion().spring;
  return animate(from, to, {
    type: "spring", stiffness, damping, mass,
    velocity: velocity * 1000, restDelta: 0.25, restSpeed: 1,
    onUpdate: update, onComplete: complete,
  });
}
