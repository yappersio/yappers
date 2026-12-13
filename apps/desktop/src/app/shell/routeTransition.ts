// Route and context transitions (design-system 5.2): a main page switch -- Home, People, Messages,
// a Space, another Space, Activity, Devices, Settings -- fades the new page's content in with a
// small rise, at most 150 ms, in the stage and the nav column, once, here; the surfaces it sits on
// (a look's cards and bars, its glass) show at once exactly as at rest, and the shell, its rails
// and the backdrop never move (contentLayers.ts). A context-column content swap crossfades with a
// slide in the direction of travel while the column's width never changes. All of it is
// compositor-only WAAPI (opacity and transform) whose clock starts at its first presented frame,
// timed by the look's motion tokens; nothing waits for it. Reduced motion switches pages at once
// and skips panel swaps. Nothing plays while a portal runs: the portal owns the regions then.

import { useLayoutEffect, useRef, type RefObject } from "react";

import { switchStatusStore } from "../../shared/theme/experienceSwitch";
import { useOptionalDecor } from "../../shared/theme/decorSlots";
import { contentLayers } from "../../shared/ui/motion/contentLayers";
import { tokenTime } from "../../shared/ui/overlay/useHubFloating";
import { portalStore } from "../../shared/ui/portal/portalStore";

const RISE_PX = 4;
const SLIDE_PX = 8;
/** A page switch's entrance never runs longer than this (the look's control time otherwise). */
const PAGE_MS = 150;

function reducedMotion(): boolean {
  return document.documentElement.dataset.hubMotion === "reduced" ||
    window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
}

function easing(element: Element): string {
  return getComputedStyle(element).getPropertyValue("--hub-ease-standard").trim() || "ease-out";
}

/** The entrance running on each element; a new one replaces it, so two never share a target. */
const running = new WeakMap<HTMLElement, Animation>();

/** A closing sheet takes over from any earlier content swap. */
export function cancelPanelSwap(sheet: HTMLElement): void {
  const content = sheet.querySelector<HTMLElement>('[data-scope="shell"][data-part="context-content"]');
  if (content) {
    running.get(content)?.cancel();
    running.delete(content);
  }
}

function enterPanel(element: HTMLElement): void {
  running.get(element)?.cancel();
  running.delete(element);
  const duration = tokenTime(element, "--hub-motion-control");
  if (duration === 0) return;
  if (reducedMotion()) return;
  const keyframes = [
    { opacity: 0, transform: `translateX(${SLIDE_PX}px)` },
    { opacity: 1, transform: "none" },
  ];
  const animation = element.animate(keyframes, { duration, easing: easing(element) });
  running.set(element, animation);
  animation.addEventListener("finish", () => {
    if (running.get(element) === animation) running.delete(element);
  });
}

function portalRunning(): boolean {
  return portalStore.getState().phase !== "idle" || switchStatusStore.getState().phase !== "idle";
}

/** Fades and raises the content of `regions` into place, over the surfaces it sits on. */
function enterPage(regions: readonly HTMLElement[]): void {
  const [first] = regions;
  if (first === undefined || reducedMotion()) return;
  const duration = Math.min(PAGE_MS, tokenTime(first, "--hub-motion-control"));
  if (duration === 0) return;
  const timing = { duration, easing: easing(first) };
  // Collect all geometry before starting any animation.
  const targets = new Set(regions.flatMap((region) => contentLayers(region).map(({ node }) => node)));
  for (const node of targets) {
    running.get(node)?.cancel();
    const animation = node.animate([{ opacity: 0, transform: `translateY(${RISE_PX}px)` }, { opacity: 1, transform: "none" }], timing);
    running.set(node, animation);
    animation.addEventListener("finish", () => {
      if (running.get(node) === animation) running.delete(node);
    });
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
 * into the next in place. A column that opens with a new panel moves as a unit (the dock's
 * own motion), so nothing slides inside it then.
 */
export function useContextSwap(title: string | null, content: RefObject<HTMLElement | null>, shown: boolean): void {
  const previous = useRef({ title, shown });
  useLayoutEffect(() => {
    const before = previous.current;
    previous.current = { title, shown };
    const node = content.current;
    if (!node || !before.shown || !shown || before.title === null || title === null || before.title === title) return;
    const sheet = node.closest<HTMLElement>('[data-scope="sheet"][data-part="content"]');
    if (portalRunning() || node.closest('[data-context-motion="busy"]') ||
        (sheet?.dataset.presentation === "overlay" &&
          (sheet.dataset.status !== "open" || sheet.getAnimations().length))) return;
    enterPanel(node);
    return () => { running.get(node)?.cancel(); running.delete(node); };
  }, [content, shown, title]);
}
