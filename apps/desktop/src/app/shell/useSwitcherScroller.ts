// The switcher's scroll (owner 2026-09-29, THEME2's many-Spaces test): with more Spaces than
// the bar or the rail can show, the skin's list of places scrolls -- a row sideways, a column
// down -- instead of folding the rest into a "+N" menu, so every Space stays one wheel turn or
// one arrow key away. This hook makes a skin's list that scroller:
//   - the mouse wheel scrolls a row sideways (a trackpad's sideways swipe already does);
//   - the list carries `data-scroll-before` / `data-scroll-after` while there is more to see
//     that way, so each look fades that edge (styles/skins/theme2.css);
//   - the current Space scrolls into view whenever it changes, and when the list first fills;
//   - the arrow keys need nothing more: moving the roving focus onto an item scrolls it in.
// `create` and `join` are not in the scroller: every skin renders them after it, pinned.

import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { useStore } from "zustand";

import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import type { SwitcherOrientation } from "./useSwitcherKeyboard";

/** A wheel "line" in pixels, for the rare device that reports lines. */
const LINE_PX = 16;
/** Room kept between a revealed item and the scroller's faded edge. */
const REVEAL_ROOM_PX = 28;

export interface SwitcherScrollerOptions {
  orientation: SwitcherOrientation;
  currentId: string | null;
  /** Anything that changes when the scroller's content may have (the items, the status). */
  contentKey: unknown;
  /** Called after every scroll and resize, with the scroller (Pixel's landmarks ride the ground). */
  onScroll?: (scroller: HTMLElement) => void;
}

export function useSwitcherScroller(ref: RefObject<HTMLElement | null>, options: SwitcherScrollerOptions): void {
  const { orientation, currentId, contentKey, onScroll } = options;
  const reducedMotion = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  const vertical = orientation === "vertical";
  const onScrollRef = useRef(onScroll);
  useLayoutEffect(() => {
    onScrollRef.current = onScroll;
  });

  useLayoutEffect(() => {
    const scroller = ref.current;
    if (scroller === null) return undefined;
    const update = () => {
      const position = vertical ? scroller.scrollTop : Math.abs(scroller.scrollLeft);
      const room = vertical
        ? scroller.scrollHeight - scroller.clientHeight
        : scroller.scrollWidth - scroller.clientWidth;
      scroller.toggleAttribute("data-scroll-before", room > 1 && position > 1);
      scroller.toggleAttribute("data-scroll-after", room > 1 && position < room - 1);
      onScrollRef.current?.(scroller);
    };
    const wheel = (event: WheelEvent) => {
      // A column scrolls itself; Shift and a sideways swipe already scroll a row sideways.
      if (vertical || event.ctrlKey || event.shiftKey) return;
      if (Math.abs(event.deltaY) <= Math.abs(event.deltaX)) return;
      if (scroller.scrollWidth - scroller.clientWidth <= 1) return;
      const unit = event.deltaMode === 1 ? LINE_PX : event.deltaMode === 2 ? scroller.clientWidth : 1;
      const before = scroller.scrollLeft;
      scroller.scrollLeft = before + event.deltaY * unit;
      if (scroller.scrollLeft !== before) event.preventDefault();
    };
    update();
    scroller.addEventListener("scroll", update, { passive: true });
    scroller.addEventListener("wheel", wheel, { passive: false });
    const observer = new ResizeObserver(update);
    observer.observe(scroller);
    for (const child of scroller.children) observer.observe(child);
    return () => {
      scroller.removeEventListener("scroll", update);
      scroller.removeEventListener("wheel", wheel);
      observer.disconnect();
    };
  }, [ref, vertical, contentKey]);

  useEffect(() => {
    const scroller = ref.current;
    if (scroller === null || currentId === null) return;
    const item = scroller.querySelector<HTMLElement>(`[data-switcher-item="${CSS.escape(currentId)}"]`);
    if (item === null) return;
    reveal(scroller, item.closest<HTMLElement>('[data-part="entry"]') ?? item, vertical, reducedMotion);
  }, [ref, currentId, vertical, contentKey, reducedMotion]);
}

/**
 * Scrolls `scroller` just enough to show `target` clear of its faded edges: smoothly over a
 * short way, at once over a long one (a glide across thirty Spaces would lag the travel).
 */
export function reveal(scroller: HTMLElement, target: HTMLElement, vertical: boolean, reducedMotion: boolean): void {
  const box = scroller.getBoundingClientRect();
  const rect = target.getBoundingClientRect();
  const [start, end, boxStart, boxEnd, span] = vertical
    ? [rect.top, rect.bottom, box.top, box.bottom, box.height]
    : [rect.left, rect.right, box.left, box.right, box.width];
  const delta =
    start < boxStart + REVEAL_ROOM_PX
      ? start - boxStart - REVEAL_ROOM_PX
      : end > boxEnd - REVEAL_ROOM_PX
        ? end - boxEnd + REVEAL_ROOM_PX
        : 0;
  if (delta === 0) return;
  const behavior: ScrollBehavior = reducedMotion || Math.abs(delta) > span * 1.5 ? "auto" : "smooth";
  scroller.scrollBy(vertical ? { top: delta, behavior } : { left: delta, behavior });
}

/** The indices of the items a skin renders in its scroller (Spaces and groups) and after it (actions). */
export function switcherSections<T extends { kind: string }>(items: readonly T[]): { places: number[]; actions: number[] } {
  const places: number[] = [];
  const actions: number[] = [];
  items.forEach((item, index) => {
    if (item.kind === "create" || item.kind === "join") actions.push(index);
    else places.push(index);
  });
  return { places, actions };
}

/**
 * Whether an item's element is within its scroller's view (or near it): a skin runs an item's
 * loops (a panning window, a turning ring) only while it can be seen. True outside a scroller.
 */
export function useShownInSwitcher(element: HTMLElement | null): boolean {
  const [shown, setShown] = useState(true);
  useEffect(() => {
    if (element === null) return undefined;
    const root = element.closest("[data-scroller]");
    if (root === null || typeof IntersectionObserver === "undefined") return undefined;
    const observer = new IntersectionObserver(
      (entries) => {
        const last = entries[entries.length - 1];
        if (last !== undefined) setShown(last.isIntersecting);
      },
      { root, rootMargin: "48px" },
    );
    observer.observe(element);
    return () => observer.disconnect();
  }, [element]);
  return shown;
}

/**
 * Gives a still copy of the chrome (a portal's mirror of the bar) the live switcher's scroll, so
 * the copy shows the places where the live row has them. Call it once the copy is in the
 * document (a detached copy has no scroll to set).
 */
export function syncSwitcherScroll(live: ParentNode, copy: ParentNode): void {
  const sources = [...live.querySelectorAll<HTMLElement>("[data-scroller]")];
  const targets = [...copy.querySelectorAll<HTMLElement>("[data-scroller]")];
  sources.forEach((source, index) => {
    const target = targets[index];
    if (target === undefined) return;
    target.scrollLeft = source.scrollLeft;
    target.scrollTop = source.scrollTop;
  });
}
