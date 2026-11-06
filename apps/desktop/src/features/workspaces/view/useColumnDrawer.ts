// The Canvas column as a drawer (0.0.1 test #110). Folded, it leaves no rail: the windows take the
// full width, and a pointer resting on the Canvas's left edge for a moment opens the column, which
// stays open until its own fold button closes it. The column slides in and out on the compositor
// (`transform` and `opacity` on the nav region only); the windows take their new frames once, as a
// window resize does, never re-laying out their chats per frame.

import { useCallback, useLayoutEffect, useRef, useState, type PointerEvent } from "react";

import { tokenTime } from "../../../shared/ui/overlay/useHubFloating";
import { readNavCollapsed, writeNavCollapsed } from "../state/navColumn";

/** How long the pointer rests on the left edge before the column opens (an intent, not a pass). */
const EDGE_INTENT_MS = 200;
/**
 * The hot zone reaches from the window's edge when the Canvas starts within this distance of it,
 * else only this far over the gap before the Canvas (Relay's doors and Horizon's dock stay
 * clickable); and this far into the Canvas.
 */
const EDGE_REACH_PX = 16;
const EDGE_GAP_PX = 4;
const EDGE_INSIDE_PX = 6;

/**
 * Places the hot zone (a fixed element in the body) over the Canvas's left edge and the gutter
 * before it, so the pointer finds it at the window's edge in every look; it follows resizes. It
 * measures in the next frame, after the fold's own layout, never forcing one in the commit.
 */
function placeEdge(zone: HTMLElement | null): (() => void) | undefined {
  if (zone === null) return undefined;
  let frame = 0;
  const place = () => {
    frame = 0;
    const route = document.querySelector<HTMLElement>(".workspace-route");
    if (route === null) return;
    const rect = route.getBoundingClientRect();
    const left = rect.left <= EDGE_REACH_PX ? 0 : rect.left - EDGE_GAP_PX;
    Object.assign(zone.style, { left: `${left}px`, top: `${rect.top}px`,
      width: `${rect.left + EDGE_INSIDE_PX - left}px`, height: `${rect.height}px` });
  };
  const schedule = () => { if (frame === 0) frame = requestAnimationFrame(place); };
  schedule();
  window.addEventListener("resize", schedule, { passive: true });
  return () => {
    cancelAnimationFrame(frame);
    window.removeEventListener("resize", schedule);
  };
}

function columnElement(): HTMLElement | null {
  return document.getElementById("hub-shell-nav");
}

function reducedMotion(): boolean {
  return document.documentElement.dataset.hubMotion === "reduced";
}

/**
 * Slides the column in (`entering`) or out, or returns null (reduced motion). The way out keeps its
 * end pose until the fold commits and cancels it.
 */
function slide(entering: boolean): Animation | null {
  const column = columnElement();
  if (column === null || reducedMotion()) return null;
  const duration = tokenTime(column, "--hub-motion-control");
  if (duration === 0) return null;
  const hidden = { transform: "translateX(-100%)", opacity: 0 };
  const shown = { transform: "none", opacity: 1 };
  column.style.willChange = "transform, opacity";
  const animation = column.animate(entering ? [hidden, shown] : [shown, hidden], {
    duration,
    easing: getComputedStyle(column).getPropertyValue("--hub-ease-standard").trim() || "ease-out",
    fill: entering ? "none" : "forwards",
  });
  const settle = () => { column.style.willChange = ""; };
  animation.finished.then(settle, settle);
  return animation;
}

export interface ColumnDrawer {
  collapsed: boolean;
  open(): void;
  close(): void;
  /** The left edge's hot zone (rendered while folded, in the body). */
  edgeRef(zone: HTMLElement | null): (() => void) | undefined;
  edge: {
    onPointerEnter(event: PointerEvent<HTMLElement>): void;
    onPointerLeave(): void;
    onPointerDown(): void;
  };
}

export function useColumnDrawer(): ColumnDrawer {
  const [collapsed, setCollapsed] = useState(readNavCollapsed);
  const intent = useRef(0);
  const entering = useRef(false);
  const leaving = useRef<Animation | null>(null);

  const open = useCallback(() => {
    window.clearTimeout(intent.current);
    if (!collapsed) return;
    writeNavCollapsed(false);
    entering.current = true;
    setCollapsed(false);
  }, [collapsed]);

  const close = useCallback(() => {
    if (collapsed) return;
    writeNavCollapsed(true);
    const exit = slide(false);
    if (exit === null) {
      setCollapsed(true);
      return;
    }
    // The windows take their new frames in one frame of their own, after the slide.
    void exit.finished.then(() => requestAnimationFrame(() => {
      leaving.current = exit;
      setCollapsed(true);
    }), () => undefined);
  }, [collapsed]);

  // The column is in the layout once unfolded and slides in from there; folded, it drops the
  // slide's kept end pose in the commit that hides it.
  useLayoutEffect(() => {
    if (collapsed) {
      leaving.current?.cancel();
      leaving.current = null;
      return;
    }
    if (!entering.current) return;
    entering.current = false;
    slide(true);
  }, [collapsed]);

  useLayoutEffect(() => () => window.clearTimeout(intent.current), []);

  return {
    collapsed,
    open,
    close,
    edgeRef: placeEdge,
    edge: {
      onPointerEnter: (event) => {
        // A touch has no resting pointer: its press opens the column (onPointerDown).
        if (event.pointerType === "touch") return;
        window.clearTimeout(intent.current);
        intent.current = window.setTimeout(open, EDGE_INTENT_MS);
      },
      onPointerLeave: () => window.clearTimeout(intent.current),
      onPointerDown: open,
    },
  };
}
