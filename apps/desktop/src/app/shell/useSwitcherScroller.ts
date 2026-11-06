// The switcher's scroll (owner 2026-09-29, THEME2's many-Spaces test): with more Spaces than
// the bar or the rail can show, the skin's list of places scrolls -- a row sideways, a column
// down -- instead of folding the rest into a "+N" menu, so every Space stays one wheel turn or
// one arrow key away. This hook makes a skin's list that scroller:
//   - the mouse wheel scrolls a row sideways (a trackpad's sideways swipe already does);
//   - the list carries `data-scroll-before` / `data-scroll-after` while there is more to see
//     that way, so each look fades that edge (styles/skins/theme2.css);
//   - the current Space scrolls into view whenever it changes, and when the list first fills;
//   - keyboard focus on an item scrolls it wholly into view;
//   - the wheel or a touchpad over any part of the band (gaps, labels, padding) scrolls the strip,
//     and the switcher carries `data-scrolling` until it settles (the looks hide their ring).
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
  /** Called after every scroll and resize, with the scroller (Pixel's landmarks ride the ground). */
  onScroll?: (scroller: HTMLElement) => void;
}

export function useSwitcherScroller(ref: RefObject<HTMLElement | null>, options: SwitcherScrollerOptions): void {
  const { orientation, currentId, onScroll } = options;
  const reducedMotion = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  const vertical = orientation === "vertical";
  const onScrollRef = useRef(onScroll);
  const currentRef = useRef(currentId);
  useLayoutEffect(() => {
    onScrollRef.current = onScroll;
    currentRef.current = currentId;
  });

  // The strip is measured only where layout is already done (a resize observation, which also
  // covers an item coming or going) or in the frame's animation callback (a scroll): never in a
  // commit, and once per frame however many scroll events it has.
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
    const wheel = (event: WheelEvent, over: "list" | "band") => {
      if (event.ctrlKey) return;
      // Over its own items a list scrolls itself the native way (a column, a sideways swipe, Shift).
      const native = over === "list" && (vertical || event.shiftKey || Math.abs(event.deltaX) >= Math.abs(event.deltaY));
      if (native) return;
      const room = vertical ? scroller.scrollHeight - scroller.clientHeight : scroller.scrollWidth - scroller.clientWidth;
      if (room <= 1) return;
      const delta = Math.abs(event.deltaX) > Math.abs(event.deltaY) ? event.deltaX : event.deltaY;
      const span = vertical ? scroller.clientHeight : scroller.clientWidth;
      const unit = event.deltaMode === 1 ? LINE_PX : event.deltaMode === 2 ? span : 1;
      const before = vertical ? scroller.scrollTop : scroller.scrollLeft;
      if (vertical) scroller.scrollTop = before + delta * unit;
      else scroller.scrollLeft = before + delta * unit;
      // At its end the strip lets the wheel go on to the page.
      if ((vertical ? scroller.scrollTop : scroller.scrollLeft) !== before) event.preventDefault();
    };
    const scrolling = createScrollingMark(scroller);
    let frame = 0;
    const onScrollEvent = () => {
      if (frame !== 0) return;
      frame = requestAnimationFrame(() => {
        frame = 0;
        update();
        scrolling.mark();
      });
    };
    // Keyboard focus brings the focused item wholly into view, clear of the faded edges, at once:
    // a glide per key press would be cut short by the next one and leave the focus outside.
    const onFocus = (event: FocusEvent) => {
      const target = event.target instanceof HTMLElement ? event.target : null;
      if (target === null || !target.matches(":focus-visible")) return;
      reveal(scroller, target.closest<HTMLElement>('[data-part="entry"]') ?? target, vertical, true);
    };
    // A look whose items change size with the focus (Night shows the focused name) keeps the
    // focused item in view once they have.
    const keepFocus = () => {
      const focused = document.activeElement;
      if (!(focused instanceof HTMLElement) || !scroller.contains(focused) || !focused.matches(":focus-visible")) return;
      reveal(scroller, focused.closest<HTMLElement>('[data-part="entry"]') ?? focused, vertical, true);
    };
    scroller.addEventListener("focusin", onFocus);

    scroller.addEventListener("scroll", onScrollEvent, { passive: true });
    const stopWheel = listenBandWheel(scroller, () => bandOf(scroller, vertical), wheel);
    // Every observation's first report (the strip's at once, an item's when it arrives) runs this
    // too, so the edges are marked and the current Space shown when the list first fills.
    const observer = new ResizeObserver(() => {
      update();
      keepFocus();
      const id = currentRef.current;
      const focused = document.activeElement;
      if (id && !(focused instanceof HTMLElement && scroller.contains(focused))) {
        const current = scroller.querySelector<HTMLElement>(`[data-switcher-item="${CSS.escape(id)}"]`);
        if (current) reveal(scroller, current.closest<HTMLElement>('[data-part="entry"]') ?? current, vertical, true);
      }
    });
    observer.observe(scroller);
    for (const child of scroller.children) observer.observe(child);
    // An item that leaves resizes nothing observed: observing the strip anew reports it once more.
    const items = new MutationObserver((records) => {
      let removed = false;
      for (const record of records) {
        record.addedNodes.forEach((node) => { if (node instanceof Element) observer.observe(node); });
        record.removedNodes.forEach((node) => {
          if (!(node instanceof Element)) return;
          observer.unobserve(node);
          removed = true;
        });
      }
      if (!removed) return;
      observer.unobserve(scroller);
      observer.observe(scroller);
    });
    items.observe(scroller, { childList: true });
    return () => {
      cancelAnimationFrame(frame);
      scroller.removeEventListener("scroll", onScrollEvent);
      scroller.removeEventListener("focusin", onFocus);
      scrolling.dispose();
      stopWheel();
      items.disconnect();
      observer.disconnect();
    };
  }, [ref, vertical]);

  useEffect(() => {
    const scroller = ref.current;
    if (scroller === null || currentId === null) return;
    const item = scroller.querySelector<HTMLElement>(`[data-switcher-item="${CSS.escape(currentId)}"]`);
    if (item === null) return;
    reveal(scroller, item.closest<HTMLElement>('[data-part="entry"]') ?? item, vertical, reducedMotion);
  }, [ref, currentId, vertical, reducedMotion]);
}

/** How long after its last move the strip counts as settled (ms). */
export const SCROLL_SETTLE_MS = 150;

/**
 * Marks the switcher (`data-scrolling` on its landmark) while its strip moves and until
 * `SCROLL_SETTLE_MS` after the last move: the looks fade their current-Space ring and the open
 * folders' backdrops meanwhile (owner 2026-10-03), so nothing stands detached from its item.
 */
export function createScrollingMark(element: HTMLElement): { mark(): void; dispose(): void } {
  const nav = element.closest<HTMLElement>('nav[data-scope="switcher"]') ?? element;
  return {
    mark() {
      nav.setAttribute("data-scrolling", "");
      const previous = settleTimers.get(nav);
      if (previous !== undefined) window.clearTimeout(previous);
      settleTimers.set(nav, window.setTimeout(() => {
        settleTimers.delete(nav);
        nav.removeAttribute("data-scrolling");
      }, SCROLL_SETTLE_MS));
    },
    // A pending settle still ends the mark: the effects re-subscribe on new content mid-scroll.
    dispose() {
      if (!settleTimers.has(nav)) nav.removeAttribute("data-scrolling");
    },
  };
}

/** One settle timer per switcher, shared by every subscription that marks it. */
const settleTimers = new WeakMap<HTMLElement, number>();

interface Band {
  left: number;
  right: number;
  top: number;
  bottom: number;
}

/**
 * The band a switcher's list sits in: the list's own span along the strip, across the whole
 * strip it stands in (the titlebar or the window strip), so its gaps, labels and padding count.
 */
function bandOf(list: HTMLElement, vertical: boolean): Band {
  const own = list.getBoundingClientRect();
  const strip = vertical ? null : list.closest('[data-scope="shell"]:is([data-part="titlebar"], [data-part="window-strip"])');
  const across = strip?.getBoundingClientRect() ?? own;
  return { left: own.left, right: own.right, top: Math.min(own.top, across.top), bottom: Math.max(own.bottom, across.bottom) };
}

/**
 * Calls `onWheel` for a wheel turned anywhere over a switcher's band (`bounds`), not only over
 * its items: the shell's titlebar keeps presses on its gaps for the window drag, so the items'
 * list sees none of them there (owner 2026-10-03). `over` says whether the wheel was over the
 * list's own items or elsewhere in the band. A control of another region over the band (the
 * search button, the window controls) keeps its wheel.
 */
export function listenBandWheel(
  list: HTMLElement,
  bounds: () => Band | null,
  onWheel: (event: WheelEvent, over: "list" | "band") => void,
): () => void {
  const nav = list.closest('nav[data-scope="switcher"]') ?? list;
  const listener = (event: WheelEvent) => {
    const target = event.target instanceof Element ? event.target : null;
    if (target !== null && list.contains(target)) {
      onWheel(event, "list");
      return;
    }
    if (target !== null && !nav.contains(target) &&
      target.closest('a[href], button, input, select, textarea, [role="button"], [role="dialog"], [role="menu"]') !== null) return;
    const band = bounds();
    if (band === null || event.clientX < band.left || event.clientX > band.right ||
      event.clientY < band.top || event.clientY > band.bottom) return;
    onWheel(event, "band");
  };
  window.addEventListener("wheel", listener, { passive: false });
  return () => window.removeEventListener("wheel", listener);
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
