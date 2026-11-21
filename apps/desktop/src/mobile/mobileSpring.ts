import { animate } from "motion";
import { activeMobileMotion } from "../shared/theme/mobileKit";

export function mobileReducedMotion(): boolean {
  return document.documentElement.dataset.hubMotion === "reduced" ||
    window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

/** Keeps a spring's progress between its start and its rest: a drawer or sheet never runs past
 * its open or closed edge (an overshoot shows the drawer's opposite rim, or a gap at the edge). */
export function clampMobileTravel(from: number, to: number, value: number): number {
  return Math.min(Math.max(from, to), Math.max(Math.min(from, to), value));
}

/** The settle's next progress: clamped to its ends and never reversing, so a spring's rebound
 * cannot open a closing drawer or re-close an opening one for a frame. */
export function advanceMobileTravel(from: number, to: number, previous: number, value: number): number {
  const next = clampMobileTravel(from, to, value);
  return to >= from ? Math.max(previous, next) : Math.min(previous, next);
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
  let progress = from;
  return animate(from, to, {
    type: "spring", stiffness, damping, mass,
    velocity: velocity * 1000, restDelta: 0.25, restSpeed: 1,
    onUpdate: (value: number) => {
      progress = advanceMobileTravel(from, to, progress, value);
      update(progress);
    }, onComplete: complete,
  });
}
