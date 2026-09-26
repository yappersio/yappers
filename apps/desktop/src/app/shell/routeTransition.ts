// Route and context transitions (design-system 5.2): a route change fades the
// new stage content in with a short rise and crossfades the nav content, with
// no exit animation; a context-column content swap crossfades with a slide
// in the direction of travel while the column's width never changes. All of
// it is compositor-only WAAPI (opacity and transform) whose clock starts at
// its first presented frame, timed by the look's motion tokens; reduced
// motion keeps the fade and drops the travel. Nothing plays while a portal
// runs: the portal owns the regions then.

import { useLayoutEffect, useRef, type RefObject } from "react";

import { tokenTime } from "../../shared/ui/overlay/useHubFloating";
import { portalStore } from "../../shared/ui/portal/portalStore";

const RISE_PX = 6;
const SLIDE_PX = 8;

function reducedMotion(): boolean {
  return document.documentElement.dataset.hubMotion === "reduced";
}

function easing(element: Element): string {
  return getComputedStyle(element).getPropertyValue("--hub-ease-standard").trim() || "ease-out";
}

/** The entrance running on each element; a new one replaces it, so two never share a target. */
const running = new WeakMap<HTMLElement, Animation>();

/** Fades `element` in, rising `distance` px along `axis` (a plain fade for 0 px or reduced motion). */
function enter(element: HTMLElement, axis: "x" | "y", distance: number, token: string): void {
  running.get(element)?.cancel();
  running.delete(element);
  const duration = tokenTime(element, token);
  if (duration === 0) return;
  const keyframes: Keyframe[] =
    distance === 0 || reducedMotion()
      ? [{ opacity: 0 }, { opacity: 1 }]
      : [
          { opacity: 0, transform: axis === "y" ? `translateY(${distance}px)` : `translateX(${distance}px)` },
          { opacity: 1, transform: "none" },
        ];
  const animation = element.animate(keyframes, { duration, easing: easing(element) });
  running.set(element, animation);
  animation.addEventListener("finish", () => {
    if (running.get(element) === animation) running.delete(element);
  });
}

function portalRunning(): boolean {
  return portalStore.getState().phase !== "idle";
}

/** Plays the route-change entrance when `routeKey` changes (never on first mount). */
export function useRouteTransition(
  routeKey: string,
  stage: RefObject<HTMLElement | null>,
  nav: RefObject<HTMLElement | null>,
): void {
  const previous = useRef(routeKey);
  useLayoutEffect(() => {
    if (previous.current === routeKey) return;
    previous.current = routeKey;
    if (portalRunning()) return;
    if (stage.current !== null) enter(stage.current, "y", RISE_PX, "--hub-motion-control");
    if (nav.current !== null) enter(nav.current, "y", 0, "--hub-motion-control");
  }, [nav, routeKey, stage]);
}

/** Crossfades the context column's content when its title changes. */
export function useContextSwap(title: string | null, content: RefObject<HTMLElement | null>): void {
  const previous = useRef(title);
  useLayoutEffect(() => {
    const before = previous.current;
    previous.current = title;
    if (before === null || title === null || before === title || portalRunning()) return;
    if (content.current !== null) enter(content.current, "x", SLIDE_PX, "--hub-motion-control");
  }, [content, title]);
}
