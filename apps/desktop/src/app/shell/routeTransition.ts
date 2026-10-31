// Route and context transitions (design-system 5.2): a main page switch -- Home, People, Messages,
// a Space, another Space, Activity, Devices, Settings -- fades the new page's content in with a
// small rise, at most 150 ms, in the stage and the nav column, once, here; the surfaces it sits on
// (a look's cards and bars, its glass) show at once exactly as at rest, and the shell, its rails
// and the backdrop never move (contentLayers.ts). A context-column content swap crossfades with a
// slide in the direction of travel while the column's width never changes. All of it is
// compositor-only WAAPI (opacity and transform) whose clock starts at its first presented frame,
// timed by the look's motion tokens; nothing waits for it. Reduced motion switches pages at once
// and keeps the swap's fade. Nothing plays while a portal runs: the portal owns the regions then.

import { useLayoutEffect, useRef, type RefObject } from "react";

import { useOptionalDecor } from "../../shared/theme/decorSlots";
import { contentLayers } from "../../shared/ui/motion/contentLayers";
import { tokenTime } from "../../shared/ui/overlay/useHubFloating";
import { portalStore } from "../../shared/ui/portal/portalStore";

const RISE_PX = 4;
const SLIDE_PX = 8;
/** A page switch's entrance never runs longer than this (the look's control time otherwise). */
const PAGE_MS = 150;
/** A title change this soon after the column opened belongs to the opening, not a swap. */
const OPEN_SETTLE_MS = 100;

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

/** Fades and raises the content of `regions` into place, over the surfaces it sits on. */
function enterPage(regions: readonly HTMLElement[]): void {
  const [first] = regions;
  if (first === undefined || reducedMotion()) return;
  const duration = Math.min(PAGE_MS, tokenTime(first, "--hub-motion-control"));
  if (duration === 0) return;
  const timing = { duration, easing: easing(first) };
  for (const region of regions) {
    for (const { node } of contentLayers(region)) {
      running.get(node)?.cancel();
      const animation = node.animate([{ opacity: 0, transform: `translateY(${RISE_PX}px)` }, { opacity: 1, transform: "none" }], timing);
      running.set(node, animation);
      animation.addEventListener("finish", () => {
        if (running.get(node) === animation) running.delete(node);
      });
    }
  }
}

/** Plays a page switch's entrance when `pageKey` (the section, and the Space) changes; never on first mount. */
export function useRouteTransition(pageKey: string, regions: readonly RefObject<HTMLElement | null>[]): void {
  const Shader = useOptionalDecor("ShaderLayer");
  const previous = useRef(pageKey);
  useLayoutEffect(() => {
    if (previous.current === pageKey) return;
    previous.current = pageKey;
    if (Shader || portalRunning()) return;
    enterPage(regions.map((region) => region.current).filter((element): element is HTMLElement => element !== null));
    // The regions are stable refs; only the key plays the entrance.
  }, [pageKey]);
}

/**
 * Crossfades the context column's content when its title changes while it shows: one panel morphs
 * into the next in place. A column that opens with a new panel grows with it instead (the dock's
 * own motion), so nothing slides inside it then.
 */
export function useContextSwap(title: string | null, content: RefObject<HTMLElement | null>, shown: boolean): void {
  const previous = useRef({ title, shown, shownAt: 0 });
  useLayoutEffect(() => {
    const before = previous.current;
    const now = performance.now();
    previous.current = { title, shown, shownAt: shown && !before.shown ? now : before.shownAt };
    if (!before.shown || !shown || before.title === null || title === null || before.title === title) return;
    // The panel a header button chooses registers a commit after the click that revealed the column.
    if (now - before.shownAt < OPEN_SETTLE_MS || portalRunning()) return;
    if (content.current !== null) enter(content.current, "x", SLIDE_PX, "--hub-motion-control");
  }, [content, shown, title]);
}
