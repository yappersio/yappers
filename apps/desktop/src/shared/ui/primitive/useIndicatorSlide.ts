// The M4 indicator slide without a shared layout (design-system 5.2, 8.2 E).
// Motion's `layoutId` keeps a projection node in a stack of its own for every
// indicator that unmounts, and nothing ever releases them: about three per
// route change in the shell's navigation, and one per hovered row in People
// (docs/design/perf/p1-memory-and-frames.md, section 2). Here an indicator is
// an ordinary element inside the target it marks, so the look's own rules
// place it; when one appears in another target it plays a FLIP from where the
// previous one was, on transform only, with the same transition the primitives
// use (`useIndicatorTransition`). Nothing outlives the element.

import { animate, type Transition } from "motion/react";
import { useLayoutEffect, useRef, type RefObject } from "react";

import { switchStatusStore } from "../../theme/experienceSwitch";
import { useHubMotion } from "../motion/useHubMotion";

/** A previous indicator is a starting point only if it left this recently: a route change replaces it in one commit. */
export const HANDOFF_MS = 1_000;

/** The slide scales and moves about the indicator's top-left corner. */
export const INDICATOR_SLIDE_STYLE = { transformOrigin: "0 0" } as const;

export interface Box {
  left: number;
  top: number;
  width: number;
  height: number;
}

export interface Inversion {
  x: number;
  y: number;
  scaleX: number;
  scaleY: number;
}

/**
 * FLIP's invert step: the transform (about the top-left corner) that puts an
 * element laid out at `last` back where `first` was; null when it did not
 * move or either box is empty (a hidden indicator).
 */
export function invertBox(first: Box, last: Box): Inversion | null {
  if (first.width <= 0 || first.height <= 0 || last.width <= 0 || last.height <= 0) return null;
  const inversion = {
    x: first.left - last.left,
    y: first.top - last.top,
    scaleX: first.width / last.width,
    scaleY: first.height / last.height,
  };
  const still = inversion.x === 0 && inversion.y === 0 && inversion.scaleX === 1 && inversion.scaleY === 1;
  return still ? null : inversion;
}

/** Whether a departure at `departedAt` is a handoff to an arrival at `now`. */
export function isHandoff(departedAt: number, now: number): boolean {
  return now - departedAt <= HANDOFF_MS;
}

interface Departure {
  box: Box;
  at: number;
  /** Who left (see `identityOf`): StrictMode's probe unmount hands the same element straight back. */
  identity: number;
}

/** Where the last indicator of each group left, for as long as a handoff can still use it. */
const departures = new Map<string, Departure>();

// A number per element instead of the element: a departure must not keep a removed indicator, and
// through it the component tree that rendered it, alive.
const identities = new WeakMap<Element, number>();
let lastIdentity = 0;

function identityOf(element: Element): number {
  let identity = identities.get(element);
  if (identity === undefined) {
    lastIdentity += 1;
    identity = lastIdentity;
    identities.set(element, identity);
  }
  return identity;
}

function depart(group: string, departure: Departure): void {
  for (const [other, earlier] of departures) if (!isHandoff(earlier.at, departure.at)) departures.delete(other);
  departures.set(group, departure);
}

/**
 * The ref of an indicator element that slides in from the previous indicator
 * of its `group`. Mount the element only while it marks its target, with
 * `INDICATOR_SLIDE_STYLE`; put the hook in the component that renders it, so
 * the element's lifetime is the hook's. No slide plays during an experience
 * switch (the layout is replaced, not navigated) or under reduced motion.
 */
export function useIndicatorSlide<E extends HTMLElement>(group: string, transition: Transition | null): RefObject<E | null> {
  const ref = useRef<E>(null);
  const { reduced } = useHubMotion();
  const latest = useRef({ transition, reduced });
  latest.current = { transition, reduced };
  useLayoutEffect(() => {
    const element = ref.current;
    if (element === null) return undefined;
    const switching = () => switchStatusStore.getState().phase !== "idle";
    const previous = departures.get(group);
    departures.delete(group);
    let playing: { stop(): void } | null = null;
    const transitionNow = latest.current.transition;
    const handoff =
      transitionNow !== null &&
      previous !== undefined &&
      previous.identity !== identityOf(element) &&
      !latest.current.reduced &&
      !switching() &&
      isHandoff(previous.at, performance.now());
    if (handoff && transitionNow !== null) {
      const inversion = invertBox(previous.box, element.getBoundingClientRect());
      if (inversion !== null) {
        const { x, y, scaleX, scaleY } = inversion;
        // In place before the first paint: the animation's first frame comes after it.
        element.style.transform = `translate(${x}px, ${y}px) scale(${scaleX}, ${scaleY})`;
        playing = animate(
          element,
          { x: [x, 0], y: [y, 0], scaleX: [scaleX, 1], scaleY: [scaleY, 1] },
          transitionNow,
        );
      }
    }
    return () => {
      if (element.isConnected && !switching()) {
        depart(group, { box: element.getBoundingClientRect(), at: performance.now(), identity: identityOf(element) });
      }
      // The slide runs on unless the element is really gone once the commit is over.
      queueMicrotask(() => {
        if (!element.isConnected) playing?.stop();
      });
    };
  }, [group]);
  return ref;
}
