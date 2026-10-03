import { anatomyClass } from "../anatomy";
// Scroll areas (design-system 7.8).
//   - Tier A (the default for every scroller): native scrolling with the
//     themed `::-webkit-scrollbar` family of `base/scrollbars.css`, a stable
//     gutter, contained overscroll.
//   - Tier B (over art: the voice stage, onboarding and portal panels): the
//     viewport hides its scrollbar and a sibling overlay scrollbar shows a
//     thumb driven by a scroll-driven animation; where the platform lacks
//     scroll-driven animations (`FEATURES`, never DevTools), one passive
//     scroll listener writes one transform per frame while scrolling (the
//     permitted rAF writer of design-system 5.1). The thumb's size comes
//     from a ResizeObserver; dragging it uses pointer capture; it hides after
//     800 ms without scrolling.
// A viewport with nothing focusable inside is itself a tab stop named by
// `label`. The thumb's size and travel are written on the thumb, the one element
// that reads them: a custom property written on the root would restyle the whole
// message list at every resize.

import {
  useEffect,
  useRef,
  type CSSProperties,
  type PointerEvent,
  type ReactNode,
  type RefObject,
} from "react";

import { FEATURES } from "../../theme/featureSupport";

/** The Tier B thumb hides after this long without scrolling (logic timer). */
export const SCROLLBAR_IDLE_MS = 800;
/** The smallest thumb, in px. */
const MIN_THUMB = 24;

export interface HubScrollAreaProps {
  tier?: "a" | "b";
  /** The viewport's accessible name, needed when it holds nothing focusable (it becomes a tab stop). */
  label?: string;
  children: ReactNode;
  /** The scrolling element, for owners that restore or anchor scroll positions. */
  viewportRef?: RefObject<HTMLDivElement | null>;
  /** Fade shadows at the scrolled edges. */
  edges?: boolean;
  className?: string;
}

/** The thumb's length and travel for a scroller (pure; exported for tests). */
export function thumbGeometry(
  client: number,
  scroll: number,
  track: number,
): { size: number; travel: number; visible: boolean } {
  if (scroll <= client || client <= 0 || track <= 0) return { size: 0, travel: 0, visible: false };
  const size = Math.max(MIN_THUMB, Math.round((client / scroll) * track));
  return { size, travel: Math.max(0, track - size), visible: true };
}

export function HubScrollArea({ tier = "a", label, children, viewportRef, edges = false, className }: HubScrollAreaProps) {
  const ownViewport = useRef<HTMLDivElement | null>(null);
  const viewport = viewportRef ?? ownViewport;
  const rootRef = useRef<HTMLDivElement | null>(null);
  const thumbRef = useRef<HTMLDivElement | null>(null);
  const trackRef = useRef<HTMLDivElement | null>(null);

  // Tier B: thumb geometry from a ResizeObserver; the scroll position through
  // the scroll-driven animation, or the permitted rAF writer.
  useEffect(() => {
    if (tier !== "b") return;
    const scroller = viewport.current;
    const root = rootRef.current;
    const track = trackRef.current;
    const thumb = thumbRef.current;
    if (scroller === null || root === null || track === null || thumb === null) return;
    let geometry = thumbGeometry(0, 0, 0);
    let frame: number | null = null;
    let idle: number | null = null;

    const writePosition = () => {
      frame = null;
      const max = scroller.scrollHeight - scroller.clientHeight;
      const progress = max <= 0 ? 0 : scroller.scrollTop / max;
      thumb.style.transform = `translateY(${progress * geometry.travel}px)`;
    };
    const measure = () => {
      geometry = thumbGeometry(scroller.clientHeight, scroller.scrollHeight, track.clientHeight);
      thumb.style.setProperty("--hub-scroll-thumb-size", `${geometry.size}px`);
      thumb.style.setProperty("--hub-scroll-thumb-travel", `${geometry.travel}px`);
      if (geometry.visible) root.dataset.overflowing = "";
      else delete root.dataset.overflowing;
      if (!FEATURES.scrollDrivenAnimations) writePosition();
    };
    const onScroll = () => {
      root.dataset.scrolling = "";
      if (idle !== null) window.clearTimeout(idle);
      idle = window.setTimeout(() => {
        idle = null;
        delete root.dataset.scrolling;
      }, SCROLLBAR_IDLE_MS);
      if (!FEATURES.scrollDrivenAnimations && frame === null) frame = requestAnimationFrame(writePosition);
    };

    const observer = new ResizeObserver(measure);
    observer.observe(scroller);
    const content = scroller.firstElementChild;
    if (content !== null) observer.observe(content);
    observer.observe(track);
    scroller.addEventListener("scroll", onScroll, { passive: true });
    measure();
    return () => {
      observer.disconnect();
      scroller.removeEventListener("scroll", onScroll);
      if (frame !== null) cancelAnimationFrame(frame);
      if (idle !== null) window.clearTimeout(idle);
    };
  }, [tier, viewport]);

  // Edge fades without scroll-driven animations: one passive listener marks
  // the ends (attribute writes only when they change).
  useEffect(() => {
    const scroller = viewport.current;
    const root = rootRef.current;
    if (!edges || FEATURES.scrollDrivenAnimations || scroller === null || root === null) return;
    const mark = () => {
      const start = scroller.scrollTop > 0;
      const end = scroller.scrollTop + scroller.clientHeight < scroller.scrollHeight - 1;
      if (start !== root.hasAttribute("data-scrolled-start")) root.toggleAttribute("data-scrolled-start", start);
      if (end !== root.hasAttribute("data-more-end")) root.toggleAttribute("data-more-end", end);
    };
    mark();
    scroller.addEventListener("scroll", mark, { passive: true });
    const observer = new ResizeObserver(mark);
    observer.observe(scroller);
    return () => {
      scroller.removeEventListener("scroll", mark);
      observer.disconnect();
    };
  }, [edges, viewport]);

  // Dragging the thumb scrolls proportionally, with pointer capture.
  const drag = useRef<{ y: number; top: number; pointer: number } | null>(null);
  function onThumbPointerDown(event: PointerEvent<HTMLDivElement>) {
    const scroller = viewport.current;
    if (event.button !== 0 || scroller === null) return;
    event.preventDefault();
    event.currentTarget.setPointerCapture(event.pointerId);
    drag.current = { y: event.clientY, top: scroller.scrollTop, pointer: event.pointerId };
  }
  function onThumbPointerMove(event: PointerEvent<HTMLDivElement>) {
    const current = drag.current;
    const scroller = viewport.current;
    const track = trackRef.current;
    if (current === null || scroller === null || track === null || current.pointer !== event.pointerId) return;
    const geometry = thumbGeometry(scroller.clientHeight, scroller.scrollHeight, track.clientHeight);
    if (geometry.travel === 0) return;
    const ratio = (scroller.scrollHeight - scroller.clientHeight) / geometry.travel;
    scroller.scrollTop = current.top + (event.clientY - current.y) * ratio;
  }
  function endThumbDrag() {
    drag.current = null;
  }

  return (
    <div
      ref={rootRef}
      data-scope="scroll-area"
      data-part="root"
      data-tier={tier}
      data-timeline={FEATURES.scrollDrivenAnimations ? "" : undefined}
      data-edges={edges ? "" : undefined}
      className={anatomyClass("scroll-area", "root", className)}
    >
      <div
        ref={viewport}
        data-scope="scroll-area"
        data-part="viewport"
        tabIndex={label === undefined ? undefined : 0}
        role={label === undefined ? undefined : "region"}
        aria-label={label} className="hub-has-scope hub-scope-scroll-area hub-has-part hub-part-viewport"
      >
        <div data-scope="scroll-area" data-part="content" className="hub-has-scope hub-scope-scroll-area hub-has-part hub-part-content">
          {children}
        </div>
      </div>
      {edges && (
        <>
          <div data-scope="scroll-area" data-part="edge-start" aria-hidden="true" className="hub-has-scope hub-scope-scroll-area hub-has-part hub-part-edge-start" />
          <div data-scope="scroll-area" data-part="edge-end" aria-hidden="true" className="hub-has-scope hub-scope-scroll-area hub-has-part hub-part-edge-end" />
        </>
      )}
      {tier === "b" && (
        <div ref={trackRef} data-scope="scroll-area" data-part="scrollbar" data-orientation="vertical" aria-hidden="true" className="hub-has-scope hub-scope-scroll-area hub-has-part hub-part-scrollbar">
          <div
            ref={thumbRef}
            data-scope="scroll-area"
            data-part="thumb"
            style={{ "--hub-scroll-thumb-size": "0px" } as CSSProperties}
            onPointerDown={onThumbPointerDown}
            onPointerMove={onThumbPointerMove}
            onPointerUp={endThumbDrag}
            onPointerCancel={endThumbDrag} className="hub-has-scope hub-scope-scroll-area hub-has-part hub-part-thumb"
          />
        </div>
      )}
    </div>
  );
}
