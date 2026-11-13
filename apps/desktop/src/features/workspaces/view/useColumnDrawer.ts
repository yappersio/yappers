// The Canvas column as a drawer (0.0.1 test #110, #206). Folded, it leaves no rail: the windows
// take the full width, and a reveal button on the Canvas's left edge fades in when the pointer
// comes near it. The choice belongs to the active Canvas in the account's layout document; a
// Canvas with no panels always starts unfolded. The column slides in and out on the compositor
// (`transform` and `opacity` on the nav region only); the windows take their new frames once, as a
// window resize does, never re-laying out their chats per frame.

import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";

import { tokenTime } from "../../../shared/ui/overlay/useHubFloating";
import type { Workspace } from "../model/types";
import { workspaceStore } from "../state/workspaceStore";

/** How far into the Canvas the revealed column button answers the pointer (#206). */
const EDGE_REVEAL_PX = 56;
/** The gutter before a Canvas that does not start at the window's edge. */
const EDGE_GAP_PX = 4;

/**
 * Places the reveal zone (a fixed element in the body) over the Canvas's left edge, so the
 * pointer finds it at the window's edge in every look; it follows resizes. It measures in the next
 * frame, after the fold's own layout, never forcing one in the commit. The zone itself passes
 * pointer events through; moving within its reach only flips `data-near`, which fades the button
 * in without re-rendering React.
 */
function placeEdge(zone: HTMLElement | null): (() => void) | undefined {
  if (zone === null) return undefined;
  let frame = 0;
  let near = false;
  const reach = { left: 0, right: 0 };
  const place = () => {
    frame = 0;
    const route = document.querySelector<HTMLElement>(".workspace-route");
    if (route === null) return;
    const rect = route.getBoundingClientRect();
    const left = rect.left <= EDGE_REVEAL_PX ? 0 : rect.left - EDGE_GAP_PX;
    const right = rect.left + EDGE_REVEAL_PX;
    reach.left = left;
    reach.right = right;
    Object.assign(zone.style, { left: `${left}px`, top: `${rect.top}px`,
      width: `${right - left}px`, height: `${rect.height}px` });
  };
  const schedule = () => { if (frame === 0) frame = requestAnimationFrame(place); };
  const pointer = (event: globalThis.PointerEvent) => {
    const next = event.clientX >= reach.left && event.clientX <= reach.right;
    if (next === near) return;
    near = next;
    zone.toggleAttribute("data-near", next);
  };
  schedule();
  window.addEventListener("resize", schedule, { passive: true });
  window.addEventListener("pointermove", pointer, { passive: true });
  return () => {
    cancelAnimationFrame(frame);
    window.removeEventListener("resize", schedule);
    window.removeEventListener("pointermove", pointer);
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
  /** The left edge's reveal zone (rendered while folded, in the body). */
  edgeRef(zone: HTMLElement | null): (() => void) | undefined;
}

export function useColumnDrawer(workspace: Workspace): ColumnDrawer {
  const hasWindows = Object.keys(workspace.windows).length > 0;
  const [collapsed, setCollapsed] = useState(() =>
    hasWindows && workspace.navCollapsed === true);
  const entering = useRef(false);
  const leaving = useRef<Animation | null>(null);

  // A Canvas with no panels is never folded; the account's choice resumes when a panel returns.
  useEffect(() => {
    if (!hasWindows) {
      setCollapsed(false);
      if (workspace.navCollapsed === true) {
        workspaceStore.setNavCollapsed(workspace.id, false);
      }
      return;
    }
    setCollapsed(workspace.navCollapsed === true);
  }, [hasWindows, workspace.id, workspace.navCollapsed]);

  const open = useCallback(() => {
    if (!collapsed) return;
    workspaceStore.setNavCollapsed(workspace.id, false);
    entering.current = true;
    setCollapsed(false);
  }, [collapsed, workspace.id]);

  const close = useCallback(() => {
    if (collapsed || !hasWindows) return;
    const commit = () => {
      setCollapsed(true);
      workspaceStore.setNavCollapsed(workspace.id, true);
    };
    const exit = slide(false);
    if (exit === null) {
      commit();
      return;
    }
    // The windows take their new frames in one frame of their own, after the slide.
    void exit.finished.then(() => requestAnimationFrame(() => {
      leaving.current = exit;
      commit();
    }), () => undefined);
  }, [collapsed, hasWindows, workspace.id]);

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

  return { collapsed, open, close, edgeRef: placeEdge };
}
